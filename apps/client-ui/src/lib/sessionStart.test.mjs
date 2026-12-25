/**
 * What comes back when the app opens, on the real session and player with a fake
 * hub: queue, title and position are there at once from what this device keeps,
 * whatever the hub does, and meet the hub's data when it arrives.
 *
 * Each scenario runs in its own process: an app starts once per page.
 */
import assert from "node:assert/strict";
import {
  FakeAudio,
  FakeHub,
  eachInItsOwnApp,
  flush,
  otherTabWrites,
  readJson,
  song,
  sounding,
  storage,
  tick,
  writeJson,
} from "../../test-client-harness.mjs";

const NOW = Date.now();
const library = (n) => Array.from({ length: n }, (_, i) => song(i + 1));
const rel = (n) => song(n).rel_path;
const QUEUE = "rekord.next.sessionQueue.default";
const POSITION = "rekord.next.sessionPosition.default";
const paths = (list) => list.map((t) => t.rel_path);

/** What the previous run of the app left on this device: song 2 at 12 s. */
function lastSession({ account = "default", at = NOW - 60_000, time = 12 } = {}) {
  storage.setItem("rekord.next.sessionAccountId", account);
  // Titles as they were then: the hub may have better ones now.
  const tracks = [1, 2, 3].map((n) => ({ ...song(n), title: `Kept ${n}` }));
  writeJson(`rekord.next.sessionQueue.${account}`, { version: 1, tracks, currentIndex: 1, updatedAt: at });
  writeJson(`rekord.next.sessionPosition.${account}`, { relPath: rel(2), time, updatedAt: at });
  // Agreed with the hub then: plays made since are told apart from it.
  writeJson(`rekord.next.userStateSync.${account}`, { revision: 1, fields: {} });
}
/** The queue another device left on the hub: song 5 at 20 s. */
function hubQueue(hub, at) {
  const cursor = { currentIndex: 1, relPath: rel(5), time: 20, updatedAt: at };
  hub.state().settings = { queue: { relPaths: [rel(4), rel(5)], ...cursor }, queueCursor: cursor };
}
async function app() {
  const { session } = await import("./session.svelte.ts");
  const { player } = await import("./player.ts");
  session.bindPlayer();
  session.bindWindow();
  return { session, player };
}
const PATCH = "PATCH /api/v1/user-state";

const scenarios = {
  "a large catalog on a slow link: queue, title and position at once, then the hub's titles": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(10_000) } });
    hub.delay = (path) => (path.includes("tracks-page") ? 350 : 20);
    lastSession();
    const { session, player } = await app();
    void session.bootstrap();
    await flush();
    assert.equal(player.current?.title, "Kept 2");
    assert.equal(player.index, 1);
    assert.equal(player.currentTime, 12);
    assert.equal(player.playing, false);
    assert.equal(hub.count("GET /api/v1/library/tracks-page"), 0, "before the catalog is even asked");
    await tick(6000);
    assert.equal(session.catalogTracks.length, 10_000);
    assert.equal(player.current.title, "Song 2");
    assert.equal(player.currentTime, 12);
    assert.deepEqual(paths(player.queue), [rel(1), rel(2), rel(3)]);
    assert.equal(FakeAudio.requested.length, 1, "the file is asked once");
    assert.equal(hub.count(PATCH), 0, "nothing was done here: nothing to send");
    assert.equal(readJson(QUEUE).updatedAt, NOW - 60_000, "nor is it a newer queue");
  },

  "on the page that asks for the hub nothing is asked of the page's own address": async () => {
    const page = new FakeHub(location.origin);
    const { session } = await app();
    for (const e of ["pageshow", "online", "offline", "focus"]) dispatchEvent(new Event(e));
    await tick(5000);
    assert.deepEqual(page.calls, []);
    assert.equal(session.hubDown, false);
  },

  "the queue is there before the address of the hub is settled, without asking it anything": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(5) } });
    lastSession();
    const { session, player } = await app();
    session.restoreOnDevice();
    assert.equal(player.current?.title, "Kept 2");
    assert.equal(player.currentTime, 12);
    await flush();
    assert.deepEqual([hub.calls.length, FakeAudio.requested.length], [0, 0]);
    // Play from the car or the lock screen, right then.
    void player.play();
    await tick(300);
    assert.equal(sounding()?.currentTime, 12);
    void session.bootstrap();
    await tick(2000);
    assert.equal(sounding()?.currentTime, 12, "the start does not touch what sounds");
    assert.equal(FakeAudio.requested.length, 1);
  },

  "hub unreachable: the title is there, play waits for the hub and starts when it is back": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(5) } });
    hub.down = true;
    lastSession();
    const { session, player } = await app();
    // No answer from the hub for the file either.
    const load = FakeAudio.prototype.load;
    const fail = (el) => queueMicrotask(() => { el.error = { code: 4 }; el.fire("error"); });
    const src = Object.getOwnPropertyDescriptor(FakeAudio.prototype, "src");
    Object.defineProperty(FakeAudio.prototype, "src", {
      ...src,
      set(v) { src.set.call(this, v); if (hub.down) fail(this); else this.error = null; },
    });
    FakeAudio.prototype.load = function () { load.call(this); if (hub.down && this._src) fail(this); };
    void session.bootstrap();
    await flush();
    assert.equal(player.current?.title, "Kept 2");
    await tick(5000);
    assert.equal(session.hubOffline, true);
    assert.equal(player.current.title, "Kept 2", "not skipped");
    void player.play();
    await tick(1000);
    assert.equal(player.playing, false);
    hub.down = false;
    await tick(40_000);
    assert.equal(sounding()?.path().includes("00002"), true);
    assert.equal(sounding().currentTime, 12);
    assert.equal(player.current.title, "Song 2");
  },

  "a newer queue left by another device takes its place while nothing was touched here": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hub.delay = () => 300;
    hubQueue(hub, NOW - 1000);
    lastSession();
    const { session, player } = await app();
    void session.bootstrap();
    await flush();
    assert.equal(player.current?.title, "Kept 2");
    // The page goes to the background meanwhile: that is no news about the queue.
    dispatchEvent(new Event("pagehide"));
    assert.equal(readJson(POSITION).updatedAt, NOW - 60_000);
    await tick(4000);
    assert.deepEqual(paths(player.queue), [rel(4), rel(5)]);
    assert.equal(player.current.title, "Song 5");
    assert.equal(player.currentTime, 20);
    assert.equal(player.playing, false);
    assert.equal(hub.count(PATCH), 0);
  },

  "an older one on the hub does not": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hubQueue(hub, NOW - 3_600_000);
    lastSession();
    const { session, player } = await app();
    void session.bootstrap();
    await tick(4000);
    assert.equal(player.current.title, "Song 2");
    assert.equal(player.currentTime, 12);
  },

  "played before the hub answered: it goes on, and becomes the account's queue": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hub.delay = () => 600;
    hubQueue(hub, NOW - 1000);
    lastSession();
    const { session, player } = await app();
    void session.bootstrap();
    await flush();
    void player.play();
    await tick(200);
    const deck = sounding();
    assert.equal(deck.currentTime, 12);
    await tick(6000);
    assert.equal(sounding(), deck);
    assert.equal(player.current.title, "Song 2");
    assert.equal(FakeAudio.requested.filter((u) => u.includes("00002")).length, 1);
    assert.deepEqual(hub.state().settings.queue.relPaths, [rel(1), rel(2), rel(3)]);
    assert.equal(hub.state().settings.queueCursor.relPath, rel(2));
    assert.ok(hub.state().settings.queue.updatedAt > NOW - 1000);
  },

  "a queue changed before the hub answered is kept and sent": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hub.delay = () => 300;
    hubQueue(hub, NOW - 1000);
    lastSession();
    const { session, player } = await app();
    void session.bootstrap();
    await flush();
    player.removeFromQueue(0);
    await tick(4000);
    assert.deepEqual(paths(player.queue), [rel(2), rel(3)]);
    assert.deepEqual(hub.state().settings.queue.relPaths, [rel(2), rel(3)]);
  },

  "the hub comes back after minutes, with a newer queue": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hubQueue(hub, NOW - 1000);
    hub.down = true;
    lastSession();
    const { session, player } = await app();
    void session.bootstrap();
    await tick(150_000, 1000);
    assert.equal(player.current.title, "Kept 2");
    hub.down = false;
    await tick(60_000, 500);
    assert.equal(player.current.title, "Song 5");
    assert.equal(player.currentTime, 20);
  },

  "nothing kept on this device: the hub's queue, also when it comes back late": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hubQueue(hub, NOW - 1000);
    hub.down = true;
    storage.setItem("rekord.next.sessionAccountId", "default");
    const { session, player } = await app();
    void session.bootstrap();
    await tick(150_000, 1000);
    assert.equal(player.current, null);
    hub.down = false;
    await tick(60_000, 500);
    assert.equal(player.current?.title, "Song 5");
  },

  "the account of this device is gone from the hub: its queue does not stay": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hub.delay = () => 100;
    lastSession({ account: "gone" });
    const { session, player } = await app();
    void session.bootstrap();
    await flush();
    assert.equal(player.current?.title, "Kept 2");
    await tick(5000);
    assert.equal(session.activeAccountId, "default");
    assert.equal(player.current, null);
    assert.equal(hub.state().settings.queue, undefined);
    assert.equal(readJson("rekord.next.sessionQueue.gone").tracks.length, 3);
  },

  "the file of the kept track is gone: no skipping by itself, the hub's newer queue still comes": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hub.delay = () => 500;
    hubQueue(hub, NOW - 1000);
    lastSession();
    const { session, player } = await app();
    void session.bootstrap();
    await flush();
    const deck = FakeAudio.all.find((a) => a._src);
    deck.error = { code: 2 };
    deck.fire("error");
    deck.fire("error");
    await tick(700);
    for (let i = 0; i < 6; i++) {
      deck.error = { code: 4 };
      deck.fire("error");
      await tick(100);
    }
    assert.equal(player.current.rel_path, rel(2));
    await tick(6000);
    assert.equal(player.current.title, "Song 5");
  },

  "the shell played while the app was closed: on from there, whatever the hub's queue": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hub.delay = () => 300;
    hubQueue(hub, NOW - 1000);
    lastSession();
    const { session, player } = await app();
    session.restoreOnDevice();
    const detail = { path: rel(3), time: 25, playing: true, played: [rel(2)] };
    dispatchEvent(new CustomEvent("rekord:standby", { detail }));
    void session.bootstrap();
    await tick(6000);
    assert.equal(player.current.title, "Song 3");
    assert.equal(sounding()?.currentTime, 25);
    // Song 3 passed its half too, a moment ago: the shell had not counted it yet.
    assert.deepEqual(hub.state().playCounts, { [rel(2)]: 1, [rel(3)]: 1 });
    assert.equal(hub.state().settings.queueCursor.relPath, rel(3));
  },

  "reopened past the half of a track: its play was counted when it got there": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hub.write("default", { playCounts: { [rel(2)]: 1 } });
    lastSession({ time: 30 });
    const { session, player } = await app();
    session.restoreOnDevice();
    void session.bootstrap();
    await tick(6000);
    assert.equal(player.currentTime, 30);
    void player.toggle();
    await tick(500);
    sounding().currentTime = 34;
    await tick(3000);
    assert.deepEqual(hub.state().playCounts, { [rel(2)]: 1 });
    // From the start again: another listen.
    player.seek(1);
    await tick(300);
    sounding().currentTime = 21;
    await tick(3000);
    assert.deepEqual(hub.state().playCounts, { [rel(2)]: 2 });
  },

  "the shell went on with a track counted here, then with one it counted itself": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6) } });
    hub.write("default", { playCounts: { [rel(2)]: 1 } });
    lastSession({ time: 30 });
    const { session, player } = await app();
    session.restoreOnDevice();
    const detail = { path: rel(3), time: 25, playing: true, played: [rel(2), rel(3)] };
    dispatchEvent(new CustomEvent("rekord:standby", { detail }));
    void session.bootstrap();
    await tick(6000);
    assert.equal(player.current.title, "Song 3");
    assert.deepEqual(hub.state().playCounts, { [rel(2)]: 1, [rel(3)]: 1 });
  },

  "another tab changes account before this one has started": async () => {
    const hub = new FakeHub(location.origin, { accounts: { default: library(6), second: library(6) } });
    hub.delay = () => 200;
    lastSession();
    const { session, player } = await app();
    session.restoreOnDevice();
    otherTabWrites("rekord.next.sessionAccountId", "second");
    void session.bootstrap();
    await tick(5000);
    assert.equal(session.activeAccountId, "second");
    assert.equal(player.current, null);
    assert.equal(readJson(QUEUE).tracks.length, 3);
    assert.equal(storage.getItem("rekord.next.sessionQueue.second"), null);
  },
};

await eachInItsOwnApp(import.meta.url, scenarios);
