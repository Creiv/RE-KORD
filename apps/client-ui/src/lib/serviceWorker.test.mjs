/** PWA service worker: audio streams bypass it (static routes) or pass straight through. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

const source = readFileSync(new URL("./platform/serviceWorker.template.js", import.meta.url), "utf8")
  .replace("__REKORD_SW_VERSION__", "test")
  .replace("__REKORD_SW_PRECACHE__", '["/", "/index.html"]');

function load() {
  const listeners = {};
  const fetched = [];
  const self = {
    location: { origin: "http://hub" },
    addEventListener: (type, fn) => (listeners[type] = fn),
    skipWaiting: () => Promise.resolve(),
    clients: { claim: () => Promise.resolve() },
  };
  const ctx = {
    self,
    URL,
    caches: { open: async () => ({ addAll: async () => {}, put: async () => {} }), match: async () => undefined, keys: async () => [] },
    fetch: (req) => {
      fetched.push(req.url);
      return Promise.resolve({ ok: true, clone: () => ({}) });
    },
    Response: { error: () => ({}) },
  };
  vm.runInNewContext(source, ctx);
  return { listeners, fetched };
}

function request(path, { range = false, destination = "", mode = "cors" } = {}) {
  return {
    url: `http://hub${path}`,
    method: "GET",
    mode,
    destination,
    headers: { has: (h) => range && h.toLowerCase() === "range" },
  };
}

function dispatch(sw, req) {
  let responded = false;
  sw.listeners.fetch({ request: req, respondWith: () => (responded = true) });
  return responded;
}

test("install registers network-only static routes for every stream path", () => {
  const sw = load();
  let routes = null;
  sw.listeners.install({ addRoutes: (r) => (routes = r), waitUntil: () => {} });
  // Built in the worker's realm: compare as plain data.
  const paths = JSON.parse(JSON.stringify(routes.filter((r) => r.condition.urlPattern).map((r) => r.condition.urlPattern.pathname)));
  assert.deepEqual(paths, ["/media/*", "/api/v1/media/*", "/api/v1/transcode/*", "/api/v1/podcasts/play/*"]);
  assert.ok(routes.every((r) => r.source === "network"));
});

test("without static routes, streams are answered straight from the network", () => {
  const sw = load();
  for (const req of [
    request("/media/Artist/Album/01.m4a"),
    request("/api/v1/transcode/a.wma?format=flac"),
    request("/api/v1/podcasts/play/3/abc"),
    request("/anything", { range: true }),
    request("/x.mp3", { destination: "audio" }),
  ]) {
    assert.equal(dispatch(sw, req), true, req.url);
  }
  assert.equal(sw.fetched.length, 5);
});

test("other API calls are left to the browser; app files still come from the cache", () => {
  const sw = load();
  assert.equal(dispatch(sw, request("/api/v1/user-state")), false);
  assert.equal(dispatch(sw, request("/assets/index-abc.js")), true);
});

// ---- Opening the app while a tunnel or proxy answers for the hub -----------------
const APP = '<!doctype html><html><head><title>RE-KORD</title></head><body><div id="app"></div></body></html>';

/** A worker with a real little cache; `answer` is what the network says. */
function shell(answer, { cached = "cached app" } = {}) {
  const listeners = {};
  const store = new Map(cached ? [["/index.html", new Response(cached)]] : []);
  const waits = [];
  vm.runInNewContext(source, {
    self: { location: { origin: "http://hub" }, addEventListener: (type, fn) => (listeners[type] = fn) },
    URL,
    Response,
    fetch: async () => answer(),
    caches: {
      open: async () => ({ put: async (key, res) => void store.set(key, res) }),
      match: async (key) => store.get(key)?.clone(),
      keys: async () => [],
    },
  });
  return {
    store,
    async open(path = "/") {
      let res;
      listeners.fetch({
        request: request(path, { mode: "navigate", destination: "document" }),
        respondWith: (p) => (res = p),
        waitUntil: (p) => waits.push(p),
      });
      res = await res;
      await Promise.all(waits);
      return res;
    },
    cachedShell: () => store.get("/index.html")?.clone().text(),
  };
}
const page = (html, status = 200) => () =>
  new Response(html, { status, headers: { "content-type": "text/html" } });

test("a gateway's error page gives way to the cached app, and never replaces it", async () => {
  for (const status of [500, 502, 503, 504, 521, 530]) {
    const sw = shell(page("<h1>Bad gateway</h1>", status));
    const res = await sw.open();
    assert.equal(await res.text(), "cached app", String(status));
    assert.equal(await sw.cachedShell(), "cached app");
  }
  // Nothing cached yet: the gateway's own page is all there is.
  const first = await shell(page("<h1>Bad gateway</h1>", 502), { cached: null }).open();
  assert.equal(first.status, 502);
  assert.match(await first.text(), /Bad gateway/);
});

test("the hub's page is served and kept for later", async () => {
  const sw = shell(page(APP));
  assert.equal(await (await sw.open("/anything")).text(), APP);
  assert.equal(await sw.cachedShell(), APP);
});

test("a page in between (tunnel notice, captive portal) is shown but not kept as the app", async () => {
  const sw = shell(page("<title>You are about to visit</title>"));
  assert.match(await (await sw.open()).text(), /about to visit/);
  assert.equal(await sw.cachedShell(), "cached app");
  // Neither is a file opened by its address.
  const file = shell(() => new Response("PNG", { headers: { "content-type": "image/png" } }));
  await file.open("/icons/icon-192.png");
  assert.equal(await file.cachedShell(), "cached app");
  // A sign-in the proxy asks for must reach the browser.
  assert.equal((await shell(page("sign in", 401)).open()).status, 401);
});

test("no network at all: the cached app", async () => {
  const sw = shell(() => Promise.reject(new TypeError("Failed to fetch")));
  assert.equal(await (await sw.open()).text(), "cached app");
});

test("the page the worker recognises is the one the client ships", () => {
  const html = readFileSync(new URL("../../index.html", import.meta.url), "utf8");
  assert.match(html, /<title>RE-KORD<\/title>/);
});
