// Shared by every Surface page: the bottom navigation, sign-in token, and a
// few helpers. Importing this file adds the navigation bar.
export const $ = (id) => document.getElementById(id);
export const store = {
  get(key, fallback) { try { const v = localStorage.getItem(key); return v === null ? fallback : JSON.parse(v); } catch { return fallback; } },
  set(key, value) { try { localStorage.setItem(key, JSON.stringify(value)); } catch {} },
};
export const el = (tag, className, text) => {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
};
export const token = () => store.get("marie.token", null);

// ---- Inside the Surface app for Android ---------------------------------------
// The app gives its own pages (and no other site) a `SurfaceNative` message
// port. A page asks with `native.request(method, params)` and hears from the
// app with `native.on(event, fn)`. In a browser `native` is null, and every
// use of it is behind that check. See mobile/android-play/.../NativeBridge.kt.
export const native = (() => {
  const port = globalThis.SurfaceNative;
  if (!port || typeof port.postMessage !== "function") return null;
  const waiting = new Map(), listeners = new Map();
  let next = 1;
  port.onmessage = (event) => {
    let message; try { message = JSON.parse(event.data); } catch { return; }
    if (message.id && waiting.has(message.id)) {
      const { resolve, reject } = waiting.get(message.id); waiting.delete(message.id);
      if (message.ok) resolve(message.result || {}); else reject(new Error(message.error || "failed"));
    } else if (message.event) {
      for (const listener of listeners.get(message.event) || []) { try { listener(message.data || {}); } catch {} }
    }
  };
  return {
    request(method, params = {}, timeoutMs = 15000) {
      return new Promise((resolve, reject) => {
        const id = String(next++);
        waiting.set(id, { resolve, reject });
        setTimeout(() => { if (waiting.delete(id)) reject(new Error("timeout")); }, timeoutMs);
        port.postMessage(JSON.stringify({ id, method, params }));
      });
    },
    on(event, listener) { listeners.set(event, [...(listeners.get(event) || []), listener]); },
  };
})();
// A web view has no speech of its own, so directions and alerts would be
// silent in the app. The phone's voice stands in, behind the same names the
// pages already use.
if (native && !("speechSynthesis" in globalThis)) {
  const speaking = new Map();
  let count = 0;
  native.on("tts.done", ({ id }) => { const utterance = speaking.get(id); if (utterance) { speaking.delete(id); utterance.onend?.({ type: "end", utterance }); } });
  globalThis.SpeechSynthesisUtterance = class { constructor(text = "") { this.text = String(text); this.onend = null; this.onerror = null; } };
  globalThis.speechSynthesis = {
    speak(utterance) {
      const id = `say-${++count}`;
      speaking.set(id, utterance);
      native.request("tts.speak", { id, text: utterance.text }).catch(() => { if (speaking.delete(id)) utterance.onerror?.({ type: "error", utterance }); });
    },
    cancel() { native.request("tts.cancel").catch(() => {}); },
    get speaking() { return speaking.size > 0; },
    get pending() { return false; },
  };
}
// Likewise "keep the screen on" (while navigating or in a conversation).
if (native && !("wakeLock" in navigator)) {
  Object.defineProperty(navigator, "wakeLock", { value: {
    async request() {
      await native.request("screen.keepOn", { on: true });
      return { released: false, addEventListener() {}, async release() { this.released = true; await native.request("screen.keepOn", { on: false }).catch(() => {}); } };
    },
  } });
}
export const newId = () => (crypto.randomUUID ? crypto.randomUUID() : `i-${Date.now()}-${Math.floor(Math.random() * 1e9)}`);

// Everything this device holds about a rider, apart from display settings.
const RIDER_KEYS = ["marie.token", "marie.name", "marie.preferredName", "marie.bike", "marie.garage", "marie.paddock", "marie.paddock.migrated",
  "marie.ride.history", "marie.ride.tracks", "marie.lastPosition", "marie.owner",
  // Ride page: recent destinations and a navigation in progress (places the rider has been going to).
  "marie.ride.recents", "marie.nav.session"];
// Removes it all: on signing out, and when a different account signs in, so
// the next person at this browser doesn't see the last rider's bikes, rides
// or routes.
export function clearRiderData() {
  for (const key of RIDER_KEYS) { try { localStorage.removeItem(key); } catch {} }
  try { sessionStorage.removeItem("marie.greeted"); } catch {}
  // The rider's own photos of their bikes (Garage, "My photos").
  try { indexedDB.deleteDatabase("surface-garage"); } catch {}
}
// A one-way id for the account this device's data belongs to (not the email itself).
export async function ownerId(email) {
  const bytes = new TextEncoder().encode((email || "").trim().toLowerCase());
  const digest = await crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(digest)].slice(0, 8).map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

export class ApiError extends Error { constructor(status, message) { super(message); this.status = status; } }
// `options.signal` lets a caller cancel a request (the Ride page's search box does); a cancelled call rejects with its AbortError.
export async function api(path, body = {}, options = {}) {
  const headers = { "Content-Type": "application/json" };
  if (token()) headers.Authorization = `Bearer ${token()}`;
  let response;
  try { response = await fetch(path, { method: "POST", headers, body: JSON.stringify(body), signal: options.signal }); }
  catch (error) { if (error?.name === "AbortError") throw error; throw new ApiError(0, "Can't reach Surface. Check your connection."); }
  let reply = {};
  try { reply = await response.json(); } catch {}
  if (!response.ok) throw new ApiError(response.status, reply.error || `Server error ${response.status}`);
  return reply;
}

// Links Marie may open: maps apps only. Anything else is ignored, whatever
// the command says, so a hijacked conversation can't send the rider elsewhere.
// Shared by the Marie and Ride pages. Returns a URL, or null.
export function mapsLink(url) {
  let safe;
  try { safe = new URL(url); } catch { return null; }
  const allowed = safe.protocol === "https:" && !safe.username && !safe.password && !safe.port && (
    (safe.hostname === "www.google.com" && safe.pathname.startsWith("/maps")) ||
    safe.hostname === "maps.apple.com" ||
    ((safe.hostname === "waze.com" || safe.hostname === "www.waze.com") && safe.pathname.startsWith("/ul")));
  return allowed ? safe : null;
}

// ---- Units: miles or kilometres, following the active bike's odometer -----
export function unit() {
  const paddock = store.get("marie.paddock", null);
  const bike = paddock?.bikes?.find((each) => each.id === paddock.active_bike) || paddock?.bikes?.[0];
  return bike?.log?.unit === "km" ? "km" : "mi";
}
export function activeBikeName() {
  const paddock = store.get("marie.paddock", null);
  const bike = paddock?.bikes?.find((each) => each.id === paddock.active_bike) || paddock?.bikes?.[0];
  return bike ? [bike.year || "", bike.make, bike.model, bike.trim].filter(Boolean).join(" ") : "";
}
// "0.3 mi", "12 mi", "450 m", "3.2 km"
export function distanceText(km) {
  if (km == null) return "";
  if (unit() === "mi") { const mi = km * 0.621371; return mi < 0.1 ? `${Math.round(mi * 5280 / 50) * 50 || 50} ft` : `${mi < 10 ? mi.toFixed(1) : Math.round(mi)} mi`; }
  return km < 1 ? `${Math.max(50, Math.round(km * 20) * 50)} m` : `${km < 10 ? km.toFixed(1) : Math.round(km)} km`;
}
export const speedText = (mps) => (mps == null ? "–" : String(Math.round(mps * (unit() === "mi" ? 2.23694 : 3.6))));
export const speedUnit = () => (unit() === "mi" ? "mph" : "km/h");
export function compass(bearing) {
  if (bearing == null) return "";
  return ["north", "north-east", "east", "south-east", "south", "south-west", "west", "north-west"][Math.round(bearing / 45) % 8];
}
export function kmBetween(a, b) {
  const rad = Math.PI / 180, dLat = (b.lat - a.lat) * rad, dLon = (b.lon - a.lon) * rad;
  const h = Math.sin(dLat / 2) ** 2 + Math.cos(a.lat * rad) * Math.cos(b.lat * rad) * Math.sin(dLon / 2) ** 2;
  return 6371 * 2 * Math.atan2(Math.sqrt(h), Math.sqrt(1 - h));
}
export function bearingBetween(a, b) {
  const rad = Math.PI / 180, dLon = (b.lon - a.lon) * rad;
  const y = Math.sin(dLon) * Math.cos(b.lat * rad);
  const x = Math.cos(a.lat * rad) * Math.sin(b.lat * rad) - Math.sin(a.lat * rad) * Math.cos(b.lat * rad) * Math.cos(dLon);
  return (Math.atan2(y, x) / rad + 360) % 360;
}

// ---- Position: the last fix is remembered so pages open on the right area --
export const lastPosition = () => store.get("marie.lastPosition", null);
export function rememberPosition(lat, lon) { store.set("marie.lastPosition", { lat: Math.round(lat * 1000) / 1000, lon: Math.round(lon * 1000) / 1000 }); }
export function locate() {
  return new Promise((resolve, reject) => {
    if (!navigator.geolocation) return reject(new Error("This device has no location service."));
    navigator.geolocation.getCurrentPosition(
      (fix) => { rememberPosition(fix.coords.latitude, fix.coords.longitude); resolve({ lat: fix.coords.latitude, lon: fix.coords.longitude }); },
      (error) => reject(new Error(error.code === 1 ? "Location is turned off for Surface. Allow it in your browser or system settings." : "Couldn't get your location.")),
      { enableHighAccuracy: true, timeout: 15000, maximumAge: 30000 });
  });
}

// ---- Rider hazard reports ---------------------------------------------------
export const HAZARDS = [
  { id: "oil", name: "Oil" }, { id: "water", name: "Standing water" }, { id: "gravel", name: "Gravel or sand" }, { id: "debris", name: "Debris" },
  { id: "pothole", name: "Pothole" }, { id: "mud", name: "Mud" }, { id: "ice", name: "Ice" }, { id: "unknown_liquid", name: "Something slick" },
];
export async function reportHazard(material, position) {
  if (!token()) throw new Error("Sign in to report a hazard.");
  await api("/api/hazards/report", { latitude: position.lat, longitude: position.lon, material, confidence: 0.8 });
}

// ---- Map (Leaflet, loaded on demand) ----------------------------------------
let leaflet = null;
export function loadMap() {
  leaflet ||= new Promise((resolve, reject) => {
    const css = document.createElement("link"); css.rel = "stylesheet"; css.href = "/marie/leaflet.css"; document.head.append(css);
    const script = document.createElement("script"); script.src = "/marie/leaflet.js";
    script.onload = () => resolve(window.L); script.onerror = () => reject(new Error("The map couldn't load."));
    document.head.append(script);
  });
  return leaflet;
}
export function addTiles(L, map) {
  map.attributionControl?.setPrefix('<a href="https://leafletjs.com" target="_blank" rel="noopener">Leaflet</a>');
  L.tileLayer("https://tile.openstreetmap.org/{z}/{x}/{y}.png", { maxZoom: 19,
    attribution: '&copy; <a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noopener">OpenStreetMap</a> contributors' }).addTo(map);
}

// ---- Navigation bar ---------------------------------------------------------
const PAGES = [
  { href: "/marie/", name: "Marie", icon: "M12 14a3 3 0 0 0 3-3V5a3 3 0 0 0-6 0v6a3 3 0 0 0 3 3zm5-3a5 5 0 0 1-10 0H5a7 7 0 0 0 6 6.92V21h2v-3.08A7 7 0 0 0 19 11h-2z" },
  { href: "/marie/ride", name: "Ride", icon: "M12 2a7 7 0 0 0-7 7c0 5.25 7 13 7 13s7-7.75 7-13a7 7 0 0 0-7-7zm0 9.5A2.5 2.5 0 1 1 12 6.5a2.5 2.5 0 0 1 0 5z" },
  { href: "/marie/garage", name: "Garage", icon: "M22 9.3 12 3 2 9.3V21h3v-8h14v8h3V9.3zM7 15h10v2H7v-2zm0 4h10v2H7v-2z" },
  { href: "/marie/community", name: "Community", icon: "M16 11a3 3 0 1 0-3-3 3 3 0 0 0 3 3zm-8 0a3 3 0 1 0-3-3 3 3 0 0 0 3 3zm0 2c-2.33 0-7 1.17-7 3.5V19h14v-2.5C15 14.17 10.33 13 8 13zm8 0c-.29 0-.62.02-.97.05A4.22 4.22 0 0 1 17 16.5V19h6v-2.5c0-2.33-4.67-3.5-7-3.5z" },
];
function addNavigation() {
  if (document.getElementById("surfaceNav")) return;
  const style = document.createElement("style");
  style.textContent = `
    #surfaceNav { position: fixed; left: 0; right: 0; bottom: 0; z-index: 1000; display: flex; justify-content: center;
      background: color-mix(in srgb, var(--surface) 94%, transparent); backdrop-filter: blur(10px); border-top: 1px solid var(--line); padding-bottom: env(safe-area-inset-bottom); }
    #surfaceNav a { flex: 1; max-width: 150px; display: flex; flex-direction: column; align-items: center; gap: 2px; padding: 8px 4px 7px;
      color: var(--muted); text-decoration: none; font: 600 14px/1.2 var(--font); }
    #surfaceNav a[aria-current=page] { color: var(--text); }
    #surfaceNav a[aria-current=page] svg { fill: var(--accent); }
    #surfaceNav svg { width: 22px; height: 22px; fill: currentColor; }
    #surfaceNav a:focus-visible { outline: 3px solid var(--info); outline-offset: -2px; border-radius: 8px; }
    body { padding-bottom: calc(58px + env(safe-area-inset-bottom)) !important; }
    #toast { bottom: calc(72px + env(safe-area-inset-bottom)) !important; }`;
  document.head.append(style);
  const nav = el("nav"); nav.id = "surfaceNav"; nav.setAttribute("aria-label", "Surface");
  const here = location.pathname.replace(/\/$/, "") || "/marie";
  for (const page of PAGES) {
    const link = el("a"); link.href = page.href;
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg"); svg.setAttribute("viewBox", "0 0 24 24"); svg.setAttribute("aria-hidden", "true");
    const path = document.createElementNS("http://www.w3.org/2000/svg", "path"); path.setAttribute("d", page.icon); svg.append(path);
    link.append(svg, el("span", "", page.name));
    if (page.href.replace(/\/$/, "") === here) link.setAttribute("aria-current", "page");
    nav.append(link);
  }
  document.body.append(nav);
}
if (document.body) addNavigation(); else document.addEventListener("DOMContentLoaded", addNavigation);

// ---- Theme ------------------------------------------------------------------------
// The page follows the phone's light or dark setting unless the rider picks one (Marie's settings).
// tokens.css holds both sets of colours; this only sets data-theme on <html> and the browser bar colour.
export const theme = {
  get: () => { const value = store.get("surface.theme", "system"); return value === "light" || value === "dark" ? value : "system"; },
  set(value) { store.set("surface.theme", value); theme.apply(); },
  apply() {
    const value = theme.get(), root = document.documentElement;
    if (value === "system") delete root.dataset.theme; else root.dataset.theme = value;
    const bar = document.querySelector('meta[name="theme-color"]'), bg = getComputedStyle(root).getPropertyValue("--bg").trim();
    if (bar && bg) bar.content = bg;
  },
};
if (typeof document !== "undefined") {
  theme.apply();
  if (typeof matchMedia === "function") matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => theme.apply());
  addEventListener("storage", (event) => { if (event.key === "surface.theme") theme.apply(); });
}

// ---- A page left open across a deploy -------------------------------------------
// It keeps its old code and its old security-policy header, and that has broken a call.
// So each page remembers the server's build id and reloads itself when it changes,
// unless a call or navigation is under way.
let loadedBuild = null;
const serverBuild = () => fetch("/marie/version", { cache: "no-store" }).then((r) => (r.ok ? r.text() : null)).catch(() => null);
const busyNow = () => !!document.querySelector('.mic.live, .mic.busy, #marieBtn[data-state="live"], #marieBtn[data-state="busy"], body.navmode, body[data-call="live"]');
export async function reloadIfStale() {
  const now = await serverBuild();
  if (!now) return false;
  if (loadedBuild === null) { loadedBuild = now; return false; }
  if (now === loadedBuild || busyNow()) return false;
  location.reload();
  return true;
}
if (typeof document !== "undefined" && typeof location !== "undefined" && location.protocol.startsWith("http")) {
  reloadIfStale();
  document.addEventListener("visibilitychange", () => { if (!document.hidden) reloadIfStale(); });
  addEventListener("focus", () => reloadIfStale());
  setInterval(reloadIfStale, 10 * 60 * 1000);
}
