/**
 * The address a track is loaded from changes while it plays: a new access key,
 * the same hub reached another way. The music goes on, and so does the player.
 */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { FakeAudio, FakeHub, song, sounding, tick } from "../../test-client-harness.mjs";

const LAN = location.origin;
const library = [1, 2, 3].map((n) => song(n));
new FakeHub(LAN, { hubId: "a".repeat(32), accounts: { default: library } });

const { session } = await import("./session.svelte.ts");
const { player } = await import("./player.ts");
const { clearAccessKey, setAccessKey } = await import("./accessKey.ts");
session.bindPlayer();
session.bindWindow();
void session.bootstrap();
await tick(1500);

async function playTo(seconds) {
  const el = sounding();
  el.currentTime = seconds;
  el.fire("timeupdate");
  await tick(100);
}

beforeEach(async () => {
  clearAccessKey(LAN);
  player.playTracks(library, 0);
  await tick(500);
  await playTo(5);
});

test("a new access key: the track that sounds goes on, and the next one starts with the key", async () => {
  const deck = sounding();
  FakeAudio.requested = [];
  setAccessKey(LAN, "k".repeat(40));
  await playTo(9);
  assert.equal(player.currentTime, 9, "the timeline moves");
  assert.equal(sounding(), deck);
  assert.equal(player.getAudioForTrack(library[0].rel_path), deck);
  deck.pause();
  deck.ended = true;
  deck.fire("ended");
  await tick(500);
  assert.equal(player.current.title, "Song 2");
  assert.ok(FakeAudio.requested.every((u) => u.includes("accessKey=kkk")), FakeAudio.requested.join());
});

test("the old key is refused in the middle of the track: on from there with the new one", async () => {
  setAccessKey(LAN, "k".repeat(40));
  FakeAudio.requested = [];
  const deck = sounding();
  deck.error = { code: 4 };
  deck.fire("error");
  await tick(500);
  assert.equal(player.current.title, "Song 1");
  assert.equal(sounding()?.currentTime, 5);
  assert.equal(FakeAudio.requested.length, 1);
  assert.ok(FakeAudio.requested[0].startsWith("/media/") && FakeAudio.requested[0].includes("accessKey=kkk"));
});
