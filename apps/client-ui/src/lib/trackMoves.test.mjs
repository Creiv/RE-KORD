/** Which tracks the hub moved, and everything kept by path that follows them. */
import assert from "node:assert/strict";
import { test } from "node:test";

const { movedUserFields, movedValue, movesAhead, pathNow, trackMoves } = await import("./trackMoves.ts");

const row = (id, rel_path, title = `T${id}`, duration_ms = 100_000 + id) => ({ id, rel_path, title, duration_ms });
const none = () => false;

test("a track with the same id under a new path has moved", () => {
  const known = [row(1, "A/1.mp3"), row(2, "A/2.mp3")];
  const moves = trackMoves(known, [row(1, "B/1.mp3")], (p) => p === "A/1.mp3");
  assert.deepEqual([...moves], [["A/1.mp3", "B/1.mp3"]]);
  // Tags rewritten on the way: the title or the exact length still says it is the same.
  assert.equal(trackMoves(known, [row(1, "B/1.mp3", " t1", 100_900)], () => true).size, 1);
  assert.equal(trackMoves(known, [row(1, "B/1.mp3", "Other title")], () => true).size, 1);
});

test("a new file that got the id of a deleted one has not", () => {
  const known = [row(9, "A/9.mp3")];
  assert.equal(trackMoves(known, [row(9, "Z/new.mp3", "New", 5_000)], () => true).size, 0);
  assert.equal(trackMoves(known, [row(9, "Z/new.mp3", "New", 100_500)], () => true).size, 0);
  assert.equal(trackMoves(known, [row(9, "A/9.mp3", "Retagged")], none).size, 0);
  // The old path is still in the catalog: a different file.
  assert.equal(trackMoves(known, [row(9, "Z/9.mp3")], none).size, 0);
});

test("two files that swapped names, and copies held under an even older path", () => {
  const moves = trackMoves([row(1, "a.mp3"), row(2, "b.mp3")], [row(1, "b.mp3"), row(2, "a.mp3")], none);
  assert.deepEqual([...moves], [["a.mp3", "b.mp3"], ["b.mp3", "a.mp3"]]);
  const old = trackMoves([row(1, "1.mp3"), row(1, "0.mp3")], [row(1, "2.mp3")], () => true);
  assert.deepEqual([...old], [["1.mp3", "2.mp3"], ["0.mp3", "2.mp3"]]);
});

const fields = (over) => ({
  playCounts: {},
  recentRelPaths: [],
  trackMoods: {},
  excludedRelPaths: [],
  excludedAlbumIds: [],
  ...over,
});

test("the path a song has now, by its id if it is the same song", () => {
  const now = [row(1, "A/2.mp3"), row(2, "A/1.mp3")];
  assert.equal(pathNow(row(1, "A/1.mp3"), now), "A/2.mp3");
  assert.equal(pathNow(row(2, "A/2.mp3", "Gone", 5_000), now), null, "its id was given out again");
  assert.equal(pathNow(row(3, "A/1.mp3"), now), null);
});

test("what an account keeps by path follows; plays on both paths add up", () => {
  const moves = new Map([["a", "b"], ["c", "d"]]);
  const f = fields({
    playCounts: { a: 3, b: 2, x: 1 },
    recentRelPaths: ["a", "x", "b"],
    trackMoods: { c: ["calm"] },
    excludedRelPaths: ["c"],
  });
  const next = movedUserFields(f, moves);
  assert.deepEqual(next.playCounts, { b: 5, x: 1 });
  assert.deepEqual(next.recentRelPaths, ["b", "x"]);
  assert.deepEqual(next.trackMoods, { d: ["calm"] });
  assert.deepEqual(next.excludedRelPaths, ["d"]);
  assert.equal(movedUserFields(next, moves), next, "nothing left: the same object");
});

test("two names swapped keep their own counts", () => {
  const moves = new Map([["a", "b"], ["b", "a"]]);
  assert.deepEqual(movedUserFields(fields({ playCounts: { a: 3, b: 2 } }), moves).playCounts, { a: 2, b: 3 });
});

test("moves the hub has yet to make are told from plays counted late on the old path", () => {
  const moves = new Map([["a", "b"], ["c", "d"], ["e", "f"]]);
  const ahead = movesAhead(fields({ playCounts: { a: 1, c: 1, d: 4 } }), moves);
  assert.deepEqual([...ahead], [["a", "b"]]);
});

test("paths inside a synced setting", () => {
  const moves = new Map([["a", "b"]]);
  const queue = { relPaths: ["a", "x"], currentIndex: 0, relPath: "a", time: 3 };
  assert.deepEqual(movedValue(queue, moves), { relPaths: ["b", "x"], currentIndex: 0, relPath: "b", time: 3 });
  const other = { relPaths: ["x"], relPath: null };
  assert.equal(movedValue(other, moves), other);
});
