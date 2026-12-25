/**
 * Plectr records are kept by path: they go with a file renamed or moved on the
 * hub's disk, on every device, and none of them brings the old path back.
 */
import assert from "node:assert/strict";
import { test } from "node:test";
import { mergePlectrStores, normalizePlectrStore, resetPlectrStore } from "./records.ts";
import { RecordMoves, joinPlectrStores, movePlectrRecords, recordsWithoutTrack } from "./recordMoves.ts";

const best = (score, day, extra = {}) => ({
  score,
  grade: "B",
  accuracy: 0.8,
  maxCombo: 3,
  hits: 5,
  misses: 0,
  updatedAt: `2026-01-${String(day).padStart(2, "0")}T00:00:00.000Z`,
  ...extra,
});
const easy = (score, day) => best(score, day, { difficulty: "easy" });
const hard = (score, day) => best(score, day, { difficulty: "hard" });
const store = (byDifficulty, extra = {}) =>
  normalizePlectrStore({
    version: 2,
    bests: Object.fromEntries(
      Object.entries(byDifficulty).map(([path, levels]) => [
        path,
        Object.values(levels).reduce((a, b) => (b.score > a.score ? b : a)),
      ]),
    ),
    byDifficulty,
    runs: 2,
    ...extra,
  });
const moves = new Map([["old.mp3", "new.mp3"]]);

test("records take the new path", () => {
  const before = store({ "old.mp3": { easy: easy(10, 1) }, "else.mp3": { easy: easy(5, 1) } });
  const after = movePlectrRecords(before, moves);
  assert.deepEqual(after, store({ "new.mp3": { easy: easy(10, 1) }, "else.mp3": { easy: easy(5, 1) } }));
  assert.equal(movePlectrRecords(after, moves), after, "nothing to move: the same store");
  assert.equal(movePlectrRecords(before, new Map()), before);
});

test("records on both paths are joined, best per level", () => {
  const both = store({
    "old.mp3": { easy: easy(10, 1), hard: hard(90, 1) },
    "new.mp3": { easy: easy(20, 2) },
  });
  both.byDifficulty["old.mp3"].easy.fc = true;
  const after = movePlectrRecords(both, moves);
  assert.deepEqual(Object.keys(after.byDifficulty), ["new.mp3"]);
  assert.deepEqual(after.byDifficulty["new.mp3"], {
    easy: { ...easy(20, 2), fc: true },
    hard: hard(90, 1),
  });
  assert.equal(after.bests["new.mp3"].score, 90);
});

test("a record under the old name of the loose tracks' folder goes too", () => {
  const after = movePlectrRecords(
    store({ "Art/Tracce/a.mp3": { easy: easy(10, 1) } }),
    new Map([["Art/Tracks/a.mp3", "Art/Album/a.mp3"]]),
  );
  assert.deepEqual(Object.keys(after.bests), ["Art/Album/a.mp3"]);
});

test("a record from before a reset never hides one from after it", () => {
  const reset = resetPlectrStore(store({}), new Date("2026-01-10T00:00:00.000Z"));
  const fresh = { ...store({ "new.mp3": { easy: easy(5, 11) } }), resetAt: reset.resetAt };
  const stale = store({ "new.mp3": { easy: easy(900, 1) } });
  for (const merged of [mergePlectrStores(fresh, stale), mergePlectrStores(stale, fresh)]) {
    assert.equal(merged.byDifficulty["new.mp3"]?.easy.score, 5);
    assert.equal(merged.bests["new.mp3"]?.score, 5);
  }
  const both = { ...fresh, byDifficulty: { ...fresh.byDifficulty, "old.mp3": { easy: easy(900, 1) } } };
  assert.equal(movePlectrRecords(both, moves).byDifficulty["new.mp3"].easy.score, 5);
});

test("a device that was closed does not bring the old path back", () => {
  const mirror = store({ "old.mp3": { easy: easy(10, 1) } });
  const hub = JSON.parse(JSON.stringify(store({ "new.mp3": { easy: easy(10, 1) } })));
  assert.equal(joinPlectrStores(hub, mirror, moves), hub, "nothing of its own: nothing to push");

  const played = store({ "old.mp3": { easy: easy(30, 3) } });
  const joined = joinPlectrStores(hub, played, moves);
  assert.deepEqual(Object.keys(joined.bests), ["new.mp3"]);
  assert.equal(joined.bests["new.mp3"].score, 30, "played offline, before it knew");
});

test("an older client that puts the old path back is not fought over it", () => {
  const mirror = store({ "new.mp3": { easy: easy(10, 1) } });
  const hub = JSON.parse(
    JSON.stringify(store({ "new.mp3": { easy: easy(10, 1) }, "old.mp3": { easy: easy(10, 1) } })),
  );
  assert.equal(joinPlectrStores(hub, mirror, moves), hub, "pushed, it would come back for ever");
  assert.deepEqual(Object.keys(movePlectrRecords(normalizePlectrStore(hub), moves).bests), ["new.mp3"]);
});

test("only records without a track are looked for", () => {
  const s = store({
    "a.mp3": { easy: easy(1, 1) },
    "gone.mp3": { easy: easy(1, 1) },
    "Art/Tracce/b.mp3": { easy: easy(1, 1) },
  });
  const catalog = new Set(["a.mp3", "Art/Tracks/b.mp3"]);
  assert.deepEqual(recordsWithoutTrack(s, (p) => catalog.has(p)), ["gone.mp3"]);
});

test("the hub is asked once for each path, again after an error", async () => {
  const asked = [];
  let answer = () => ({});
  const known = new RecordMoves(async (paths) => {
    asked.push(paths);
    return answer();
  });
  const none = () => false;
  assert.equal(await known.find(["gone.mp3", "old.mp3"], none), false);
  assert.equal(await known.find(["gone.mp3", "old.mp3"], none), false);
  assert.deepEqual(asked, [["gone.mp3", "old.mp3"]]);

  answer = () => {
    throw new Error("offline");
  };
  await assert.rejects(known.find(["b.mp3"], none));
  answer = () => ({ "b.mp3": "c.mp3" });
  assert.equal(await known.find(["b.mp3"], none), true);
  assert.deepEqual([...known.all], [["b.mp3", "c.mp3"]]);

  // Moved again: the first path leads to the last place.
  answer = () => ({ "c.mp3": "d.mp3" });
  assert.equal(await known.find(["c.mp3"], none), true);
  assert.deepEqual([...known.all], [["b.mp3", "d.mp3"], ["c.mp3", "d.mp3"]]);

  // Another file is called b.mp3 now: what is recorded there is its own.
  assert.equal(await known.find([], (p) => p === "b.mp3"), false);
  assert.deepEqual([...known.all], [["c.mp3", "d.mp3"]]);
  answer = () => ({ "b.mp3": "e.mp3" });
  assert.equal(await known.find(["b.mp3"], none), true, "it left in its turn");
});
