/**
 * Files renamed or moved on the hub's disk while the app is open, on the real
 * session and player: the hub keeps the track's id and lists the old path as
 * removed. The music goes on, everything held by path follows, and a play is
 * counted once.
 */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { FakeAudio, FakeHub, lengths, readJson, song, sounding, storage, tick } from "../../test-client-harness.mjs";

const native = { queue: null };
globalThis.RekordMediaNative = new Proxy({}, {
  get: (_, name) => (...args) => {
    if (name === "queue") native.queue = JSON.parse(args[0]);
    if (name === "inFront") return true;
  },
});

const OLD = "Artist/Albun";
const NEW = "Artist/Album";
const library = (folder) => [1, 2, 3, 4].map((n) => song(n, { folder }));
const hub = new FakeHub(location.origin, { accounts: { default: library(OLD) } });
const handle = hub.handle;
let delta = null;
hub.handle = function (method, url, account, body) {
  if (url.pathname === "/api/v1/library/changes" && url.searchParams.get("since") && delta) {
    return { status: 200, body: { ok: true, data: delta } };
  }
  return handle.call(this, method, url, account, body);
};
hub.extra = (method, path) => {
  const tracks = hub.accounts.get("default").tracks;
  if (path.endsWith("/favorites")) return [tracks[1]];
  if (/\/albums\/\d+\/tracks$/.test(path)) return tracks;
  if (/\/playlists\/\d+\/tracks$/.test(path)) return tracks.slice(0, 2);
};
lengths.set("Alb", 40);

const { session } = await import("./session.svelte.ts");
const { player } = await import("./player.ts");
const { loadUserPrefs } = await import("./userPrefs.ts");
session.bindPlayer();
session.bindWindow();
void session.bootstrap();
await tick(1500);

const oldOf = (n) => library(OLD)[n - 1].rel_path;
const newOf = (n) => library(NEW)[n - 1].rel_path;

/** The hub's scan after the rename: catalog, accounts, then the two events. */
function rename({ scanning = false, accounts = true } = {}) {
  const a = hub.accounts.get("default");
  a.tracks = library(NEW);
  delta = { revision: "r2", full: false, scanning, updated: library(NEW), removed: [1, 2, 3, 4].map(oldOf) };
  hub.publish("library", { indexEpoch: 2 });
  if (accounts) moveAccount();
}
function moveAccount() {
  const { state } = hub.accounts.get("default");
  const next = JSON.parse(JSON.stringify(state).replaceAll(OLD, NEW));
  hub.write("default", next);
}
/** Seconds of playback on the deck that sounds. */
async function listen(from, to) {
  for (let t = from; t <= to; t += 1) {
    const el = sounding();
    el.currentTime = t;
    el.fire("timeupdate");
    await tick(100);
  }
}

beforeEach(async () => {
  player.clearQueue();
  await tick(5000);
  // Back to the first name, loaded from scratch.
  hub.accounts.get("default").tracks = library(OLD);
  hub.write("default", { playCounts: {}, recentRelPaths: [], trackMoods: {}, excludedRelPaths: [], settings: {} });
  delta = null;
  await tick(1000);
  await session.loadCatalogTracks();
  await session.loadFavorites();
  await tick(5000);
  FakeAudio.requested = [];
  hub.calls = [];
});

test("the playing track goes on without a gap, under the new path everywhere", async () => {
  await session.openAlbum({ id: 7, name: "Album", artist_id: 7, artist_name: "Artist" });
  player.playTracks(session.catalogTracks, 0);
  await tick(500);
  await listen(1, 10);
  const deck = sounding();
  FakeAudio.requested = [];
  rename();
  await tick(3000);

  assert.equal(sounding(), deck, "the same deck sounds");
  assert.equal(deck.currentTime, 10);
  assert.ok(!FakeAudio.requested.some((u) => u.includes("00001")), "the playing file is not asked again");
  assert.equal(player.playing, true);
  assert.equal(player.current.rel_path, newOf(1));
  assert.deepEqual(player.queue.map((t) => t.rel_path), [1, 2, 3, 4].map(newOf));
  assert.deepEqual(session.catalogTracks.map((t) => t.rel_path), [1, 2, 3, 4].map(newOf));
  assert.deepEqual(session.tracks.map((t) => t.rel_path), [1, 2, 3, 4].map(newOf));
  assert.deepEqual(session.favorites.map((t) => t.rel_path), [newOf(2)]);
  assert.deepEqual(readJson("rekord.next.sessionQueue.default").tracks.map((t) => t.rel_path), [1, 2, 3, 4].map(newOf));
  assert.equal(player.getAudioForTrack(newOf(1)), deck);

  await listen(11, 14);
  assert.equal(Math.round(player.currentTime), 14, "the timeline keeps moving");
  assert.equal(readJson("rekord.next.sessionPosition.default").relPath, newOf(1));
});

test("the play is counted once, on the new path, also when it was counted just before the rename", async () => {
  hub.write("default", { playCounts: { [oldOf(1)]: 3, [oldOf(2)]: 5 } });
  await tick(1000);
  player.playTracks(session.catalogTracks, 0);
  await tick(500);
  await listen(15, 22);
  assert.equal(loadUserPrefs().playCounts[oldOf(1)], 4);
  rename();
  await tick(3000);
  await listen(23, 30);
  await tick(3000);
  assert.deepEqual(loadUserPrefs().playCounts, { [newOf(1)]: 4, [newOf(2)]: 5 });
  assert.deepEqual(hub.state().playCounts, { [newOf(1)]: 4, [newOf(2)]: 5 });
  assert.deepEqual(loadUserPrefs().recentRelPaths, [newOf(1)]);
});

test("a play counted after the rename and before the news of it joins the others", async () => {
  hub.write("default", { playCounts: { [oldOf(1)]: 3 } });
  await tick(1000);
  player.playTracks(session.catalogTracks, 0);
  await tick(500);
  rename();
  // The account's news is in, the catalog's waits for the burst to settle.
  await tick(300);
  await listen(18, 22);
  assert.equal(player.current.rel_path, oldOf(1));
  await tick(6000);
  assert.deepEqual(hub.state().playCounts, { [newOf(1)]: 4 });
  assert.deepEqual(loadUserPrefs().playCounts, { [newOf(1)]: 4 });
});

test("the catalog's news before the accounts' (scan still finishing): no play twice", async () => {
  hub.write("default", { playCounts: { [oldOf(1)]: 3 } });
  await tick(1000);
  rename({ scanning: true, accounts: false });
  await tick(3000);
  assert.deepEqual(hub.state().playCounts, { [oldOf(1)]: 3 }, "left to the hub");
  moveAccount();
  await tick(3000);
  assert.deepEqual(hub.state().playCounts, { [newOf(1)]: 3 });
  assert.deepEqual(loadUserPrefs().playCounts, { [newOf(1)]: 3 });
});

test("a play here on the new path before the hub moved the account adds one", async () => {
  hub.write("default", { playCounts: { [oldOf(1)]: 3 } });
  await tick(1000);
  player.playTracks(session.catalogTracks, 0);
  await tick(500);
  rename({ scanning: true, accounts: false });
  await tick(3000);
  await listen(18, 22);
  await tick(2000);
  // As the hub does it: both paths add up.
  const counts = hub.state().playCounts;
  hub.write("default", { playCounts: { [newOf(1)]: (counts[oldOf(1)] ?? 0) + (counts[newOf(1)] ?? 0) } });
  await tick(3000);
  assert.deepEqual(hub.state().playCounts, { [newOf(1)]: 4 });
  assert.deepEqual(loadUserPrefs().playCounts, { [newOf(1)]: 4 });
});

test("no new queue goes to the hub, and what the shell keeps has the new addresses", async () => {
  player.playTracks(session.catalogTracks, 0);
  await tick(3000);
  assert.equal(hub.state().settings.queue.relPaths[0], oldOf(1));
  const at = hub.state().settings.queue.updatedAt;
  rename();
  await tick(3000);
  assert.deepEqual(hub.state().settings.queue.relPaths, [1, 2, 3, 4].map(newOf));
  assert.equal(hub.state().settings.queue.updatedAt, at, "the hub's own copy, moved by the hub");
  assert.deepEqual(session.syncedSettings.queue.relPaths, [1, 2, 3, 4].map(newOf));
  assert.deepEqual(native.queue.tracks.map((t) => t.path), [1, 2, 3, 4].map(newOf));
  // Played by the shell meanwhile, from the addresses it had before.
  player.pause();
  await tick(500);
  dispatchEvent(new CustomEvent("rekord:standby", { detail: { path: oldOf(3), time: 12, playing: true, played: [oldOf(2)] } }));
  await tick(500);
  assert.equal(player.current.rel_path, newOf(3));
  assert.equal(loadUserPrefs().playCounts[newOf(2)], 1);
});

test("the connection of the playing file breaks after the rename: on from the new address, same point", async () => {
  player.playTracks(session.catalogTracks, 0);
  await tick(500);
  await listen(1, 9);
  rename();
  await tick(3000);
  FakeAudio.requested = [];
  const deck = sounding();
  deck.error = { code: 2 };
  deck.fire("error");
  await tick(500);
  assert.equal(player.current.rel_path, newOf(1), "not skipped");
  assert.equal(player.playing, true);
  assert.equal(sounding().currentTime, 9);
  assert.ok(FakeAudio.requested.every((u) => u.includes("Artist/Album/")), FakeAudio.requested.join());
  assert.ok(!FakeAudio.requested.some((u) => u.includes("transcode")), "the file is not to blame");
});

test("renamed in the middle of a crossfade: it ends on the track coming in", async () => {
  player.applyCrossfadeSec(4);
  player.playTracks(session.catalogTracks, 0);
  await tick(500);
  await listen(33, 36);
  await tick(300);
  assert.equal(FakeAudio.all.filter((a) => !a.paused).length, 2, "both decks sound");
  FakeAudio.requested = [];
  rename();
  await tick(1700);
  assert.equal(player.current.rel_path.startsWith(NEW), true);
  assert.deepEqual(FakeAudio.requested, []);
  await tick(5000);
  player.applyCrossfadeSec(0);
  assert.equal(player.current.rel_path, newOf(2));
  assert.equal(FakeAudio.all.filter((a) => !a.paused).length, 1);
  assert.ok(sounding().path().includes("00002"));
});

test("the next track starts from the new address", async () => {
  player.playTracks(session.catalogTracks, 0);
  await tick(500);
  await listen(1, 9);
  rename();
  await tick(3000);
  FakeAudio.requested = [];
  player.next();
  await tick(500);
  assert.equal(player.current.rel_path, newOf(2));
  assert.ok(sounding().path().includes(newOf(2).split("/").pop()));
  assert.ok(FakeAudio.requested.every((u) => u.includes("Artist/Album/")), FakeAudio.requested.join());
});

test("a new file that got the id of a deleted one takes nobody's place", async () => {
  player.playTracks(session.catalogTracks, 0);
  await tick(500);
  const other = { ...song(4, { folder: "Zed/New", title: "Another" }), duration_ms: 90_000 };
  hub.accounts.get("default").tracks = [...library(OLD).slice(0, 3), other];
  delta = { revision: "r2", full: false, scanning: false, updated: [other], removed: [oldOf(4)] };
  hub.publish("library", { indexEpoch: 2 });
  await tick(3000);
  assert.equal(player.queue[3].rel_path, oldOf(4));
  assert.ok(session.catalogTracks.some((t) => t.rel_path === other.rel_path));
});

test("renamed while the app was closed: the queue kept here follows the catalog", async () => {
  player.playTracks(session.catalogTracks, 2);
  await tick(500);
  await listen(1, 12);
  player.pause();
  await tick(1000);
  hub.accounts.get("default").tracks = library(NEW);
  // The whole catalog again, as after a start.
  await session.loadCatalogTracks();
  await tick(1000);
  assert.deepEqual(player.queue.map((t) => t.rel_path), [1, 2, 3, 4].map(newOf));
  assert.equal(player.current.rel_path, newOf(3));
  assert.equal(Math.round(player.currentTime), 12);
  assert.equal(storage.getItem("rekord.next.sessionQueue.default").includes(OLD), false);
});
