// Turn-by-turn navigation for the Ride page: pure logic, no page, map or
// network access, so it can be tested on its own. The Ride page feeds it
// location fixes and shows (and speaks) what it returns.
//
// A route is what POST /api/nav/route returns in `routes[n]`.

const RAD = Math.PI / 180;
const EARTH_M = 6371008.8;
const finite = (n) => typeof n === "number" && Number.isFinite(n);
const clamp = (n, lo, hi) => Math.min(hi, Math.max(lo, n));

function haversineM(lat1, lon1, lat2, lon2) {
  const dLat = (lat2 - lat1) * RAD, dLon = (lon2 - lon1) * RAD;
  const h = Math.sin(dLat / 2) ** 2 + Math.cos(lat1 * RAD) * Math.cos(lat2 * RAD) * Math.sin(dLon / 2) ** 2;
  return 2 * EARTH_M * Math.atan2(Math.sqrt(h), Math.sqrt(1 - h));
}
const angleDiff = (a, b) => { const d = Math.abs(a - b) % 360; return d > 180 ? 360 - d : d; };
const COMPASS = ["north", "north-east", "east", "south-east", "south", "south-west", "west", "north-west"];
const compassName = (deg) => COMPASS[Math.round((((deg % 360) + 360) % 360) / 45) % 8];
// "Turn left onto Mission Blvd" -> "turn left onto Mission Blvd" (but leave "US-101" alone)
const lcFirst = (s) => (s && /[A-Z]/.test(s[0]) && !/[A-Z]/.test(s[1] || "") ? s[0].toLowerCase() + s.slice(1) : s || "");

// ---- Spoken and written numbers --------------------------------------------
const ONES = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen"];
const TENS = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
function words(n) {
  if (n < 20) return ONES[n];
  if (n < 100) return TENS[Math.floor(n / 10)] + (n % 10 ? " " + ONES[n % 10] : "");
  if (n < 1000) return ONES[Math.floor(n / 100)] + " hundred" + (n % 100 ? " " + words(n % 100) : "");
  return String(n);
}
const decimalWords = (v) => { // 1.3 -> "one point three"
  const [whole, frac] = v.toFixed(1).split(".");
  return frac === "0" ? words(+whole) : `${words(+whole)} point ${words(+frac)}`;
};

export function distanceLabel(metres, unit = "mi") {
  const m = finite(metres) ? Math.max(0, metres) : 0;
  if (unit === "km") {
    if (m < 950) {
      const v = Math.max(m < 100 ? 10 : 0, m < 100 ? Math.round(m / 10) * 10 : Math.round(m / 50) * 50);
      return { value: String(v), unit: "m", text: `${v} m`, spoken: `${words(v)} metres` };
    }
    const km = m / 1000, v = km < 10 ? Math.round(km * 10) / 10 : Math.round(km);
    const spoken = v === 1 ? "one kilometre" : `${v < 10 ? decimalWords(v) : words(v)} kilometres`;
    return { value: String(v), unit: "km", text: `${v} km`, spoken };
  }
  const ft = m * 3.28084;
  if (ft < 950) {
    const v = ft < 100 ? Math.max(10, Math.round(ft / 10) * 10) : ft < 500 ? Math.round(ft / 50) * 50 : Math.round(ft / 100) * 100;
    return { value: String(v), unit: "ft", text: `${v} ft`, spoken: `${words(v)} feet` };
  }
  const mi = m / 1609.344;
  const v = mi < 10 ? Math.round(mi * 10) / 10 : Math.round(mi);
  let spoken;
  if (mi < 0.95) {
    if (Math.abs(mi - 0.25) < 0.04) spoken = "a quarter mile";
    else if (Math.abs(mi - 0.5) < 0.06) spoken = "half a mile";
    else if (Math.abs(mi - 0.75) < 0.04) spoken = "three quarters of a mile";
    else spoken = `${words(Math.round(mi * 10))} ${Math.round(mi * 10) === 1 ? "tenth" : "tenths"} of a mile`;
  } else if (v === 1) spoken = "one mile";
  else if (v === 1.5) spoken = "a mile and a half";
  else if (v < 10 && v % 1 === 0.5) spoken = `${words(Math.floor(v))} and a half miles`;
  else spoken = `${v < 10 ? decimalWords(v) : words(v)} miles`;
  return { value: String(v), unit: "mi", text: `${v} mi`, spoken };
}

export function durationLabel(seconds) {
  const mins = Math.max(1, Math.round((finite(seconds) ? seconds : 0) / 60));
  const h = Math.floor(mins / 60), m = mins % 60;
  return h ? (m ? `${h} h ${m} min` : `${h} h`) : `${m} min`;
}

export function clockLabel(ms) {
  // Newer ICU puts a narrow no-break space before AM/PM; a plain space reads better and tests easier.
  return new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }).replace(/[  ]/g, " ");
}

// ---- Maneuver icons: stroke-only paths on a 0 0 24 24 viewBox ------------------
const ARROWS = {
  straight: "M12 20V5M6 11l6-6 6 6",
  right: "M7 20v-8a3 3 0 0 1 3-3h7M14 5l4 4-4 4",
  left: "M17 20v-8a3 3 0 0 0-3-3H7M10 5L6 9l4 4",
  slight_right: "M8 20v-6l7-7M9 7h6v6",
  slight_left: "M16 20v-6L9 7M15 7H9v6",
  sharp_right: "M6 5v5l10 9M9 19h7v-7",
  sharp_left: "M18 5v5L8 19M15 19H8v-7",
  uturn: "M8 20V10a4 4 0 0 1 8 0v6M13 13l3 3 3-3",
};
const GLYPHS = {
  depart: "M7 21h10M12 17V5M6 11l6-6 6 6",
  arrive: "M7 21V4M7 4h11l-3 4 3 4H7",
  merge: "M6 20c0-5 6-5 6-10V5M18 20c0-5-6-5-6-10M8 8l4-4 4 4",
  fork_left: "M12 21v-7M12 14l-5-6M7 12V8h4M12 14l5-6",
  fork_right: "M12 21v-7M12 14l5-6M17 12V8h-4M12 14l-5-6",
  roundabout_right: "M12 21v-7M12 14a4 4 0 1 1 0-8 4 4 0 1 1 0 8M16 6l4-4M16 2h4v4",
  roundabout_left: "M12 21v-7M12 14a4 4 0 1 1 0-8 4 4 0 1 1 0 8M8 6L4 2M8 2H4v4",
  roundabout_straight: "M12 21v-7M12 14a4 4 0 1 1 0-8 4 4 0 1 1 0 8M12 6V2M9 5l3-3 3 3",
};
const side = (mod) => (/left/.test(mod || "") ? "left" : /right/.test(mod || "") ? "right" : null);
export function maneuverGlyph(step) {
  const { maneuver, modifier } = step || {};
  if (maneuver === "depart" || maneuver === "arrive" || maneuver === "merge") return GLYPHS[maneuver];
  if (maneuver === "fork") return GLYPHS[`fork_${side(modifier) || "right"}`];
  if (maneuver === "roundabout") return GLYPHS[`roundabout_${side(modifier) || "straight"}`];
  if (maneuver === "uturn" || modifier === "uturn") return ARROWS.uturn;
  if (maneuver === "on_ramp" || maneuver === "off_ramp") return ARROWS[side(modifier) ? `slight_${side(modifier)}` : "straight"];
  return ARROWS[modifier && ARROWS[modifier] ? modifier : "straight"];
}

// ---- Route geometry, computed once per route object -----------------------------
const prepared = new WeakMap();
function prepare(route) {
  let p = prepared.get(route);
  if (p) return p;
  const pts = route?.points;
  if (!Array.isArray(pts) || pts.length < 2) throw new Error("This route has no shape to follow.");
  const n = pts.length, lat0 = pts[0][0], lon0 = pts[0][1];
  const kx = 111320 * Math.cos(lat0 * RAD), ky = 110574; // metres per degree here: flat-earth is fine over a route
  const x = new Float64Array(n), y = new Float64Array(n), cum = new Float64Array(n);
  const len = new Float64Array(n - 1), brg = new Float64Array(n - 1);
  for (let i = 0; i < n; i++) { x[i] = (pts[i][1] - lon0) * kx; y[i] = (pts[i][0] - lat0) * ky; }
  for (let i = 0; i < n - 1; i++) {
    len[i] = haversineM(pts[i][0], pts[i][1], pts[i + 1][0], pts[i + 1][1]);
    cum[i + 1] = cum[i] + len[i];
    brg[i] = ((Math.atan2(x[i + 1] - x[i], y[i + 1] - y[i]) / RAD) + 360) % 360;
  }
  // Steps: guarantee a depart and an arrive so a bare route still works.
  let steps = Array.isArray(route.steps) ? route.steps.filter(Boolean) : [];
  if (!steps.length) steps = [{ maneuver: "depart", modifier: null, instruction: "Head out", point_index: 0, distance_m: cum[n - 1], duration_s: route.duration_s || 0 },
    { maneuver: "arrive", modifier: null, instruction: "You have arrived", point_index: n - 1, distance_m: 0, duration_s: 0 }];
  const at = [];
  let run = 0;
  for (const s of steps) { run = Math.max(run, cum[clamp(Math.round(s.point_index) || 0, 0, n - 1)]); at.push(run); }
  // Durations from the route; if it gave none, assume a city pace so ETA still moves.
  const anyDur = steps.some((s) => s.duration_s > 0);
  const dur = steps.map((s, i) => {
    if (anyDur) return s.duration_s > 0 ? s.duration_s : 0;
    return i + 1 < steps.length ? (at[i + 1] - at[i]) / 13.4 : 0;
  });
  const remFrom = new Float64Array(steps.length + 1);
  for (let i = steps.length - 1; i >= 0; i--) remFrom[i] = remFrom[i + 1] + dur[i];
  p = { route, n, x, y, cum, len, brg, total: cum[n - 1], steps, at, dur, remFrom, lat0, lon0, kx, ky };
  prepared.set(route, p);
  return p;
}
// Largest i in [0, hi] with a[i] <= v (a is non-decreasing).
function floorIndex(a, v, hi) {
  let lo = 0, h = hi;
  while (lo < h) { const mid = (lo + h + 1) >> 1; if (a[mid] <= v) lo = mid; else h = mid - 1; }
  return lo;
}

export function congestionAhead(route, along_m = 0) {
  const g = prepare(route), out = [];
  for (const c of route.congestion || []) {
    const a = clamp(Math.round(c.from_index), 0, g.n - 1), b = clamp(Math.round(c.to_index), 0, g.n - 1);
    const from = Math.max(g.cum[Math.min(a, b)], along_m), to = g.cum[Math.max(a, b)];
    if (to > from) out.push({ level: c.level, from_m: from, to_m: to });
  }
  return out.sort((p, q) => p.from_m - q.from_m);
}

// ---- Tuning ----------------------------------------------------------------------
const OFF_MIN_M = 35;            // never call a fix off-route within this of the road...
const OFF_ACCURACY_X = 2;        // ...or within this many times its reported accuracy
const UNUSABLE_ACCURACY_M = 100; // a fix this vague says nothing about being off route
const DISCARD_ACCURACY_M = 200;  // and this vague isn't even used to move the dot
const OFF_FIXES = 3, OFF_MS = 3000, OFF_MS_ALONE = 8000; // 3 bad fixes over 3 s, or 8 s of them
const OFF_MOVE_M = 40;          // standing still off the road (a car park) is not "off route"
const OFF_MOVE_UNJOINED_M = 150, OFF_MS_UNJOINED = 10000; // never yet on the route: be patient
const REROUTE_COOLOFF_MS = 15000, REROUTE_COOLOFF_M = 100;
const HEADING_PENALTY_M = 40;   // a snap against the heading costs as much as being 40 m further away
const MIN_HEADING_SPEED = 2;    // m/s; below that heading is noise
const STOPPED_MPS = 1;
// Distances at which to announce a coming maneuver, by road speed. Round, easily said numbers.
const EARLY = {
  mi: { fast: [3219, 805], mid: [805, 402], slow: [402] },   // 2 mi + half mile, half + quarter mile, quarter mile
  km: { fast: [3000, 800], mid: [800, 400], slow: [400] },
};
const FAST_MPS = 22, MID_MPS = 13; // ~50 mph, ~29 mph
const DEFAULT_MPS = 11;

function actionText(step) {
  const m = step.modifier, s = side(m);
  switch (step.maneuver) {
    case "turn": case "end_of_road":
      if (m === "uturn") return "make a U-turn";
      if (m === "straight" || !m) return "continue straight";
      return `turn ${m.startsWith("slight") ? "slightly " : m.startsWith("sharp") ? "sharply " : ""}${s}`;
    case "continue": return s ? `keep ${s}` : "continue straight";
    case "merge": return "merge";
    case "on_ramp": return "take the ramp";
    case "off_ramp": return step.exit ? `take exit ${step.exit}` : "take the exit";
    case "fork": return s ? `keep ${s}` : "continue";
    case "roundabout": return "enter the roundabout";
    case "uturn": return "make a U-turn";
    case "arrive": return "arrive at your destination";
    default: return "continue";
  }
}
const phrase = (step) => lcFirst(step.instruction) || actionText(step);

// What Marie speaks from when the rider asks "what's my next turn?": the engine's
// State in words. No coordinates, ever: this leaves the page for the voice server.
export function statusReport(state, { destination = "", unit = "mi" } = {}) {
  const empty = { status: "no_route", destination: "", next: null, then: null, remaining_distance: "", remaining_time: "", arrival_time: "" };
  if (!state) return empty;
  const status = state.status === "arrived" ? "arrived" : state.status === "off_route" ? "off_route" : "navigating";
  const say = (step) => (step ? step.instruction || actionText(step) : null);
  const next = status !== "arrived" && state.next?.step
    ? { instruction: say(state.next.step), distance: distanceLabel(state.next.distance_m, unit).spoken } : null;
  return {
    status, destination: typeof destination === "string" ? destination : "",
    next, then: next ? say(state.then) : null,
    remaining_distance: distanceLabel(state.remaining_m, unit).spoken,
    remaining_time: status === "arrived" ? "" : durationLabel(state.remaining_s),
    arrival_time: status === "arrived" ? "" : clockLabel(state.eta_ms),
  };
}

export function createNavigator(route, { unit = "mi", now = Date.now } = {}) {
  let g = prepare(route);
  const u = unit === "km" ? "km" : "mi";
  // Kept across a reroute: the rider's pace, last speed, and when we last asked.
  const keep = { lastAt: null, lastX: null, lastY: null, spd: null, factor: 1, act: 0, pred: 0, rerouteAt: null, rerouteX: 0, rerouteY: 0 };
  let s, last = null;
  const fresh = () => ({
    seg: 0, along: null, said: new Set(), run: null, offConfirmed: false, joined: false,
    arrived: false, announceStart: true, prevAlong: null, prevRem: null, firstSeen: false,
  });
  s = fresh();

  // Pull the fix onto the route. Search forward of where we were first, widen only when lost.
  function snap(x, y, speed, heading, dt, acc) {
    const useHeading = finite(heading) && speed != null && speed >= MIN_HEADING_SPEED;
    const spd = speed || 0;
    const expect = s.along == null ? 0 : s.along + spd * Math.min(dt, 60);
    const allow = Math.max(40, 1.5 * spd * dt + acc);
    const fwdPen = 0.02, backPen = 0.15;
    let best = null;
    const scan = (from, to) => {
      for (let i = from; i <= to; i++) {
        const dx = g.x[i + 1] - g.x[i], dy = g.y[i + 1] - g.y[i], l2 = dx * dx + dy * dy;
        let t = l2 > 0 ? ((x - g.x[i]) * dx + (y - g.y[i]) * dy) / l2 : 0;
        t = clamp(t, 0, 1);
        const d = Math.hypot(x - (g.x[i] + t * dx), y - (g.y[i] + t * dy));
        if (best && d >= best.score) continue; // penalties only add, so this can't win
        const along = g.cum[i] + t * g.len[i];
        const delta = along - expect;
        let score = d;
        if (useHeading) score += (angleDiff(heading, g.brg[i]) / 180) * HEADING_PENALTY_M;
        if (delta > allow) score += (delta - allow) * fwdPen;
        else if (delta < -allow) score += (-delta - allow) * backPen;
        if (!best || score < best.score) best = { seg: i, t, d, along, score };
      }
    };
    const base = s.along ?? 0;
    const lo = floorIndex(g.cum, Math.max(0, base - 100), g.n - 2);
    const hi = floorIndex(g.cum, base + 300 + 2 * spd * Math.min(dt, 120), g.n - 2);
    if (s.along != null) scan(lo, hi);
    const lost = !best || best.d > Math.max(60, 2.5 * acc);
    if (lost) {
      const windowBest = best;
      best = null;
      scan(0, g.n - 2);
      if (windowBest && windowBest.score <= best.score + 10) best = windowBest;
    }
    // Hold still rather than creep backwards with GPS jitter.
    if (s.along != null && best.along < s.along && s.along - best.along < 40) {
      best = { ...best, seg: s.seg, along: s.along, t: clamp((s.along - g.cum[s.seg]) / (g.len[s.seg] || 1), 0, 1) };
    }
    return best;
  }

  function update(fix) {
    if (!fix || !finite(fix.lat) || !finite(fix.lon)) return last || initial();
    const acc = finite(fix.accuracy) && fix.accuracy > 0 ? fix.accuracy : 25;
    if (acc > DISCARD_ACCURACY_M && last) return { ...last, reroute: false, say: [] };
    let at = finite(fix.at) ? fix.at : now();
    let dt = keep.lastAt == null ? 0 : Math.max(0, (at - keep.lastAt) / 1000);
    if (keep.lastAt != null && at < keep.lastAt) at = keep.lastAt;
    const x = (fix.lon - g.lon0) * g.kx, y = (fix.lat - g.lat0) * g.ky;

    // Speed: the device's, or worked out from the last two fixes when it is missing.
    let v0 = finite(fix.speed) && fix.speed >= 0 ? fix.speed : null;
    if (v0 == null && keep.lastX != null && dt >= 0.5) v0 = Math.min(70, Math.hypot(x - keep.lastX, y - keep.lastY) / dt);
    if (v0 != null) keep.spd = keep.spd == null ? v0 : keep.spd + (v0 - keep.spd) * 0.5;
    const spd = keep.spd;
    const heading = finite(fix.heading) ? fix.heading : null;
    const stopped = v0 != null && v0 < STOPPED_MPS;

    const sn = snap(x, y, spd, heading, dt, acc);
    s.seg = sn.seg; s.along = sn.along;
    const along = sn.along;
    const sx = g.x[sn.seg] + sn.t * (g.x[sn.seg + 1] - g.x[sn.seg]), sy = g.y[sn.seg] + sn.t * (g.y[sn.seg + 1] - g.y[sn.seg]);
    const off = Math.hypot(x - sx, y - sy);
    const say = [];
    const remM = g.total - along;
    const endDist = Math.hypot(x - g.x[g.n - 1], y - g.y[g.n - 1]);

    // Off route: needs a few bad fixes over a few seconds, real movement, and decent accuracy.
    const tol = Math.max(OFF_MIN_M, OFF_ACCURACY_X * acc);
    if (off <= tol) { s.run = null; s.offConfirmed = false; s.joined = true; }
    else if (acc <= UNUSABLE_ACCURACY_M && dt >= 0) {
      if (!s.run) s.run = { t: at, n: 0, x, y, moved: 0 };
      if (at > (s.run.lastAt ?? -1)) s.run.n++;
      s.run.lastAt = at;
      s.run.moved = Math.max(s.run.moved, Math.hypot(x - s.run.x, y - s.run.y));
      const span = at - s.run.t;
      const needMove = s.joined ? Math.max(OFF_MOVE_M, acc) : OFF_MOVE_UNJOINED_M;
      const needMs = s.joined ? OFF_MS : OFF_MS_UNJOINED;
      if (!s.arrived && s.run.moved >= needMove && span >= needMs && (s.run.n >= OFF_FIXES || span >= OFF_MS_ALONE)) s.offConfirmed = true;
    }
    let reroute = false;
    if (s.offConfirmed && !s.arrived) {
      if (keep.rerouteAt == null || (at - keep.rerouteAt >= REROUTE_COOLOFF_MS && Math.hypot(x - keep.rerouteX, y - keep.rerouteY) >= REROUTE_COOLOFF_M)) {
        reroute = true; keep.rerouteAt = at; keep.rerouteX = x; keep.rerouteY = y;
        say.push("Rerouting.");
      }
    }

    // Arrival: at the end, or close to it and stopped.
    let arrivedNow = false;
    if (!s.arrived && (remM <= 25 || (remM <= 150 && stopped && endDist <= Math.max(60, acc)))) {
      s.arrived = arrivedNow = true;
    }
    const status = s.arrived ? "arrived" : s.offConfirmed ? "off_route" : "on_route";

    // Where we are in the steps.
    const k = floorIndex(g.at, s.arrived ? g.total : along, g.steps.length - 1);
    let nextIdx = -1;
    if (!s.arrived) for (let i = k + 1; i < g.steps.length; i++) if (g.at[i] > along) { nextIdx = i; break; }
    const step = g.steps[k];
    const nextStep = nextIdx >= 0 ? g.steps[nextIdx] : null;
    const dNext = nextIdx >= 0 ? g.at[nextIdx] - along : 0;
    // Road speed for scaling prompts: live if moving, else what the route expects on this step.
    const expected = nextIdx >= 0 && g.dur[nextIdx - 1] > 0 && g.at[nextIdx] > g.at[nextIdx - 1] ? (g.at[nextIdx] - g.at[nextIdx - 1]) / g.dur[nextIdx - 1] : DEFAULT_MPS;
    const v = spd != null && spd >= MIN_HEADING_SPEED ? spd : expected;
    const chainGap = clamp(v * 8, 200, 500);
    let thenIdx = nextIdx >= 0 && nextIdx + 1 < g.steps.length && g.at[nextIdx + 1] - g.at[nextIdx] <= chainGap ? nextIdx + 1 : -1;
    // Arriving right after a turn is worth a mention, but "then arrive" after the arrive step itself isn't.

    // Time left: partial current step plus all later steps, nudged by how the rider is really doing.
    let rem = 0;
    if (!s.arrived) {
      const segLen = g.at[k + 1] - g.at[k];
      const frac = k + 1 < g.steps.length && segLen > 0 ? clamp((along - g.at[k]) / segLen, 0, 1) : 1;
      rem = k + 1 < g.steps.length ? g.dur[k] * (1 - frac) + g.remFrom[k + 1] : 0;
      if (s.prevRem != null && dt > 0 && dt <= 15 && v0 != null && v0 > 1.5) {
        const decay = Math.exp(-dt / 150);
        keep.act = keep.act * decay + dt;
        keep.pred = keep.pred * decay + Math.max(0, s.prevRem - rem);
      }
      let target = 1;
      if (keep.pred >= 45) { const ratio = keep.act / keep.pred; if (Math.abs(ratio - 1) > 0.1) target = clamp(ratio, 0.7, 1.6); }
      keep.factor += (target - keep.factor) * (dt > 0 ? 1 - Math.exp(-dt / 45) : 0);
      s.prevRem = rem;
      rem *= 1 + (keep.factor - 1) * 0.7;
    }
    s.prevAlong = along;

    // Voice prompts.
    const key = (a, b) => `${a}:${b}`;
    const enough = (idx, thr) => g.at[idx] - (idx > 0 ? g.at[idx - 1] : 0) >= thr * 0.95;
    const lbl = (m) => distanceLabel(m, u);
    const chain = thenIdx >= 0 ? `, then ${actionText(g.steps[thenIdx])}` : "";
    if (arrivedNow) say.push("You have arrived.");
    else if (status === "on_route" && nextStep) {
      const tiers = (EARLY[u][v >= FAST_MPS ? "fast" : v >= MID_MPS ? "mid" : "slow"]).filter((m) => nextStep.maneuver !== "arrive" || m <= 1700);
      if (s.announceStart) {
        s.announceStart = false;
        const dir = compassName(sn.seg >= 0 ? g.brg[sn.seg] : 0), road = step.road ? ` on ${step.road}` : "";
        const lead = along <= 100 ? "Head" : "Continue";
        const tail = dNext < 150 ? `then ${phrase(nextStep)}` : `then in ${lbl(dNext).spoken} ${phrase(nextStep)}`;
        say.push(`${lead} ${dir}${road}, ${tail}`);
        for (const m of tiers) if (m >= dNext) s.said.add(key(nextIdx, m));
      } else {
        const nowAt = clamp(v * 4 + 20, 30, 160);
        if (nextStep.maneuver !== "arrive" && dNext <= nowAt && !s.said.has(key(nextIdx, "now"))) {
          s.said.add(key(nextIdx, "now"));
          for (const m of tiers) s.said.add(key(nextIdx, m)); // anything earlier is now stale
          say.push(`${nextStep.instruction || actionText(nextStep)}${chain}`);
        } else {
          const due = tiers.filter((m) => m >= dNext && !s.said.has(key(nextIdx, m)));
          if (due.length) {
            for (const m of due) s.said.add(key(nextIdx, m));
            const m = due[due.length - 1]; // the nearest one reached; larger ones were overtaken
            if (enough(nextIdx, m) && dNext >= m * 0.5) {
              say.push(nextStep.maneuver === "arrive" ? `Your destination is in ${lbl(m).spoken}.`
                : `In ${lbl(m).spoken}, ${phrase(nextStep)}${chain}`);
            }
          }
        }
      }
    }
    if (s.announceStart && status !== "on_route") s.announceStart = false;

    const pos = { lat: route0Lat(sn), lon: route0Lon(sn), bearing_deg: g.brg[sn.seg], point_index: sn.seg, along_m: along };
    keep.lastAt = at; keep.lastX = x; keep.lastY = y;
    const remaining_s = Math.max(0, rem);
    last = {
      status, snapped: pos, off_route_m: off, reroute,
      step_index: k, step,
      next: nextStep ? { step: nextStep, distance_m: dNext } : null,
      then: thenIdx >= 0 && nextStep ? g.steps[thenIdx] : null,
      remaining_m: s.arrived ? 0 : Math.max(0, remM), remaining_s, eta_ms: now() + remaining_s * 1000,
      progress: s.arrived ? 1 : g.total > 0 ? clamp(along / g.total, 0, 1) : 0,
      say,
    };
    return last;
  }
  function route0Lat(sn) { const a = g.route.points[sn.seg], b = g.route.points[sn.seg + 1]; return a[0] + sn.t * (b[0] - a[0]); }
  function route0Lon(sn) { const a = g.route.points[sn.seg], b = g.route.points[sn.seg + 1]; return a[1] + sn.t * (b[1] - a[1]); }

  // Before any fix: the state at the start, so the page can draw something.
  function initial() {
    const p = g.route.points[0], step = g.steps[0], nextStep = g.steps[1] || null;
    return {
      status: "on_route", snapped: { lat: p[0], lon: p[1], bearing_deg: g.brg[0], point_index: 0, along_m: 0 }, off_route_m: 0, reroute: false,
      step_index: 0, step, next: nextStep ? { step: nextStep, distance_m: g.at[1] } : null, then: null,
      remaining_m: g.total, remaining_s: g.remFrom[0], eta_ms: now() + g.remFrom[0] * 1000, progress: 0, say: [],
    };
  }

  return {
    update,
    // A new route after a reroute: start tracking afresh and announce it, but keep pace, speed and the reroute cool-off.
    replace(next) {
      g = prepare(next);
      s = fresh();
      last = null;
      keep.lastX = keep.lastY = null; // the flat-earth frame is per route
    },
    get route() { return g.route; },
  };
}
