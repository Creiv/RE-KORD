/** Lyrics of a track when lists carry only their kind (hub ≥ 6.0, `lyrics=0`). */
import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { LyricsFollower, trackLyricsKind, wordsMissing } from "./trackLyrics.ts";

const LRC = "[00:01.00] one\n[00:02.00] two";
let paths = 0;
const track = (more = {}) => {
  paths += 1;
  return { id: paths, rel_path: `A/B/${paths}.mp3`, updated_at: "t1", ...more };
};
const settled = async () => {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
};

/** A follower on a hub that has `words`, by path. */
function follower(words) {
  const seen = { asked: [], shown: [], fail: 0 };
  const load = async (id) => {
    seen.asked.push(id);
    if (seen.fail > 0) {
      seen.fail -= 1;
      throw new Error("unreachable");
    }
    return { id, ...words[id] };
  };
  return { seen, f: new LyricsFollower(load, (w) => seen.shown.push(w)) };
}

test("the kind comes from the words, else from the hub", () => {
  assert.equal(trackLyricsKind(track({ lyrics: LRC })), "lrc");
  assert.equal(trackLyricsKind(track({ lyrics: "la la", lyrics_kind: "lrc" })), "plain");
  assert.equal(trackLyricsKind(track({ lyrics_kind: "lrc" })), "lrc");
  assert.equal(trackLyricsKind(track({ lyrics: null })), "off");
  assert.equal(trackLyricsKind(null), "off");
});

test("words are missing when the hub has some, or did not say", () => {
  assert.equal(wordsMissing(track({ lyrics: null, lyrics_kind: "lrc" })), true);
  assert.equal(wordsMissing(track({ lyrics_kind: "off" })), false);
  assert.equal(wordsMissing(track({ lyrics: LRC, lyrics_kind: "lrc" })), false);
  // A queue saved by an older version: nobody knows.
  assert.equal(wordsMissing(track()), true);
  // Hub before 6.0, track edited to have none.
  assert.equal(wordsMissing(track({ lyrics: null })), false);
  assert.equal(wordsMissing(track({ rel_path: "ext:pod/1/a" })), false);
});

test("the playing track's words are read once, the others' never", async () => {
  const a = track({ lyrics_kind: "lrc" });
  const b = track({ lyrics_kind: "off" });
  const { seen, f } = follower({ [a.id]: { rel_path: a.rel_path, lyrics: LRC } });
  f.follow(a);
  f.follow({ ...a, title: "New title" });
  await settled();
  f.follow(a);
  f.follow(b);
  assert.deepEqual(seen.asked, [a.id]);
  assert.deepEqual(seen.shown, ["", LRC, "", ""]);
  // Back on the first: from memory.
  f.follow(a);
  assert.deepEqual(seen.asked, [a.id]);
  assert.equal(seen.shown.at(-1), LRC);
});

test("a hub that sends the words is not asked", () => {
  const { seen, f } = follower({});
  f.follow(track({ lyrics: LRC }));
  assert.deepEqual(seen.asked, []);
  assert.equal(seen.shown.at(-1), LRC);
});

test("a late answer never lands on the next track", async () => {
  const a = track({ lyrics_kind: "plain" });
  const { seen, f } = follower({ [a.id]: { rel_path: a.rel_path, lyrics: "words of a" } });
  f.follow(a);
  f.follow(track({ lyrics_kind: "off" }));
  await settled();
  assert.ok(!seen.shown.includes("words of a"));
});

test("words changed elsewhere are read again, the old ones stay meanwhile", async () => {
  const a = track({ lyrics_kind: "lrc" });
  const hub = { [a.id]: { rel_path: a.rel_path, lyrics: LRC } };
  const { seen, f } = follower(hub);
  f.follow(a);
  await settled();
  hub[a.id].lyrics = "[00:01.00] better";
  f.follow({ ...a, updated_at: "t2" });
  assert.equal(seen.shown.at(-1), LRC);
  await settled();
  assert.equal(seen.shown.at(-1), "[00:01.00] better");
});

test("a failed read is tried again, by itself and when the hub is back", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const a = track({ lyrics_kind: "lrc" });
    const { seen, f } = follower({ [a.id]: { rel_path: a.rel_path, lyrics: LRC } });
    seen.fail = 2;
    f.follow(a);
    await settled();
    mock.timers.tick(4_000);
    await settled();
    assert.equal(seen.asked.length, 2);
    f.follow(a);
    await settled();
    assert.equal(seen.shown.at(-1), LRC);
    mock.timers.tick(60_000);
    await settled();
    assert.equal(seen.asked.length, 3);
  } finally {
    mock.timers.reset();
  }
});

test("an id that is another song's now gives no words", async () => {
  const a = track();
  const { seen, f } = follower({ [a.id]: { rel_path: "Other/Song.mp3", lyrics: LRC } });
  f.follow(a);
  await settled();
  assert.equal(seen.shown.at(-1), "");
});
