/**
 * Crossfade state machine of the real PlayerController, on fake <audio>
 * decks and mocked timers: double `ended`, Next / pause / Space (toggle)
 * during a fade, a stuck incoming deck (watchdog) and a refused one (no
 * reload loop). Regression tests for the freeze at crossfaded track changes.
 */
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks, stripTypeScriptTypes } from "node:module";
import { mock, test } from "node:test";
import { fileURLToPath } from "node:url";
import { compileModule } from "svelte/compiler";

// ---- Loading player.ts outside Vite -----------------------------------------
// `*.svelte.ts` stores (i18n, toasts) need the Svelte compiler, locale JSON
// needs a module wrapper and `import.meta.glob` (Vite only) has nothing to find.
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

// ---- Browser stand-ins -------------------------------------------------------
class FakeStorage {
  #m = new Map();
  getItem(k) { return this.#m.has(k) ? this.#m.get(k) : null; }
  setItem(k, v) { this.#m.set(k, String(v)); }
  removeItem(k) { this.#m.delete(k); }
  clear() { this.#m.clear(); }
  key(i) { return [...this.#m.keys()][i] ?? null; }
  get length() { return this.#m.size; }
}

const winEvents = new EventTarget();
Object.assign(globalThis, {
  window: globalThis,
  addEventListener: winEvents.addEventListener.bind(winEvents),
  removeEventListener: winEvents.removeEventListener.bind(winEvents),
  dispatchEvent: winEvents.dispatchEvent.bind(winEvents),
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  localStorage: new FakeStorage(),
  sessionStorage: new FakeStorage(),
  location: new URL("http://127.0.0.1:7422/"),
  document: Object.assign(new EventTarget(), {
    visibilityState: "visible",
    hidden: false,
    documentElement: { dataset: {}, style: { setProperty() {}, removeProperty() {} } },
  }),
  HTMLMediaElement: { HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2, HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4 },
  MediaError: { MEDIA_ERR_ABORTED: 1, MEDIA_ERR_NETWORK: 2, MEDIA_ERR_DECODE: 3, MEDIA_ERR_SRC_NOT_SUPPORTED: 4 },
});
Object.defineProperty(globalThis, "navigator", {
  value: { userAgent: "node-test", languages: ["it"], language: "it" },
  configurable: true,
});

const TRACK_SEC = 20;
/** Paths whose `play()` never settles / rejects (set per test). */
const stalled = new Set();
const refused = new Set();

class FakeAudio extends EventTarget {
  static all = [];
  constructor() {
    super();
    FakeAudio.all.push(this);
    this.paused = true;
    this.currentTime = 0;
    this.duration = NaN;
    this.ended = false;
    this.error = null;
    this.readyState = 0;
    this.preload = "";
    this.crossOrigin = null;
    this._src = null;
    this._volume = 1;
    this.volumeWrites = [];
    this.playCalls = 0;
    this.loads = 0;
  }
  get volume() { return this._volume; }
  set volume(v) { this._volume = v; this.volumeWrites.push(v); }
  get src() { return this._src ? new URL(this._src, location.href).href : ""; }
  set src(v) { this._src = v; }
  get currentSrc() { return this.src; }
  getAttribute(k) { return k === "src" ? this._src : null; }
  setAttribute(k, v) { if (k === "src") this._src = v; }
  removeAttribute(k) { if (k === "src") this._src = null; }
  fire(type) { this.dispatchEvent(new Event(type)); }
  load() {
    this.loads += 1;
    this.paused = true;
    this.ended = false;
    this.currentTime = 0;
    if (!this._src) {
      this.readyState = 0;
      this.duration = NaN;
      return;
    }
    this.readyState = 4;
    this.duration = TRACK_SEC;
    queueMicrotask(() => {
      this.fire("loadedmetadata");
      this.fire("durationchange");
      this.fire("canplay");
    });
  }
  path() { return decodeURIComponent(this._src ?? ""); }
  play() {
    this.playCalls += 1;
    const p = this.path();
    if ([...refused].some((r) => p.includes(r))) {
      return Promise.reject(new DOMException("refused", "NotSupportedError"));
    }
    if ([...stalled].some((r) => p.includes(r))) return new Promise(() => {});
    const was = this.paused;
    this.paused = false;
    this.ended = false;
    if (was) queueMicrotask(() => { this.fire("play"); this.fire("playing"); });
    return Promise.resolve();
  }
  pause() {
    if (this.paused) return;
    this.paused = true;
    queueMicrotask(() => this.fire("pause"));
  }
}
globalThis.Audio = FakeAudio;
globalThis.HTMLAudioElement = FakeAudio;
Object.assign(FakeAudio, { HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2, HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4 });
globalThis.HTMLMediaElement = FakeAudio;
/** A copy of the element's output, as Chromium and Gecko give it. */
FakeAudio.prototype.captureStream = function captureStream() {
  this.captures = (this.captures ?? 0) + 1;
  return { getAudioTracks: () => (this._src ? [{ kind: "audio" }] : []) };
};

class FakeParam {
  constructor() { this.value = 1; this.sets = []; }
  cancelScheduledValues() {}
  setValueAtTime(v) { this.value = v; this.sets.push(v); }
  linearRampToValueAtTime(v) { this.value = v; this.sets.push(v); }
}
class FakeNode {
  constructor() { this.gain = new FakeParam(); this.outputs = []; this.disconnected = 0; }
  connect(n) { this.outputs.push(n); }
  disconnect() { this.disconnected += 1; }
}
class FakeAudioContext {
  static all = [];
  constructor() {
    FakeAudioContext.all.push(this);
    this.state = "running";
    this.currentTime = 0;
    this.destination = new FakeNode();
    this.elementSources = [];
    this.streamSources = [];
    this.closed = false;
    this.onstatechange = null;
  }
  createGain() { return new FakeNode(); }
  createAnalyser() { return new FakeNode(); }
  createMediaElementSource(el) { const n = new FakeNode(); n.el = el; this.elementSources.push(n); return n; }
  createMediaStreamSource(stream) { const n = new FakeNode(); n.stream = stream; this.streamSources.push(n); return n; }
  resume() { this.state = "running"; return Promise.resolve(); }
  close() { this.closed = true; this.state = "closed"; return Promise.resolve(); }
}
globalThis.AudioContext = FakeAudioContext;
globalThis.Image = class { decoding = ""; src = ""; };

// Levels are planned on `performance.now()`: it follows the mocked clock.
mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: 1_000_000 });
Object.defineProperty(globalThis, "performance", { value: { now: () => Date.now() }, configurable: true });
const { player } = await import("./player.ts");

// ---- Helpers -----------------------------------------------------------------
const flush = async () => {
  for (let i = 0; i < 5; i++) await new Promise((r) => setImmediate(r));
};
const tick = async (ms) => {
  for (let left = ms; left > 0; left -= 50) {
    mock.timers.tick(Math.min(50, left));
    await flush();
  }
};
const track = (n) => ({
  id: n,
  rel_path: `Artist/Album/${String(n).padStart(2, "0")} - Song ${n}.m4a`,
  title: `Song ${n}`,
  artist_name: "Artist",
  album_name: "Album",
  duration_ms: TRACK_SEC * 1000,
  track_number: n,
  album_id: 1,
  artist_id: 1,
});
const audible = () => FakeAudio.all.filter((a) => !a.paused);
/** The deck holding track `n` (the sounding one first, then the newest). */
const deckWith = (n) => {
  const decks = FakeAudio.all.filter((a) => a.path().includes(`Song ${n}.m4a`));
  return decks.find((a) => !a.paused) ?? decks.at(-1);
};
const advance = async (el, t) => {
  el.currentTime = t;
  el.fire("timeupdate");
  await flush();
};
const endDeck = async (el) => {
  el.currentTime = el.duration;
  el.ended = true;
  el.paused = true;
  el.fire("pause");
  el.fire("ended");
  await flush();
};

/** A fresh queue of five tracks, crossfade 3 s, playing track 1. */
async function start() {
  stalled.clear();
  refused.clear();
  player.applyCrossfadeSec(3);
  player.playSequence([1, 2, 3, 4, 5].map(track), 0);
  await tick(100);
  const a = deckWith(1);
  assert.ok(a && !a.paused, "track 1 plays");
  return a;
}

/** Bring track 1 into its fade window: the crossfade into track 2 starts. */
async function intoFade(a) {
  await advance(a, TRACK_SEC - 2.5);
  await flush();
  const b = deckWith(2);
  assert.ok(b, "track 2 is on the other deck");
  return b;
}

// ---- Tests -------------------------------------------------------------------

/** Does the analyser chain reach the destination only through a silent gain? */
function sinkIsMuted(ctx) {
  const into = (node) => FakeAudioContext.all.flatMap(() => []).concat(
    [...allNodes(ctx)].filter((n) => n.outputs.includes(node)),
  );
  const feeders = into(ctx.destination);
  return feeders.length > 0 && feeders.every((n) => n.gain.value === 0);
}
function* allNodes(ctx) {
  const seen = new Set();
  const stack = [...ctx.elementSources, ...ctx.streamSources];
  while (stack.length) {
    const n = stack.pop();
    if (!n || seen.has(n)) continue;
    seen.add(n);
    yield n;
    stack.push(...n.outputs);
  }
}

test("the analyser listens to a copy of the decks: playback is never re-routed (issue #117)", async () => {
  const a = await start();
  const release = player.acquireAnalyser();
  await flush();
  const ctx = FakeAudioContext.all.at(-1);
  assert.ok(ctx, "graph built");
  assert.equal(ctx.elementSources.length, 0, "no createMediaElementSource");
  assert.ok(ctx.streamSources.length >= 1, "deck captured");
  assert.ok(player.getAnalyser(), "analyser available");
  assert.ok(sinkIsMuted(ctx), "the copy ends in silence");
  // Levels still live on the element: a crossfade moves its volume.
  const b = await intoFade(a);
  await tick(1_500);
  assert.ok(a.volume < 0.95 && a.volume > 0.05, `outgoing deck fades on the element (${a.volume})`);
  assert.ok(b.volume > 0.05, `incoming deck ramps up on the element (${b.volume})`);
  await endDeck(a);
  await tick(500);
  assert.equal(b.volume, 1, "incoming deck at full level after the swap");
  // The new deck got its own copy once it had media.
  assert.ok(ctx.streamSources.length >= 2, "second deck captured too");
  // Releasing the lease drops the copies at once and closes the context; no deck
  // element is replaced (nothing was routed).
  const decksBefore = FakeAudio.all.length;
  release();
  await tick(46_000);
  assert.equal(ctx.closed, true, "context closed after the grace");
  assert.equal(player.getAnalyser(), null);
  assert.equal(FakeAudio.all.length, decksBefore, "no deck swapped out");
  assert.ok(!b.paused, "track 2 still plays");
});

test("without captureStream the decks are routed through the graph as before", async () => {
  const capture = FakeAudio.prototype.captureStream;
  delete FakeAudio.prototype.captureStream;
  let release = () => {};
  try {
    const a = await start();
    const contexts = FakeAudioContext.all.length;
    release = player.acquireAnalyser();
    await flush();
    assert.equal(FakeAudioContext.all.length, contexts + 1, "a fresh context for this mode");
    const ctx = FakeAudioContext.all.at(-1);
    assert.equal(ctx.streamSources.length, 0);
    assert.equal(ctx.elementSources.length, 2, "both decks routed");
    assert.equal(a.volume, 1, "routed deck plays at 1, its level is on the GainNode");
    assert.ok(player.getAnalyser());
  } finally {
    release();
    await tick(46_000);
    FakeAudio.prototype.captureStream = capture;
  }
});
