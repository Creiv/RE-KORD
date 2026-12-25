/**
 * The state agreed with the hub as kept in localStorage: what a new start or
 * another tab reads must never be older than what this tab agreed on, or the
 * plays in between are counted twice.
 */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { readJson, storage, writeJson } from "../../test-client-harness.mjs";

const { SyncBaseStore } = await import("./syncBase.ts");
const { loadUserPrefs, patchUserPrefs } = await import("./userPrefs.ts");

const KEY = "rekord.next.userStateSync.default";
const counts = (n) => Object.fromEntries(Array.from({ length: n }, (_, i) => [`Artist/Album/${i}.mp3`, i + 1]));
const fields = (playCounts, rest = {}) => ({
  playCounts,
  recentRelPaths: [],
  trackMoods: {},
  excludedRelPaths: [],
  excludedAlbumIds: [],
  ...rest,
});

beforeEach(() => {
  storage.limit = Infinity;
  storage.clear();
});

test("a push on its way is kept as what it changes, not as a second copy", () => {
  const agreed = fields(counts(500), { trackMoods: { "x.mp3": ["calm"] }, excludedAlbumIds: [3] });
  const sent = fields(
    { ...agreed.playCounts, "new.mp3": 1 },
    { trackMoods: { "y.mp3": ["party"] }, excludedAlbumIds: [], recentRelPaths: ["new.mp3"] },
  );
  delete sent.playCounts["Artist/Album/7.mp3"];
  const store = new SyncBaseStore();
  store.write("default", { revision: 4, fields: agreed });
  const one = storage.getItem(KEY).length;
  store.write("default", { revision: 4, fields: agreed, inflight: sent });
  assert.ok(storage.getItem(KEY).length < one + 300);
  // Another tab, or the next start.
  assert.deepEqual(new SyncBaseStore().read("default"), { revision: 4, fields: agreed, inflight: sent });
});

test("the format before 6.0 is still read", () => {
  writeJson(KEY, { revision: 9, fields: fields({ "a.mp3": 1 }), inflight: fields({ "a.mp3": 2 }) });
  assert.deepEqual(new SyncBaseStore().read("default"), {
    revision: 9,
    fields: fields({ "a.mp3": 1 }),
    inflight: fields({ "a.mp3": 2 }),
  });
});

test("storage full: the old state does not stay behind", () => {
  const store = new SyncBaseStore();
  store.write("default", { revision: 1, fields: fields(counts(50)) });
  storage.limit = storage.used + 5;
  const next = fields({ ...counts(50), "one more.mp3": 1 });
  store.write("default", { revision: 2, fields: next });
  assert.deepEqual(store.read("default"), { revision: 2, fields: next });
  assert.deepEqual(new SyncBaseStore().read("default"), { revision: 2, fields: null, inflight: null });
});

test("storage full: another tab that writes later is heard", () => {
  const store = new SyncBaseStore();
  store.write("default", { revision: 1, fields: fields(counts(50)) });
  storage.limit = storage.used + 5;
  store.write("default", { revision: 2, fields: fields({ ...counts(50), "one more.mp3": 1 }) });
  const theirs = fields({ "a.mp3": 1 });
  new SyncBaseStore().write("default", { revision: 3, fields: theirs });
  assert.deepEqual(store.read("default")?.fields, theirs);
});

test("storage full: a state newer than the stored prefs is not kept whole", () => {
  patchUserPrefs({ playCounts: counts(50) });
  const store = new SyncBaseStore();
  store.write("default", { revision: 1, fields: fields(counts(50)) });
  storage.limit = storage.used + 5;
  const more = { ...counts(50), "one more.mp3": 1 };
  patchUserPrefs({ playCounts: more });
  const onDisk = () => readJson("rekord.next.userPrefs.default").playCounts["one more.mp3"];
  assert.equal(onDisk(), undefined);
  assert.equal(loadUserPrefs().playCounts["one more.mp3"], 1);
  // The room the state gives up goes to the prefs, which hold the plays.
  store.write("default", { revision: 2, fields: fields(more) });
  assert.equal(onDisk(), 1);
  assert.equal(new SyncBaseStore().read("default").fields, null);
});
