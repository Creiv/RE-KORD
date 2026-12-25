/**
 * Files renamed or moved on the hub's disk: it keeps the track (same id) and
 * gives it a new path. Everything here that knows a track by its path follows,
 * like the hub does with what it stores (`crates/core/src/moves.rs`).
 */
import type { SyncedUserFields } from "./userStateMerge";

/** Old path → new path. */
export type TrackMoves = ReadonlyMap<string, string>;

export type SongRow = { id: number; title: string; duration_ms: number };
type TrackRow = SongRow & { rel_path: string };

/** As the hub allows when the tags were rewritten too. */
const LENGTH_SLACK_MS = 1000;

/**
 * An id alone does not prove it: the highest one is given out again once its
 * track is deleted, so a new file may carry it.
 */
function sameSong(a: SongRow, b: SongRow): boolean {
  const apart = Math.abs(a.duration_ms - b.duration_ms);
  if (a.duration_ms > 0 && b.duration_ms > 0) {
    if (apart === 0) return true;
    if (apart > LENGTH_SLACK_MS) return false;
  }
  return a.title.trim().toLowerCase() === b.title.trim().toLowerCase();
}

/** The path `song` has in the catalog, whatever it was when it was taken from there. */
export function pathNow(song: SongRow, catalog: readonly TrackRow[]): string | null {
  for (const track of catalog) {
    if (track.id === song.id) return sameSong(song, track) ? track.rel_path : null;
  }
  return null;
}

/**
 * Tracks held here (`known`) that the hub now lists (`now`) under another
 * path. `gone` tells whether a path left the catalog.
 */
export function trackMoves(
  known: Iterable<TrackRow>,
  now: readonly TrackRow[],
  gone: (relPath: string) => boolean,
): Map<string, string> {
  const moves = new Map<string, string>();
  if (!now.length) return moves;
  const byId = new Map(now.map((t) => [t.id, t]));
  const byPath = new Map(now.map((t) => [t.rel_path, t.id]));
  for (const old of known) {
    const track = byId.get(old.id);
    if (!track || track.rel_path === old.rel_path || moves.has(old.rel_path)) continue;
    // Its old path may already belong to another file (two names swapped).
    if (!byPath.has(old.rel_path) && !gone(old.rel_path)) continue;
    if (sameSong(old, track)) moves.set(old.rel_path, track.rel_path);
  }
  return moves;
}

function movedKeys<V>(map: Record<string, V>, moves: TrackMoves, join: (there: V, moved: V) => V) {
  if (!Object.keys(map).some((k) => moves.has(k))) return map;
  const out: Record<string, V> = {};
  for (const [key, value] of Object.entries(map)) {
    const to = moves.get(key) ?? key;
    out[to] = to in out ? join(out[to]!, value) : value;
  }
  return out;
}

export function movedList(list: string[], moves: TrackMoves): string[] {
  if (!list.some((p) => moves.has(p))) return list;
  return [...new Set(list.map((p) => moves.get(p) ?? p))];
}

/** What an account keeps by path, under the new paths (same object: nothing to move). */
export function movedUserFields(fields: SyncedUserFields, moves: TrackMoves): SyncedUserFields {
  const next: SyncedUserFields = {
    ...fields,
    playCounts: movedKeys(fields.playCounts, moves, (a, b) => a + b),
    trackMoods: movedKeys(fields.trackMoods, moves, (a) => a),
    recentRelPaths: movedList(fields.recentRelPaths, moves),
    excludedRelPaths: movedList(fields.excludedRelPaths, moves),
  };
  const same = (Object.keys(fields) as (keyof SyncedUserFields)[]).every((k) => next[k] === fields[k]);
  return same ? fields : next;
}

/**
 * The moves the hub has not made yet in a state it handed out: the old path is
 * there, the new one is not. (With both, something was still counted on the old
 * path after the move: that is ours to put right.)
 */
export function movesAhead(agreed: SyncedUserFields, moves: TrackMoves): TrackMoves {
  const has = (p: string) =>
    p in agreed.playCounts ||
    p in agreed.trackMoods ||
    agreed.recentRelPaths.includes(p) ||
    agreed.excludedRelPaths.includes(p);
  return new Map([...moves].filter(([from, to]) => has(from) && !has(to)));
}

/** Paths anywhere in a synced setting (the queue and its cursor). Same value: none there. */
export function movedValue(value: unknown, moves: TrackMoves): unknown {
  if (typeof value === "string") return moves.get(value) ?? value;
  if (Array.isArray(value)) {
    const next = value.map((v) => movedValue(v, moves));
    return next.some((v, i) => v !== value[i]) ? next : value;
  }
  if (value && typeof value === "object") {
    const entries = Object.entries(value).map(([k, v]) => [k, movedValue(v, moves)] as const);
    const from = value as Record<string, unknown>;
    return entries.some(([k, v]) => v !== from[k]) ? Object.fromEntries(entries) : value;
  }
  return value;
}
