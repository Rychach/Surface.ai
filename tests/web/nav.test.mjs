import test from "node:test";
import assert from "node:assert/strict";
import { createNavigator, distanceLabel, durationLabel, clockLabel, maneuverGlyph, congestionAhead, statusReport } from "../../src/web/nav.js";

// ---- Synthetic world: metres east/north of a point in San Jose ----------------------
const BASE = { lat: 37.3382, lon: -121.8863 };
const ll = (e, n) => [BASE.lat + n / 110574, BASE.lon + e / (111320 * Math.cos(BASE.lat * Math.PI / 180))];
const dist = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1]);

// corners: [[e, n], ...]; maneuvers: { cornerIndex: stepFields }. Roads are densified every 20 m.
function buildRoute(corners, maneuvers, { mps = 11, congestion = [] } = {}) {
  const points = [], cornerAt = [];
  corners.forEach((c, i) => {
    if (i === 0) { points.push(ll(...c)); cornerAt.push(0); return; }
    const p = corners[i - 1], d = dist(p, c), n = Math.max(1, Math.round(d / 20));
    for (let j = 1; j <= n; j++) points.push(ll(p[0] + (c[0] - p[0]) * j / n, p[1] + (c[1] - p[1]) * j / n));
    cornerAt.push(points.length - 1);
  });
  const idx = Object.keys(maneuvers).map(Number).sort((a, b) => a - b);
  const steps = idx.map((ci, k) => {
    const next = idx[k + 1];
    let m = 0;
    if (next !== undefined) for (let i = ci + 1; i <= next; i++) m += dist(corners[i - 1], corners[i]);
    return { modifier: null, road: "", ref: "", exit: "", ...maneuvers[ci], point_index: cornerAt[ci], distance_m: m, duration_s: m / mps };
  });
  const total = steps.reduce((a, s) => a + s.distance_m, 0);
  return { id: "r", summary: "test", distance_m: total, duration_s: total / mps, typical_duration_s: total / mps, traffic_delay_s: null, points, steps, congestion };
}
const depart = (road = "Mission Blvd") => ({ maneuver: "depart", instruction: `Head north on ${road}`, road });
const arrive = { maneuver: "arrive", instruction: "You have arrived" };

// Drives a polyline (metres) at a speed; returns the list of states. opts: noise (m), acc, from (m along), to, hz, t0, nullSpeed, nullHeading
function ride(nav, corners, mps, opts = {}) {
  const { noise = 0, acc = 5, hz = 1, t0 = 1_700_000_000_000, nullSpeed = false, nullHeading = false, from = 0, to = Infinity, skip = () => false } = opts;
  let seed = 7; const rnd = () => ((seed = (seed * 1664525 + 1013904223) % 4294967296) / 4294967296 - 0.5) * 2;
  const segs = []; let total = 0;
  for (let i = 1; i < corners.length; i++) { const d = dist(corners[i - 1], corners[i]); segs.push({ a: corners[i - 1], b: corners[i], d, at: total }); total += d; }
  const out = []; let tick = 0;
  for (let m = from; m <= Math.min(total, to); m += mps / hz, tick++) {
    if (skip(tick)) continue;
    const sg = segs.findLast((q) => q.at <= m) || segs[0], f = Math.min(1, (m - sg.at) / sg.d);
    const e = sg.a[0] + (sg.b[0] - sg.a[0]) * f + noise * rnd(), n = sg.a[1] + (sg.b[1] - sg.a[1]) * f + noise * rnd();
    const [lat, lon] = ll(e, n);
    const heading = (Math.atan2(sg.b[0] - sg.a[0], sg.b[1] - sg.a[1]) * 180 / Math.PI + 360) % 360;
    out.push(nav.update({ lat, lon, accuracy: acc, speed: nullSpeed ? null : mps, heading: nullHeading ? null : heading, at: t0 + tick * 1000 / hz }));
  }
  return out;
}
const said = (states) => states.flatMap((s) => s.say);
const T = (nav) => ({ nav });

// Town route: north 1000 m, turn right, east 1500 m, arrive.
const townCorners = [[0, 0], [0, 1000], [1500, 1000]];
const townRoute = () => buildRoute(townCorners, { 0: depart(), 1: { maneuver: "turn", modifier: "right", instruction: "Turn right onto Alum Rock Ave", road: "Alum Rock Ave" }, 2: arrive });

// ---- Labels ----------------------------------------------------------------------------
test("distanceLabel in miles reads naturally", () => {
  assert.deepEqual(distanceLabel(402, "mi"), { value: "0.2", unit: "mi", text: "0.2 mi", spoken: "a quarter mile" });
  assert.equal(distanceLabel(805, "mi").spoken, "half a mile");
  assert.equal(distanceLabel(3219, "mi").spoken, "two miles");
  assert.equal(distanceLabel(3219, "mi").text, "2 mi");
  assert.equal(distanceLabel(1609, "mi").spoken, "one mile");
  assert.equal(distanceLabel(2092, "mi").spoken, "one point three miles");
  assert.equal(distanceLabel(482, "mi").spoken, "three tenths of a mile");
  assert.equal(distanceLabel(482, "mi").text, "0.3 mi");
  assert.equal(distanceLabel(12070, "mi").spoken, "seven and a half miles");
  assert.equal(distanceLabel(20000, "mi").spoken, "twelve miles");
  assert.equal(distanceLabel(244, "mi").text, "800 ft");
  assert.equal(distanceLabel(244, "mi").spoken, "eight hundred feet");
  assert.equal(distanceLabel(30, "mi").text, "100 ft");
  assert.equal(distanceLabel(15, "mi").spoken, "50 feet".replace("50", "fifty"));
  assert.equal(distanceLabel(0, "mi").text, "10 ft");
});
test("distanceLabel in kilometres reads naturally", () => {
  assert.equal(distanceLabel(400, "km").text, "400 m");
  assert.equal(distanceLabel(400, "km").spoken, "four hundred metres");
  assert.equal(distanceLabel(1000, "km").spoken, "one kilometre");
  assert.equal(distanceLabel(1500, "km").spoken, "one point five kilometres");
  assert.equal(distanceLabel(1500, "km").text, "1.5 km");
  assert.equal(distanceLabel(3000, "km").spoken, "three kilometres");
  assert.equal(distanceLabel(12400, "km").text, "12 km");
  assert.equal(distanceLabel(12400, "km").spoken, "twelve kilometres");
  assert.equal(distanceLabel(NaN, "km").text, "10 m");
});
test("durationLabel and clockLabel", () => {
  assert.equal(durationLabel(4320), "1 h 12 min");
  assert.equal(durationLabel(480), "8 min");
  assert.equal(durationLabel(7200), "2 h");
  assert.equal(durationLabel(10), "1 min");
  assert.match(clockLabel(Date.UTC(2026, 5, 1, 22, 42)), /^\d{1,2}:\d{2}(\s?(AM|PM))?$/i);
});

// ---- Glyphs ------------------------------------------------------------------------------
test("every maneuver and modifier has a stroke path", () => {
  const maneuvers = ["depart", "turn", "continue", "merge", "on_ramp", "off_ramp", "fork", "roundabout", "uturn", "end_of_road", "arrive"];
  const mods = [null, "left", "right", "slight_left", "slight_right", "sharp_left", "sharp_right", "straight", "uturn"];
  const seen = new Set();
  for (const maneuver of maneuvers) for (const modifier of mods) {
    const d = maneuverGlyph({ maneuver, modifier });
    assert.match(d, /^[MmLlHhVvCcAaZz0-9 .,\-]+$/, `${maneuver}/${modifier}`);
    assert.ok(d.startsWith("M"));
    seen.add(d);
  }
  assert.ok(seen.size >= 12);
  assert.notEqual(maneuverGlyph({ maneuver: "turn", modifier: "left" }), maneuverGlyph({ maneuver: "turn", modifier: "right" }));
  assert.equal(maneuverGlyph({ maneuver: "turn", modifier: "uturn" }), maneuverGlyph({ maneuver: "uturn" }));
  assert.ok(maneuverGlyph(undefined));
  assert.ok(maneuverGlyph({ maneuver: "teleport", modifier: "sideways" }));
});

// ---- Straight run with one turn ------------------------------------------------------------
test("town ride: start prompt, early prompt, final prompt, arrival", () => {
  const nav = createNavigator(townRoute());
  const states = ride(nav, townCorners, 11);
  const say = said(states);
  assert.match(say[0], /^Head north on Mission Blvd, then in (a mile|one mile|0\.\d|.*tenths|half a mile)/);
  assert.ok(say.includes("In a quarter mile, turn right onto Alum Rock Ave"), say.join(" | "));
  assert.ok(say.includes("Turn right onto Alum Rock Ave"), say.join(" | "));
  assert.equal(say.at(-1), "You have arrived.");
  assert.equal(states.at(-1).status, "arrived");
  assert.equal(states.at(-1).progress, 1);
  assert.equal(states.at(-1).next, null);
  assert.equal(new Set(say).size, say.length, "nothing said twice");
  for (const s of states) assert.equal(s.reroute, false);
  // the quarter-mile prompt comes before the turn prompt, and the turn prompt is 4-6 s out
  const idxNow = states.findIndex((s) => s.say.includes("Turn right onto Alum Rock Ave"));
  assert.ok(states[idxNow].next.distance_m < 80 && states[idxNow].next.distance_m > 30, String(states[idxNow].next.distance_m));
});
test("state fields track the ride", () => {
  const nav = createNavigator(townRoute());
  const states = ride(nav, townCorners, 11, { to: 600 });
  const s = states.at(-1);
  assert.equal(s.status, "on_route");
  assert.equal(s.step_index, 0);
  assert.equal(s.next.step.maneuver, "turn");
  assert.ok(Math.abs(s.next.distance_m - (1000 - s.snapped.along_m)) < 30);
  assert.ok(Math.abs(s.snapped.bearing_deg) < 1 || s.snapped.bearing_deg > 359);
  assert.ok(s.off_route_m < 1);
  assert.ok(s.remaining_m > 1800 && s.remaining_m < 2000);
  assert.ok(s.progress > 0.2 && s.progress < 0.3);
  assert.equal(s.then, null);
  const after = ride(nav, townCorners, 11, { from: 1100, to: 1200 }).at(-1);
  assert.equal(after.step_index, 1);
  assert.equal(after.step.maneuver, "turn");
  assert.equal(after.next.step.maneuver, "arrive");
});
test("km units give metric prompts", () => {
  const nav = createNavigator(townRoute(), { unit: "km" });
  const say = said(ride(nav, townCorners, 11));
  assert.match(say[0], /kilometre|metres/);
  assert.ok(say.includes("In four hundred metres, turn right onto Alum Rock Ave"), say.join(" | "));
  assert.ok(!say.join(" ").match(/mile|feet/));
});
test("mi units never say kilometres", () => {
  const say = said(ride(createNavigator(townRoute(), { unit: "mi" }), townCorners, 11));
  assert.ok(!say.join(" ").match(/kilomet|metres/));
});

// ---- Freeway exit ---------------------------------------------------------------------------
const freewayCorners = [[0, 0], [0, 12000], [800, 12400]];
const freewayRoute = () => buildRoute(freewayCorners, {
  0: { maneuver: "depart", instruction: "Head north on I-880 N", road: "I-880 N" },
  1: { maneuver: "off_ramp", modifier: "right", instruction: "Take exit 7 toward Fremont Blvd", road: "Fremont Blvd", exit: "7" },
  2: arrive,
}, { mps: 29 });
test("freeway exit gets 2 mile, half mile and a final prompt", () => {
  const nav = createNavigator(freewayRoute());
  const states = ride(nav, freewayCorners, 29);
  const say = said(states);
  assert.ok(say.includes("In two miles, take exit 7 toward Fremont Blvd"), say.join(" | "));
  assert.ok(say.includes("In half a mile, take exit 7 toward Fremont Blvd"), say.join(" | "));
  assert.ok(say.includes("Take exit 7 toward Fremont Blvd"), say.join(" | "));
  const iNow = states.findIndex((s) => s.say.includes("Take exit 7 toward Fremont Blvd"));
  assert.ok(states[iNow].next.distance_m > 80 && states[iNow].next.distance_m < 190, String(states[iNow].next.distance_m));
  assert.ok(!say.some((l) => /quarter/.test(l)));
});

// ---- Two quick turns -----------------------------------------------------------------------
const quickCorners = [[0, 0], [0, 800], [150, 800], [150, 1400]];
const quickRoute = () => buildRoute(quickCorners, {
  0: depart(),
  1: { maneuver: "turn", modifier: "right", instruction: "Turn right onto Story Rd", road: "Story Rd" },
  2: { maneuver: "turn", modifier: "left", instruction: "Turn left onto King Rd", road: "King Rd" },
  3: arrive,
});
test("close maneuvers chain with 'then'", () => {
  const nav = createNavigator(quickRoute());
  const states = ride(nav, quickCorners, 11);
  const say = said(states);
  assert.ok(say.some((l) => l === "In a quarter mile, turn right onto Story Rd, then turn left"), say.join(" | "));
  assert.ok(say.includes("Turn right onto Story Rd, then turn left"), say.join(" | "));
  assert.ok(say.includes("Turn left onto King Rd"), say.join(" | "));
  const near = states.find((s) => s.next?.step.road === "Story Rd" && s.next.distance_m < 200);
  assert.equal(near.then.instruction, "Turn left onto King Rd");
  assert.equal(states[5].then.instruction, "Turn left onto King Rd"); // follows closely after the next one, even while far from it
  assert.equal(createNavigator(townRoute()).update({ lat: ll(0, 5)[0], lon: ll(0, 5)[1], accuracy: 5, speed: 5, heading: 0, at: 1 }).then, null);
  assert.equal(states.at(-1).status, "arrived");
});
test("step tracking survives a missed fix over two close turns", () => {
  const nav = createNavigator(quickRoute());
  const states = ride(nav, quickCorners, 11, { skip: (t) => t >= 70 && t <= 82 }); // gap over both turns
  const idx = states.map((s) => s.step_index);
  for (let i = 1; i < idx.length; i++) assert.ok(idx[i] >= idx[i - 1]);
  assert.equal(states.at(-1).status, "arrived");
});

// ---- Self-crossing route ---------------------------------------------------------------------
// A figure-eight style loop: north, east, south back across the first leg, west, north again beyond.
const crossCorners = [[0, 0], [0, 600], [400, 600], [400, 300], [-300, 300], [-300, 900]];
const crossRoute = () => buildRoute(crossCorners, {
  0: depart(),
  1: { maneuver: "turn", modifier: "right", instruction: "Turn right onto A St", road: "A St" },
  2: { maneuver: "turn", modifier: "right", instruction: "Turn right onto B St", road: "B St" },
  3: { maneuver: "turn", modifier: "right", instruction: "Turn right onto C St", road: "C St" },
  4: { maneuver: "turn", modifier: "right", instruction: "Turn right onto D St", road: "D St" },
  5: arrive,
});
test("snapping does not jump at a self-crossing, with heading", () => {
  const nav = createNavigator(crossRoute());
  const states = ride(nav, crossCorners, 11);
  const al = states.map((s) => s.snapped.along_m);
  for (let i = 1; i < al.length; i++) assert.ok(al[i] - al[i - 1] > 0 && al[i] - al[i - 1] < 20, `jump at ${i}: ${al[i - 1]} -> ${al[i]}`);
  assert.equal(states.at(-1).status, "arrived");
});
test("snapping does not jump at a self-crossing, without heading or speed", () => {
  const nav = createNavigator(crossRoute());
  const states = ride(nav, crossCorners, 11, { nullSpeed: true, nullHeading: true });
  const al = states.map((s) => s.snapped.along_m);
  for (let i = 1; i < al.length; i++) assert.ok(al[i] - al[i - 1] > -1 && al[i] - al[i - 1] < 25, `jump at ${i}: ${al[i - 1]} -> ${al[i]}`);
  assert.equal(states.at(-1).status, "arrived");
});
test("out-and-back: opposite directions on the same road are told apart by heading", () => {
  const corners = [[0, 0], [0, 1000], [0, 500], [500, 500]]; // up the road, back down half of it, then east
  const route = buildRoute(corners, { 0: depart(), 1: { maneuver: "uturn", modifier: "uturn", instruction: "Make a U-turn", road: "Mission Blvd" }, 2: { maneuver: "turn", modifier: "left", instruction: "Turn left onto Z St", road: "Z St" }, 3: arrive });
  const nav = createNavigator(route);
  const states = ride(nav, corners, 11);
  const al = states.map((s) => s.snapped.along_m);
  for (let i = 1; i < al.length; i++) assert.ok(al[i] >= al[i - 1] - 1 && al[i] - al[i - 1] < 25, `jump at ${i}`);
  assert.equal(states.at(-1).status, "arrived");
});

// ---- GPS gap --------------------------------------------------------------------------------
test("a GPS gap over the turn drops stale prompts instead of piling them up", () => {
  const nav = createNavigator(townRoute());
  const states = ride(nav, townCorners, 11, { skip: (t) => t >= 60 && t <= 120 }); // ~660 m of silence, spanning the quarter mile and the turn point (about 1000 m)
  const after = states.find((s, i) => i > 0 && states[i - 1] && s.snapped.along_m > 700 && s.snapped.along_m < 1500);
  const gapSay = states.flatMap((s) => s.say);
  // ~660 m gap from ~660 to ~1320: the whole turn is overtaken. Nothing about the turn should be said late.
  assert.ok(!gapSay.includes("Turn right onto Alum Rock Ave") || states.findIndex((s) => s.say.includes("Turn right onto Alum Rock Ave")) < 60);
  assert.ok(after);
  assert.equal(states.at(-1).status, "arrived");
  assert.ok(states.every((s) => s.say.length <= 2));
});
test("after a gap, only the most urgent early prompt is spoken", () => {
  const nav = createNavigator(freewayRoute());
  const before = ride(nav, freewayCorners, 29, { to: 8000 });
  const resumed = ride(nav, freewayCorners, 29, { from: 11500, to: 11700, t0: 1_700_000_000_000 + 2_000_000 });
  const say = [...said(before), ...said(resumed)].filter((l) => /take exit/i.test(l));
  assert.ok(!say.includes("In two miles, take exit 7 toward Fremont Blvd") || before.some((s) => s.say.includes("In two miles, take exit 7 toward Fremont Blvd")));
  assert.ok(resumed.flatMap((s) => s.say).length <= 2);
  assert.equal(resumed[0].say.filter((l) => l.startsWith("In ")).length <= 1, true);
});

// ---- Off route and reroute -------------------------------------------------------------------
// Ride north then veer east off the road, away from the route.
const driftCorners = [[0, 0], [0, 400], [600, 600]];
function driftRide(nav, opts = {}) {
  return ride(nav, driftCorners, 11, opts);
}
test("drifting off route fires reroute once, then cools off", () => {
  const nav = createNavigator(townRoute());
  const states = driftRide(nav, { acc: 5 });
  const firing = states.filter((s) => s.reroute);
  const firstAt = states.findIndex((s) => s.reroute);
  assert.equal(states.slice(0, firstAt + 15).filter((s) => s.reroute).length, 1, "once, then quiet for the cool-off");
  const gaps = states.map((s, i) => (s.reroute ? i : -1)).filter((i) => i >= 0).map((i, k, a) => a[k] - a[k - 1]).slice(1);
  assert.ok(gaps.every((g) => g >= 15), `gaps ${gaps}`);
  assert.equal(firing[0].status, "off_route");
  assert.ok(firing[0].off_route_m > 40);
  assert.deepEqual(firing[0].say, ["Rerouting."]);
  assert.ok(states.filter((s) => s.status === "off_route").length > 3);
  // keep going for a long time still off route: it fires again only after the cool-off and movement
  const more = ride(nav, [[600, 600], [3000, 1200]], 11, { t0: 1_700_000_000_000 + 100_000 });
  const fires = more.filter((s) => s.reroute);
  assert.ok(fires.length >= 2 && fires.length <= 12, String(fires.length));
});
test("no reroute from one bad fix or a short wobble", () => {
  const nav = createNavigator(townRoute());
  const states = ride(nav, townCorners, 11, { to: 300 });
  const [lat, lon] = ll(120, 320);
  const wobble = nav.update({ lat, lon, accuracy: 5, speed: 11, heading: 0, at: 1_700_000_400_000 });
  assert.equal(wobble.reroute, false);
  assert.equal(wobble.status, "on_route");
  const back = ride(nav, townCorners, 11, { from: 330, to: 500, t0: 1_700_000_401_000 });
  assert.ok(back.every((s) => !s.reroute && s.status === "on_route"));
  assert.ok(states.length);
});
test("poor accuracy fixes never trigger a reroute", () => {
  const nav = createNavigator(townRoute());
  ride(nav, townCorners, 11, { to: 200 });
  // 150 m accuracy, 100 m wide of the road, for 20 seconds
  const out = [];
  for (let i = 0; i < 20; i++) { const [lat, lon] = ll(100, 250 + i * 11); out.push(nav.update({ lat, lon, accuracy: 150, speed: 11, heading: 0, at: 1_700_000_300_000 + i * 1000 })); }
  assert.ok(out.every((s) => !s.reroute && s.status === "on_route"));
  // moderate noise (accuracy 40 m, 40 m scatter) while on the road is also fine
  const nav2 = createNavigator(townRoute());
  const noisy = ride(nav2, townCorners, 11, { noise: 40, acc: 40, to: 1200 });
  assert.ok(noisy.every((s) => !s.reroute));
});
test("fixes with terrible accuracy are ignored for position", () => {
  const nav = createNavigator(townRoute());
  const before = ride(nav, townCorners, 11, { to: 300 }).at(-1);
  const [lat, lon] = ll(2000, 2000);
  const bad = nav.update({ lat, lon, accuracy: 900, speed: 11, heading: 0, at: 1_700_000_300_000 });
  assert.equal(bad.snapped.along_m, before.snapped.along_m);
  assert.deepEqual(bad.say, []);
  assert.equal(bad.reroute, false);
});
test("parked off the road at the start does not nag", () => {
  const nav = createNavigator(townRoute());
  const out = [];
  for (let i = 0; i < 120; i++) { const [lat, lon] = ll(60 + (i % 3), -10 + (i % 2)); out.push(nav.update({ lat, lon, accuracy: 8, speed: i % 2 ? 0 : null, heading: null, at: 1_700_000_000_000 + i * 1000 })); }
  assert.ok(out.every((s) => !s.reroute && s.status === "on_route"));
});
test("leaving a car park and joining the road does not reroute", () => {
  const nav = createNavigator(townRoute());
  const lot = [[80, 0], [30, 0], [0, 10], [0, 400]];
  const out = ride(nav, lot, 6);
  assert.ok(out.every((s) => !s.reroute));
});
test("duplicate timestamps and null speed/heading are tolerated", () => {
  const nav = createNavigator(townRoute());
  const [lat, lon] = ll(0, 100);
  const a = nav.update({ lat, lon, accuracy: 5, speed: null, heading: null, at: 5000 });
  const b = nav.update({ lat, lon, accuracy: 5, speed: null, heading: null, at: 5000 });
  const c = nav.update({ lat, lon, accuracy: 5, speed: null, heading: null, at: 4000 }); // backwards clock
  assert.equal(a.status, "on_route");
  assert.deepEqual(b.say, []);
  assert.deepEqual(c.say, []);
  assert.ok(Number.isFinite(c.remaining_s));
  assert.doesNotThrow(() => nav.update({ lat: NaN, lon: 0 }));
  assert.doesNotThrow(() => nav.update({ lat, lon, accuracy: null, speed: -1, heading: NaN, at: undefined }));
});
test("replace() starts afresh on the new route and keeps the cool-off", () => {
  const nav = createNavigator(townRoute());
  const states = driftRide(nav, { to: 520 });
  assert.equal(states.filter((s) => s.reroute).length, 1);
  const fixAt = states.at(-1).snapped;
  // new route from where the rider is, going east then north
  const corners = [[600, 600], [1200, 600], [1200, 1200]];
  const route2 = buildRoute(corners, { 0: { maneuver: "depart", instruction: "Head east on Capitol Expy", road: "Capitol Expy" }, 1: { maneuver: "turn", modifier: "left", instruction: "Turn left onto Tully Rd", road: "Tully Rd" }, 2: arrive });
  nav.replace(route2);
  assert.equal(nav.route, route2);
  const next = ride(nav, corners, 11, { t0: 1_700_000_000_000 + 60_000 });
  assert.match(next[0].say[0], /^Head east on Capitol Expy, then in /);
  assert.ok(next.every((s) => s.status !== "off_route" && !s.reroute));
  assert.equal(next.at(-1).status, "arrived");
  assert.ok(fixAt);
});
test("route with only depart and arrive", () => {
  const corners = [[0, 0], [0, 3000]];
  const route = buildRoute(corners, { 0: depart(), 1: arrive });
  const nav = createNavigator(route);
  const states = ride(nav, corners, 11);
  const say = said(states);
  assert.match(say[0], /^Head north on Mission Blvd, then in .* arrive at your destination|^Head north on Mission Blvd, then in .* you have arrived/i);
  assert.equal(say.at(-1), "You have arrived.");
  assert.equal(states.at(-1).status, "arrived");
});
test("zero-length steps and repeated point indexes are fine", () => {
  const route = townRoute();
  route.steps.splice(1, 0, { maneuver: "continue", modifier: "straight", instruction: "Continue", road: "", ref: "", exit: "", point_index: 0, distance_m: 0, duration_s: 0 });
  route.steps.splice(3, 0, { maneuver: "continue", modifier: "straight", instruction: "Continue", road: "", ref: "", exit: "", point_index: route.steps[2].point_index, distance_m: 0, duration_s: 0 });
  const nav = createNavigator(route);
  const states = ride(nav, townCorners, 11);
  assert.equal(states.at(-1).status, "arrived");
  for (const s of states) { assert.ok(Number.isFinite(s.remaining_s)); if (s.next) assert.ok(s.next.distance_m > 0); }
});
test("a route with no steps still works", () => {
  const route = townRoute(); route.steps = [];
  const nav = createNavigator(route);
  assert.equal(ride(nav, townCorners, 11).at(-1).status, "arrived");
  assert.throws(() => createNavigator({ points: [[1, 1]] }));
});

// ---- Arrival ----------------------------------------------------------------------------------
test("arrival: stopped just short of the end counts, a pass-by does not", () => {
  const nav = createNavigator(townRoute());
  ride(nav, townCorners, 11, { to: 2400 });
  const [lat, lon] = ll(1440, 1000); // 60 m short, standing still
  const s = nav.update({ lat, lon, accuracy: 10, speed: 0, heading: null, at: 1_700_000_500_000 });
  assert.equal(s.status, "arrived");
  assert.deepEqual(s.say, ["You have arrived."]);
  const again = nav.update({ lat, lon, accuracy: 10, speed: 0, heading: null, at: 1_700_000_501_000 });
  assert.equal(again.status, "arrived");
  assert.deepEqual(again.say, []);
  assert.equal(again.remaining_m, 0);
  // a loop whose end is the start: sitting at the start is not arrival
  const loop = [[0, 0], [0, 800], [800, 800], [800, 0], [0, 0]];
  const lr = buildRoute(loop, { 0: depart(), 1: { maneuver: "turn", modifier: "right", instruction: "Turn right", road: "" }, 2: { maneuver: "turn", modifier: "right", instruction: "Turn right", road: "" }, 3: { maneuver: "turn", modifier: "right", instruction: "Turn right", road: "" }, 4: arrive });
  const n2 = createNavigator(lr);
  const st = ride(n2, loop, 11);
  assert.ok(st.slice(0, 20).every((x) => x.status === "on_route"));
  assert.equal(st.at(-1).status, "arrived");
});

// ---- ETA ----------------------------------------------------------------------------------------
test("ETA counts down in step with the ride and stays stable at the predicted pace", () => {
  const route = townRoute();
  const t0 = 1_700_000_000_000; let clock = t0;
  const nav = createNavigator(route, { now: () => clock });
  const states = [];
  const origUpdate = nav.update;
  // drive with a manual clock
  const corners = townCorners;
  const pts = ride({ update: (f) => { clock = f.at; return origUpdate(f); } }, corners, 11);
  states.push(...pts);
  const etas = pts.map((s) => s.eta_ms);
  const finalEta = etas[etas.length - 2];
  for (let i = 5; i < pts.length - 2; i++) assert.ok(Math.abs(pts[i].eta_ms - finalEta) < 12000, `eta drift at ${i}: ${pts[i].eta_ms - finalEta}`);
  const rem = pts.map((s) => s.remaining_s);
  for (let i = 1; i < rem.length; i++) assert.ok(rem[i] <= rem[i - 1] + 0.01);
  assert.ok(Math.abs(pts[0].remaining_s - route.duration_s) < 5);
});
test("ETA reflects the partial current step and slow-down nudges it gently", () => {
  const route = townRoute();
  let clock = 0;
  const nav = createNavigator(route, { now: () => clock });
  const wrap = { update: (f) => { clock = f.at; return nav.update(f); } };
  // half-way along the first step at the predicted pace: about half its duration is left
  const half = ride(wrap, townCorners, 11, { to: 500, t0: 0 }).at(-1);
  assert.ok(Math.abs(half.remaining_s - (route.duration_s - 500 / 11)) < 6, `${half.remaining_s} vs ${route.duration_s - 500 / 11}`);
  // now ride at half the predicted speed: the estimate rises, but never jumps
  const slow = ride(wrap, townCorners, 5.5, { from: 500, to: 1500, t0: 60_000 });
  const rem = slow.map((s) => s.remaining_s);
  let maxJump = 0;
  for (let i = 1; i < rem.length; i++) maxJump = Math.max(maxJump, rem[i] - rem[i - 1]);
  assert.ok(maxJump < 1, `remaining rose by ${maxJump} in one update`);
  const predictedLeft = (route.duration_s - 1500 / 11);
  assert.ok(slow.at(-1).remaining_s > predictedLeft * 1.1, `nudged: ${slow.at(-1).remaining_s} vs ${predictedLeft}`);
  assert.ok(slow.at(-1).remaining_s < predictedLeft * 1.6, "but bounded");
});
test("ETA with a long stop does not run away", () => {
  const route = townRoute();
  const nav = createNavigator(route);
  const base = ride(nav, townCorners, 11, { to: 400 }).at(-1);
  const [lat, lon] = ll(0, 410);
  let last;
  for (let i = 0; i < 200; i++) last = nav.update({ lat, lon, accuracy: 5, speed: 0, heading: null, at: 1_700_000_400_000 + i * 1000 });
  assert.ok(Math.abs(last.remaining_s - base.remaining_s) < 5);
});

// ---- Congestion ----------------------------------------------------------------------------------
test("congestionAhead measures in metres along the route and trims what is behind", () => {
  const route = townRoute();
  route.congestion = [{ from_index: 10, to_index: 20, level: "slow" }, { from_index: 60, to_index: 70, level: "heavy" }];
  const all = congestionAhead(route, 0);
  assert.equal(all.length, 2);
  assert.ok(Math.abs(all[0].from_m - 200) < 5 && Math.abs(all[0].to_m - 400) < 5);
  const mid = congestionAhead(route, 300);
  assert.equal(mid[0].level, "slow");
  assert.equal(mid[0].from_m, 300);
  const past = congestionAhead(route, 1500);
  assert.deepEqual(past, []);
  assert.deepEqual(congestionAhead({ ...route, congestion: undefined }, 0), []);
});

// ---- Performance ----------------------------------------------------------------------------------
test("an update on a 5,000 point route is cheap", () => {
  const pts = []; const corners = [];
  for (let i = 0; i < 5000; i++) corners.push([Math.sin(i / 300) * 800, i * 8]);
  const points = corners.map(([e, n]) => ll(e, n));
  const route = { id: "big", summary: "", distance_m: 40000, duration_s: 2400, typical_duration_s: 2400, traffic_delay_s: null, points,
    steps: [{ maneuver: "depart", modifier: null, instruction: "Head north", road: "X", point_index: 0, distance_m: 40000, duration_s: 2400 }, { maneuver: "arrive", modifier: null, instruction: "Arrive", road: "", point_index: 4999, distance_m: 0, duration_s: 0 }], congestion: [] };
  const nav = createNavigator(route);
  const start = performance.now();
  let n = 0;
  for (let i = 0; i < 4900; i += 8) { const [e, nn] = corners[i]; nav.update({ lat: ll(e, nn)[0], lon: ll(e, nn)[1], accuracy: 5, speed: 20, heading: null, at: i * 400 }); n++; }
  const per = (performance.now() - start) / n;
  assert.ok(per < 2, `${per} ms per update`);
  pts.push(0);
});

// ---- statusReport: what Marie speaks from ------------------------------------------
test("statusReport with no route is the no_route report", () => {
  assert.deepEqual(statusReport(null, { destination: "Ignored", unit: "mi" }),
    { status: "no_route", destination: "", next: null, then: null, remaining_distance: "", remaining_time: "", arrival_time: "" });
});

test("statusReport describes the next turn, the one after, and what is left", () => {
  const route = buildRoute([[0, 0], [0, 2000], [150, 2000], [150, 2600]],
    { 0: depart(), 1: { maneuver: "turn", modifier: "right", instruction: "Turn right onto Oak St", road: "Oak St" }, 2: { maneuver: "turn", modifier: "left", instruction: "", road: "" }, 3: arrive });
  const nav = createNavigator(route, { unit: "mi", now: () => 0 });
  const state = nav.update({ lat: ll(0, 1700)[0], lon: ll(0, 1700)[1], speed: 11, heading: 0, accuracy: 5, at: 1000 });
  const report = statusReport(state, { destination: "Cafe", unit: "mi" });
  assert.equal(report.status, "navigating");
  assert.equal(report.destination, "Cafe");
  assert.equal(report.next.instruction, "Turn right onto Oak St");
  assert.equal(report.next.distance, distanceLabel(state.next.distance_m, "mi").spoken);
  assert.equal(report.then, "turn left");   // the engine's own wording when the route gave none
  assert.equal(report.remaining_distance, distanceLabel(state.remaining_m, "mi").spoken);
  assert.equal(report.remaining_time, durationLabel(state.remaining_s));
  assert.equal(report.arrival_time, clockLabel(state.eta_ms));
  assert.equal(statusReport(state, { unit: "km" }).next.distance, distanceLabel(state.next.distance_m, "km").spoken);
  // Words and times only: nothing numeric that could be a position.
  assert.doesNotMatch(JSON.stringify(report), /37\.|-121\.|lat|lon/i);
});

test("statusReport for off route, arrived and a bad destination", () => {
  const fake = { status: "off_route", next: { step: { maneuver: "turn", modifier: "left", instruction: "Turn left" }, distance_m: 300 }, then: null, remaining_m: 5000, remaining_s: 600, eta_ms: 0 };
  assert.equal(statusReport(fake, { destination: 5 }).status, "off_route");
  assert.equal(statusReport(fake, { destination: 5 }).destination, "");
  assert.equal(statusReport(fake).then, null);
  const arrived = statusReport({ ...fake, status: "arrived", next: null, remaining_m: 0 }, { destination: "Home" });
  assert.equal(arrived.status, "arrived");
  assert.equal(arrived.next, null);
  assert.equal(arrived.arrival_time, "");
});
