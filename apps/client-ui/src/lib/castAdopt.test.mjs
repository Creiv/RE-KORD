/**
 * Casting on the real player and controller, with a fake receiver: reopening
 * the app while a Chromecast plays our queue must follow it, not reload it.
 */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { FakeHub, flush, song, sounding, tick } from "../../test-client-harness.mjs";

const LAN = "http://192.168.0.10:7799";
new FakeHub(location.origin, { accounts: { default: [] } });
const { player } = await import("./player.ts");
const { setServerBaseUrl } = await import("./config.ts");
const { castController, registerCastBackend } = await import("./cast/castController.svelte.ts");
const { castStreamUrl, relPathOfCastUrl } = await import("./cast/castMedia.ts");
new FakeHub(LAN, { accounts: { default: [] } });
setServerBaseUrl(LAN);

const IDLE = { session: "available", deviceName: null, player: "idle", idleReason: null, currentTime: 0, duration: 0, mediaUrl: null };
const url = (track, key = "") => `${castStreamUrl(track.rel_path, LAN, { transcodeAvailable: true }).url}${key}`;

/** A receiver: what it plays, and every command it was sent. */
class FakeReceiver {
  id = "fake";
  status = { ...IDLE };
  commands = [];
  listeners = new Set();
  isAvailable = async () => true;
  getStatus = () => this.status;
  subscribe = (fn) => (this.listeners.add(fn), () => this.listeners.delete(fn));
  set(patch) {
    this.status = { ...this.status, ...patch };
    for (const fn of this.listeners) fn(this.status);
  }
  async requestSession() {
    this.set({ session: "connected", deviceName: "Salotto" });
  }
  async endSession() {
    this.set({ ...IDLE });
  }
  async loadMedia(u, _type, meta, opts) {
    this.commands.push(`load ${meta.title} @${opts.startTime} ${opts.autoplay ? "playing" : "paused"}`);
    this.set({ player: opts.autoplay ? "playing" : "paused", idleReason: null, mediaUrl: u, currentTime: opts.startTime, duration: 40 });
  }
  async play() { this.commands.push("play"); this.set({ player: "playing" }); }
  async pause() { this.commands.push("pause"); this.set({ player: "paused" }); }
  async seek(s) { this.commands.push(`seek ${s}`); this.set({ currentTime: s }); }
  async stop() { this.commands.push("stop"); }
}

const songs = [1, 2, 3, 4, 5].map((n) => song(n));
let receiver;

/** The app just opened: its queue restored and paused on song 1 at 12 s. */
beforeEach(async () => {
  if (receiver) {
    await castController.disconnect();
    await tick(500);
  }
  player.clearQueue();
  player.playSequence(songs, 0);
  await tick(300);
  player.pause();
  player.seek(12);
  await tick(300);
  receiver = new FakeReceiver();
  registerCastBackend(receiver);
  await flush();
  assert.equal(castController.available, true);
});

const playing = (track, at, extra = {}) => ({
  session: "connected",
  deviceName: "Salotto",
  player: "playing",
  mediaUrl: url(track),
  currentTime: at,
  duration: 40,
  ...extra,
});

test("a receiver already playing a track of the queue is followed, not reloaded", async () => {
  receiver.set(playing(songs[2], 33));
  await tick(300);
  assert.deepEqual(receiver.commands, []);
  assert.equal(player.current.title, "Song 3");
  assert.equal(player.playing, true);
  assert.equal(player.currentTime, 33);
  assert.equal(sounding(), null, "nothing sounds here");
  // Its commands reach the receiver, and the queue goes on from there.
  player.pause();
  await tick(100);
  assert.equal(player.playing, false);
  await player.toggle();
  await tick(100);
  assert.deepEqual(receiver.commands, ["pause", "play"]);
  receiver.set({ player: "idle", idleReason: "finished" });
  await tick(300);
  assert.equal(receiver.commands.at(-1), "load Song 4 @0 playing");
});

test("the receiver's state may come a moment after the session", async () => {
  receiver.set({ session: "connected", deviceName: "Salotto" });
  await tick(500);
  assert.deepEqual(receiver.commands, [], "nothing pushed on a session joined by itself");
  receiver.set(playing(songs[1], 5, { player: "paused" }));
  await tick(300);
  assert.deepEqual(receiver.commands, []);
  assert.equal(player.current.title, "Song 2");
  assert.equal(player.playing, false);
  assert.equal(player.currentTime, 5);
});

test("a play already counted before the app closed is not counted again", async () => {
  const before = player.playCount(songs[2]);
  receiver.set(playing(songs[2], 30));
  await tick(300);
  receiver.set({ currentTime: 35 });
  await tick(300);
  assert.equal(player.playCount(songs[2]), before);
  // One followed from its first half counts when it gets there, once.
  receiver.set(playing(songs[3], 10));
  await castController.disconnect();
  await tick(300);
  player.pause();
  await tick(300);
  const other = player.playCount(songs[3]);
  receiver.set(playing(songs[3], 10));
  for (const at of [15, 21, 25]) receiver.set({ currentTime: at });
  await tick(300);
  assert.equal(player.playCount(songs[3]), other + 1);
});

test("joined by itself on an idle receiver or on someone else's media: play sends our track", async () => {
  receiver.set({ session: "connected", deviceName: "Salotto" });
  await tick(300);
  await player.toggle();
  await tick(300);
  assert.deepEqual(receiver.commands, ["load Song 1 @12 playing"]);

  await castController.disconnect();
  await tick(300);
  player.pause();
  await tick(300);
  receiver.commands = [];
  receiver.set(playing(songs[1], 50, { mediaUrl: "https://example.org/media/Other/film.mp4" }));
  await tick(300);
  assert.equal(player.current.title, "Song 1");
  assert.equal(player.playing, false);
  assert.deepEqual(receiver.commands, []);
  await player.toggle();
  await tick(300);
  assert.match(receiver.commands.join(), /^load Song 1 @\d+ playing$/);
});

test("connecting from the button hands over the current track, as before", async () => {
  await castController.connect();
  await tick(300);
  assert.deepEqual(receiver.commands, ["load Song 1 @12 paused"]);

  // Music on here: it goes to the receiver, whatever that was playing.
  await castController.disconnect();
  await tick(300);
  await player.play();
  await tick(300);
  receiver.commands = [];
  receiver.requestSession = async () => receiver.set(playing(songs[3], 20));
  await castController.connect();
  await tick(300);
  assert.match(receiver.commands.join(), /^load Song 1 @\d+ playing$/);
  assert.equal(player.current.title, "Song 1");
});

test("a cast URL leads back to its track, whatever the address, key or format", () => {
  for (const rel of ["A/B/01 - Però #1?.mp3", "A/B/02 - x%20y.flac", "ext:pod/3/abc"]) {
    const { url: u } = castStreamUrl(rel, LAN, { transcodeAvailable: true });
    assert.equal(relPathOfCastUrl(u), rel);
    assert.equal(relPathOfCastUrl(`${u}${u.includes("?") ? "&" : "?"}accessKey=abc`), rel);
  }
  for (const other of [null, "", "nope", "https://example.org/film.mp4", `${LAN}/media/`, `${LAN}/media/%E0%A4%A`]) {
    assert.equal(relPathOfCastUrl(other), null, String(other));
  }
});
