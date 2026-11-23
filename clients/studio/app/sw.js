// The offline app's service worker (ST-13 part 4). The build fills in
// VERSION and FILES: every file of the app, so that it opens with no
// network. Each version has its own cache; the old one is dropped once
// the new version takes over, the next time the app starts.
const VERSION = "__VERSION__";
const FILES = __FILES__;
const CACHE = `urdr-studio-${VERSION}`;

self.addEventListener("install", (event) => {
  event.waitUntil(caches.open(CACHE).then((cache) => cache.addAll(FILES)));
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches.keys().then((keys) => Promise.all(keys.filter((k) => k.startsWith("urdr-studio-") && k !== CACHE).map((k) => caches.delete(k)))),
  );
});

self.addEventListener("fetch", (event) => {
  const request = event.request;
  if (request.method !== "GET" || new URL(request.url).origin !== self.location.origin) return;
  // Opening the app, at any address under it, opens its page.
  // A server may answer with `Vary: Origin`, and module scripts are asked
  // for with an origin while the cache was filled without: that must not
  // keep the copy from being used.
  const key = request.mode === "navigate" ? "./index.html" : request.url;
  event.respondWith(caches.open(CACHE).then((cache) => cache.match(key, { ignoreSearch: true, ignoreVary: true }).then((hit) => hit ?? fetch(request))));
});
