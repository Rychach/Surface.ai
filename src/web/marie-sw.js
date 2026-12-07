// Marie service worker: lets Chrome install the app. API calls and voice always
// go to the network; nothing personal is cached.
//
// Pages are never cached here. A cached page comes back with the headers it was
// saved with, including its security policy, so an old copy can refuse what the
// current server allows (a call failed that way). Only fixed files are kept.
const SHELL = "marie-shell-v2";
const SHELL_FILES = ["/marie/vapi.js", "/marie/icon-192.png", "/marie/manifest.webmanifest"];

self.addEventListener("install", (event) => {
  event.waitUntil(caches.open(SHELL).then((cache) => cache.addAll(SHELL_FILES)).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches.keys().then((keys) => Promise.all(keys.filter((key) => key !== SHELL).map((key) => caches.delete(key))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  if (event.request.method !== "GET" || url.origin !== self.location.origin || !url.pathname.startsWith("/marie/")) return;
  if (event.request.mode === "navigate" || url.pathname === "/marie/version") return;   // always the network
  // Network first so updates show up straight away; the cached copy only covers a dropped connection.
  event.respondWith(
    fetch(event.request)
      .then((response) => {
        if (response.ok) caches.open(SHELL).then((cache) => cache.put(event.request, response.clone()));
        return response;
      })
      .catch(() => caches.match(event.request))
  );
});
