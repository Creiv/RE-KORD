/**
 * What this device keeps of the Plectr records and what of it goes to the hub.
 * The hub's copy follows the files renamed on its disk; a copy here from before
 * that must never go back over it, and what the hub never had must not be lost.
 */
import assert from "node:assert/strict";
import { test } from "node:test";
import { applyRunToStore, emptyPlectrStore, normalizePlectrStore, resetPlectrStore } from "./records.ts";
import {
  addRun,
  mirrorJson,
  nothingUnsent,
  parseMirror,
  stillUnsent,
  takeHubCopy,
  withUnsent,
} from "./recordSync.ts";

const NONE = new Map();
const at = (day) => `2026-01-${String(day).padStart(2, "0")}T00:00:00.000Z`;
const best = (score, day, extra = {}) => ({
  score, grade: "B", accuracy: 0.8, maxCombo: 3, hits: 5, misses: 0,
  ...(day ? { updatedAt: at(day) } : {}), difficulty: "easy", ...extra,
});
/** `{ path: [score, day] }`, one level each. */
const store = (records, extra = {}) => {
  const bests = Object.fromEntries(Object.entries(records).map(([p, r]) => [p, best(...r)]));
  const byDifficulty = Object.fromEntries(Object.entries(bests).map(([p, b]) => [p, { [b.difficulty]: b }]));
  return normalizePlectrStore({ version: 2, bests, byDifficulty, runs: 2, ...extra });
};
const viaHub = (value) => JSON.parse(JSON.stringify(value));
const scores = (s) => Object.fromEntries(Object.entries(s.bests).map(([p, b]) => [p, b.score]).sort());
const sent = (s) => ({ store: s, unsent: null, old: false });
/** As versions 5.x left it. */
const from5 = (s) => parseMirror(viaHub(s));
const result = (score, extra = {}) => ({
  score, grade: "A", accuracy: 0.9, maxCombo: 9, hits: 9, misses: 1, ...extra,
});
/** A run played here, saved as `persist.svelte.ts` does. */
const play = (mirror, path, score, day, opts = {}) => {
  const { store: before, unsent } = mirror;
  const { store: after } = applyRunToStore(before, path, result(score), "easy", new Date(at(day)), opts);
  const mine = addRun(unsent ?? nothingUnsent(before), before, after, path, "easy");
  return { store: withUnsent(before, mine), unsent: mine, old: false };
};

for (const [name, mirrorOf] of [["this version's", sent], ["a 5.x", from5]]) {
  test(`tracks renumbered by one keep their own records, with ${name} mirror`, () => {
    const mirror = mirrorOf(store({ "A/01": [100, 1], "A/02": [900, 2] }));
    const hub = store({ "A/02": [100, 1], "A/03": [900, 2] });
    // What the hub says of moved files: a path the catalog has now is left out.
    const next = takeHubCopy(mirror, viaHub(mirror.store), viaHub(hub), new Map([["A/01", "A/02"]]));
    assert.deepEqual(next, sent(hub));
  });

  test(`two names swapped, with ${name} mirror`, () => {
    const mirror = mirrorOf(store({ "A/01": [100, 1], "A/02": [900, 2] }));
    const hub = store({ "A/01": [900, 2], "A/02": [100, 1] });
    assert.deepEqual(takeHubCopy(mirror, viaHub(mirror.store), viaHub(hub), NONE), sent(hub));
    // A device whose synced copy did not fit in the storage.
    assert.deepEqual(takeHubCopy(mirror, undefined, viaHub(hub), NONE), sent(hub));
  });
}

test("only the run made here is added to the hub's copy, wherever the others are now", () => {
  const mirror = play(sent(store({ "A/01": [100, 1], "A/02": [900, 2] })), "A/05", 300, 5);
  const hub = store({ "A/01": [900, 2], "A/02": [100, 1] });
  const next = takeHubCopy(mirror, undefined, viaHub(hub), NONE);
  assert.deepEqual(scores(next.store), { "A/01": 900, "A/02": 100, "A/05": 300 });
  assert.deepEqual(scores(next.unsent.records), { "A/05": 300 });
  assert.equal(next.store.runs, 3);
  // Once the hub has it, there is nothing left to say.
  assert.equal(stillUnsent(next.unsent, normalizePlectrStore(viaHub(next.store))), null);
});

test("a run made here goes under the path of now", () => {
  const mirror = play(sent(store({})), "A/01", 300, 5);
  const next = takeHubCopy(mirror, undefined, viaHub(store({})), new Map([["A/01", "B/01"]]));
  assert.deepEqual(scores(next.store), { "B/01": 300 });
  assert.deepEqual(scores(next.unsent.records), { "B/01": 300 });
});

test("a run the hub took without its answer arriving is not sent again under the old name", () => {
  const mirror = play(sent(store({ "A/01": [100, 1], "A/02": [900, 2] })), "A/02", 950, 5);
  const run = mirror.store.bests["A/02"];
  const hub = normalizePlectrStore({
    ...mirror.store,
    bests: { "A/01": run, "A/02": best(100, 1) },
    byDifficulty: { "A/01": { easy: run }, "A/02": { easy: best(100, 1) } },
  });
  assert.deepEqual(takeHubCopy(mirror, undefined, viaHub(hub), NONE), sent(hub));
});

test("a run that is no record leaves only the counters, a full combo its mark", () => {
  const before = sent(store({ "A/01": [900, 1] }));
  const worse = play(before, "A/01", 50, 5);
  assert.deepEqual(worse.unsent.records.bests, {});
  assert.deepEqual(worse.unsent.records.byDifficulty, {});
  assert.equal(worse.unsent.records.runs, 3);

  // Swapped meanwhile: the mark goes to the record it is about.
  const combo = play(before, "A/01", 50, 5, { fc: true });
  const hub = store({ "A/02": [900, 1], "A/01": [700, 2] });
  const next = takeHubCopy(combo, undefined, viaHub(hub), NONE);
  assert.deepEqual(scores(next.store), { "A/01": 700, "A/02": 900 });
  assert.equal(next.store.byDifficulty["A/02"].easy.fc, true);
  assert.equal(next.store.byDifficulty["A/01"].easy.fc, undefined);
});

test("5.x mirror: what never reached the hub is joined, once", () => {
  // Day 2 is the newest the hub knows of: 7 was played with the hub away.
  const mirror = from5(store({ "A/01": [100, 1], "A/02": [900, 2], "A/07": [400, 7] }));
  const hub = store({ "A/01": [900, 2], "A/02": [100, 1] });
  const next = takeHubCopy(mirror, viaHub(mirror.store), viaHub(hub), NONE);
  assert.deepEqual(scores(next.store), { "A/01": 900, "A/02": 100, "A/07": 400 });
  assert.deepEqual(scores(next.unsent.records), { "A/07": 400 });
  assert.equal(next.old, false);
  // From then on the hub's copy wins.
  const later = { ...next, unsent: null };
  const moved = store({ "A/01": [900, 2], "A/03": [100, 1], "A/07": [400, 7] });
  assert.deepEqual(takeHubCopy(later, undefined, viaHub(moved), NONE), sent(moved));
});

test("5.x mirror: a record beaten on another device does not come back on the wrong song", () => {
  // A/02's 900 (day 2) was sent, then beaten elsewhere, then the names swapped.
  const old = store({ "A/01": [100, 3], "A/02": [900, 2] });
  const hub = store({ "A/01": [950, 6], "A/02": [100, 3] });
  assert.deepEqual(takeHubCopy(from5(old), viaHub(old), viaHub(hub), NONE), sent(hub));
  // The newest of all, when this device had already seen the better one.
  const last = store({ "A/01": [100, 1], "A/02": [900, 4] });
  const seen = store({ "A/01": [100, 1], "A/02": [950, 6] });
  const now = store({ "A/01": [950, 6], "A/02": [100, 1] });
  assert.deepEqual(takeHubCopy(from5(last), viaHub(seen), viaHub(now), NONE), sent(now));
});

test("5.x mirror and a hub without records: all of it is news, choices included", () => {
  const old = store({ "A/01": [100, 1] }, { difficulty: "hard", settings: { speed: 1.5 } });
  const next = takeHubCopy(from5(old), viaHub(old), undefined, NONE);
  assert.deepEqual(next.store, old);
  assert.equal(next.unsent.difficulty, "hard");
  // This version knows it had sent them: that hub was restored to before them.
  const gone = takeHubCopy(sent(old), viaHub(old), undefined, NONE);
  assert.deepEqual(gone.store.bests, {});
  assert.equal(gone.unsent, null);
  assert.equal(gone.store.difficulty, "hard");
});

test("a reset made elsewhere empties this copy; one made here empties the hub's", () => {
  const all = store({ "A/01": [100, 1], "A/02": [900, 2] });
  const hub = resetPlectrStore(all, new Date(at(5)));
  assert.deepEqual(takeHubCopy(sent(all), viaHub(all), viaHub(hub), NONE), sent(hub));
  assert.deepEqual(takeHubCopy(from5(all), viaHub(all), viaHub(hub), NONE), sent(hub));

  const mine = { records: resetPlectrStore(nothingUnsent(all).records, new Date(at(5))) };
  const here = play({ store: hub, unsent: mine, old: false }, "A/02", 40, 6);
  const next = takeHubCopy(here, undefined, viaHub(all), NONE);
  assert.deepEqual(scores(next.store), { "A/02": 40 });
  assert.equal(next.store.runs, 1);
  assert.equal(next.store.resetAt, at(5));
  assert.equal(stillUnsent(next.unsent, normalizePlectrStore(viaHub(next.store))), null);

  // Only the reset, nothing played since: also the time of the last run goes.
  const last = takeHubCopy(
    { store: hub, unsent: mine, old: false }, undefined,
    viaHub({ ...all, lastRunAt: at(2) }), NONE,
  );
  assert.deepEqual([last.store.bests, last.store.runs, last.store.lastRunAt], [{}, 0, null]);
});

test("a choice made here stays until the hub has it; the others are the hub's", () => {
  const mine = { ...nothingUnsent(emptyPlectrStore()), difficulty: "hard", settings: { lightStage: "on" } };
  const hub = store({}, { difficulty: "normal", settings: { speed: 1.5 } });
  const next = takeHubCopy({ store: emptyPlectrStore(), unsent: mine, old: false }, undefined, viaHub(hub), NONE);
  assert.equal(next.store.difficulty, "hard");
  assert.equal(next.store.settings.speed, 1.5);
  assert.equal(next.store.settings.lightStage, "on");
  assert.equal(next.store.lowEnd, true);
  assert.equal(stillUnsent(next.unsent, normalizePlectrStore(viaHub(next.store))), null);
});

test("records under the old name of the loose tracks' folder stay one track", () => {
  const next = play(sent(store({ "Art/Tracce/a": [100, 1] })), "Art/Tracks/a", 300, 5);
  assert.deepEqual(scores(next.store), { "Art/Tracks/a": 300 });
  const again = takeHubCopy(next, undefined, viaHub(store({ "Art/Tracce/a": [100, 1] })), NONE);
  assert.deepEqual(scores(again.store), { "Art/Tracks/a": 300 });
  assert.deepEqual(Object.keys(again.store.byDifficulty), ["Art/Tracks/a"]);
});

test("the mirror reads back as written, and an older client reads it as its own", () => {
  const mirror = play(sent(store({ "A/01": [100, 1] })), "A/02", 300, 5);
  mirror.unsent.settings = { speed: 1.5 };
  mirror.rev = 7;
  const raw = viaHub(mirrorJson(mirror));
  assert.deepEqual(parseMirror(raw), mirror);
  assert.deepEqual(normalizePlectrStore(raw), mirror.store);
  assert.equal(parseMirror(viaHub(mirrorJson(sent(mirror.store)))).old, false);
  assert.equal(parseMirror(viaHub(normalizePlectrStore(raw))).old, true, "written back by a 5.x page");
  assert.equal(parseMirror(null), null);
});
