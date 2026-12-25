/**
 * The real player and session stores in node: `.svelte.ts` modules compiled as
 * Vite would, a fake browser (storage, <audio>, events, server-sent events)
 * and fake hubs that answer `fetch`. Timers and the clock are mocked: a test
 * moves time with `tick`.
 *
 * Import it first, then the modules under test with `await import(...)`: the
 * browser stand-ins must exist before they load.
 */
import { execFile } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks, stripTypeScriptTypes } from "node:module";
import { mock, test } from "node:test";
import { fileURLToPath } from "node:url";
import { compileModule } from "svelte/compiler";

registerHooks({
  resolve(specifier, context, next) {
    if (specifier.startsWith(".") && specifier.endsWith(".svelte")) {
      const guess = `${specifier}.ts`;
      if (existsSync(fileURLToPath(new URL(guess, context.parentURL)))) return next(guess, context);
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url.startsWith("file:") && url.endsWith(".svelte.ts")) {
      const file = fileURLToPath(url);
      const src = stripTypeScriptTypes(readFileSync(file, "utf8")).replace(
        /import\.meta\.glob\s*\([^)]*\)/g,
        "({})",
      );
      const out = compileModule(src, { generate: "client", filename: file });
      return { format: "module", source: out.js.code, shortCircuit: true };
    }
    if (url.startsWith("file:") && url.endsWith(".json")) {
      return {
        format: "module",
        source: `export default ${readFileSync(fileURLToPath(url), "utf8")};`,
        shortCircuit: true,
      };
    }
    return next(url, context);
  },
});

// ---- Storage -----------------------------------------------------------------

/** localStorage with an optional limit (characters, keys included), like browsers. */
export class FakeStorage {
  map = new Map();
  limit = Infinity;
  get used() {
    let n = 0;
    for (const [k, v] of this.map) n += k.length + v.length;
    return n;
  }
  getItem(k) { return this.map.has(k) ? this.map.get(k) : null; }
  setItem(k, v) {
    const next = String(v);
    const old = this.map.get(k);
    const after = this.used - (old == null ? 0 : k.length + old.length) + k.length + next.length;
    if (after > this.limit) throw new DOMException("full", "QuotaExceededError");
    this.map.set(k, next);
  }
  removeItem(k) { this.map.delete(k); }
  clear() { this.map.clear(); }
  key(i) { return [...this.map.keys()][i] ?? null; }
  get length() { return this.map.size; }
}

export const storage = new FakeStorage();
export const readJson = (key) => JSON.parse(storage.getItem(key) ?? "null");
export const writeJson = (key, value) => storage.setItem(key, JSON.stringify(value));

// ---- Window ------------------------------------------------------------------

const winEvents = new EventTarget();
Object.assign(globalThis, {
  window: globalThis,
  addEventListener: winEvents.addEventListener.bind(winEvents),
  removeEventListener: winEvents.removeEventListener.bind(winEvents),
  dispatchEvent: winEvents.dispatchEvent.bind(winEvents),
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  requestAnimationFrame: (fn) => setTimeout(() => fn(Date.now()), 16),
  cancelAnimationFrame: (id) => clearTimeout(id),
  localStorage: storage,
  sessionStorage: new FakeStorage(),
  location: new URL("http://127.0.0.1:7422/"),
  document: Object.assign(new EventTarget(), {
    visibilityState: "visible",
    hidden: false,
    documentElement: {
      dataset: {},
      style: { setProperty() {}, removeProperty() {} },
      setAttribute() {},
      removeAttribute() {},
    },
    querySelector: () => null,
    getElementById: () => null,
  }),
  HTMLMediaElement: { HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2, HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4 },
  MediaError: { MEDIA_ERR_ABORTED: 1, MEDIA_ERR_NETWORK: 2, MEDIA_ERR_DECODE: 3, MEDIA_ERR_SRC_NOT_SUPPORTED: 4 },
});
Object.defineProperty(globalThis, "navigator", {
  value: { userAgent: "node-test", languages: ["it"], language: "it", onLine: true },
  configurable: true,
});

// Node's own would keep the test process alive.
globalThis.BroadcastChannel = class extends EventTarget {
  postMessage() {}
  close() {}
};

/** What the browser tells this tab when another one writes `key`. */
export function otherTabWrites(key, value) {
  if (value == null) storage.removeItem(key);
  else storage.setItem(key, value);
  const event = new Event("storage");
  Object.assign(event, { key, newValue: value });
  dispatchEvent(event);
}

// ---- <audio> -----------------------------------------------------------------

/** Seconds per path fragment; 40 otherwise. */
export const lengths = new Map();
/** Path fragments whose load gets no answer yet (buffering). */
export const hung = new Set();

export class FakeAudio extends EventTarget {
  static all = [];
  /** Every `src` that was set, in order: what was asked to the hub. */
  static requested = [];
  constructor() {
    super();
    FakeAudio.all.push(this);
    this.paused = true;
    this._at = 0;
    this.duration = NaN;
    this.ended = false;
    this.error = null;
    this.readyState = 0;
    this.networkState = 0;
    this.seeking = false;
    this.preload = "";
    this.crossOrigin = null;
    this.loop = false;
    this.volume = 1;
    this._src = null;
  }
  get src() { return this._src ? new URL(this._src, location.href).href : ""; }
  set src(v) {
    this._src = v;
    this.asked = false;
    FakeAudio.requested.push(decodeURIComponent(v));
  }
  get currentSrc() { return this.src; }
  get currentTime() { return this._at; }
  /** A seek reports the new position also while paused, as in browsers. */
  set currentTime(v) {
    this._at = v;
    if (this.readyState > 0) queueMicrotask(() => this.fire("timeupdate"));
  }
  getAttribute(k) { return k === "src" ? this._src : null; }
  setAttribute(k, v) { if (k === "src") this.src = v; }
  removeAttribute(k) { if (k === "src") this._src = null; }
  fire(type) { this.dispatchEvent(new Event(type)); }
  path() { return decodeURIComponent(this._src ?? ""); }
  /** The hub answers now: metadata, then enough to play. */
  answer() {
    this.readyState = 4;
    const len = [...lengths].find(([k]) => this.path().includes(k));
    this.duration = len ? len[1] : 40;
    queueMicrotask(() => {
      this.fire("loadedmetadata");
      this.fire("durationchange");
      this.fire("canplay");
      if (this.wantsPlay) void this.play();
    });
  }
  load() {
    this.paused = true;
    this.ended = false;
    this.error = null;
    this._at = 0;
    this.readyState = 0;
    this.duration = NaN;
    this.wantsPlay = false;
    this.asked = true;
    if (!this._src || [...hung].some((h) => this.path().includes(h))) return;
    this.answer();
  }
  play() {
    if (this.readyState === 0) {
      // Set but never loaded: play starts the load, as in browsers.
      if (!this.asked) this.load();
      this.wantsPlay = true;
      return new Promise(() => {});
    }
    const was = this.paused;
    this.paused = false;
    this.wantsPlay = false;
    if (was) queueMicrotask(() => { this.fire("play"); this.fire("playing"); });
    return Promise.resolve();
  }
  pause() {
    this.wantsPlay = false;
    if (this.paused) return;
    this.paused = true;
    queueMicrotask(() => this.fire("pause"));
  }
}
globalThis.Audio = FakeAudio;
globalThis.HTMLAudioElement = FakeAudio;
globalThis.Image = class { decoding = ""; src = ""; };

/** The deck that sounds, or null. */
export const sounding = () => FakeAudio.all.find((a) => !a.paused) ?? null;
/** Decks holding `fragment`, newest last. */
export const decksWith = (fragment) => FakeAudio.all.filter((a) => a.path().includes(fragment));

// ---- Hubs --------------------------------------------------------------------

const EMPTY_STATE = () => ({
  playCounts: {},
  recentRelPaths: [],
  trackMoods: {},
  excludedRelPaths: [],
  excludedAlbumIds: [],
  settings: {},
});

/** Hubs by origin: `fetch` and `EventSource` find them here. */
export const hubs = new Map();

/**
 * One hub: accounts with their tracks and user state. `delay(path)` gives the
 * milliseconds an answer takes; `down` makes it unreachable; `gateway` is the
 * status a tunnel answers with, as a page, while the hub behind it is off;
 * `calls` lists every request as "METHOD path?query".
 */
export class FakeHub {
  constructor(origin, { hubId = null, accounts = { default: [] } } = {}) {
    this.origins = [origin];
    this.hubId = hubId;
    this.version = "6.0.0";
    this.down = false;
    this.gateway = 0;
    this.delay = () => 0;
    this.calls = [];
    this.streams = new Set();
    this.accounts = new Map();
    this.revision = 0;
    for (const [id, tracks] of Object.entries(accounts)) {
      this.accounts.set(id, { tracks, state: EMPTY_STATE(), revision: ++this.revision });
    }
    hubs.set(origin, this);
  }
  /** The same hub at another address (LAN and tunnel). */
  alias(origin) {
    this.origins.push(origin);
    hubs.set(origin, this);
    return this;
  }
  /** Another device writes the account's state. */
  write(account, patch) {
    const a = this.accounts.get(account);
    a.state = { ...a.state, ...patch, settings: { ...a.state.settings, ...patch.settings } };
    a.revision = ++this.revision;
    this.publish("userState", { accountId: account, revision: a.revision });
    return a.revision;
  }
  publish(kind, data) {
    for (const es of this.streams) es.receive(kind, data);
  }
  count(prefix) {
    return this.calls.filter((c) => c.startsWith(prefix)).length;
  }
  state(account = "default") {
    return this.accounts.get(account).state;
  }
  handle(method, url, account, body) {
    const path = url.pathname;
    const ok = (data) => ({ status: 200, body: { ok: true, data } });
    if (path === "/api/v1/health") {
      return {
        status: 200,
        body: { ok: true, service: "RE-KORD", version: this.version, modules: [], ...(this.hubId ? { hubId: this.hubId } : {}) },
      };
    }
    if (path === "/api/v1/accounts") {
      return ok({
        defaultAccountId: "default",
        accounts: [...this.accounts.keys()].map((id) => ({ id, name: id })),
      });
    }
    const a = this.accounts.get(account);
    if (!a) return { status: 404, body: { ok: false, error: "account_not_found" } };
    if (path === "/api/v1/library/stats") {
      return ok({ track_count: a.tracks.length, artist_count: 1, album_count: 1, scanning: false });
    }
    if (path === "/api/v1/library/tracks-page") {
      const limit = Number(url.searchParams.get("limit"));
      const offset = Number(url.searchParams.get("offset"));
      return ok({ items: a.tracks.slice(offset, offset + limit), total: a.tracks.length });
    }
    if (path === "/api/v1/library/changes") {
      return ok({ revision: "r1", updated: [], removed: [], full: false });
    }
    if (path === "/api/v1/user-state") {
      const full = () => ({ ...a.state, revision: a.revision });
      if (method === "GET") return ok(full());
      if (body.expectedRevision != null && body.expectedRevision !== a.revision) {
        return { status: 409, body: { ok: false, error: "revision_conflict", current: full() } };
      }
      const { expectedRevision: _, settings, ...fields } = body;
      a.state = { ...a.state, ...fields, settings: { ...a.state.settings, ...settings } };
      a.revision = ++this.revision;
      // The real hub publishes before it answers (`update_user_state`).
      this.publish("userState", { accountId: account, revision: a.revision });
      return ok(full());
    }
    const extra = this.extra?.(method, path, account);
    if (extra !== undefined) return ok(extra);
    return ok([]);
  }
}

const accountOf = (url, headers) =>
  headers["X-KORD-Account-Id"] ?? url.searchParams.get("accountId") ?? "default";

globalThis.fetch = async (input, init = {}) => {
  const url = new URL(String(input), location.href);
  const hub = hubs.get(url.origin);
  if (!hub || hub.down) throw new TypeError("fetch failed");
  const method = init.method ?? "GET";
  hub.calls.push(`${method} ${url.pathname}${url.search}`);
  const headers = init.headers instanceof Headers ? Object.fromEntries(init.headers) : { ...init.headers };
  const account = accountOf(url, headers);
  // Never answered from inside the call, like any request.
  await Promise.resolve();
  if (hub.gateway) {
    return new Response("<h1>Tunnel error</h1>", {
      status: hub.gateway,
      headers: { "content-type": "text/html" },
    });
  }
  const wait = hub.delay(url.pathname + url.search, method);
  const respond = () => {
    const out = hub.handle(method, url, account, init.body ? JSON.parse(init.body) : null);
    return new Response(JSON.stringify(out.body), {
      status: out.status,
      headers: { "content-type": "application/json" },
    });
  };
  // Written when it arrives, answered after the delay.
  if (method !== "GET") {
    const res = respond();
    if (wait) await new Promise((r) => setTimeout(r, wait));
    return res;
  }
  if (wait) await new Promise((r) => setTimeout(r, wait));
  if (hub.down) throw new TypeError("fetch failed");
  return respond();
};

globalThis.EventSource = class extends EventTarget {
  constructor(url) {
    super();
    this.hub = hubs.get(new URL(url, location.href).origin);
    this.hub?.streams.add(this);
    queueMicrotask(() => this.receive("hello", { version: this.hub?.version }));
  }
  receive(kind, data) {
    const event = new Event(kind);
    event.data = JSON.stringify(data);
    this.dispatchEvent(event);
  }
  close() { this.hub?.streams.delete(this); }
};

// ---- One app per process -----------------------------------------------------

/**
 * Scenarios that need an app opened from scratch: `file` (the test's own
 * `import.meta.url`) runs again for each, in its own process, with what the
 * device kept (`storage`) written by the scenario itself.
 */
export async function eachInItsOwnApp(file, scenarios) {
  const wanted = process.env.REKORD_SCENARIO;
  if (wanted) {
    await scenarios[wanted]();
    process.exit(0);
  }
  for (const name of Object.keys(scenarios)) {
    test(name, async () => {
      const env = { ...process.env, REKORD_SCENARIO: name };
      delete env.NODE_TEST_CONTEXT;
      const args = [...process.execArgv.filter((a) => a !== "--test"), fileURLToPath(file)];
      const { code, output } = await new Promise((resolve) =>
        execFile(process.execPath, args, { env }, (e, out, err) =>
          resolve({ code: e?.code ?? 0, output: out + err }),
        ),
      );
      if (code !== 0) throw new Error(output);
    });
  }
}

// ---- Time --------------------------------------------------------------------

mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: 1_800_000_000_000 });
Object.defineProperty(globalThis, "performance", { value: { now: () => Date.now() }, configurable: true });
if (!AbortSignal.timeout.mocked) {
  AbortSignal.timeout = () => new AbortController().signal;
  AbortSignal.timeout.mocked = true;
}

/** Let promises and microtasks settle. */
export const flush = async () => {
  for (let i = 0; i < 12; i++) await new Promise((r) => setImmediate(r));
};
/** Move the clock by `ms`, settling every `step`. */
export const tick = async (ms, step = 100) => {
  await flush();
  for (let left = ms; left > 0; left -= step) {
    mock.timers.tick(Math.min(step, left));
    await flush();
  }
};

/** A library track of `album` (id = its number, offset by `base`). */
export const song = (n, { folder = "Artist/Album", title = `Song ${n}`, base = 0 } = {}) => ({
  id: base + n,
  rel_path: `${folder}/${String(n).padStart(5, "0")} - ${title}.mp3`,
  title,
  artist_name: folder.split("/")[0],
  album_name: folder.split("/")[1] ?? "Album",
  duration_ms: 40_000,
  track_number: n,
  album_id: base + 7,
  artist_id: base + 7,
  has_cover: false,
});
