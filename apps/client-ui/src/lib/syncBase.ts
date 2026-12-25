/**
 * The last account state this device and the hub agreed on, per account.
 *
 * Kept in localStorage, not only in memory: tabs share the prefs, so they must
 * share what "already on the hub" means too, or one tab's pushed plays would
 * be counted again by the other on a conflict.
 *
 * What is stored must never be older than the truth: plays are rebased as
 * "local minus agreed", so an old copy left behind by a write that did not fit
 * (storage full) adds the same plays again at every conflict. When the state
 * does not fit, only its revision stays: whoever reads that takes the hub's
 * copy as it is.
 */
import { syncedFieldsOf, sameJsonValue, type SyncedUserFields } from "./userStateMerge";
import { storePendingUserPrefs } from "./userPrefs";

export type SyncBase = {
  revision: number | null;
  /** Null: agreed at `revision`, but the state itself did not fit in the storage. */
  fields: SyncedUserFields | null;
  /** State a push sent whose answer has not come back (see `agreedBase`). */
  inflight?: SyncedUserFields | null;
};

const PREFIX = "rekord.next.userStateSync.";

/** What a push changes, not a second copy of everything: null drops a key. */
type SentChange = {
  playCounts?: Record<string, number | null>;
  trackMoods?: Record<string, string[] | null>;
  recentRelPaths?: string[];
  excludedRelPaths?: string[];
  excludedAlbumIds?: number[];
};

function mapChange<V>(from: Record<string, V>, to: Record<string, V>): Record<string, V | null> {
  const out: Record<string, V | null> = {};
  for (const key of Object.keys(to)) if (!sameJsonValue(from[key], to[key])) out[key] = to[key]!;
  for (const key of Object.keys(from)) if (!(key in to)) out[key] = null;
  return out;
}

function applyMapChange<V>(from: Record<string, V>, change: Record<string, V | null> | undefined) {
  const out = { ...from };
  for (const [key, value] of Object.entries(change ?? {})) {
    if (value === null) delete out[key];
    else out[key] = value;
  }
  return out;
}

function sentChange(from: SyncedUserFields, to: SyncedUserFields): SentChange {
  const list = <T>(a: T[], b: T[]) => (sameJsonValue(a, b) ? undefined : b);
  return {
    playCounts: mapChange(from.playCounts, to.playCounts),
    trackMoods: mapChange(from.trackMoods, to.trackMoods),
    recentRelPaths: list(from.recentRelPaths, to.recentRelPaths),
    excludedRelPaths: list(from.excludedRelPaths, to.excludedRelPaths),
    excludedAlbumIds: list(from.excludedAlbumIds, to.excludedAlbumIds),
  };
}

function applySentChange(from: SyncedUserFields, change: SentChange): SyncedUserFields {
  return syncedFieldsOf({
    playCounts: applyMapChange(from.playCounts, change.playCounts),
    trackMoods: applyMapChange(from.trackMoods, change.trackMoods),
    recentRelPaths: change.recentRelPaths ?? from.recentRelPaths,
    excludedRelPaths: change.excludedRelPaths ?? from.excludedRelPaths,
    excludedAlbumIds: change.excludedAlbumIds ?? from.excludedAlbumIds,
  });
}

function readRaw(account: string): string | null {
  try {
    return localStorage.getItem(PREFIX + account);
  } catch {
    return null;
  }
}

function writeRaw(account: string, value: unknown): boolean {
  try {
    localStorage.setItem(PREFIX + account, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}

function parse(raw: string | null): SyncBase | null {
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const isObject = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object";
    const revision = Number(parsed.revision);
    const fields = isObject(parsed.fields) ? syncedFieldsOf(parsed.fields) : null;
    let inflight: SyncedUserFields | null = null;
    if (fields && isObject(parsed.sent)) inflight = applySentChange(fields, parsed.sent as SentChange);
    // Before 6.0 the whole state was written twice.
    else if (isObject(parsed.inflight)) inflight = syncedFieldsOf(parsed.inflight);
    return {
      revision: parsed.revision != null && Number.isFinite(revision) ? revision : null,
      fields,
      inflight,
    };
  } catch {
    return null;
  }
}

export class SyncBaseStore {
  /** This tab's last write; `left`: what the storage held after it did not fit. */
  private mem: { account: string; base: SyncBase; left: string | null; stored: boolean } | null = null;

  read(account: string): SyncBase | null {
    const raw = readRaw(account);
    const mem = this.mem?.account === account ? this.mem : null;
    // The storage still holds what our failed write left there: ours is the
    // one to trust. Anything else was written since, by another tab.
    if (mem && (raw == null || (!mem.stored && raw === mem.left))) return mem.base;
    return parse(raw);
  }

  write(account: string, base: SyncBase) {
    const { revision, fields, inflight } = base;
    // Prefs that did not fit are older on disk than this state: the next start
    // would take the difference for plays removed here, and remove them there.
    let stored = storePendingUserPrefs(account);
    if (stored) {
      stored = writeRaw(
        account,
        fields && inflight
          ? { revision, fields, sent: sentChange(fields, inflight) }
          : { revision, fields },
      );
    }
    if (!stored) {
      // Without the journal it may still fit. The revision alone always does
      // (it replaces something longer) and frees the room the prefs need.
      const whole = !!inflight && storePendingUserPrefs(account) && writeRaw(account, { revision, fields });
      if (!whole) {
        writeRaw(account, { revision });
        storePendingUserPrefs(account);
      }
    }
    this.mem = { account, base, stored, left: stored ? null : readRaw(account) };
  }
}
