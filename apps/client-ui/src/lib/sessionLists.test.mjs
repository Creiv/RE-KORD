/**
 * Lists that belong to one selection or one account, on the real session store
 * with a fake hub:
 * - the answer for an album or artist left meanwhile never fills the page of
 *   the one open now;
 * - a catalog still paging when the account changes stops there: the new
 *   account loads its own;
 * - the album order saved for the account comes back, whichever it is.
 */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { FakeHub, flush, song, storage, tick } from "../../test-client-harness.mjs";

const ORIGIN = location.origin;
const many = (n, folder, base) => Array.from({ length: n }, (_, i) => song(i + 1, { folder, base }));
const hub = new FakeHub(ORIGIN, {
  accounts: { default: many(5000, "OLD/Album", 0), second: many(5000, "NEW/Album", 100_000) },
});
const artist = (id) => ({ id, name: `Artist ${id}` });
const album = (id) => ({ id, name: `Album ${id}`, artist_id: 1, artist_name: "Artist 1" });
hub.extra = (method, path) => {
  let m = /\/library\/albums\/(\d+)\/tracks$/.exec(path);
  if (m) return [{ ...song(1, { base: Number(m[1]) * 10 }), album_id: Number(m[1]) }];
  m = /\/library\/artists\/(\d+)\/albums$/.exec(path);
  if (m) return [album(Number(m[1]) * 10)];
};

const { session } = await import("./session.svelte.ts");
const { toasts } = await import("./toasts.svelte.ts");
session.bindPlayer();

beforeEach(() => {
  hub.delay = () => 0;
  hub.down = false;
});

const slow = (...parts) => (path) => (parts.some((p) => path.includes(p)) ? 300 : 10);
const albumsShown = () => [...new Set(session.tracks.map((t) => t.album_id))];

test("switching account while the catalog is paging: only the new account's tracks", async () => {
  hub.delay = (path) => (path.includes("tracks-page") ? 100 : 0);
  void session.bootstrap();
  await tick(250);
  const loaded = session.catalogTracks.length;
  assert.ok(loaded > 0 && loaded < 5000, `catalog still paging (${loaded})`);
  void session.switchAccount("second");
  await tick(3000);
  const owners = {};
  for (const t of session.catalogTracks) owners[t.artist_name] = (owners[t.artist_name] ?? 0) + 1;
  assert.deepEqual(owners, { NEW: 5000 });
  assert.equal(session.catalogLoaded, true);
});

test("a late track list never fills the album opened after it", async () => {
  hub.delay = slow("/albums/7/");
  void session.openAlbum(album(7));
  void session.openAlbum(album(8));
  await tick(500);
  assert.equal(session.selectedAlbum.id, 8);
  assert.deepEqual(albumsShown(), [8]);
});

test("a late track list stays out of the artist page and of a search", async () => {
  void session.openArtist(artist(1));
  await tick(50);
  hub.delay = slow("/albums/7/");
  void session.openAlbum(album(7));
  void session.backLibrary();
  await tick(500);
  assert.equal(session.libraryLevel, "artist");
  assert.deepEqual(session.tracks, []);

  void session.openAlbum(album(7));
  session.query = "";
  session.focusSearch();
  await tick(500);
  assert.equal(session.libraryLevel, "search");
  assert.deepEqual(session.tracks, []);
});

test("a late album list never fills the artist opened after it", async () => {
  hub.delay = slow("/artists/2/");
  void session.openArtist(artist(2));
  void session.openArtist(artist(3));
  await tick(500);
  assert.equal(session.selectedArtist.id, 3);
  assert.deepEqual(session.albums.map((a) => a.id), [30]);

  // Same when the artist's page is reached by going back from an album.
  hub.delay = () => 0;
  void session.openArtist(artist(2));
  await tick(50);
  void session.openAlbum(album(20));
  await tick(50);
  hub.delay = slow("/artists/2/");
  void session.backLibrary();
  void session.openArtist(artist(3));
  await tick(500);
  assert.deepEqual(session.albums.map((a) => a.id), [30]);
});

test("a late failure of a page left meanwhile neither clears the list nor complains", async () => {
  const failing = (path) => (path.includes("/albums/9/") ? 300 : 0);
  hub.delay = failing;
  const before = toasts.items.length;
  void session.openAlbum(album(9));
  await tick(100);
  void session.openAlbum(album(8));
  await tick(50);
  hub.down = true;
  await tick(400);
  assert.deepEqual(albumsShown(), [8]);
  assert.equal(toasts.items.length, before);
  hub.down = false;
  await tick(20_000);
});

test("a track of an artist reached late does not take over the page opened meanwhile", async () => {
  hub.extra = ((inner) => (method, path, account) => {
    let m = /\/library\/artists\/(\d+)$/.exec(path);
    if (m) return artist(Number(m[1]));
    m = /\/library\/albums\/(\d+)$/.exec(path);
    if (m) return album(Number(m[1]));
    return inner(method, path, account);
  })(hub.extra);
  hub.delay = (path) => (/\/albums\/40(\?|$)/.test(path) ? 300 : 0);
  void session.openLibraryForTrack({ ...song(1), artist_id: 4, album_id: 40 });
  await tick(100);
  void session.openArtist(artist(5));
  await tick(500);
  assert.equal(session.selectedArtist.id, 5);
  assert.equal(session.libraryLevel, "artist");
});

test("a catalog of one page asked for the previous account is dropped too", async () => {
  hub.accounts.get("default").tracks = many(20, "OLD/Album", 0);
  hub.accounts.get("second").tracks = many(30, "NEW/Album", 100_000);
  hub.delay = () => 0;
  await tick(100);
  void session.switchAccount("default");
  await tick(200);
  session.catalogTracks = [];
  hub.delay = (path) => (path.includes("tracks-page") ? 200 : 0);
  void session.loadCatalogTracks();
  await flush();
  void session.switchAccount("second");
  await tick(1000);
  assert.equal(session.catalogTracks.length, 30);
  assert.ok(session.catalogTracks.every((t) => t.artist_name === "NEW"));
});

test("the page open when the library changes under it does not stay on what is gone", async () => {
  const known = hub.extra;
  let albums = [];
  const row = (id, folder, name = folder) => ({ ...album(id), name, folder_key: folder, track_count: 1 });
  hub.extra = (method, path) => {
    if (path === "/api/v1/library/albums") return albums;
    if (path === "/api/v1/library/artists") {
      return albums.length ? [{ ...artist(1), name: albums[0].folder_key.split("/")[0] }] : [];
    }
    const m = /\/library\/albums\/(\d+)\/tracks$/.exec(path);
    if (!m) return known(method, path);
    const count = albums.find((a) => a.id === Number(m[1]))?.track_count ?? 0;
    return Array.from({ length: count }, (_, i) => ({ ...song(i + 1), album_id: Number(m[1]) }));
  };
  const now = async (...list) => {
    albums = list;
    void session.refreshAll();
    await tick(1000);
    return [session.libraryLevel, session.selectedArtist?.id, session.selectedAlbum?.name, session.tracks.length];
  };
  const [one, two] = [row(1, "Old/One"), row(2, "Old/Two")];
  await now(one, two);
  void session.openArtist(session.artists[0]);
  void session.openAlbum(one);
  await tick(500);
  assert.deepEqual(await now(one, two), ["album", 1, "Old/One", 1]);
  assert.deepEqual(await now({ ...one, name: "Uno", track_count: 3 }, two), ["album", 1, "Uno", 3], "edited, with more tracks");
  assert.deepEqual(await now(two), ["artist", 1, undefined, 0]);
  assert.deepEqual(session.albums.map((a) => a.id).filter((id) => id === 1), []);
  // Another music folder: the ids start again from 1.
  void session.openAlbum(two);
  await tick(500);
  assert.deepEqual(await now(row(1, "New/A"), row(2, "New/B")), ["artists", undefined, undefined, 0]);
  // Opened from outside the account's selection: in no list, before or after.
  void session.openAlbum(row(50, "Else/Where"));
  await tick(500);
  assert.equal((await now(row(1, "New/A")))[0], "album");
  hub.extra = known;
  void session.backLibrary();
  await tick(500);
});

test("a catalog delta asked for the previous account is dropped", async () => {
  hub.delay = (path) => (path.includes("library/changes?since") ? 200 : 0);
  const handle = hub.handle;
  hub.handle = function (method, url, account, body) {
    if (url.pathname === "/api/v1/library/changes" && url.searchParams.get("since")) {
      return {
        status: 200,
        body: { ok: true, data: { revision: "r2", updated: [song(999, { folder: "NEW/Album", base: 100_000 })], removed: [], full: false } },
      };
    }
    return handle.call(this, method, url, account, body);
  };
  void session.syncCatalogDelta();
  await flush();
  void session.switchAccount("default");
  await tick(1500);
  hub.handle = handle;
  assert.deepEqual([...new Set(session.catalogTracks.map((t) => t.artist_name))], ["OLD"]);
});

for (const order of ["added", "name", "plays", "date"]) {
  test(`the album order "${order}" saved for the account comes back`, async () => {
    hub.delay = () => 0;
    void session.switchAccount("default");
    await tick(500);
    hub.write("second", { settings: { artistAlbumSort: order } });
    void session.switchAccount("second");
    await tick(500);
    assert.equal(session.artistAlbumSort, order);
    void session.switchAccount("default");
    await tick(500);
    assert.equal(session.artistAlbumSort, "date");
    storage.removeItem("rekord.next.syncedSettings.second");
  });
}
