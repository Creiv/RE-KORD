/**
 * What this device keeps of the account's Plectr records: a copy of them all, as
 * last known, and apart what the hub does not have yet.
 *
 * Records are kept by path and the hub's copy follows the files renamed on its
 * disk. A copy here cannot tell: with two names swapped, or an album renumbered
 * by one, an old record looks like a better one of another song. So the hub's
 * copy replaces this one whenever it is known, and nothing goes back to the hub
 * but what is unsent.
 */
import { sameJsonValue } from "../userStateMerge";
import { DIFFICULTY_IDS } from "./config";
import { movePlectrRecords, type PathMoves } from "./recordMoves";
import {
  emptyPlectrStore,
  isDifficulty,
  lookupByRelPathAliases,
  mergePlectrStores,
  normalizePlectrSettings,
  normalizePlectrStore,
  pickBetterRaw,
  type DifficultyBests,
  type PlectrSettings,
  type PlectrStore,
} from "./records";
import type { DifficultyId, PlectrBestScore } from "./types";

export type PlectrUnsent = {
  /** Records made here, and the counters after them. Its choices mean nothing. */
  records: PlectrStore;
  /** Choices made here. */
  difficulty?: DifficultyId;
  settings?: Partial<PlectrSettings>;
};

export type PlectrMirror = {
  store: PlectrStore;
  /** Null: the hub has it all. */
  unsent: PlectrUnsent | null;
  /** Written by a version before 6.0, which did not note what was sent. */
  old: boolean;
  /** Revision of the account on the hub that the store was made from. */
  rev?: number | null;
};

/* ── Storage ── */

/** In the storage it is a store like before 6.0, with `unsent` next to the rest. */
export function mirrorJson({ store, unsent, old, rev }: PlectrMirror): unknown {
  return old ? store : { ...store, unsent, rev: rev ?? null };
}

export function parseMirror(raw: unknown): PlectrMirror | null {
  if (!raw || typeof raw !== "object") return null;
  const { unsent, rev } = raw as { unsent?: unknown; rev?: unknown };
  return {
    store: normalizePlectrStore(raw),
    unsent: parseUnsent(unsent),
    old: unsent === undefined,
    rev: typeof rev === "number" ? rev : null,
  };
}

function parseUnsent(raw: unknown): PlectrUnsent | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  const out: PlectrUnsent = { records: normalizePlectrStore(r.records) };
  if (isDifficulty(r.difficulty)) out.difficulty = r.difficulty;
  if (r.settings && typeof r.settings === "object") out.settings = chosenSettings({}, r.settings);
  return out;
}

/** The keys of `patch`, as valid values. */
export function chosenSettings(
  from: Partial<PlectrSettings>,
  patch: Partial<PlectrSettings>,
): Partial<PlectrSettings> {
  const valid = normalizePlectrSettings({ ...from, ...patch });
  return Object.fromEntries(Object.entries(valid).filter(([key]) => key in patch));
}

/* ── What is unsent ── */

const countersOf = ({ runs, fullRuns, notesHit, lastRunAt, resetAt }: PlectrStore) => ({
  runs,
  fullRuns,
  notesHit,
  lastRunAt,
  resetAt,
});

/** To add to: the counters of `store` and no record. */
export function nothingUnsent(store: PlectrStore): PlectrUnsent {
  return { records: { ...emptyPlectrStore(), ...countersOf(store) } };
}

/** A run that made `after` out of `before`: its record, if it is one, and the counters. */
export function addRun(
  mine: PlectrUnsent,
  before: PlectrStore,
  after: PlectrStore,
  path: string,
  difficulty: DifficultyId,
): PlectrUnsent {
  const records = { ...mine.records, ...countersOf(after) };
  const level = after.byDifficulty[path]?.[difficulty];
  if (level && level !== recordAt(before, path, difficulty)) {
    const row = { ...records.byDifficulty[path], [difficulty]: level };
    records.byDifficulty = { ...records.byDifficulty, [path]: row };
  }
  const best = after.bests[path];
  if (best && best !== recordAt(before, path)) records.bests = { ...records.bests, [path]: best };
  return { ...mine, records };
}

/** `store` with what is unsent on top: the best of each record, the choices made here. */
export function withUnsent(store: PlectrStore, mine: PlectrUnsent | null): PlectrStore {
  if (!mine) return store;
  const { records, difficulty, settings: chosen } = mine;
  // A record there under the other name of the loose tracks' folder is of the same track.
  const paths = [...Object.keys(records.bests), ...Object.keys(records.byDifficulty)];
  const out = mergePlectrStores(movePlectrRecords(store, new Map(paths.map((p) => [p, p]))), records);
  if (difficulty) out.difficulty = difficulty;
  if (chosen) out.settings = normalizePlectrSettings({ ...out.settings, ...chosen });
  if (chosen?.lightStage) {
    out.lowEnd = chosen.lightStage === "auto" ? null : chosen.lightStage === "on";
  }
  return out;
}

/**
 * What the hub's copy still lacks; null: nothing. A run that is there counts as
 * sent under whatever path: the answer to the push may have been lost, and the
 * file renamed since.
 */
export function stillUnsent(mine: PlectrUnsent | null, hub: PlectrStore): PlectrUnsent | null {
  if (!mine) return null;
  // What a reset made here is about to remove beats nothing.
  const { resetAt } = mine.records;
  const theirs = mergePlectrStores(hub, { ...emptyPlectrStore(), resetAt });
  const runs = runsOf(theirs);
  const left: PlectrUnsent = {
    records: sift(mine.records, (path, best, level) => {
      const same = runs.get(runKey(best));
      if (same) {
        // Only a full combo can be news about a run it has: it goes where that is.
        const known = (!best.fc || same.best.fc) && (!best.ap || same.best.ap);
        return known ? null : same.path;
      }
      const there = recordAt(theirs, path, level);
      return there && pickBetterRaw(there, best) === there ? null : path;
    }),
  };
  if (mine.difficulty && mine.difficulty !== hub.difficulty) left.difficulty = mine.difficulty;
  const chosen = Object.entries(mine.settings ?? {}).filter(
    ([key, value]) => !sameJsonValue(value, hub.settings[key as keyof PlectrSettings]),
  );
  if (chosen.length) left.settings = Object.fromEntries(chosen);
  return sameJsonValue(withUnsent(hub, left), hub) ? null : left;
}

/**
 * What may never have reached the hub, in a mirror that does not say. Each push
 * carried every record, so what is older than the newest one the hub has too went
 * with it: if it is not there any more it was beaten elsewhere, and its path may
 * be another song's by now. The rest is taken as unsent, this once.
 *
 * `shown`: the mirror joined with the hub's copy of the last time, as those
 * versions showed it.
 */
export function unsentOfOldMirror(
  mirror: PlectrStore,
  shown: PlectrStore,
  hub: PlectrStore,
): PlectrUnsent {
  const runs = runsOf(hub);
  const shared = [...runsOf(shown)].filter(([key]) => runs.has(key));
  const sentUntil = shared.map(([, { best }]) => best.updatedAt ?? "").sort().pop();
  return {
    records: sift(mirror, (path, best, level) => {
      const now = recordAt(shown, path, level);
      if (!now || runKey(now) !== runKey(best)) return null;
      return sentUntil === undefined || (best.updatedAt ?? "") > sentUntil ? path : null;
    }),
  };
}

/**
 * The hub's copy is in (`hub`, as it came; nothing: it has none) and replaces
 * the mirror, with what is unsent on top. `synced`: its copy of the last time.
 */
export function takeHubCopy(
  mirror: PlectrMirror,
  synced: unknown,
  hub: unknown,
  moves: PathMoves,
): PlectrMirror {
  let theirs = normalizePlectrStore(hub);
  let mine = mirror.unsent;
  if (mirror.old) {
    const shown = mergePlectrStores(normalizePlectrStore(synced), mirror.store);
    mine = unsentOfOldMirror(mirror.store, shown, theirs);
  }
  if (hub == null) {
    const { difficulty, settings, lowEnd } = mirror.store;
    if (mirror.old) mine = { ...mine!, difficulty, settings };
    else theirs = { ...theirs, difficulty, settings, lowEnd };
  }
  if (mine) mine = { ...mine, records: movePlectrRecords(mine.records, moves) };
  const unsent = stillUnsent(mine, theirs);
  return { store: withUnsent(theirs, unsent), unsent, old: false };
}

/* ── Records one by one ── */

/** The same run, wherever it is kept: two never end in the same millisecond with the same numbers. */
function runKey(best: PlectrBestScore): string {
  return [best.updatedAt ?? "", best.score, best.hits, best.misses, best.maxCombo].join(" ");
}

function recordAt(store: PlectrStore, path: string, level?: DifficultyId) {
  return level
    ? lookupByRelPathAliases(store.byDifficulty, path)?.[level]
    : lookupByRelPathAliases(store.bests, path);
}

function runsOf(store: PlectrStore): Map<string, { path: string; best: PlectrBestScore }> {
  const runs = new Map<string, { path: string; best: PlectrBestScore }>();
  sift(store, (path, best) => {
    const key = runKey(best);
    const same = runs.get(key);
    runs.set(key, { path, best: same ? pickBetterRaw(same.best, best) : best });
    return null;
  });
  return runs;
}

/** Each record under the path `pathFor` gives it, the best where two meet; null: left out. */
function sift(
  store: PlectrStore,
  pathFor: (path: string, best: PlectrBestScore, level?: DifficultyId) => string | null,
): PlectrStore {
  const bests: Record<string, PlectrBestScore> = {};
  const byDifficulty: Record<string, DifficultyBests> = {};
  const better = (there: PlectrBestScore | undefined, best: PlectrBestScore) =>
    there ? pickBetterRaw(there, best) : best;
  for (const [path, best] of Object.entries(store.bests)) {
    const to = pathFor(path, best);
    if (to != null) bests[to] = better(bests[to], best);
  }
  for (const [path, levels] of Object.entries(store.byDifficulty)) {
    for (const id of DIFFICULTY_IDS) {
      const best = levels[id];
      const to = best && pathFor(path, best, id);
      if (!best || to == null) continue;
      const row = (byDifficulty[to] ??= {});
      row[id] = better(row[id], best);
    }
  }
  return { ...store, bests, byDifficulty };
}
