/**
 * What is pressed while a track is still loading and the previous one goes on
 * sounding (far from home, a slow disk), on the real player: the track shown is
 * always the one that ends up playing.
 */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { FakeAudio, decksWith, hung, song, sounding, tick } from "../../test-client-harness.mjs";

const { player } = await import("./player.ts");
const { loadUserPrefs } = await import("./userPrefs.ts");
const list = [1, 2, 3, 4, 5].map((n) => song(n));

const at = async (t) => {
  const el = sounding();
  el.currentTime = t;
  el.fire("timeupdate");
  await tick(100);
};
/** The hub answers for everything that was waiting. */
const answered = async () => {
  hung.clear();
  for (const el of FakeAudio.all) if (el.getAttribute("src") && el.readyState === 0) el.answer();
  await tick(500);
};
const plays = (title) => {
  assert.equal(player.current?.title, title);
  assert.equal(player.playing, true);
  assert.ok(sounding(), "something sounds");
  assert.ok(sounding().path().includes(title), `${title} is shown, ${sounding().path()} plays`);
};

beforeEach(async () => {
  hung.clear();
  player.clearQueue();
  player.applyCrossfadeSec(0);
  while (player.repeat !== "off") player.cycleRepeat();
  player.playTracks(list, 0);
  await tick(500);
  plays("Song 1");
});

test("previous, on a track that has not started: the one before it", async () => {
  await at(20);
  hung.add("Song 4");
  player.playQueueIndex(3);
  await tick(500);
  void player.prev();
  await answered();
  plays("Song 3");
});

test("next, on the last track while it loads, does not lose it", async () => {
  hung.add("Song 5");
  player.playQueueIndex(4);
  await tick(500);
  void player.next();
  await answered();
  plays("Song 5");
});

test("play, on a track being loaded paused, plays that one and not the previous", async () => {
  hung.add("Song 2");
  await at(5);
  player.pause();
  await tick(100);
  player.removeFromQueue(0);
  await tick(100);
  void player.play();
  await tick(100);
  assert.equal(decksWith("Song 1").some((el) => !el.paused), false);
  await answered();
  plays("Song 2");
});

test("the same track again near its end: not the next one under its name, nor a play for what was over", async () => {
  await at(5);
  await at(33);
  hung.add("Song 1");
  const plays1 = () => loadUserPrefs().playCounts[list[0].rel_path];
  const before = plays1();
  assert.ok(before >= 1);
  player.playTracks(list, 0);
  await tick(100);
  await at(34);
  assert.equal(player.currentTime, 0);
  await answered();
  plays("Song 1");
  assert.equal(sounding().currentTime, 0);
  assert.equal(plays1(), before);
});

test("repeat one, chosen while the next track fades in, repeats that one", async () => {
  player.applyCrossfadeSec(3);
  await at(37.5);
  assert.equal(FakeAudio.all.filter((el) => !el.paused).length, 2);
  player.cycleRepeat();
  player.cycleRepeat();
  assert.equal(player.repeat, "one");
  await tick(4000);
  plays("Song 2");
  assert.equal(sounding().loop, true);
});
