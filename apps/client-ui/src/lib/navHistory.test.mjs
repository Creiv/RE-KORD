/**
 * Where the arrow, the artist name and the system Back lead, on the real
 * session and the real history binding (fake `history`, fake hub):
 * - an album opened from the search results or from another section never
 *   leads to an artist visited before;
 * - on a phone the open playlist is a page of its own, on wider screens it is
 *   not.
 */
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks, stripTypeScriptTypes } from "node:module";
import { beforeEach, test } from "node:test";
import { fileURLToPath } from "node:url";
import { compileModule } from "svelte/compiler";

// ---- Loading the runes modules outside Vite (as in playerPositionSync.test.mjs) --
const UI = new URL("../../../../packages/ui/src/lib/", import.meta.url);
registerHooks({
  resolve(specifier, context, next) {
    // The package's index also exports components, which node cannot load.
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
  currentTime = 0;
  duration = NaN;
  volume = 1;
  getAttribute() { return null; }
  removeAttribute() {}
  load() {}
  pause() {}
  play() { return Promise.resolve(); }
}

/** Width of the pretend screen, as the 900px media query sees it. */
const narrow = Object.assign(new EventTarget(), { matches: true });
const winEvents = new EventTarget();
Object.assign(globalThis, {
  window: globalThis,
  addEventListener: winEvents.addEventListener.bind(winEvents),
  removeEventListener: winEvents.removeEventListener.bind(winEvents),
  dispatchEvent: winEvents.dispatchEvent.bind(winEvents),
  matchMedia: (q) =>
    q.includes("899.98") ? narrow : { matches: false, addEventListener() {}, removeEventListener() {} },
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

const entries = [{ state: null }];
let at = 0;
/** Traversals requested and not delivered yet (asynchronous, as in browsers). */
const pending = [];
const traverse = (delta) =>
  pending.push(() => {
    const to = at + delta;
    if (to < 0 || to >= entries.length) return;
    at = to;
    const ev = new Event("popstate");
    ev.state = entries[at].state;
    dispatchEvent(ev);
  });
Object.defineProperty(globalThis, "history", {
  value: {
    get state() { return entries[at].state; },
    pushState(state) {
      entries.length = at + 1;
      entries.push({ state: structuredClone(state) });
      at += 1;
    },
    replaceState(state) { entries[at] = { state: structuredClone(state) }; },
    back: () => traverse(-1),
    forward: () => traverse(1),
  },
});

// ---- A small hub ---------------------------------------------------------------
const artists = [1, 2].map((id) => ({ id, name: `Artist ${id}`, sort_name: null, album_count: 1, track_count: 1 }));
const albums = [
  { id: 10, artist_id: 1, name: "First", artist_name: "Artist 1" },
  { id: 20, artist_id: 2, name: "Second", artist_name: "Artist 2" },
  { id: 30, artist_id: null, name: "Loose", artist_name: "Somebody" },
].map((a) => ({ ...a, folder_key: `${a.artist_name}/${a.name}`, track_count: 1, has_cover: false }));
const tracks = albums.map((a, i) => ({
  id: 100 + i,
  rel_path: `${a.folder_key}/01 - Song.mp3`,
  title: "Song",
  artist_name: a.artist_name,
  album_name: a.name,
  album_id: a.id,
  artist_id: a.artist_id,
  duration_ms: 1000,
}));
const playlists = ["p-1", "p-2"].map((id) => ({ id, name: `List ${id}`, created_at: "", track_count: 1 }));
function answer(path) {
  let m;
  if ((m = path.match(/\/library\/artists\/(\d+)\/albums$/))) return albums.filter((a) => a.artist_id === +m[1]);
  if ((m = path.match(/\/library\/artists\/(\d+)$/))) return artists.find((a) => a.id === +m[1]) ?? null;
  if ((m = path.match(/\/library\/albums\/(\d+)\/tracks$/))) return tracks.filter((t) => t.album_id === +m[1]);
  if (path.endsWith("/library/artists")) return artists;
  if (path.endsWith("/search")) return { tracks };
  if (path.endsWith("/playlists")) return playlists;
  if ((m = path.match(/\/playlists\/([^/]+)$/))) return { id: m[1], name: m[1], tracks: [tracks[0]] };
  return null;
}
/** Requests a test wants answered late. */
let slow = null;
globalThis.fetch = async (url) => {
  const path = new URL(url, location.href).pathname;
  // The hub takes longer to search than to list an album.
  if (path.endsWith("/search") || slow?.test(path)) await new Promise((r) => setTimeout(r, 40));
  const body = answer(path);
  return new Response(JSON.stringify(body ? { ok: true, data: body } : { ok: false, error: "not found" }), {
    status: body ? 200 : 404,
    headers: { "content-type": "application/json" },
  });
};

const { flushSync } = await import("svelte");
const { effect_root } = await import("svelte/internal/client");
const { session } = await import("./session.svelte.ts");
const { bindNavHistory } = await import("./navHistory.svelte.ts");

// ---- Helpers -------------------------------------------------------------------
/** Let the hub answer, the effects run and every history step land. */
async function settle() {
  for (let quiet = 0; quiet < 10; ) {
    await new Promise((r) => setTimeout(r, 0));
    flushSync();
    const step = pending.shift();
    if (step) step();
    quiet = step ? 0 : quiet + 1;
  }
}
const back = async () => {
  history.back();
  await settle();
};
const where = () => {
  if (session.view === "playlists") {
    return narrow.matches && session.playlistPageId ? `playlist ${session.playlistPageId}` : "playlists";
  }
  if (session.view !== "library") return session.view;
  if (session.libraryLevel === "artist") return `artist ${session.selectedArtist?.name}`;
  if (session.libraryLevel === "album") return `album ${session.selectedAlbum?.name}`;
  return session.libraryLevel;
};
async function setNarrow(matches) {
  narrow.matches = matches;
  narrow.dispatchEvent(new Event("change"));
  await settle();
}

let unbind = () => {};
beforeEach(async () => {
  unbind();
  narrow.matches = true;
  slow = null;
  entries.length = 1;
  entries[0] = { state: null };
  at = 0;
  await session.resetLibraryRoot();
  session.view = "dashboard";
  session.artists = artists;
  session.allAlbums = albums;
  session.catalogTracks = tracks;
  session.playlists = playlists;
  session.activePlaylistId = null;
  session.closePlaylistPage();
  let teardown;
  const stop = effect_root(() => {
    teardown = bindNavHistory();
  });
  unbind = () => {
    teardown();
    stop();
  };
  await settle();
});

async function searchAndOpen(album) {
  session.focusSearch();
  session.query = album.name;
  await session.searchLibrary();
  await settle();
  await session.openAlbum(album);
  await settle();
  assert.equal(where(), `album ${album.name}`);
}

// ---- Tests ---------------------------------------------------------------------
test("album from the search results: the name opens its artist, the arrow the results", async () => {
  await searchAndOpen(albums[1]);
  assert.equal(session.libraryBack, "search");
  await session.backLibrary();
  await settle();
  assert.equal(where(), "search");
  assert.equal(session.query, "Second", "with the words that found it");
  assert.equal(session.tracks.length, 1, "and their results");

  await session.openAlbum(albums[1]);
  await settle();
  await session.openAlbumArtist();
  await settle();
  assert.equal(where(), "artist Artist 2");
  assert.deepEqual(session.albums.map((a) => a.name), ["Second"]);
  assert.equal(session.libraryBack, "search", "the search is still what led here");
});

test("system Back walks search, album and artist one page at a time", async () => {
  await searchAndOpen(albums[1]);
  await session.openAlbumArtist();
  await settle();
  await back();
  assert.equal(where(), "album Second");
  assert.equal(session.tracks.length, 1);
  await back();
  assert.equal(where(), "search");
  assert.equal(session.query, "Second");
  await back();
  assert.equal(where(), "dashboard");
  history.forward();
  await settle();
  history.forward();
  await settle();
  assert.equal(where(), "album Second", "and Forward opens it again");
});

test("album from another section never leads to the artist visited before", async () => {
  await session.openArtist(artists[0]);
  await settle();
  session.navigate("statistics");
  await settle();
  await session.openAlbum(albums[1]);
  await settle();
  assert.equal(session.selectedArtist, null);
  assert.equal(session.libraryBack, "artist");
  await session.backLibrary();
  await settle();
  assert.equal(where(), "artist Artist 2", "what the arrow says");
  assert.deepEqual(session.albums.map((a) => a.name), ["Second"]);
  await back();
  assert.equal(where(), "album Second");
  await back();
  assert.equal(where(), "statistics");
  await back();
  assert.equal(where(), "artist Artist 1", "the page left before Statistics");
});

test("artist to album and back, as before: no new history entry, albums still there", async () => {
  await session.openArtist(artists[0]);
  await settle();
  await session.openAlbum(albums[0]);
  await settle();
  const depth = at;
  const done = session.backLibrary();
  assert.deepEqual(session.albums.map((a) => a.name), ["First"], "no empty page while the hub answers");
  await done;
  await settle();
  assert.equal(where(), "artist Artist 1");
  assert.equal(at, depth - 1);
  assert.equal(session.libraryBack, "artists");
});

test("Back to an album edited meanwhile shows it as it is now", async () => {
  await session.openAlbum(albums[0]);
  await settle();
  session.navigate("statistics");
  await settle();
  await session.openAlbum(albums[1]);
  await settle();
  session.applyLibraryChange({ albums: [{ id: 10, name: "First, remastered" }] }, { broadcast: false });
  await back();
  await back();
  assert.equal(where(), "album First, remastered");
});

test("results that arrive late stay out of the album opened meanwhile", async () => {
  session.focusSearch();
  session.catalogTracks = []; // the hub searches
  session.query = "Song";
  const searching = session.searchLibrary();
  await session.openAlbum(albums[1]);
  await searching;
  await settle();
  assert.deepEqual(session.tracks.map((t) => t.album_name), ["Second"]);
});

test("album without an artist, or whose artist is gone: the artists list", async () => {
  await session.openAlbum(albums[2]);
  await settle();
  assert.equal(session.libraryBack, "artists");
  await session.openAlbumArtist();
  await settle();
  assert.equal(where(), "artists");

  await session.openAlbum({ ...albums[1], id: 21, artist_id: 9 });
  await settle();
  await session.backLibrary();
  await settle();
  assert.equal(where(), "artists");
});

test("pages that load slowly never fill the one opened meanwhile", async () => {
  slow = /artists\/1\/albums|albums\/10\/tracks/;
  const first = session.openArtist(artists[0]);
  await session.openArtist(artists[1]);
  await first;
  assert.deepEqual(session.albums.map((a) => a.name), ["Second"]);
  const album = session.openAlbum(albums[0]);
  await session.openAlbum(albums[1]);
  await album;
  assert.deepEqual(session.tracks.map((t) => t.album_name), ["Second"]);
});

test("Back steps over an album deleted meanwhile", async () => {
  session.navigate("statistics");
  await settle();
  await session.openAlbum(albums[1]);
  await settle();
  // Deleted from its page: the lists are read again, its artist comes on screen.
  session.allAlbums = albums.filter((a) => a.id !== 20);
  await session.backLibrary();
  await settle();
  assert.equal(where(), "artist Artist 2");
  await back();
  assert.equal(where(), "statistics", "not the page of an album that is gone");
  await back();
  assert.equal(where(), "dashboard");
});

test("the last album of an artist deleted from its page: the artists list", async () => {
  await session.openArtist(artists[1]);
  await session.openAlbum(albums[1]);
  await settle();
  const gone = artists.pop();
  session.artists = [...artists];
  await session.backLibrary();
  await settle();
  artists.push(gone);
  assert.equal(where(), "artists", "not an artist page with nothing in it");
});

test("Back to an album found by search: the arrow still finds its results", async () => {
  await searchAndOpen(albums[1]);
  await session.resetLibraryRoot(); // the Library button, tapped again
  await settle();
  assert.equal(session.query, "");
  await back();
  assert.equal(where(), "album Second");
  assert.equal(session.libraryBack, "search");
  await session.backLibrary();
  await settle();
  assert.equal(where(), "search");
  assert.equal(session.query, "Second");
  assert.equal(session.tracks.length, 1);
});

test("phone: a tapped playlist is a page, Back returns to the list", async () => {
  session.navigate("playlists");
  await settle();
  await session.openPlaylist("p-1");
  await settle();
  assert.equal(where(), "playlist p-1");
  await back();
  assert.equal(where(), "playlists");
  assert.equal(session.activePlaylistId, "p-1", "its row stays marked");

  // The arrow on the page reuses the entry: one Back leaves the section.
  await session.openPlaylist("p-2");
  await settle();
  session.closePlaylistPage();
  await settle();
  assert.equal(where(), "playlists");
  await back();
  assert.equal(where(), "dashboard");
});

test("phone: from a playlist to an album and back to that playlist", async () => {
  session.navigate("playlists");
  await settle();
  await session.openPlaylist("p-1");
  await settle();
  await session.openAlbum(albums[0]);
  await settle();
  await back();
  assert.equal(where(), "playlist p-1");
  await back();
  assert.equal(where(), "playlists");
});

test("phone: only opening a playlist opens its page", async () => {
  session.navigate("playlists");
  await settle();
  await session.loadPlaylist("p-1"); // the play button of a row
  await settle();
  assert.equal(where(), "playlists");
  assert.equal(session.playlistTracks.length, 1);
  await session.openPlaylist("p-1");
  await settle();
  await session.resetSectionRoot("playlists");
  await settle();
  assert.equal(where(), "playlists");
  // Deleted elsewhere: no page left to show.
  await session.openPlaylist("p-2");
  await settle();
  session.playlists = [playlists[0]];
  await settle();
  assert.equal(where(), "playlists");
  await session.loadPlaylist("p-1");
  await settle();
  assert.equal(where(), "playlists", "playing another one does not open its page");
});

test("wide screen: list and detail together, no history entry per playlist", async () => {
  await setNarrow(false);
  session.navigate("playlists");
  await settle();
  const depth = at;
  await session.openPlaylist("p-1");
  await session.openPlaylist("p-2");
  await settle();
  assert.equal(at, depth);
  // The window gets narrow: the open playlist is what stays on screen.
  await setNarrow(true);
  assert.equal(where(), "playlist p-2");
  await back();
  assert.equal(where(), "playlists");
});
