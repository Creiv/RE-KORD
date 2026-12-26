/**
 * Two hubs, one device. Every hub has an account "default": what is kept here
 * of one (catalog, queue, plays, agreed state, records) must never reach the
 * other, must be there again when coming back, and what versions before 6.0
 * left, without a hub's name on it, stays with the hub in use. The same hub at
 * another address is not another hub.
 */
import assert from "node:assert/strict";
import {
  FakeAudio,
  FakeHub,
  eachInItsOwnApp,
  hubs,
  otherTabWrites,
  readJson,
  song,
  sounding,
  storage,
  tick,
  writeJson,
} from "../../test-client-harness.mjs";

const A = location.origin;
const B = "http://10.0.0.5:7420";
const TUNNEL = "https://music.example";
const ID_A = "a".repeat(32);
const ID_B = "b".repeat(32);
const tracks = (hub, n = 3) =>
  Array.from({ length: n }, (_, i) => song(i + 1, { folder: `HUB-${hub}/Album`, title: `${hub} ${i + 1}` }));
const PATCH = "PATCH /api/v1/user-state";
const paths = (list) => list.map((t) => t.rel_path);

function twoHubs({ ids = true } = {}) {
  const a = new FakeHub(A, { hubId: ids ? ID_A : null, accounts: { default: tracks("A") } });
  const b = new FakeHub(B, { hubId: ids ? ID_B : null, accounts: { default: tracks("B") } });
  return { a, b };
}
async function app() {
  const { session } = await import("./session.svelte.ts");
  const { player } = await import("./player.ts");
  const { loadUserPrefs } = await import("./userPrefs.ts");
  session.bindPlayer();
  session.bindWindow();
  void session.bootstrap();
  await tick(2000);
  return { session, player, loadUserPrefs };
}
/** Listens to the current track past its half. */
async function listen(player) {
  for (let t = 1; t <= 24; t += 1) {
    const el = sounding();
    el.currentTime = t;
    el.fire("timeupdate");
    await tick(100);
  }
}
/** Away from home: hub `a` is only behind the tunnel, its old address loads nothing. */
async function leaveHome(a) {
  hubs.delete(A);
  hubs.set(TUNNEL, a);
  const load = FakeAudio.prototype.load;
  FakeAudio.prototype.load = function () {
    if (!this.src.startsWith(A)) return load.call(this);
    Object.assign(this, { paused: true, readyState: 0, _at: 0, asked: true });
    queueMicrotask(() => fail(this));
  };
  const fail = (el) => {
    el.paused = true;
    el.error = { code: 2 };
    el.fire("error");
  };
  fail(sounding());
  await tick(3000);
}
/** What 5.5 left on this device, with a play the hub never heard of. */
function from55() {
  storage.setItem("rekord.next.sessionAccountId", "default");
  const rel = tracks("A").map((t) => t.rel_path);
  writeJson("rekord.next.sessionQueue.default", {
    version: 1, tracks: tracks("A"), currentIndex: 2, updatedAt: Date.now() - 5000,
  });
  writeJson("rekord.next.sessionPosition.default", { relPath: rel[2], time: 15, updatedAt: Date.now() - 5000 });
  writeJson("rekord.next.userPrefs.default", { theme: "sunset", playCounts: { [rel[0]]: 4 }, recentRelPaths: [rel[0]] });
  writeJson("rekord.next.userStateSync.default", {
    revision: 1, fields: { playCounts: { [rel[0]]: 3 }, recentRelPaths: [rel[0]] },
  });
  writeJson("rekord-achievements-streak", { count: 9, lastDate: "2027-01-14" });
}

const scenarios = {
  "from one hub to the other and back, both with an account 'default'": async () => {
    const { a, b } = twoHubs();
    const { session, player, loadUserPrefs } = await app();
    player.playTracks(session.catalogTracks, 1);
    await tick(500);
    await listen(player);
    await tick(3000);
    assert.equal(a.state().playCounts[paths(tracks("A"))[1]], 1);

    await Promise.all([session.connectTo(B, "default", ID_B), tick(3000)]);
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("B")));
    assert.equal(sounding(), null);
    assert.equal(player.queue.length, 0);
    assert.deepEqual(loadUserPrefs().playCounts, {});
    assert.deepEqual(loadUserPrefs().recentRelPaths, []);
    assert.equal(b.count(PATCH), 0, "nothing of A is sent to B");
    assert.equal(b.count("GET /api/v1/library/changes?since"), 0, "nor A's cursor asked to B");

    player.playTracks(session.catalogTracks, 0);
    await tick(500);
    await listen(player);
    await tick(3000);
    assert.deepEqual(b.state().playCounts, { [paths(tracks("B"))[0]]: 1 });
    assert.ok(!JSON.stringify(b.state()).includes("HUB-A"), JSON.stringify(b.state()));

    a.calls = [];
    await Promise.all([session.connectTo(A, "default", ID_A), tick(3000)]);
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("A")));
    assert.equal(player.current?.title, "A 2");
    assert.equal(player.currentTime, 24);
    assert.equal(player.playing, false);
    assert.deepEqual(loadUserPrefs().playCounts, { [paths(tracks("A"))[1]]: 1 });
    assert.ok(!JSON.stringify(a.state()).includes("HUB-B"), JSON.stringify(a.state()));
  },

  "plays the old hub could not take are not lost, nor given to the new one": async () => {
    const { a, b } = twoHubs();
    const { session, player } = await app();
    player.playTracks(session.catalogTracks, 0);
    await tick(3000);
    a.down = true;
    await listen(player);
    await tick(3000);
    assert.deepEqual(a.state().playCounts, {});
    await Promise.all([session.connectTo(B, "default", ID_B), tick(6000)]);
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("B")));
    assert.equal(session.hubOffline, false);
    assert.deepEqual(b.state().playCounts, {});
    a.down = false;
    await Promise.all([session.connectTo(A, "default", ID_A), tick(6000)]);
    assert.deepEqual(a.state().playCounts, { [paths(tracks("A"))[0]]: 1 });
  },

  "the first start of this version keeps what the previous one left, for the hub in use": async () => {
    const { a, b } = twoHubs();
    a.write("default", { playCounts: { [paths(tracks("A"))[0]]: 3 }, recentRelPaths: [paths(tracks("A"))[0]] });
    from55();
    const { session, player, loadUserPrefs } = await app();
    const { readStreakState } = await import("./achievements.ts");
    await tick(3000);
    assert.equal(player.current?.title, "A 3");
    assert.equal(player.currentTime, 15);
    assert.deepEqual(loadUserPrefs().playCounts, { [paths(tracks("A"))[0]]: 4 });
    assert.equal(a.state().playCounts[paths(tracks("A"))[0]], 4, "the play not sent yet arrives");
    assert.equal(readStreakState().count, 9);
    await Promise.all([session.connectTo(B, "default", ID_B), tick(3000)]);
    assert.deepEqual(loadUserPrefs().playCounts, {});
    assert.equal(readStreakState().count, 0);
    assert.equal(player.current, null);
    assert.ok(!JSON.stringify(b.state()).includes("HUB-A"));
    await Promise.all([session.connectTo(A, "default", ID_A), tick(3000)]);
    assert.equal(readStreakState().count, 9);
    assert.equal(player.current?.title, "A 3");
    // Same place as before: a client of the previous version still finds them.
    assert.equal(readJson("rekord.next.sessionQueue.default").tracks.length, 3);
  },

  "the same hub through the tunnel: the music goes on, nothing is loaded again": async () => {
    const { a } = twoHubs();
    a.alias(TUNNEL);
    const { session, player } = await app();
    player.playTracks(session.catalogTracks, 0);
    await tick(500);
    const deck = sounding();
    deck.currentTime = 10;
    deck.fire("timeupdate");
    a.calls = [];
    await Promise.all([session.connectTo(TUNNEL, "default", ID_A), tick(2000)]);
    assert.equal(sounding(), deck);
    assert.equal(player.current.title, "A 1");
    assert.equal(a.count("GET /api/v1/library/tracks-page"), 0);
    deck.currentTime = 11;
    deck.fire("timeupdate");
    assert.equal(player.currentTime, 11);
    FakeAudio.requested = [];
    player.next();
    await tick(500);
    assert.ok(FakeAudio.requested.every((u) => u.startsWith(TUNNEL)), FakeAudio.requested.join());
  },

  "the same hub through the tunnel, once the old address is gone: the music that waited goes on": async () => {
    const { a } = twoHubs();
    const { session, player } = await app();
    player.playTracks(session.catalogTracks, 0);
    await tick(500);
    await listen(player);
    await leaveHome(a);
    assert.equal(player.waitingForHub, true);
    await Promise.all([session.connectTo(TUNNEL, "default", ID_A), tick(3000)]);
    assert.equal(player.waitingForHub, false);
    assert.equal(sounding()?.currentTime, 24);
  },

  "the same, when it is another tab that finds the new address": async () => {
    const { a } = twoHubs();
    const { session, player } = await app();
    player.playTracks(session.catalogTracks, 0);
    await tick(500);
    await listen(player);
    await leaveHome(a);
    otherTabWrites("rekord.next.hubs", JSON.stringify([{ scope: "", id: ID_A, origins: [A, TUNNEL] }]));
    otherTabWrites("rekord.serverBaseUrl", TUNNEL);
    await tick(3000);
    assert.equal(player.waitingForHub, false);
    assert.equal(sounding()?.currentTime, 24);
  },

  "a hub that takes its time over the last edits does not stop the next one from being kept in step": async () => {
    const { a, b } = twoHubs();
    const { session, player } = await app();
    a.delay = () => 12_000;
    session.setSyncedSetting("libOverviewSort", "plays");
    await Promise.all([session.connectTo(B, "default", ID_B), tick(6000)]);
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("B")));
    // The old hub answers now, the new one goes on being told.
    await tick(10_000);
    player.playTracks(session.catalogTracks, 0);
    await tick(500);
    await listen(player);
    await tick(3000);
    assert.deepEqual(b.state().playCounts, { [paths(tracks("B"))[0]]: 1 });
  },

  "a slow hub that answers after it was left is not taken for the new one": async () => {
    const { a, b } = twoHubs();
    b.write("default", { playCounts: { [paths(tracks("B"))[2]]: 7 } });
    const { session, player, loadUserPrefs } = await app();
    player.playTracks(session.catalogTracks, 0);
    await tick(500);
    await listen(player);
    await tick(3000);
    a.delay = (path) => (path.includes("/health") ? 9000 : 0);
    void session.refreshAll();
    await tick(1000);
    void session.connectTo(B, "default", ID_B);
    await tick(1000);
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("B")), "without waiting for the old one");
    await tick(12_000);
    assert.equal(session.boundKey, "default@h2");
    assert.deepEqual(loadUserPrefs().playCounts, { [paths(tracks("B"))[2]]: 7 });
    assert.deepEqual(readJson("rekord.next.hubs"), [
      { scope: "", id: ID_A, origins: [A] },
      { scope: "h2", id: ID_B, origins: [B] },
    ]);
    assert.deepEqual(readJson("rekord.next.userPrefs.default").playCounts, { [paths(tracks("A"))[0]]: 1 });
  },

  "nor is one that is found off after it was left": async () => {
    const { a, b } = twoHubs();
    const { session } = await app();
    a.delay = (path) => (path.includes("/health") ? 9000 : 0);
    void session.refreshAll();
    await tick(1000);
    void session.connectTo(B, "default", ID_B);
    await tick(1000);
    a.down = true;
    const asked = b.count("GET /api/v1/health");
    await tick(12_000);
    assert.equal(session.hubOffline, false);
    assert.equal(session.error, "");
    assert.equal(b.count("GET /api/v1/health"), asked);
  },

  "shows of one hub do not stay on the page of the other": async () => {
    const { a, b } = twoHubs();
    const show = (name) => ({ sources: [{ id: 1, name, episodes: [] }] });
    a.extra = (_method, path) => (path === "/api/v1/podcasts" ? show("A show") : undefined);
    b.extra = (_method, path) => (path === "/api/v1/podcasts" ? show("B show") : undefined);
    const { session } = await app();
    const { podcasts } = await import("./podcasts/store.svelte.ts");
    const names = () => podcasts.sources.map((s) => s.name);
    void podcasts.load();
    await tick(500);
    assert.deepEqual(names(), ["A show"]);
    // Asked again, answered after the change.
    a.delay = (path) => (path.includes("/podcasts") ? 9000 : 0);
    void podcasts.load({ force: true });
    await Promise.all([session.connectTo(B, "default", ID_B), tick(2000)]);
    b.delay = () => 300;
    void podcasts.load();
    assert.deepEqual(names(), []);
    await tick(1000);
    assert.deepEqual(names(), ["B show"]);
    await tick(10_000);
    assert.deepEqual(names(), ["B show"]);
  },

  "a hub that does not say who it is (before 6.0) is known by its address": async () => {
    const { b } = twoHubs({ ids: false });
    from55();
    const { session, player, loadUserPrefs } = await app();
    assert.equal(player.current?.title, "A 3");
    await Promise.all([session.connectTo(B, "default", null), tick(3000)]);
    assert.equal(player.current, null);
    assert.deepEqual(loadUserPrefs().playCounts, {});
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("B")));
    assert.equal(b.count(PATCH), 0);
    await Promise.all([session.connectTo(A, "default", null), tick(3000)]);
    assert.equal(player.current?.title, "A 3");
  },

  "another hub answers at the usual address": async () => {
    const { a } = twoHubs();
    from55();
    writeJson("rekord.next.hubs", [{ scope: "", id: ID_B, origins: [A] }]);
    const { session, player, loadUserPrefs } = await app();
    await tick(2000);
    assert.equal(player.current, null, "the queue of the hub that was here before does not stay");
    assert.deepEqual(loadUserPrefs().playCounts, {});
    assert.equal(a.count(PATCH), 0);
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("A")));
  },

  "Settings, address typed by hand: which hub it is decides": async () => {
    const { a, b } = twoHubs();
    a.alias(TUNNEL);
    const { session, player } = await app();
    player.playTracks(session.catalogTracks, 0);
    await tick(500);
    const inUse = session.serverUrl;
    const saving = session.saveServer(`${TUNNEL}/`);
    assert.equal(session.serverUrl, inUse, "the hub in use, until the new one has answered");
    await Promise.all([saving, tick(2000)]);
    assert.equal(session.serverUrl, TUNNEL);
    assert.equal(sounding()?.path().includes("HUB-A"), true, "same hub: goes on");
    await Promise.all([session.saveServer(B), tick(2000)]);
    assert.equal(session.serverUrl, B);
    assert.equal(sounding(), null);
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("B")));
    assert.equal(b.count(PATCH), 0);
  },

  "another tab goes to the other hub: this one follows, without mixing": async () => {
    const { b } = twoHubs();
    const { session, player } = await app();
    player.playTracks(session.catalogTracks, 0);
    await tick(3000);
    otherTabWrites(
      "rekord.next.hubs",
      JSON.stringify([{ scope: "", id: ID_A, origins: [A] }, { scope: "h2", id: ID_B, origins: [B] }]),
    );
    otherTabWrites("rekord.serverBaseUrl", B);
    await tick(4000);
    assert.deepEqual(paths(session.catalogTracks), paths(tracks("B")));
    assert.equal(session.serverUrl, B);
    assert.equal(player.current, null);
    assert.equal(b.count(PATCH), 0);
    assert.equal(readJson("rekord.next.sessionQueue.default").tracks[0].title, "A 1");
  },

  "Plectr records and the synced settings of one hub stay there": async () => {
    const { b } = twoHubs();
    const { session } = await app();
    const { plectrRecords } = await import("./plectr/persist.svelte.ts");
    plectrRecords.setDifficulty("hard");
    session.setSyncedSetting("libOverviewSort", "plays");
    await tick(3000);
    await Promise.all([session.connectTo(B, "default", ID_B), tick(3000)]);
    assert.notEqual(plectrRecords.difficulty, "hard");
    assert.equal(session.syncedSetting("libOverviewSort"), undefined);
    assert.deepEqual(b.state().settings, {});
    await Promise.all([session.connectTo(A, "default", ID_A), tick(3000)]);
    assert.equal(plectrRecords.difficulty, "hard");
  },
};

await eachInItsOwnApp(import.meta.url, scenarios);
