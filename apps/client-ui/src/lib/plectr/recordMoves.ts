/**
 * Plectr records and files renamed or moved on the hub's disk. Records are kept
 * by path, on the hub and on every device, and the copies are joined with
 * best-of semantics: one that still has the old path would bring it back as a
 * second track. So each device moves its own, with what the hub tells it.
 */
import { sameJsonValue } from "../userStateMerge";
import {
  mergePlectrStores,
  normalizePlectrStore,
  relPathAliases,
  type PlectrStore,
} from "./records";

/** Old path → path of now. */
export type PathMoves = ReadonlyMap<string, string>;

/** Under the new paths; what lands on a path already taken goes one layer up. */
function layered<V>(map: Record<string, V>, pathNow: (path: string) => string): Record<string, V>[] {
  const layers: Record<string, V>[] = [{}];
  for (const [path, value] of Object.entries(map)) {
    const now = pathNow(path);
    let layer = layers.find((l) => !Object.hasOwn(l, now));
    if (!layer) layers.push((layer = {}));
    layer[now] = value;
  }
  return layers;
}

/**
 * The store with every record under the path of now. Two records of the same
 * track are joined like those of two devices (`mergePlectrStores`).
 * Same object: nothing to move.
 */
export function movePlectrRecords(store: PlectrStore, moves: PathMoves): PlectrStore {
  if (!moves.size) return store;
  const pathNow = (path: string) => {
    for (const alias of relPathAliases(path)) {
      const now = moves.get(alias);
      if (now) return now;
    }
    return path;
  };
  const paths = [...Object.keys(store.bests), ...Object.keys(store.byDifficulty)];
  if (paths.every((path) => pathNow(path) === path)) return store;
  const bests = layered(store.bests, pathNow);
  const levels = layered(store.byDifficulty, pathNow);
  const layer = (i: number) => ({ ...store, bests: bests[i] ?? {}, byDifficulty: levels[i] ?? {} });
  let out: PlectrStore = layer(0);
  for (let i = 1; i < Math.max(bests.length, levels.length); i += 1) {
    out = mergePlectrStores(out, layer(i));
  }
  return out;
}

/**
 * This device's records joined into the hub's copy (`hub`, as it came). The very
 * same value when they add nothing to it, even if it has old paths in it: a
 * client before 6.0 puts those back at each turn, and pushing against it would
 * never end. Who reads the store moves them.
 */
export function joinPlectrStores(hub: unknown, mine: PlectrStore, moves: PathMoves): unknown {
  const theirs = movePlectrRecords(normalizePlectrStore(hub), moves);
  const joined = mergePlectrStores(theirs, movePlectrRecords(mine, moves));
  return sameJsonValue(joined, theirs) ? hub : joined;
}

/** Paths with a record and no track in the catalog: renamed, deleted or hidden. */
export function recordsWithoutTrack(
  store: Pick<PlectrStore, "bests" | "byDifficulty">,
  hasTrack: (relPath: string) => boolean,
): string[] {
  const paths = new Set([...Object.keys(store.bests), ...Object.keys(store.byDifficulty)]);
  return [...paths].filter((path) => !relPathAliases(path).some(hasTrack));
}

/** The moves this device has learnt from the hub, for one account of one hub. */
export class RecordMoves {
  private moves = new Map<string, string>();
  private asked = new Set<string>();
  private ask: (paths: string[]) => Promise<Record<string, string>>;

  /** `ask` gives the path of now for those the hub saw moving. */
  constructor(ask: (paths: string[]) => Promise<Record<string, string>>) {
    this.ask = ask;
  }

  get all(): PathMoves {
    return this.moves;
  }

  /** Asks about paths without a track, once each; true when some had moved. */
  async find(paths: string[], hasTrack: (relPath: string) => boolean): Promise<boolean> {
    // In use again: what is recorded there belongs to the file it has now.
    for (const path of [...this.moves.keys(), ...this.asked]) {
      if (!hasTrack(path)) continue;
      this.moves.delete(path);
      this.asked.delete(path);
    }
    const unknown = paths.filter((path) => !this.asked.has(path) && !this.moves.has(path));
    if (!unknown.length) return false;
    const found = await this.ask([...new Set(unknown.flatMap(relPathAliases))]);
    for (const path of unknown) this.asked.add(path);
    const learnt = Object.entries(found);
    for (const [from, now] of this.moves) this.moves.set(from, found[now] ?? now);
    for (const [from, now] of learnt) this.moves.set(from, now);
    return learnt.length > 0;
  }
}
