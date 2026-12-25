/**
 * Background playback (Android, screen off) on the real PlayerController, with
 * fake <audio> decks, mocked timers and a fake `window.RekordMediaNative`:
 * a stalled stream is reconnected at its position, a `play()` refused in the
 * background is retried, a network error with the hub reachable reconnects
 * instead of skipping, a lost `ended` still advances, and the shell hears what
 * the player means to do (`wantsPlay`) and why it paused (`pauseReason`).
 */
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks, stripTypeScriptTypes } from "node:module";
import { mock, test } from "node:test";
import { fileURLToPath } from "node:url";
import { compileModule } from "svelte/compiler";

// ---- Loading player.ts outside Vite (same hooks as playerCrossfade.test.mjs) --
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

/** Is the app on the screen? The shell knows, whatever `visibilityState` says. */
let appInFront = true;
/** What crossed the Android bridge. */
const updates = [];
const queues = [];
const logs = [];
const winEvents = new EventTarget();
const doc = Object.assign(new EventTarget(), {
  visibilityState: "visible",
  hidden: false,
  documentElement: { dataset: {}, style: { setProperty() {}, removeProperty() {} } },
});
Object.assign(globalThis, {
  window: globalThis,
  addEventListener: winEvents.addEventListener.bind(winEvents),
  removeEventListener: winEvents.removeEventListener.bind(winEvents),
  dispatchEvent: winEvents.dispatchEvent.bind(winEvents),
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  localStorage: new FakeStorage(),
  sessionStorage: new FakeStorage(),
  location: new URL("http://127.0.0.1:7422/"),
  document: doc,
  HTMLMediaElement: { HAVE_NOTHING: 0, HAVE_METADATA: 1, HAVE_CURRENT_DATA: 2, HAVE_FUTURE_DATA: 3, HAVE_ENOUGH_DATA: 4 },
  MediaError: { MEDIA_ERR_ABORTED: 1, MEDIA_ERR_NETWORK: 2, MEDIA_ERR_DECODE: 3, MEDIA_ERR_SRC_NOT_SUPPORTED: 4 },
  RekordMediaNative: {
    update: (json) => updates.push(JSON.parse(json)),
    stop: () => updates.push(null),
    log: (m) => logs.push(m),
    queue: (json) => queues.push(JSON.parse(json)),
    inFront: () => appInFront,
  },
});
Object.defineProperty(globalThis, "navigator", {
  value: { userAgent: "node-test", languages: ["it"], language: "it", onLine: true },
  configurable: true,
});
/** The hub answers /health (a network error then means a broken connection). */
let hubUp = true;
globalThis.fetch = async () => {
  if (!hubUp) throw new TypeError("Failed to fetch");
  return new Response(JSON.stringify({ service: "RE-KORD", version: "5.1.0" }), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
};

const TRACK_SEC = 40;
/** Paths whose `play()` is refused once (consumed) / never settles. */
const refuseOnce = new Set();
const stalled = new Set();
/** Paths whose load never gets an answer (dead link): no metadata, no data. */
const hung = new Set();

/** What a page frozen by Chromium gets only when it wakes up (null: not frozen). */
let frozen = null;
const wakePage = () => {
  const held = frozen ?? [];
  frozen = null;
  for (const deliver of held) deliver();
};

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
    this.networkState = 0;
    this.seeking = false;
    this.preload = "";
    this.crossOrigin = null;
    this.loop = false;
    this._src = null;
    this._volume = 1;
    this.playCalls = 0;
    this.loads = 0;
    this.pendingPlays = [];
  }
  /** Like browsers: pause() and load() reject a play() still pending. */
  abortPendingPlays() {
    const pending = this.pendingPlays;
    this.pendingPlays = [];
    for (const reject of pending) reject(new DOMException("interrupted", "AbortError"));
  }
  get volume() { return this._volume; }
  set volume(v) { this._volume = v; }
  get src() { return this._src ? new URL(this._src, location.href).href : ""; }
  set src(v) { this._src = v; }
  get currentSrc() { return this.src; }
  getAttribute(k) { return k === "src" ? this._src : null; }
  setAttribute(k, v) { if (k === "src") this._src = v; }
  removeAttribute(k) { if (k === "src") this._src = null; }
  fire(type) {
    if (frozen) frozen.push(() => this.dispatchEvent(new Event(type)));
    else this.dispatchEvent(new Event(type));
  }
  load() {
    this.loads += 1;
    this.abortPendingPlays();
    this.paused = true;
    this.ended = false;
    this.error = null;
    this.currentTime = 0;
    if (!this._src || [...hung].some((r) => this.path().includes(r))) {
      this.readyState = 0;
      this.duration = NaN;
      // The position went back to 0: browsers say so with a timeupdate.
      if (this._src) queueMicrotask(() => this.fire("timeupdate"));
      return;
    }
    this.readyState = 4;
    this.duration = this.path().includes("/live") ? Infinity : TRACK_SEC;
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
    const refused = [...refuseOnce].find((r) => p.includes(r));
    if (refused) {
      refuseOnce.delete(refused);
      return Promise.reject(new DOMException("not now", "NotAllowedError"));
    }
    if ([...stalled].some((r) => p.includes(r))) {
      this.paused = false;
      return new Promise((_, reject) => this.pendingPlays.push(reject));
    }
    const was = this.paused;
    this.paused = false;
    this.ended = false;
    if (frozen) {
      this.fire("play");
      return new Promise((resolve, reject) => {
        this.pendingPlays.push(reject);
        frozen.push(resolve);
      });
    }
    if (was) queueMicrotask(() => { this.fire("play"); this.fire("playing"); });
    return Promise.resolve();
  }
  pause() {
    this.abortPendingPlays();
    if (this.paused) return;
    this.paused = true;
    queueMicrotask(() => this.fire("pause"));
  }
}
globalThis.Audio = FakeAudio;
globalThis.HTMLAudioElement = FakeAudio;
globalThis.Image = class { decoding = ""; src = ""; };

mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: 1_000_000 });
Object.defineProperty(globalThis, "performance", { value: { now: () => Date.now() }, configurable: true });
const { player } = await import("./player.ts");

// ---- Helpers -----------------------------------------------------------------
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));
};
const tick = async (ms) => {
  for (let left = ms; left > 0; left -= 100) {
    mock.timers.tick(Math.min(100, left));
    await flush();
  }
};
const track = (n) => ({
  id: n,
  rel_path: `Artist/Album/${String(n).padStart(2, "0")} - Song ${n}.mp3`,
  title: `Song ${n}`,
  artist_name: "Artist",
  album_name: "Album",
  duration_ms: TRACK_SEC * 1000,
  track_number: n,
  album_id: 1,
  artist_id: 1,
});
const audible = () => FakeAudio.all.filter((a) => !a.paused);
const deckWith = (n) => {
  const decks = FakeAudio.all.filter((a) => a.path().includes(`Song ${n}.mp3`));
  return decks.find((a) => !a.paused) ?? decks.at(-1);
};
const advance = async (el, t) => {
  el.currentTime = t;
  el.fire("timeupdate");
  await flush();
};
const heartbeat = async () => {
  dispatchEvent(new CustomEvent("rekord:playback-watchdog", { detail: { stalledMs: 0 } }));
  await flush();
};
const lastUpdate = () => updates.filter(Boolean).at(-1);
const hide = (hidden) => {
  doc.visibilityState = hidden ? "hidden" : "visible";
  doc.hidden = hidden;
};

/** A fresh queue of four tracks, no crossfade, playing track 1, screen off. */
async function start({ crossfade = 0 } = {}) {
  refuseOnce.clear();
  stalled.clear();
  hung.clear();
  hubUp = true;
  hide(false);
  player.applyCrossfadeSec(crossfade);
  player.playSequence([1, 2, 3, 4].map(track), 0);
  await tick(200);
  const a = deckWith(1);
  assert.ok(a && !a.paused, "track 1 plays");
  hide(true);
  logs.length = 0;
  return a;
}

// ---- Tests -------------------------------------------------------------------
test("the shell hears 'wants to play' from the tap, before the first sound", async () => {
  hide(false);
  updates.length = 0;
  stalled.add("Song 7.mp3");
  player.playSequence([track(7), track(8)], 0);
  await tick(200);
  const u = lastUpdate();
  assert.equal(u.title, "Song 7");
  assert.equal(u.playing, false, "nothing sounds yet");
  assert.equal(u.wantsPlay, true, "but the player means to play");
  stalled.clear();
  player.clearQueue();
  await tick(200);
});

test("tracks advance across boundaries with the screen off, next deck warmed early", async () => {
  const a = await start();
  // The next track is opened 20 s before the end, not at the boundary.
  await advance(a, TRACK_SEC - 21);
  assert.equal(deckWith(2), undefined, "not yet");
  await advance(a, TRACK_SEC - 19);
  const b = deckWith(2);
  assert.ok(b && b.paused && b.readyState === 4, "track 2 buffered on the other deck");
  const loads = b.loads;
  a.currentTime = TRACK_SEC;
  a.ended = true;
  a.paused = true;
  a.fire("pause");
  a.fire("ended");
  await tick(200);
  assert.equal(player.current?.title, "Song 2");
  assert.deepEqual(audible(), [b]);
  assert.equal(b.loads, loads, "no second request at the boundary");
  assert.equal(lastUpdate().playing, true);
  assert.equal(lastUpdate().wantsPlay, true);
});

test("a stream that stops progressing is reconnected at its position", async () => {
  const a = await start();
  await advance(a, 15);
  const loads = a.loads;
  // Wi-Fi dozed: the element keeps 'playing' but time no longer moves.
  a.fire("waiting");
  await tick(5000);
  await heartbeat();
  assert.equal(a.loads, loads, "not yet: a short wait is normal buffering");
  await tick(8000);
  await heartbeat();
  await tick(300);
  assert.ok(a.loads > loads, "reloaded");
  assert.equal(player.current?.title, "Song 1", "same track, not skipped");
  assert.equal(a.currentTime, 15, "at the position where it stopped");
  assert.ok(!a.paused, "and playing");
  assert.ok(logs.some((m) => /no progress for \d+s, reconnecting at 15s/.test(m)), logs.join("\n"));
});

test("a play() refused in the background at a track change is retried", async () => {
  const a = await start();
  refuseOnce.add("Song 2.mp3");
  await advance(a, TRACK_SEC - 10);
  a.currentTime = TRACK_SEC;
  a.ended = true;
  a.paused = true;
  a.fire("ended");
  await tick(200);
  assert.equal(player.current?.title, "Song 2");
  assert.equal(player.playing, false);
  assert.equal(lastUpdate().wantsPlay, true, "still means to play: the shell keeps it awake");
  await tick(3500);
  await heartbeat();
  await tick(200);
  assert.equal(player.playing, true, `playing after the retry\n${logs.join("\n")}`);
  assert.ok(!deckWith(2).paused);
  assert.ok(logs.some((m) => m.includes("refused in the background")), logs.join("\n"));
});

test("a network error with the hub reachable reconnects instead of skipping", async () => {
  const a = await start();
  await advance(a, 22);
  const loads = a.loads;
  a.error = { code: 2 };
  a.fire("error");
  await tick(500);
  assert.equal(player.current?.title, "Song 1", "not skipped");
  assert.ok(!a.paused && a.loads > loads, `reloaded and playing\n${logs.join("\n")}`);
  assert.equal(a.currentTime, 22);
  assert.ok(logs.some((m) => m.includes("network error at 22s, hub reachable")), logs.join("\n"));
});

test("an `ended` that never reached the player still advances", async () => {
  const a = await start();
  await advance(a, TRACK_SEC - 1);
  a.currentTime = TRACK_SEC;
  a.ended = true;
  a.paused = true; // …and no event at all.
  await tick(10_000);
  await heartbeat();
  await tick(200);
  assert.equal(player.current?.title, "Song 2");
  assert.equal(player.playing, true);
});

test("a pause the player did not ask for is reported as external, a user pause as user", async () => {
  const a = await start();
  // Chromium on an audio focus loss: the element pauses by itself.
  a.pause();
  await tick(1200);
  assert.equal(lastUpdate().playing, false);
  assert.equal(lastUpdate().pauseReason, "external");
  assert.equal(lastUpdate().wantsPlay, false, "the shell decides whether to resume");
  // The pause is not a stall: the watch leaves it alone.
  await tick(6000);
  await heartbeat();
  assert.ok(a.paused, "no automatic play() from the page");
  // Resumed (by the shell's play command), then paused by the user.
  dispatchEvent(new CustomEvent("rekord:media-action", { detail: { action: "play" } }));
  await tick(1200);
  assert.equal(lastUpdate().playing, true);
  assert.equal(lastUpdate().pauseReason, "");
  player.pause();
  await tick(1200);
  assert.equal(lastUpdate().pauseReason, "user");
});

test("pause from the car while already interrupted becomes a user pause", async () => {
  const a = await start();
  a.pause();
  await tick(1200);
  assert.equal(lastUpdate().pauseReason, "external");
  dispatchEvent(new CustomEvent("rekord:media-action", { detail: { action: "pause" } }));
  await tick(1200);
  assert.equal(lastUpdate().pauseReason, "user");
});

test("a network change reconnects a stalled stream at once", async () => {
  const a = await start();
  await advance(a, 30);
  const loads = a.loads;
  await tick(3000);
  dispatchEvent(new CustomEvent("rekord:network", { detail: { available: true, transport: "cellular" } }));
  await tick(300);
  assert.ok(a.loads > loads, "reloaded on the new network");
  assert.equal(a.currentTime, 30);
  assert.ok(!a.paused);
});

test("a crossfade completes on media events alone (timers frozen with the screen off)", async () => {
  const a = await start({ crossfade: 3 });
  await advance(a, TRACK_SEC - 2.8);
  const b = deckWith(2);
  assert.ok(b && !b.paused, "the incoming deck started");
  // No timer runs: only the outgoing deck's own events arrive.
  await advance(a, TRACK_SEC - 1);
  a.currentTime = TRACK_SEC;
  a.ended = true;
  a.paused = true;
  a.fire("pause");
  a.fire("ended");
  await flush();
  assert.equal(player.current?.title, "Song 2");
  assert.deepEqual(audible(), [b]);
  assert.equal(player.playing, true);
  player.applyCrossfadeSec(0);
});

test("a second reconnect during a dead link keeps the position (not back to 0)", async () => {
  const a = await start();
  await advance(a, 15);
  hung.add("Song 1.mp3");
  stalled.add("Song 1.mp3");
  await tick(13_000);
  await heartbeat();
  await tick(20_000);
  for (let i = 0; i < 4; i++) {
    await heartbeat();
    await tick(10_000);
  }
  const reconnects = logs.filter((m) => m.includes("reconnecting at"));
  assert.ok(reconnects.length >= 2, logs.join("\n"));
  for (const m of reconnects) assert.match(m, /reconnecting at 15s/);
  assert.equal(player.currentTime, 15, "the timeline keeps the position meanwhile");
  // The link comes back: the next reconnect resumes at 15 s.
  hung.clear();
  stalled.clear();
  await tick(30_000);
  await heartbeat();
  await tick(500);
  assert.equal(a.currentTime, 15);
  assert.ok(!a.paused);
});

test("hub gone: waits with the intent to play, no reload storm, resumes where it was", async () => {
  const a = await start();
  await advance(a, 22);
  const loads = a.loads;
  hubUp = false;
  a.error = { code: 2 };
  a.fire("error");
  await tick(500);
  assert.equal(player.waitingForHub, true);
  assert.equal(player.playing, false);
  assert.equal(lastUpdate().wantsPlay, true, "the shell keeps the service up for the return");
  for (let i = 0; i < 6; i++) {
    await tick(10_000);
    await heartbeat();
  }
  assert.equal(a.loads, loads, "the watch leaves an outage to the session");
  hubUp = true;
  player.resumeAfterOutage();
  await tick(500);
  assert.equal(player.playing, true);
  assert.equal(a.currentTime, 22);
});

test("a reconnect that fails because the hub is gone keeps the intent to play", async () => {
  const a = await start();
  await advance(a, 15);
  hung.add("Song 1.mp3");
  stalled.add("Song 1.mp3");
  await tick(13_000);
  await heartbeat();
  assert.ok(logs.some((m) => m.includes("reconnecting at 15s")), logs.join("\n"));
  // The reconnect's request is refused: the element reports an error.
  hubUp = false;
  a.error = { code: 4 };
  a.fire("error");
  await tick(500);
  assert.equal(player.waitingForHub, true);
  assert.equal(lastUpdate().wantsPlay, true);
  hung.clear();
  stalled.clear();
  hubUp = true;
  player.resumeAfterOutage();
  await tick(500);
  assert.equal(player.playing, true, "playing again, not left paused");
  assert.equal(a.currentTime, 15);
});

test("'format not supported' with the hub reachable still falls back to the transcoder", async () => {
  const a = await start();
  await advance(a, 5);
  a.error = { code: 4 };
  a.fire("error");
  await tick(500);
  const playing = audible();
  assert.equal(playing.length, 1);
  assert.match(playing[0].path(), /transcode/);
  assert.equal(playing[0].currentTime, 5, "from where it was, not from the top");
  assert.equal(player.current?.title, "Song 1");
});

test("while the shell reports another app's audio, the watch does not fight for it", async () => {
  const a = await start();
  refuseOnce.add("Song 2.mp3");
  await advance(a, TRACK_SEC - 10);
  a.currentTime = TRACK_SEC;
  a.ended = true;
  a.paused = true;
  a.fire("ended");
  await tick(200);
  assert.equal(player.playing, false, "refused: waiting to retry");
  const plays = deckWith(2).playCalls;
  for (let i = 0; i < 3; i++) {
    dispatchEvent(new CustomEvent("rekord:playback-watchdog", { detail: { stalledMs: 0, otherAudio: true } }));
    await tick(10_000);
  }
  assert.equal(deckWith(2).playCalls, plays, "no play() while the other audio lasts");
  await heartbeat();
  await tick(3500);
  await heartbeat();
  await tick(200);
  assert.equal(player.playing, true, "retried once it is over");
});

test("pause while waiting for the hub: the shell is told, no idle watch timer", async () => {
  const a = await start();
  await advance(a, 12);
  hubUp = false;
  a.error = { code: 2 };
  a.fire("error");
  await tick(500);
  assert.equal(player.waitingForHub, true);
  assert.equal(lastUpdate().wantsPlay, true);
  await player.toggle();
  await tick(200);
  assert.equal(lastUpdate().wantsPlay, false, "a pause during the outage reaches the shell");
  await player.toggle();
  await tick(200);
  assert.equal(lastUpdate().wantsPlay, true, "and so does play");
  hubUp = true;
  player.resumeAfterOutage();
  await tick(500);
  assert.equal(player.playing, true);
});

/** A load held by `hung` gets its answer now (metadata and data arrive). */
const answer = async (el) => {
  el.readyState = 4;
  el.duration = TRACK_SEC;
  el.fire("loadedmetadata");
  el.fire("durationchange");
  el.fire("canplay");
  await flush();
};

/** Track 1 stalls at 15 s and the watch starts a reconnect that is still loading. */
async function reconnectInFlight() {
  const a = await start();
  await advance(a, 15);
  hung.add("Song 1.mp3");
  const loads = a.loads;
  await tick(13_000);
  await heartbeat();
  assert.ok(a.loads > loads, "a reconnect is loading");
  assert.ok(a.paused, "silent while it loads");
  return a;
}

test("pause (player button) during a reconnect wins: no play() once it has loaded", async () => {
  const a = await reconnectInFlight();
  const plays = a.playCalls;
  await player.toggle();
  await flush();
  assert.equal(player.playing, false);
  assert.equal(a.playCalls, plays, "the button did not start the reloading element");
  hung.clear();
  await answer(a);
  await tick(9_000);
  assert.ok(a.paused, "still paused after the reload finished");
  assert.equal(a.playCalls, plays);
  assert.equal(player.playing, false);
  await tick(500);
  assert.equal(lastUpdate().wantsPlay, false, "the shell lets go");
  assert.equal(lastUpdate().pauseReason, "user");
  for (let i = 0; i < 4; i++) {
    await heartbeat();
    await tick(10_000);
  }
  assert.ok(a.paused, "the watch does not restart it either");
});

test("pause from the car during a reconnect wins", async () => {
  const a = await reconnectInFlight();
  const plays = a.playCalls;
  dispatchEvent(new CustomEvent("rekord:media-action", { detail: { action: "pause" } }));
  await flush();
  hung.clear();
  await answer(a);
  await tick(9_000);
  assert.ok(a.paused);
  assert.equal(a.playCalls, plays);
  assert.equal(player.playing, false);
});

test("pause while a skipped-to track is loading: it loads paused", async () => {
  await start();
  hung.add("Song 2.mp3");
  void player.next();
  await flush();
  const b = deckWith(2);
  assert.ok(b && b.paused, "track 2 is loading");
  player.pause();
  await flush();
  hung.clear();
  await answer(b);
  await tick(9_000);
  assert.equal(player.current?.title, "Song 2");
  assert.deepEqual(audible(), [], "nothing plays");
  assert.equal(player.playing, false);
  // Play again works as usual.
  await player.toggle();
  await flush();
  assert.deepEqual(audible(), [b]);
  assert.equal(player.playing, true);
});

test("a play() retry pending in the background is dropped by a pause", async () => {
  const a = await start();
  refuseOnce.add("Song 2.mp3");
  await advance(a, TRACK_SEC - 10);
  a.currentTime = TRACK_SEC;
  a.ended = true;
  a.paused = true;
  a.fire("ended");
  await tick(200);
  assert.equal(lastUpdate().wantsPlay, true, "retry pending");
  const b = deckWith(2);
  const plays = b.playCalls;
  dispatchEvent(new CustomEvent("rekord:media-action", { detail: { action: "pause" } }));
  await flush();
  for (let i = 0; i < 4; i++) {
    await heartbeat();
    await tick(5_000);
  }
  assert.equal(b.playCalls, plays, "no retry after the pause");
  assert.equal(player.playing, false);
  assert.equal(lastUpdate().wantsPlay, false);
});

// ---- Play as a command: a car sends it twice, a woken page gets it in bursts ----
const command = (action, value) =>
  dispatchEvent(new CustomEvent("rekord:media-action", { detail: { action, value } }));

test("a play sent twice in a row starts the track, it does not pause it again", async () => {
  const a = await start();
  player.pause();
  await tick(1200);
  assert.ok(a.paused);
  // Same task burst: the element's own `play` event has not arrived yet.
  command("play");
  command("play");
  await tick(1200);
  assert.ok(!a.paused, "still playing after the burst");
  assert.equal(player.playing, true);
  command("play");
  await tick(1200);
  assert.ok(!a.paused, "a late one changes nothing");
});

test("every play from the car is answered, also when nothing changes", async () => {
  // Silence means a frozen page: the shell would play by itself and pause this one.
  const a = await start();
  await advance(a, 22);
  hubUp = false;
  a.error = { code: 2 };
  a.fire("error");
  await tick(400);
  assert.equal(player.waitingForHub, true);
  let sent = updates.length;
  command("play");
  await tick(400);
  assert.ok(updates.length > sent, "waiting for the hub already");
  assert.equal(lastUpdate().wantsPlay, true);

  hubUp = true;
  await start();
  hung.add("Song 2.mp3");
  void player.next();
  await tick(400);
  sent = updates.length;
  command("play");
  await tick(400);
  assert.ok(updates.length > sent, "a track is loading slowly already");
  assert.equal(lastUpdate().wantsPlay, true);

  hung.clear();
});

test("a page kept awake by the shell knows when it is really looked at", async () => {
  const { onPageInView } = await import("./nativeMedia.ts");
  const seen = [];
  const off = onPageInView((v) => seen.push(v));
  try {
    hide(true);
    doc.dispatchEvent(new Event("visibilitychange"));
    appInFront = false;
    hide(false);
    doc.dispatchEvent(new Event("visibilitychange"));
    assert.deepEqual(seen, [false, false], "visible for Chromium, nobody is looking");
    appInFront = true;
    dispatchEvent(new Event("rekord:in-front"));
    assert.deepEqual(seen, [false, false, true]);
  } finally {
    off();
    appInFront = true;
  }
  dispatchEvent(new Event("rekord:in-front"));
  assert.equal(seen.length, 3);
});

test("a play sent twice while the hub is away keeps meaning 'play'", async () => {
  const a = await start();
  await advance(a, 22);
  hubUp = false;
  a.error = { code: 2 };
  a.fire("error");
  await tick(400);
  assert.equal(player.waitingForHub, true);
  command("pause");
  await tick(200);
  assert.equal(lastUpdate().wantsPlay, false);
  let asked = 0;
  player.setOutageListener((playAsked) => { if (playAsked) asked += 1; });
  command("play");
  command("play");
  await tick(200);
  assert.equal(lastUpdate().wantsPlay, true, "the second play did not cancel the first");
  assert.ok(asked >= 1, "and the hub is looked for at once, not at the next backoff");
  hubUp = true;
  assert.equal(player.resumeAfterOutage(), true);
  await tick(400);
  assert.equal(player.playing, true, "plays when the hub answers");
  player.setOutageListener(null);
});

test("a play from the car refused in the background is retried", async () => {
  const a = await start();
  player.pause();
  await tick(1200);
  refuseOnce.add("Song 1.mp3");
  command("play");
  await tick(300);
  assert.equal(lastUpdate().wantsPlay, true, "the shell keeps the phone awake for the retry");
  for (let i = 0; i < 4 && a.paused; i++) {
    await heartbeat();
    await tick(5_000);
  }
  assert.ok(!a.paused, "played on a later attempt");
  assert.equal(player.playing, true);
});

test("a page kept awake for the car behaves as in the background", async () => {
  const a = await start();
  player.pause();
  await tick(1200);
  // The shell tells a frozen page that it is visible, with the phone in a pocket.
  hide(false);
  appInFront = false;
  try {
    refuseOnce.add("Song 1.mp3");
    command("play");
    await tick(300);
    assert.equal(lastUpdate().wantsPlay, true, "nobody is there to read an error: it is retried");
    for (let i = 0; i < 4 && a.paused; i++) {
      await heartbeat();
      await tick(5_000);
    }
    assert.ok(!a.paused, "played on a later attempt");
    command("seekto", 21);
    assert.equal(a.currentTime, 21, "without waiting for a frame that is never drawn");
  } finally {
    appInFront = true;
  }
});

// ---- The Android shell plays while the page is gone (RekordStandby.kt) ----
const standby = (detail) => dispatchEvent(new CustomEvent("rekord:standby", { detail }));

test("the shell is left the queue, with addresses it can stream by itself", async () => {
  await start();
  await tick(600);
  const q = queues.at(-1);
  assert.equal(q.index, 0);
  assert.deepEqual(q.tracks.map((x) => x.title), ["Song 1", "Song 2", "Song 3", "Song 4"]);
  assert.match(q.tracks[1].url, /^http:\/\/127\.0\.0\.1:7422\/media\/Artist\/Album\/02%20-%20Song%202\.mp3/);
  assert.equal(q.tracks[1].durationMs, TRACK_SEC * 1000);
  const sent = queues.length;
  await player.next();
  await tick(600);
  assert.equal(queues.at(-1).tracks[queues.at(-1).index].title, "Song 2", "follows the current track");
  assert.equal(queues.length, sent + 1, "once per change");
  await tick(5000);
  assert.equal(queues.length, sent + 1, "not while it just plays");
});

test("a very long queue leaves only what a long drive needs", async () => {
  await start();
  player.playSequence(Array.from({ length: 2000 }, (_, i) => track(i + 1)), 1000);
  await tick(600);
  const q = queues.at(-1);
  assert.ok(q.tracks.length <= 160, `${q.tracks.length} tracks`);
  assert.equal(q.tracks[q.index].title, "Song 1001");
  assert.equal(q.repeat, "off", "a slice of the queue must not start over");
});

test("the page goes on from where the shell got to", async () => {
  const a = await start();
  player.pause();
  await tick(1200);
  standby({ path: track(3).rel_path, time: 42, playing: true, played: [] });
  await tick(1200);
  assert.equal(player.current?.title, "Song 3");
  assert.equal(player.playing, true);
  const c = deckWith(3);
  assert.ok(!c.paused && a.paused);
  assert.equal(c.currentTime, 42);
  assert.equal(queues.at(-1).tracks[queues.at(-1).index].title, "Song 3", "and the shell has the new place");
});

test("a pause right after a play is not lost", async () => {
  const a = await start();
  player.pause();
  await tick(1200);
  // Same burst: the element's own `play` event has not arrived yet.
  command("play");
  command("pause");
  await tick(1200);
  assert.ok(a.paused, "silent");
  assert.equal(player.playing, false);
  assert.equal(updates.at(-1).wantsPlay, false);
  assert.equal(updates.at(-1).pauseReason, "user", "the shell must not resume it");
});

for (const first of ["what it had missed", "the shell's word"]) {
  test(`a frozen page wakes up after the shell played, ${first} first: one music, where the shell got to`, async () => {
    const a = await start();
    player.pause();
    await tick(1200);
    frozen = [];
    command("play");
    await tick(5000);
    assert.equal(player.playing, false, "no sign of life");
    // The shell plays by itself and takes its play back.
    command("pause");
    await tick(30_000);
    if (first === "what it had missed") {
      wakePage();
      await tick(300);
      assert.deepEqual(audible(), [], "the old play does not start");
    }
    standby({ path: track(3).rel_path, time: 42, playing: true, played: [track(2).rel_path] });
    wakePage();
    await tick(1200);
    assert.equal(player.current?.title, "Song 3");
    assert.equal(player.playing, true);
    assert.deepEqual(audible(), [deckWith(3)]);
    assert.equal(deckWith(3).currentTime, 42);
  });
}

test("paused in the car, opened at home: right track and second, no sound", async () => {
  await start();
  player.pause();
  await tick(1200);
  standby({ path: track(2).rel_path, time: 30, playing: false, played: [track(1).rel_path] });
  await tick(1200);
  assert.equal(player.current?.title, "Song 2");
  assert.equal(player.playing, false);
  assert.deepEqual(audible(), []);
  assert.equal(Math.round(player.currentTime), 30);
});

test("news from another queue, or with music on already, change nothing", async () => {
  const a = await start();
  standby({ path: track(3).rel_path, time: 42, playing: true });
  await tick(600);
  assert.equal(player.current?.title, "Song 1", "the user pressed play first");
  assert.ok(!a.paused);
  player.pause();
  await tick(1200);
  standby({ path: "Someone/Else/01 - Not here.mp3", time: 10, playing: true });
  await tick(600);
  assert.equal(player.current?.title, "Song 1");
  assert.equal(player.playing, false);
});

test("removing the only track while it plays ends it for the phone too", async () => {
  await start();
  player.playSequence([track(1)], 0);
  await tick(1200);
  assert.equal(lastUpdate().playing, true);
  updates.length = 0;
  player.removeFromQueue(0);
  await tick(1200);
  assert.equal(player.playing, false);
  assert.equal(updates.at(-1), null, "the shell drops the notification, the locks and the kept queue");
});

// ---- Live streams --------------------------------------------------------------
const radio = {
  id: -7,
  rel_path: "ext:pod/3/live",
  title: "Radio",
  artist_name: "Station",
  album_name: "",
  duration_ms: 0,
  track_number: null,
  album_id: null,
  artist_id: null,
  external: { kind: "live", sourceId: 3, key: "live", sourceName: "Station", art: false },
};
const liveDeck = () => FakeAudio.all.filter((a) => a.path().includes("/podcasts/play/3/live")).at(-1);
/** The hub closed the stream without an error: the browser says `ended`. */
const streamEnds = async (el) => {
  el.ended = true;
  el.paused = true;
  el.fire("pause");
  el.fire("ended");
  await flush();
};
/** Song 1, then a live station started now, then Song 2. */
async function startRadio() {
  await start();
  player.playSequence([track(1), radio, track(2)], 1);
  await tick(200);
  const el = liveDeck();
  assert.ok(el && !el.paused, "the radio plays");
  await advance(el, 300);
  return el;
}

test("a live stream closed by the station or the hub is connected again, not skipped", async () => {
  const el = await startRadio();
  const loads = el.loads;
  await streamEnds(el);
  await tick(300);
  assert.equal(player.current?.title, "Radio");
  assert.equal(player.playing, true);
  assert.deepEqual(audible(), [el]);
  assert.equal(el.loads, loads + 1, "one new connection");

  // Hours later, again: every long stretch starts from scratch.
  for (let i = 0; i < 5; i++) {
    await advance(el, 100);
    await tick(70_000);
    await streamEnds(el);
    await tick(300);
    assert.equal(player.current?.title, "Radio");
    assert.deepEqual(audible(), [el]);
  }
});

test("a live stream closed under repeat-one is connected again too", async () => {
  player.repeat = "one";
  const el = await startRadio();
  assert.equal(el.loop, false);
  player.cycleRepeat();
  player.cycleRepeat();
  player.cycleRepeat();
  assert.equal(player.repeat, "one");
  assert.equal(el.loop, false, "a stream has no start to loop back to");
  await streamEnds(el);
  await tick(300);
  assert.equal(player.current?.title, "Radio");
  assert.deepEqual(audible(), [el]);
  player.repeat = "off";
});

test("a station off for a few seconds is waited for; one that stays off gives way to the queue", async () => {
  const el = await startRadio();
  const { load, play } = el;
  el.play = function () {
    return this.error
      ? Promise.reject(new DOMException("no source", "NotSupportedError"))
      : play.call(this);
  };
  let down = true;
  let refused = 0;
  el.load = function () {
    load.call(this);
    if (!down || !this.path().includes("/live")) return;
    refused += 1;
    this.readyState = 0;
    queueMicrotask(() => {
      this.error = { code: 4 };
      this.fire("error");
    });
  };
  await streamEnds(el);
  await tick(500);
  assert.equal(player.current?.title, "Radio");
  assert.equal(player.playing, true, "it means to play while it waits");
  assert.equal(refused, 1);
  down = false;
  await tick(3000);
  assert.deepEqual(audible(), [el], "back with the station");

  // On air for a while (the stall watch wants to see it move).
  for (let t = 5; t <= 70; t += 5) {
    await tick(5000);
    await advance(el, t);
  }
  down = true;
  refused = 0;
  await streamEnds(el);
  await tick(20_000);
  assert.equal(refused, 3, "a few attempts, no storm");
  assert.equal(player.current?.title, "Song 2");
  assert.equal(player.playing, true);
  delete el.load;
  delete el.play;
});

test("pause while a live stream is about to be connected again wins", async () => {
  const el = await startRadio();
  await streamEnds(el);
  await tick(300);
  await streamEnds(el);
  // The second attempt waits a moment: paused in it.
  player.pause();
  await tick(20_000);
  assert.equal(player.current?.title, "Radio");
  assert.equal(player.playing, false);
  assert.deepEqual(audible(), []);
  await player.play();
  await tick(300);
  assert.deepEqual(audible(), [el]);
});

test("play after a longer pause of a live stream goes back to the live edge", async () => {
  const el = await startRadio();
  const loads = el.loads;
  player.pause();
  await tick(2000);
  await player.toggle();
  await tick(300);
  assert.equal(el.loads, loads, "a short pause keeps the connection");
  assert.deepEqual(audible(), [el]);

  player.pause();
  await tick(60_000);
  await player.toggle();
  await tick(300);
  assert.equal(el.loads, loads + 1);
  assert.equal(player.current?.title, "Radio");
  assert.equal(player.playing, true);
  assert.deepEqual(audible(), [el]);
});

test("casting: a live stream the receiver reports finished is sent again, a few times", async () => {
  await startRadio();
  const sent = [];
  player.setRemoteOutput({
    loadTrack: (t) => sent.push(t.title),
    play() {},
    pause() {},
    seek() {},
  });
  assert.deepEqual(sent, ["Radio"]);
  for (let i = 0; i < 3; i++) {
    player.notifyRemoteEnded();
    await flush();
  }
  assert.deepEqual(sent, ["Radio", "Radio", "Radio", "Radio"]);
  player.notifyRemoteEnded();
  await flush();
  assert.equal(sent.at(-1), "Song 2");
  assert.deepEqual(audible(), [], "nothing sounds on this device");
  player.setRemoteOutput(null);
  await tick(300);
  player.pause();
  await tick(300);
});

// ---- Clear and its Undo --------------------------------------------------------
/** The stall check's timer (see syncNativeIntent). */
const watching = () => player.watchTimer !== 0;

test("a cleared queue ends it for the phone, Undo gives everything back", async () => {
  const a = await start();
  await advance(a, 12);
  await tick(600);
  updates.length = 0;
  queues.length = 0;
  const cleared = player.clearQueue();
  await tick(600);
  assert.equal(updates.at(-1), null, "the shell drops the notification and the kept queue");
  assert.deepEqual(audible(), []);
  assert.equal(watching(), false, "no stall check left running for an empty queue");

  assert.equal(player.restoreQueue(cleared), true);
  await tick(600);
  const u = lastUpdate();
  assert.equal(u.title, "Song 1");
  assert.equal(u.playing, true);
  assert.equal(u.positionMs, 12_000);
  assert.equal(queues.length, 1, "the queue for the standby player goes again");
  assert.deepEqual(queues[0].tracks.map((x) => x.title), ["Song 1", "Song 2", "Song 3", "Song 4"]);
  assert.equal(queues[0].index, 0);
});

test("cleared during a crossfade: Undo goes back to the outgoing track, which fades again", async () => {
  const a = await start({ crossfade: 3 });
  await advance(a, TRACK_SEC - 2.8);
  assert.equal(audible().length, 2, "fading");
  const cleared = player.clearQueue();
  await tick(1000);
  assert.deepEqual(audible(), []);
  player.restoreQueue(cleared);
  await tick(200);
  assert.equal(player.current?.title, "Song 1");
  assert.equal(audible().length, 1);
  const back = deckWith(1);
  assert.equal(back.currentTime, TRACK_SEC - 2.8);
  await advance(back, TRACK_SEC - 2.6);
  assert.ok(!deckWith(2).paused, "the next one comes in");
  await tick(3500);
  assert.equal(player.current?.title, "Song 2");
  assert.deepEqual(audible(), [deckWith(2)]);
  player.applyCrossfadeSec(0);
});

test("Undo while the hub is away: it waits, then plays from the same second", async () => {
  const a = await start();
  await advance(a, 15);
  const cleared = player.clearQueue();
  await tick(600);
  hubUp = false;
  hung.add("Song 1.mp3");
  player.restoreQueue(cleared);
  await flush();
  const loading = FakeAudio.all.filter((d) => d.path().includes("Song 1.mp3") && d.readyState === 0).at(-1);
  loading.error = { code: 4 };
  loading.fire("error");
  await tick(500);
  assert.equal(player.waitingForHub, true);
  assert.equal(player.currentTime, 15, "the timeline keeps the place");
  hubUp = true;
  hung.clear();
  player.resumeAfterOutage();
  await tick(500);
  assert.equal(player.playing, true);
  assert.equal(deckWith(1).currentTime, 15);
  // The place is used once: the same track tapped again starts from the top.
  player.playQueueIndex(0);
  await tick(500);
  assert.equal(deckWith(1).currentTime, 0);
});

test("Undo on a very slow link still lands on the same second", async () => {
  const a = await start();
  await advance(a, 15);
  const cleared = player.clearQueue();
  await tick(600);
  hung.add("Song 1.mp3");
  player.restoreQueue(cleared);
  // No answer in 8 s: the active deck is tried directly.
  await tick(9000);
  assert.equal(player.currentTime, 15);
  hung.clear();
  const late = deckWith(1);
  late.load();
  await tick(500);
  assert.equal(late.currentTime, 15);
});

test("cleared while waiting for the hub: nothing is left waiting", async () => {
  const a = await start();
  await advance(a, 22);
  hubUp = false;
  a.error = { code: 2 };
  a.fire("error");
  await tick(500);
  assert.equal(player.waitingForHub, true);
  const cleared = player.clearQueue();
  assert.equal(player.waitingForHub, false);
  hubUp = true;
  player.restoreQueue(cleared);
  await tick(500);
  assert.equal(player.playing, true, "it meant to play");
  assert.equal(deckWith(1).currentTime, 22);
});

test("cleared while casting: the receiver stops, Undo loads it there again", async () => {
  const a = await start();
  await advance(a, 5);
  const calls = [];
  player.setRemoteOutput({
    loadTrack: (tr, at, autoplay) => calls.push([tr.title, at, autoplay]),
    play: () => calls.push("play"),
    pause: () => calls.push("pause"),
    seek: (at) => calls.push(["seek", at]),
  });
  player.reportRemoteState({ playing: true, currentTime: 18, duration: TRACK_SEC });
  calls.length = 0;
  const cleared = player.clearQueue();
  await tick(600);
  assert.deepEqual(calls, ["pause"]);
  player.restoreQueue(cleared);
  await tick(600);
  assert.deepEqual(calls, ["pause", ["Song 1", 18, true]]);
  assert.equal(player.currentTime, 18);
  assert.equal(player.playing, true);
  assert.deepEqual(audible(), [], "not on this device");
  player.reportRemoteState({ playing: false, currentTime: 18 });
  player.setRemoteOutput(null);
  await tick(200);
});
