/**
 * Plectr records between this device and the hub, on the real session and
 * records stores: files renamed on the hub's disk (it moves its own copy), the
 * hub away, answers lost, other tabs, accounts and hubs, what 5.x left here.
 */
import assert from "node:assert/strict";
import {
  FakeHub,
  eachInItsOwnApp,
  otherTabWrites,
  readJson,
  song,
  storage,
  tick,
  writeJson,
} from "../../../test-client-harness.mjs";

const PATCH = "PATCH /api/v1/user-state";
const MIRROR = "rekord.next.plectr.default";
const SYNCED = "rekord.next.syncedSettings.default";
const HERE = location.origin;
const p = (n, folder = "A/One") => `${folder}/${String(n).padStart(2, "0")}.mp3`;
const track = (id, path) => ({ ...song(id), rel_path: path, title: `Song ${id}` });
const day = (n) => new Date(1_800_000_000_000 - (30 - n) * 86_400_000).toISOString();
const best = (score, n) => ({
  score, grade: "B", accuracy: 0.8, maxCombo: 3, hits: 5, misses: 0, updatedAt: day(n), difficulty: "easy",
});
const records = (map, extra = {}) => ({
  version: 2,
  difficulty: "easy",
  bests: Object.fromEntries(Object.entries(map).map(([path, r]) => [path, best(...r)])),
  byDifficulty: Object.fromEntries(Object.entries(map).map(([path, r]) => [path, { easy: best(...r) }])),
  runs: 2, fullRuns: 0, notesHit: 10, lastRunAt: day(2), lowEnd: null, resetAt: null,
  ...extra,
});
const scores = (store) =>
  Object.fromEntries(Object.entries(store?.bests ?? {}).map(([path, b]) => [path, b.score]).sort());
const run = (score, extra = {}) => ({ score, grade: "A", accuracy: 0.9, maxCombo: 9, hits: 9, misses: 1, ...extra });

/** A hub that moves tracks and records like the real one: all at once, names may go round. */
class Hub extends FakeHub {
  log = {};
  scanning = false;
  /** Requests written, and never answered. */
  mute = false;
  handle(method, url, account, body) {
    const ok = (data) => ({ status: 200, body: { ok: true, data } });
    const { tracks } = this.accounts.get(account);
    if (url.pathname === "/api/v1/library/moved") {
      const here = new Set(tracks.map((t) => t.rel_path));
      const known = body.relPaths.filter((path) => this.log[path] && !here.has(path));
      return ok({ moved: Object.fromEntries(known.map((path) => [path, this.log[path]])) });
    }
    if (url.pathname === "/api/v1/library/changes" && this.delta) return ok({ ...this.delta, scanning: this.scanning });
    const res = super.handle(method, url, account, body);
    if (url.pathname === "/api/v1/library/stats") res.body.data.scanning = this.scanning;
    if (this.mute && method === "PATCH") throw new TypeError("connection lost");
    return res;
  }
  renameFiles(moves, account = "default") {
    const a = this.accounts.get(account);
    const from = new Set(a.tracks.map((t) => t.rel_path));
    a.tracks = a.tracks.map((t) => ({ ...t, rel_path: moves[t.rel_path] ?? t.rel_path }));
    const now = new Set(a.tracks.map((t) => t.rel_path));
    for (const [old, path] of Object.entries(this.log)) this.log[old] = moves[path] ?? path;
    Object.assign(this.log, moves);
    this.delta = {
      revision: `r${Date.now()}`, full: false,
      updated: a.tracks.filter((t) => Object.values(moves).includes(t.rel_path)),
      removed: [...from].filter((path) => !now.has(path)),
    };
    this.publish("library", { indexEpoch: 2 });
  }
  renameRecords(moves, account = "default") {
    const { plectr } = this.state(account).settings;
    const move = (map) => Object.fromEntries(Object.entries(map).map(([path, v]) => [moves[path] ?? path, v]));
    this.write(account, {
      settings: { plectr: { ...plectr, bests: move(plectr.bests), byDifficulty: move(plectr.byDifficulty) } },
    });
  }
  rename(moves) {
    this.renameFiles(moves);
    this.renameRecords(moves);
  }
  scores(account = "default") {
    return scores(this.state(account).settings.plectr);
  }
}

const SWAP = { [p(1)]: p(2), [p(2)]: p(1) };
const BY_ONE = { [p(1)]: p(2), [p(2)]: p(3) };
const BEFORE = { [p(1)]: [100, 1], [p(2)]: [900, 2] };

function newHub({ plectr = records(BEFORE), n = 2, ...opts } = {}) {
  const tracks = Array.from({ length: n }, (_, i) => track(i + 1, p(i + 1)));
  const hub = new Hub(HERE, { accounts: { default: tracks }, ...opts });
  if (plectr) hub.write("default", { settings: { plectr } });
  return hub;
}
/** What a page used until now left here, with everything on the hub. */
function leftBy(version, plectr = records(BEFORE)) {
  storage.setItem("rekord.next.sessionAccountId", "default");
  writeJson("rekord.next.plectr.meta.default", { legacyImported: true });
  writeJson(MIRROR, version === "5.x" ? plectr : { ...plectr, unsent: null });
  writeJson(SYNCED, { plectr });
}
async function app(ms = 6000) {
  const { session } = await import("../session.svelte.ts");
  const { plectrRecords } = await import("./persist.svelte.ts");
  session.bindPlayer();
  session.bindWindow();
  void session.bootstrap();
  await tick(ms);
  /** As AppShell does when the catalog changes, and a view that opens. */
  const settle = async () => {
    await plectrRecords.followMovedFiles();
    await tick(2000);
    await plectrRecords.ensureReady();
    await tick(3000);
  };
  return { session, plectrRecords, settle, shown: () => scores(plectrRecords.store) };
}
const stored = () => readJson(MIRROR);

const scenarios = {};

for (const version of ["6.0", "5.x"]) {
  for (const [name, moves] of [["two names swapped", SWAP], ["an album renumbered by one", BY_ONE]]) {
    scenarios[`${name} while the app was closed, on a device left by ${version}: the hub keeps its records`] = async () => {
      const hub = newHub();
      hub.rename(moves);
      const right = hub.scores();
      leftBy(version);
      hub.calls = [];
      const { settle, shown } = await app();
      await settle();
      assert.deepEqual(hub.scores(), right);
      assert.equal(hub.count(PATCH), 0, "nothing to say");
      assert.deepEqual(shown(), right);
      assert.deepEqual(scores(stored()), right);
      assert.equal(stored().unsent, null);
    };
  }
}

scenarios["names swapped with the app open, catalog or records first"] = async () => {
  const hub = newHub();
  leftBy("6.0");
  const { settle, shown } = await app();
  for (const order of [["renameFiles", "renameRecords"], ["renameRecords", "renameFiles"]]) {
    hub.calls = [];
    for (const step of order) {
      hub[step](SWAP);
      await tick(4000);
      await settle();
    }
    assert.equal(hub.count(PATCH), 0);
    assert.deepEqual(shown(), hub.scores());
  }
  assert.deepEqual(hub.scores(), { [p(1)]: 100, [p(2)]: 900 });
};

scenarios["renumbered with the app open: no record is moved twice, also when the accounts follow late"] = async () => {
  const hub = newHub();
  leftBy("6.0");
  const { settle, shown } = await app();
  hub.calls = [];
  hub.scanning = true;
  hub.renameFiles(BY_ONE);
  await tick(4000);
  await settle();
  assert.equal(hub.count(PATCH), 0, "the hub still has to move its own");
  hub.renameRecords(BY_ONE);
  hub.scanning = false;
  await tick(4000);
  await settle();
  assert.deepEqual(hub.scores(), { [p(2)]: 100, [p(3)]: 900 });
  assert.deepEqual(shown(), hub.scores());
  assert.equal(hub.count(PATCH), 0);
};

scenarios["played with the hub away: only that is sent when it is back, under the name of now"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  hub.down = true;
  const { session, plectrRecords, settle, shown } = await app();
  assert.deepEqual(shown(), { [p(1)]: 100, [p(2)]: 900 }, "the mirror works alone");
  assert.equal(plectrRecords.recordRun(p(5), run(300), "easy").newRecord, true);
  plectrRecords.recordRun(p(4), run(200), "hard");
  assert.deepEqual(shown(), { [p(1)]: 100, [p(2)]: 900, [p(4)]: 200, [p(5)]: 300 });
  assert.deepEqual(scores(stored().unsent.records), { [p(4)]: 200, [p(5)]: 300 });

  hub.rename({ ...SWAP, [p(5)]: "B/New.mp3" });
  hub.down = false;
  await tick(20_000);
  await session.refreshAll();
  await tick(5000);
  await settle();
  const right = { [p(1)]: 900, [p(2)]: 100, [p(4)]: 200, "B/New.mp3": 300 };
  assert.deepEqual(hub.scores(), right);
  assert.deepEqual(shown(), right);
  assert.deepEqual(scores(stored()), right);
  assert.equal(stored().unsent, null);
  assert.equal(hub.state().settings.plectr.runs, 4);
  hub.calls = [];
  await settle();
  assert.equal(hub.count(PATCH), 0);
};

scenarios["the page closed with a run unsent: sent at the next start"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  const mine = records({ [p(5)]: [300, 9] }, { runs: 3 });
  writeJson(MIRROR, { ...records({ ...BEFORE, [p(5)]: [300, 9] }), unsent: { records: mine, difficulty: "hard" } });
  hub.rename(SWAP);
  const { shown, plectrRecords } = await app();
  assert.deepEqual(hub.scores(), { [p(1)]: 900, [p(2)]: 100, [p(5)]: 300 });
  assert.equal(hub.state().settings.plectr.difficulty, "hard");
  assert.equal(plectrRecords.difficulty, "hard");
  assert.deepEqual(shown(), hub.scores());
  assert.equal(stored().unsent, null);
};

scenarios["5.x with a run the hub never got: sent once, the old ones never"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("5.x", records({ ...BEFORE, [p(5)]: [300, 9] }));
  hub.rename(SWAP);
  const right = { [p(1)]: 900, [p(2)]: 100, [p(5)]: 300 };
  const { settle } = await app();
  await settle();
  assert.deepEqual(hub.scores(), right);
  assert.deepEqual([scores(stored()), stored().unsent], [right, null]);
  // Reset from another device: nothing brings them back.
  hub.write("default", { settings: { plectr: records({}, { resetAt: day(20) }) } });
  hub.calls = [];
  await tick(3000);
  await settle();
  assert.deepEqual(hub.scores(), {});
  assert.equal(hub.count(PATCH), 0);
};

scenarios["5.x mirror, first start with the hub away: a new run and the old records are kept"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("5.x");
  hub.down = true;
  const { session, plectrRecords, shown } = await app();
  plectrRecords.recordRun(p(4), run(200), "easy");
  assert.deepEqual(shown(), { [p(1)]: 100, [p(2)]: 900, [p(4)]: 200 });
  hub.rename(SWAP);
  hub.down = false;
  await tick(20_000);
  await session.refreshAll();
  await tick(5000);
  assert.deepEqual(hub.scores(), { [p(1)]: 900, [p(2)]: 100, [p(4)]: 200 });
  assert.deepEqual(shown(), hub.scores());
};

scenarios["the answer to the push is lost and the names swapped: the run is not sent again"] = async () => {
  const hub = newHub();
  leftBy("6.0");
  const { plectrRecords, settle, shown } = await app();
  hub.mute = true;
  plectrRecords.recordRun(p(1), run(500), "easy");
  await tick(1000);
  assert.deepEqual(hub.scores(), { [p(1)]: 500, [p(2)]: 900 });
  assert.ok(stored().unsent);
  hub.rename(SWAP);
  hub.mute = false;
  await tick(8000);
  await settle();
  assert.deepEqual(hub.scores(), { [p(1)]: 900, [p(2)]: 500 });
  assert.deepEqual(shown(), hub.scores());
  assert.equal(stored().unsent, null);
};

scenarios["another device saves at the same time: both runs stay, the choice made here too"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  const { plectrRecords, shown } = await app();
  const { publish } = hub;
  hub.publish = () => {};
  hub.write("default", { settings: { plectr: records({ ...BEFORE, [p(3)]: [70, 9] }) } });
  hub.publish = publish;
  plectrRecords.recordRun(p(4), run(200), "easy");
  plectrRecords.setDifficulty("hard");
  await tick(3000);
  assert.deepEqual(hub.scores(), { [p(1)]: 100, [p(2)]: 900, [p(3)]: 70, [p(4)]: 200 });
  assert.equal(hub.state().settings.plectr.difficulty, "hard");
  assert.deepEqual(shown(), hub.scores());
  assert.equal(stored().unsent, null);
};

scenarios["a run saved under the old name during the scan is moved, once the hub is done with its own"] = async () => {
  const hub = newHub({ n: 1, plectr: records({ [p(1)]: [100, 1] }) });
  leftBy("6.0", records({ [p(1)]: [100, 1] }));
  const { plectrRecords, settle, shown } = await app();
  hub.scanning = true;
  hub.rename({ [p(1)]: "B/New.mp3" });
  plectrRecords.recordRun(p(1), run(500), "easy");
  await tick(4000);
  await settle();
  assert.deepEqual(shown(), { "B/New.mp3": 500 });
  assert.equal(hub.scores()[p(1)], 500, "not yet");
  hub.scanning = false;
  // Nothing in the catalog changes any more: it looks again by itself.
  await tick(15_000);
  assert.deepEqual(hub.scores(), { "B/New.mp3": 500 });
  assert.deepEqual(scores(stored()), { "B/New.mp3": 500 });
};

scenarios["a name learnt is asked again once the files have moved on"] = async () => {
  const hub = newHub();
  leftBy("6.0");
  const { settle, shown } = await app();
  // Another device, away until now, sends what it has.
  const late = (map) => {
    const { plectr } = hub.state().settings;
    const more = records(map);
    hub.write("default", {
      settings: {
        plectr: {
          ...plectr,
          bests: { ...plectr.bests, ...more.bests },
          byDifficulty: { ...plectr.byDifficulty, ...more.byDifficulty },
        },
      },
    });
  };
  hub.rename({ [p(2)]: p(7) });
  await tick(4000);
  late({ [p(2)]: [950, 9] });
  await tick(1000);
  await settle();
  assert.deepEqual(hub.scores(), { [p(1)]: 100, [p(7)]: 950 });
  hub.rename({ [p(7)]: p(1), [p(1)]: p(7) });
  await tick(4000);
  late({ [p(2)]: [600, 9] });
  await tick(1000);
  await settle();
  assert.deepEqual(hub.scores(), { [p(1)]: 950, [p(7)]: 100 }, "not to the song that is there now");
  assert.deepEqual(shown(), hub.scores());
};

scenarios["a run on a file that took a name left by another is its own"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  hub.down = true;
  const { session, plectrRecords, settle, shown } = await app();
  const back = async () => {
    hub.down = false;
    await tick(20_000);
    await session.refreshAll();
    await tick(5000);
    await settle();
  };
  plectrRecords.recordRun(p(4), run(200), "easy");
  hub.rename({ [p(4)]: p(7) });
  await back();
  assert.deepEqual(hub.scores(), { [p(1)]: 100, [p(2)]: 900, [p(7)]: 200 });
  plectrRecords.resetRecords();
  await tick(3000);
  hub.rename({ [p(5)]: p(4) });
  await tick(4000);
  await settle();
  hub.down = true;
  plectrRecords.recordRun(p(4), run(300), "easy");
  assert.deepEqual(shown(), { [p(4)]: 300 });
  await back();
  assert.deepEqual(hub.scores(), { [p(4)]: 300 });
};

scenarios["names swapped in the last seconds of a run: it goes to the song that was played"] = async () => {
  const hub = newHub({ n: 3, plectr: records({}) });
  leftBy("6.0", records({}));
  const { session, plectrRecords } = await app();
  const [song, , other] = session.catalogTracks;
  hub.rename(SWAP);
  await tick(4000);
  plectrRecords.recordRun(p(1), run(400), "easy", { song });
  // An id given out again after its track was deleted is no proof.
  plectrRecords.recordRun(p(3), run(70), "easy", { song: { ...other, id: 2, title: "Gone", duration_ms: 9000 } });
  await tick(3000);
  assert.deepEqual(hub.scores(), { [p(2)]: 400, [p(3)]: 70 });
};

scenarios["records reset here with the hub away: the hub's go, a run after it stays"] = async () => {
  const hub = newHub();
  leftBy("6.0");
  hub.down = true;
  const { session, plectrRecords, shown } = await app();
  plectrRecords.resetRecords();
  assert.deepEqual(shown(), {});
  await tick(1000);
  plectrRecords.recordRun(p(1), run(40), "easy");
  hub.rename(SWAP);
  hub.down = false;
  await tick(20_000);
  await session.refreshAll();
  await tick(5000);
  assert.deepEqual(hub.scores(), { [p(1)]: 40 });
  assert.equal(hub.state().settings.plectr.runs, 1);
  assert.deepEqual(shown(), { [p(1)]: 40 });
};

scenarios["two tabs: a run of the other one is shown here and is not undone by this one's push"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  const { plectrRecords, shown } = await app();
  // The other tab: saves, sends, is answered. The hub's news finds the shared
  // base already there, so this tab does not read the account again.
  const after = records({ ...BEFORE, [p(3)]: [300, 9] }, { runs: 3 });
  const { publish } = hub;
  hub.publish = () => {};
  const revision = hub.write("default", { settings: { plectr: after } });
  hub.publish = publish;
  const base = readJson("rekord.next.userStateSync.default");
  otherTabWrites("rekord.next.userStateSync.default", JSON.stringify({ ...base, revision }));
  hub.publish("userState", { accountId: "default", revision });
  otherTabWrites(MIRROR, JSON.stringify({ ...after, unsent: null }));
  await tick(1000);
  assert.deepEqual(shown(), { [p(1)]: 100, [p(2)]: 900, [p(3)]: 300 });

  // And then the hub swaps two names, of which this tab hears nothing.
  hub.publish = () => {};
  hub.renameRecords(SWAP);
  const swapped = hub.accounts.get("default").revision;
  hub.publish = publish;
  otherTabWrites("rekord.next.userStateSync.default", JSON.stringify({ ...base, revision: swapped }));
  plectrRecords.recordRun(p(4), run(200), "easy");
  await tick(3000);
  assert.deepEqual(hub.scores(), { [p(1)]: 900, [p(2)]: 100, [p(3)]: 300, [p(4)]: 200 });
  assert.deepEqual(shown(), hub.scores());
  assert.equal(stored().unsent, null);
};

/** The other tab saved and sent a run, and this one has not heard of it from the hub. */
function savedByOtherTab(hub, map) {
  const { publish } = hub;
  hub.publish = () => {};
  const plectr = records(map);
  const revision = hub.write("default", { settings: { plectr } });
  hub.publish = publish;
  const base = readJson("rekord.next.userStateSync.default");
  otherTabWrites("rekord.next.userStateSync.default", JSON.stringify({ ...base, revision }));
  otherTabWrites(MIRROR, JSON.stringify({ ...plectr, unsent: null, rev: revision }));
}

scenarios["two tabs: an answer from before the other one's run does not take it away"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  const { plectrRecords, shown } = await app();
  const { fetch } = globalThis;
  globalThis.fetch = async (input, init) => {
    const answer = await fetch(input, init);
    if (String(input).includes("/user-state")) await new Promise((r) => setTimeout(r, 3000));
    return answer;
  };
  await tick(20_000);
  hub.calls = [];
  window.dispatchEvent(new Event("focus"));
  await tick(1000);
  assert.equal(hub.count("GET /api/v1/user-state"), 1);
  const after = { ...BEFORE, [p(3)]: [300, 9] };
  savedByOtherTab(hub, after);
  await tick(2500);
  assert.deepEqual(scores(stored()), scores(records(after)));
  await tick(5000);
  assert.deepEqual(shown(), scores(records(after)));
  plectrRecords.setDifficulty("hard");
  await tick(9000);
  assert.deepEqual(hub.scores(), scores(records(after)));
  assert.equal(hub.state().settings.plectr.difficulty, "hard");
};

scenarios["two tabs: records the other one had from before meet the hub's first"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  const { plectrRecords, shown } = await app();
  const { rev } = stored();
  plectrRecords.recordRun(p(3), run(300), "easy");
  await tick(3000);
  // It started its run before that, and noted it on top of what it had.
  const mine = records({ [p(4)]: [200, 9] }, { runs: 1 });
  otherTabWrites(MIRROR, JSON.stringify({ ...records({ ...BEFORE, [p(4)]: [200, 9] }), unsent: { records: mine }, rev }));
  plectrRecords.recordRun(p(5), run(50), "easy");
  await tick(3000);
  assert.deepEqual(hub.scores(), { [p(1)]: 100, [p(2)]: 900, [p(3)]: 300, [p(4)]: 200, [p(5)]: 50 });
  assert.deepEqual(shown(), hub.scores());
  assert.equal(stored().unsent, null);
  // Anything else sent from here leaves them as they are: no doubt at the next run.
  hub.calls = [];
  const { patchUserPrefs } = await import("../userPrefs.ts");
  patchUserPrefs({ playCounts: { [p(1)]: 1 } });
  await tick(3000);
  plectrRecords.recordRun(p(5), run(60), "easy");
  await tick(3000);
  assert.equal(hub.scores()[p(5)], 60);
  assert.equal(hub.count(PATCH), 2);
};

scenarios["another tab adds a run while this one's push is out: it stays unsent"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  const { plectrRecords } = await app();
  hub.delay = (path, method) => (method === "PATCH" ? 1000 : 0);
  plectrRecords.recordRun(p(4), run(200), "easy");
  await tick(600);
  assert.equal(hub.count(PATCH), 1);
  const mirror = stored();
  const mine = best(300, 29);
  mirror.bests[p(5)] = mirror.unsent.records.bests[p(5)] = mine;
  mirror.byDifficulty[p(5)] = mirror.unsent.records.byDifficulty[p(5)] = { easy: mine };
  otherTabWrites(MIRROR, JSON.stringify(mirror));
  await tick(2000);
  assert.deepEqual(scores(stored().unsent.records), { [p(5)]: 300 });
  // Its page closed before sending: whoever hears from the hub next does.
  hub.write("default", { playCounts: { [p(1)]: 1 } });
  await tick(5000);
  assert.deepEqual(hub.scores(), { [p(1)]: 100, [p(2)]: 900, [p(4)]: 200, [p(5)]: 300 });
  assert.equal(stored().unsent, null);
};

scenarios["the account is changed with a run on its way: each keeps its own"] = async () => {
  const hub = newHub({ n: 5 });
  hub.accounts.set("anna", { tracks: [track(1, p(1))], state: { ...hub.state(), settings: {} }, revision: 1 });
  leftBy("6.0");
  const { session, plectrRecords, shown } = await app();
  hub.delay = (path, method) => (method === "PATCH" ? 1000 : 0);
  plectrRecords.recordRun(p(4), run(200), "easy");
  void session.switchAccount("anna");
  await tick(8000);
  assert.deepEqual(shown(), {});
  plectrRecords.recordRun(p(1), run(77), "easy");
  await tick(3000);
  assert.deepEqual(hub.scores("anna"), { [p(1)]: 77 });
  assert.deepEqual(hub.scores(), { [p(1)]: 100, [p(2)]: 900, [p(4)]: 200 });
  assert.equal(stored().unsent, null);
  hub.renameRecords(SWAP);
  void session.switchAccount("default");
  await tick(8000);
  assert.deepEqual(shown(), { [p(1)]: 900, [p(2)]: 100, [p(4)]: 200 });
  assert.deepEqual(hub.scores(), shown());
  assert.deepEqual(hub.scores("anna"), { [p(1)]: 77 });
};

scenarios["the hub is left with a run unsent: it goes to that hub when it is used again"] = async () => {
  const B = "http://10.0.0.5:7420";
  const hub = newHub({ n: 5, hubId: "a".repeat(32) });
  const other = new Hub(B, { hubId: "b".repeat(32), accounts: { default: [track(1, p(1))] } });
  leftBy("6.0");
  const { session, plectrRecords, shown } = await app();
  hub.down = true;
  plectrRecords.recordRun(p(4), run(200), "easy");
  await tick(1000);
  void session.connectTo(B, "default", "b".repeat(32));
  await tick(12_000);
  assert.deepEqual(shown(), {});
  plectrRecords.recordRun(p(1), run(55), "easy");
  await tick(3000);
  assert.deepEqual(other.scores(), { [p(1)]: 55 });
  hub.renameRecords(SWAP);
  hub.down = false;
  void session.connectTo(HERE, "default", "a".repeat(32));
  await tick(12_000);
  assert.deepEqual(hub.scores(), { [p(1)]: 900, [p(2)]: 100, [p(4)]: 200 });
  assert.deepEqual(shown(), hub.scores());
  assert.deepEqual(other.scores(), { [p(1)]: 55 });
};

scenarios["storage full: the run is shown, sent, and not doubted"] = async () => {
  const hub = newHub({ n: 5 });
  leftBy("6.0");
  const { plectrRecords, shown } = await app();
  storage.limit = storage.used;
  plectrRecords.recordRun(p(4), run(200), "easy");
  assert.deepEqual(shown(), { [p(1)]: 100, [p(2)]: 900, [p(4)]: 200 });
  await tick(3000);
  assert.deepEqual(hub.scores(), shown());
  hub.renameRecords(SWAP);
  await tick(3000);
  assert.deepEqual(hub.scores(), { [p(1)]: 900, [p(2)]: 100, [p(4)]: 200 });
  assert.deepEqual(shown(), hub.scores());
};

await eachInItsOwnApp(import.meta.url, scenarios);
