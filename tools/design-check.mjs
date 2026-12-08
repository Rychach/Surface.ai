// Checks pages against the numbers in DESIGN.md, in both themes, on a phone-sized screen:
// tap targets at least 48px, text at least 14px, text contrast at least 4.5:1 (3:1 for large text).
// A page in riding mode (body.navmode) is held to the riding numbers: 64px, 20px, 7:1 (4.5:1 large).
//
//   node --experimental-websocket tools/design-check.mjs http://127.0.0.1:8787 /marie/ [/marie/ride/ ...] [--shots <dir>]
//        [--geo <lat,lon>]    give the page this position, with location allowed
//        [--eval <file.js>]   run this in each page after it loads (e.g. to start navigation), then check
//
// Only for a local server: it creates a throwaway account to see the signed-in screens.
// Needs Google Chrome. Exits 1 if anything fails.
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const args = process.argv.slice(2);
const shotsAt = args.indexOf("--shots");
const shots = shotsAt >= 0 ? args.splice(shotsAt, 2)[1] : null;
const option = (flag) => { const at = args.indexOf(flag); return at >= 0 ? args.splice(at, 2)[1] : null; };
const geo = option("--geo"), prepare = option("--eval") ? fs.readFileSync(process.argv[process.argv.indexOf("--eval") + 1], "utf8") : null;
const [base, ...pages] = args;
if (!base || !/^http:\/\/(127\.0\.0\.1|localhost)(:\d+)?$/.test(base) || !pages.length) {
  console.error("usage: design-check.mjs http://127.0.0.1:<port> <page path> [...] [--shots <dir>]   (local servers only)");
  process.exit(2);
}
const CHROME = process.env.CHROME || "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const PORT = 9700 + Math.floor(Math.random() * 200);
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "surface-design-check-"));
const chrome = spawn(CHROME, ["--headless=new", `--remote-debugging-port=${PORT}`, `--user-data-dir=${profile}`, "--no-first-run", "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Runs in the page. Returns a list of problems.
const AUDIT = `(() => {
  const problems = [], riding = document.body.classList.contains("navmode");
  const minTap = riding ? 63.5 : 47.5, minText = riding ? 19.9 : 13.9;
  const visible = (el) => { const r = el.getBoundingClientRect(), s = getComputedStyle(el); return r.width > 0 && r.height > 0 && s.visibility !== "hidden" && s.display !== "none" && !el.closest(".hidden"); };
  const name = (el) => (el.id ? "#" + el.id : el.tagName.toLowerCase() + (el.className && typeof el.className === "string" ? "." + el.className.trim().split(/\\s+/).join(".") : "")) + " “" + (el.getAttribute("aria-label") || el.textContent || "").trim().slice(0, 28) + "”";
  // Tap targets
  for (const el of document.querySelectorAll("button, a[href], input, select, textarea, [role=button], [role=tab]")) {
    if (!visible(el) || el.closest(".leaflet-control-attribution")) continue;
    const r = el.getBoundingClientRect(), field = /^(INPUT|SELECT|TEXTAREA)$/.test(el.tagName) && !/^(checkbox|radio|range)$/.test(el.type);
    const boxed = /^(checkbox|radio)$/.test(el.type) && el.closest("label");   // the label is the target
    if (boxed && boxed.getBoundingClientRect().height >= minTap) continue;
    if (r.height < minTap || (!field && r.width < minTap)) problems.push("tap " + Math.round(r.width) + "x" + Math.round(r.height) + " " + name(el));
  }
  // Text size and contrast
  const lum = (c) => { const v = c.map((x) => { x /= 255; return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4; }); return 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]; };
  const parse = (text) => { const m = text.match(/rgba?\\(([^)]+)\\)/); if (!m) return null; const p = m[1].split(/[ ,/]+/).map(Number); return { rgb: p.slice(0, 3), a: p.length > 3 ? p[3] : 1 }; };
  const backdrop = (el) => { let rgb = [255, 255, 255], layers = []; for (let n = el; n && n.nodeType === 1; n = n.parentElement) { const c = parse(getComputedStyle(n).backgroundColor); if (c && c.a > 0) { layers.push(c); if (c.a >= 0.99) break; } }
    const root = parse(getComputedStyle(document.documentElement).backgroundColor) || parse(getComputedStyle(document.body).backgroundColor); if (!layers.length || layers[layers.length - 1].a < 0.99) layers.push(root && root.a > 0 ? { rgb: root.rgb, a: 1 } : { rgb, a: 1 });
    rgb = layers.pop().rgb; while (layers.length) { const top = layers.pop(); rgb = rgb.map((v, i) => top.rgb[i] * top.a + v * (1 - top.a)); } return rgb; };
  const seen = new Set();
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const el = node.parentElement;
    if (!node.textContent.trim() || !el || seen.has(el) || !visible(el) || el.closest("svg, .leaflet-container, .sr-only, script, style")) continue;
    seen.add(el);
    const s = getComputedStyle(el), size = parseFloat(s.fontSize), bold = parseInt(s.fontWeight, 10) >= 700;
    if (size < minText) problems.push("text " + size + "px " + name(el));
    const fg = parse(s.color); if (!fg) continue;
    const bg = backdrop(el), ink = fg.rgb.map((v, i) => v * fg.a + bg[i] * (1 - fg.a));
    const hi = Math.max(lum(ink), lum(bg)), lo = Math.min(lum(ink), lum(bg)), ratio = (hi + 0.05) / (lo + 0.05);
    const large = size >= 24 || (size >= 18.66 && bold), need = riding ? (large ? 4.5 : 7) : large ? 3 : 4.5;
    if (parseFloat(s.opacity) < 1 || ratio < need) problems.push("contrast " + ratio.toFixed(2) + " (needs " + need + ") " + name(el));
  }
  return problems;
})()`;

let failed = 0;
try {
  let target; for (let i = 0; i < 60 && !target; i++) { try { target = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find((t) => t.type === "page"); } catch { await sleep(250); } }
  if (!target) throw new Error("Chrome did not start");
  const ws = new WebSocket(target.webSocketDebuggerUrl); await new Promise((r) => (ws.onopen = r));
  let n = 0; const waiting = new Map();
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && waiting.has(d.id)) { waiting.get(d.id)(d.result ?? d.error); waiting.delete(d.id); } };
  const send = (method, params = {}) => new Promise((r) => { const id = ++n; waiting.set(id, r); ws.send(JSON.stringify({ id, method, params })); });
  const run = async (expression) => (await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true })).result?.value;
  await send("Page.enable");
  await send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  if (geo) { const [latitude, longitude] = geo.split(",").map(Number); await send("Browser.grantPermissions", { origin: base, permissions: ["geolocation"] }); await send("Emulation.setGeolocationOverride", { latitude, longitude, accuracy: 8 }); }
  const post = async (p, body) => (await fetch(base + p, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) })).json().catch(() => ({}));
  const reg = await post("/api/auth/register", { name: "Design Check", email: `design-check-${Date.now()}@example.com`, password: "local-test-Password-1!" });
  const token = reg.token || (await post("/api/auth/mfa/enroll/confirm", { pending_token: reg.pending_token, code: "" })).token;
  await send("Page.navigate", { url: base + pages[0] }); await sleep(1200);
  if (token) await run(`localStorage.setItem("marie.token", ${JSON.stringify(JSON.stringify(token))}); localStorage.setItem("marie.name", JSON.stringify("Design Check"))`);
  else console.log("note: could not sign in (two-factor is required here); checking the signed-out screens");
  if (shots) fs.mkdirSync(shots, { recursive: true });
  for (const scheme of ["dark", "light"]) {
    await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
    for (const page of pages) {
      await send("Page.navigate", { url: base + page }); await sleep(3000);
      if (prepare) { const note = await run(prepare); if (note) console.log("  prepared:", note); }
      const problems = (await run(AUDIT)) || ["the check did not run"];
      failed += problems.length;
      console.log(`${problems.length ? "FAIL" : "ok  "} ${page} (${scheme})${problems.length ? "\n  " + problems.join("\n  ") : ""}`);
      if (shots) { const shot = await send("Page.captureScreenshot", { format: "png" }); fs.writeFileSync(path.join(shots, `${page.replace(/\W+/g, "-").replace(/^-|-$/g, "") || "home"}-${scheme}.png`), Buffer.from(shot.data, "base64")); }
    }
  }
  ws.close();
} finally {
  chrome.kill();
  await sleep(300); fs.rmSync(profile, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
