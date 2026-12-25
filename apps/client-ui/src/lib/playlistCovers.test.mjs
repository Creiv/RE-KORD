/**
 * Playlist thumbnails, on the real session and API client (fake hub):
 * - a hub that sends `cover` with the list is not asked for a single playlist,
 *   and the thumbnail follows the edits made here;
 * - an older hub is asked once per playlist, failures apart, and only about the
 *   rows on screen.
 */
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks, stripTypeScriptTypes } from "node:module";
import { afterEach, beforeEach, test } from "node:test";
import { fileURLToPath } from "node:url";
import { compileModule } from "svelte/compiler";

// ---- Loading the runes modules outside Vite (as in playerPositionSync.test.mjs) --
const UI = new URL("../../../../packages/ui/src/lib/", import.meta.url);
registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "@rekord/ui") return next(new URL("backStack.ts", UI).href, context);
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
  key(i) { return [...this.#m.keys()][i] ?? null; }
  get length() { return this.#m.size; }
}
class FakeAudio extends EventTarget {
  paused = true;
  getAttribute() { return null; }
  removeAttribute() {}
  load() {}
  pause() {}
}
Object.assign(globalThis, {
  window: globalThis,
  addEventListener() {},
  removeEventListener() {},
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  localStorage: new FakeStorage(),
  sessionStorage: new FakeStorage(),
  location: new URL("http://127.0.0.1:7422/"),
  document: Object.assign(new EventTarget(), {
    visibilityState: "visible",
    hidden: false,
    documentElement: { dataset: {}, style: { setProperty() {}, removeProperty() {} } },
    querySelector: () => null,
  }),
  Audio: FakeAudio,
  HTMLAudioElement: FakeAudio,
});
Object.defineProperty(globalThis, "navigator", {
  value: { userAgent: "node-test", languages: ["it"], language: "it", onLine: true },
  configurable: true,
});

// ---- A small hub ---------------------------------------------------------------
const track = (id, version) => ({
  id,
  rel_path: `A/B${id}/01.mp3`,
  title: `Song ${id}`,
  album_id: id * 10,
  has_cover: version != null,
  cover_version: version ?? null,
});
const red = track(1, "v-red");
const blue = track(2, "v-blue");
const bare = track(3);
/** Tracks per playlist; a function answers in its place (failures). */
let stored = {};
let asked = [];
globalThis.fetch = async (url, init) => {
  const path = new URL(url, location.href).pathname;
  const id = path.match(/\/playlists\/([^/]+)$/)?.[1];
  if (id) asked.push(id);
  if (typeof stored[id] === "function") return stored[id]();
  const data = id ? { id, name: id, tracks: stored[id] ?? [] } : {};
  return new Response(JSON.stringify({ ok: true, data }), {
    headers: { "content-type": "application/json" },
  });
};

const { session } = await import("./session.svelte.ts");
const { toasts } = await import("./toasts.svelte.ts");
const { FirstTrackLookUp, playlistCoverUrl } = await import("./playlistCovers.ts");

const listed = (id, count, cover) => ({ id, name: id, created_at: "", track_count: count, ...cover });
/** `10 v-red`: album and version in the thumbnail's address. */
const cover = (id) => {
  const src = playlistCoverUrl(session.playlists.find((p) => p.id === id), 128);
  if (!src) return src;
  const u = new URL(src, location.href);
  return `${u.pathname.match(/\/covers\/album\/(\d+)$/)[1]} ${u.searchParams.get("v")}`;
};
let found = 0;
const covers = new FirstTrackLookUp(() => (found += 1));
/** The rows of `lists` come on screen; done once the hub has answered. */
const lookUp = async (lists) => {
  for (const pl of lists) covers.want(pl);
  for (let i = 0; i < 40; i++) await new Promise((r) => setImmediate(r));
};

beforeEach(() => {
  stored = {};
  asked = [];
  found = 0;
});
// Their countdowns would keep the run waiting.
afterEach(() => toasts.clear());

test("covers sent with the list: shown as they are, no playlist downloaded", async () => {
  session.playlists = [
    listed("a", 2, { cover: { album_id: 10, cover_version: "v-red" } }),
    listed("b", 2, { cover: null }),
  ];
  await lookUp(session.playlists);
  assert.deepEqual(asked, []);
  assert.equal(cover("a"), "10 v-red");
  assert.equal(cover("b"), null);
});

test("the thumbnail follows what is changed here", async () => {
  session.playlists = [
    listed("a", 3, { cover: { album_id: 10, cover_version: "v-red" } }),
    listed("new", 0, { cover: null }),
  ];
  stored = { a: [red, blue, bare] };
  await session.openPlaylist("a");

  await session.movePlaylistTrack("a", 1, 0);
  assert.equal(cover("a"), "20 v-blue");
  await session.removeFromPlaylist("a", 2);
  assert.equal(cover("a"), "10 v-red");

  // A new cover for that album.
  const change = (album) => session.applyLibraryChange({ albums: [album] }, { broadcast: false });
  change({ id: 10, has_cover: true, cover_version: "v-red-2" });
  assert.equal(cover("a"), "10 v-red-2");
  change({ id: 10, has_cover: false });
  assert.equal(cover("a"), null);

  // The first track of an empty playlist.
  session.catalogTracks = [red, blue, bare];
  await session.addToPlaylist("new", 2);
  assert.equal(cover("new"), "20 v-blue");
  await session.addToPlaylist("new", 1);
  assert.equal(cover("new"), "20 v-blue", "later ones do not change it");
});

test("older hub: each playlist is read once, a failure is tried again", async () => {
  session.playlists = [listed("x", 1), listed("y", 1), listed("empty", 0)];
  stored = {
    x: [red],
    y: () => new Response(JSON.stringify({ ok: false, error: "busy" }), { status: 500 }),
  };
  await lookUp(session.playlists);
  assert.deepEqual(asked, ["x", "y"]);
  assert.equal(found, 1);
  assert.equal(cover("x"), "10 v-red");
  assert.equal(cover("y"), null);

  stored.y = [blue];
  await lookUp(session.playlists);
  assert.deepEqual(asked, ["x", "y", "y"], "only the one that failed");
  assert.equal(cover("y"), "20 v-blue");

  // Its first track may have changed with the count.
  session.playlists = [listed("x", 2), listed("y", 1)];
  stored.x = [blue, red];
  await lookUp(session.playlists);
  assert.deepEqual(asked, ["x", "y", "y", "x"]);
  assert.equal(cover("x"), "20 v-blue");
});

test("older hub: rows scrolled past before their turn are not asked about", async () => {
  session.playlists = Array.from({ length: 6 }, (_, i) => listed(`row-${i}`, 1));
  stored = Object.fromEntries(session.playlists.map((p) => [p.id, [red]]));
  for (const pl of session.playlists) covers.want(pl);
  for (const pl of session.playlists.slice(0, 4)) covers.drop(pl.id);
  await lookUp([]);
  assert.deepEqual(asked, ["row-0", "row-1", "row-4", "row-5"]);
});

test("older hub that stops answering is not asked about every playlist", async (t) => {
  // The session starts probing for the hub: not in this test.
  t.mock.timers.enable({ apis: ["setTimeout"] });
  session.playlists = Array.from({ length: 10 }, (_, i) => listed(`off-${i}`, 1));
  const gone = () => {
    throw new TypeError("Failed to fetch");
  };
  stored = Object.fromEntries(session.playlists.map((p) => [p.id, gone]));
  await lookUp(session.playlists);
  assert.ok(new Set(asked).size <= 2, `asked about ${asked.length}`);
});
