/**
 * Where Plectr records live.
 *
 * Per account, synced with the hub user-state as `settings.plectr` through the
 * session's synced-settings API when it exists (`session.syncedSetting` /
 * `session.setSyncedSetting`); otherwise — and always as an offline mirror —
 * in per-account localStorage. Both copies are merged with best-of semantics
 * (`mergePlectrStores`), so a run saved before the account state arrived, or
 * on a client without the synced API, is never lost. Files renamed on the hub's
 * disk take their records along in both (`followMovedFiles`).
 *
 * One-shot imports, per account and device: the legacy client's difficulty
 * (`rekord-plectr-difficulty`) and legacy `plectrBests` if the hub still
 * returns them in the user state.
 */
import { getSelectedAccountId } from "../account";
import { ApiError, api } from "../api";
import { getServerBaseUrl } from "../config";
import { session } from "../session.svelte";
import { readLegacyPlectrPlayMode } from "./difficulty";
import { RecordMoves, joinPlectrStores, movePlectrRecords, recordsWithoutTrack } from "./recordMoves";
import {
  applyRunToStore,
  countPlectrTracksPlayed,
  emptyPlectrStore,
  mergePlectrBests,
  mergePlectrStores,
  normalizePlectrSettings,
  normalizePlectrStore,
  resetPlectrStore,
  type PlectrSettings,
  type PlectrStore,
  type RunApplyOptions,
} from "./records";
import type { DifficultyId, GameResult } from "./types";

export const PLECTR_SETTING_KEY = "plectr";
const LOCAL_PREFIX = "rekord.next.plectr.";
const META_PREFIX = "rekord.next.plectr.meta.";

type SyncedSettingsApi = {
  syncedSetting: (key: string) => unknown;
  setSyncedSetting: (key: string, value: unknown) => void;
};

type LocalMeta = { legacyImported?: boolean };

function syncedApi(): SyncedSettingsApi | null {
  const s = session as unknown as Partial<SyncedSettingsApi>;
  if (typeof s.syncedSetting === "function" && typeof s.setSyncedSetting === "function") {
    return s as SyncedSettingsApi;
  }
  return null;
}

function accountKey(): string {
  return (getSelectedAccountId() || "").trim() || "default";
}

function readJson(key: string): unknown {
  try {
    const raw = localStorage.getItem(key);
    return raw ? JSON.parse(raw) : null;
  } catch {
    return null;
  }
}

function writeJson(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    /* quota / private mode: the synced copy still has it */
  }
}

function readLocal(): PlectrStore {
  return normalizePlectrStore(readJson(LOCAL_PREFIX + accountKey()));
}

function readSyncedRaw(): unknown {
  return syncedApi()?.syncedSetting(PLECTR_SETTING_KEY) ?? null;
}

function readSynced(): PlectrStore | null {
  const raw = readSyncedRaw();
  return raw == null ? null : normalizePlectrStore(raw);
}

/** Old path → new one; a hub that does not know the question knows of none. */
async function askMoves(relPaths: string[]): Promise<Record<string, string>> {
  try {
    return (await api.movedTracks(relPaths)).moved;
  } catch (e) {
    if (e instanceof ApiError && (e.status === 404 || e.status === 405)) return {};
    throw e;
  }
}

function lowEndOf(settings: PlectrSettings): boolean | null {
  return settings.lightStage === "on" ? true : settings.lightStage === "off" ? false : null;
}

class PlectrPersistence {
  /** Bumped on local writes / account switches: views re-read `store`. */
  revision = $state(0);
  private importing = new Set<string>();
  /** Parsed store, reused until the revision, account or synced value changes. */
  private cache: { rev: number; account: string; synced: unknown; store: PlectrStore } | null = null;
  private known: { scope: string; moves: RecordMoves } | null = null;

  constructor() {
    // Pull / 409 rebase: combine this device's records with the hub's instead
    // of letting one copy replace the other. Hub first, as in `store`.
    session.registerSyncedMerge(PLECTR_SETTING_KEY, (local, remote) => {
      const mine = normalizePlectrStore(local);
      if (remote == null) return movePlectrRecords(mine, this.moves.all);
      return joinPlectrStores(remote, mine, this.moves.all);
    });
    if (typeof window !== "undefined") {
      window.addEventListener("rekord-account-session-changed", () => {
        this.revision += 1;
      });
      window.addEventListener("storage", (event) => {
        if (event.key?.startsWith(LOCAL_PREFIX)) this.revision += 1;
      });
    }
  }

  /** Moves of files the hub told of; they are of this hub and account only. */
  private get moves(): RecordMoves {
    const scope = `${getServerBaseUrl()}\n${accountKey()}`;
    if (this.known?.scope !== scope) this.known = { scope, moves: new RecordMoves(askMoves) };
    return this.known.moves;
  }

  /** Current records for the active account (reactive). */
  get store(): PlectrStore {
    const rev = this.revision;
    const account = accountKey();
    const syncedRaw = readSyncedRaw();
    const c = this.cache;
    if (c && c.rev === rev && c.account === account && c.synced === syncedRaw) return c.store;
    const local = readLocal();
    const synced = syncedRaw == null ? null : normalizePlectrStore(syncedRaw);
    const both = synced ? mergePlectrStores(synced, local) : local;
    const store = movePlectrRecords(both, this.moves.all);
    this.cache = { rev, account, synced: syncedRaw, store };
    return store;
  }

  get settings(): PlectrSettings {
    return this.store.settings;
  }

  get difficulty(): DifficultyId {
    return this.store.difficulty;
  }

  get tracksPlayed(): number {
    return countPlectrTracksPlayed(this.store.bests);
  }

  private write(next: PlectrStore) {
    writeJson(LOCAL_PREFIX + accountKey(), next);
    syncedApi()?.setSyncedSetting(PLECTR_SETTING_KEY, next);
    this.revision += 1;
  }

  update(fn: (store: PlectrStore) => PlectrStore): PlectrStore {
    const next = fn(this.store);
    this.write(next);
    return next;
  }

  setDifficulty(id: DifficultyId) {
    if (this.store.difficulty === id) return;
    this.update((s) => ({ ...s, difficulty: id }));
  }

  setLowEnd(on: boolean) {
    this.setSettings({ lightStage: on ? "on" : "off" });
  }

  setSettings(patch: Partial<PlectrSettings>) {
    this.update((s) => {
      const settings = normalizePlectrSettings({ ...s.settings, ...patch });
      return { ...s, settings, lowEnd: lowEndOf(settings) };
    });
  }

  /**
   * Saves a run; returns whether it set a new record for its difficulty.
   * Runs that do not count (`opts.eligible === false`) change nothing.
   */
  recordRun(
    relPath: string,
    result: GameResult,
    difficulty: DifficultyId,
    opts: RunApplyOptions = {},
  ): { newRecord: boolean; previous: GameResult | null } {
    const current = this.store;
    // The file may have been renamed during the run.
    const path = this.moves.all.get(relPath) ?? relPath;
    const out = applyRunToStore(current, path, result, difficulty, new Date(), opts);
    if (out.store !== current) this.write(out.store);
    return { newRecord: out.newRecord, previous: out.previous };
  }

  resetRecords() {
    this.update((s) => resetPlectrStore(s));
  }

  /**
   * Merges legacy records (legacy `plectrBests` map, e.g. from a legacy
   * user-state.json import) into the account's store.
   */
  importLegacyBests(bests: Record<string, unknown> | null | undefined): number {
    if (!bests || typeof bests !== "object") return 0;
    const before = countPlectrTracksPlayed(this.store.bests);
    const next = this.update((s) => ({ ...s, bests: mergePlectrBests(s.bests, bests) }));
    return countPlectrTracksPlayed(next.bests) - before;
  }

  /**
   * Records whose track is not in the catalog any more: the hub is asked, once,
   * whether the file was renamed or moved, and then they take the new path in
   * both copies. To be called when the catalog changes.
   */
  async followMovedFiles(): Promise<void> {
    const store = this.store;
    if (!countPlectrTracksPlayed(store.bests) && !Object.keys(store.byDifficulty).length) return;
    const moves = this.moves;
    const catalog = new Set(session.catalogTracks.map((track) => track.rel_path));
    const hasTrack = (relPath: string) => catalog.has(relPath);
    try {
      if (!(await moves.find(recordsWithoutTrack(store, hasTrack), hasTrack))) return;
    } catch {
      // Hub away: at the next change.
      return;
    }
    if (this.moves !== moves) return;
    const local = readLocal();
    const movedLocal = movePlectrRecords(local, moves.all);
    if (movedLocal !== local) writeJson(LOCAL_PREFIX + accountKey(), movedLocal);
    const synced = readSynced();
    const movedSynced = synced && movePlectrRecords(synced, moves.all);
    // The hub has usually moved its copy by itself, and there is nothing to push.
    if (movedSynced !== synced) syncedApi()?.setSyncedSetting(PLECTR_SETTING_KEY, movedSynced);
    this.revision += 1;
  }

  /**
   * Pushes this device's copy into the synced setting when it holds records
   * the account does not have yet, and runs the one-shot legacy imports.
   * Call from views on mount; cheap after the first time.
   */
  async ensureReady(): Promise<void> {
    const account = accountKey();
    const synced = readSyncedRaw();
    if (synced != null) {
      const joined = joinPlectrStores(synced, readLocal(), this.moves.all);
      if (joined !== synced) syncedApi()?.setSyncedSetting(PLECTR_SETTING_KEY, joined);
    }

    const metaKey = META_PREFIX + account;
    const meta = (readJson(metaKey) ?? {}) as LocalMeta;
    if (meta.legacyImported || this.importing.has(account)) return;
    this.importing.add(account);
    try {
      const legacyDifficulty = readLegacyPlectrPlayMode();
      if (legacyDifficulty && this.store.difficulty === emptyPlectrStore().difficulty) {
        this.update((s) => ({ ...s, difficulty: legacyDifficulty }));
      }
      try {
        const remote = (await api.getUserState()) as unknown as Record<string, unknown>;
        const settings = (remote?.settings ?? {}) as Record<string, unknown>;
        const legacyBests = (remote?.plectrBests ?? settings.plectrBests) as
          | Record<string, unknown>
          | undefined;
        if (accountKey() === account && legacyBests) this.importLegacyBests(legacyBests);
      } catch {
        // Hub offline: try again next time.
        return;
      }
      writeJson(metaKey, { ...meta, legacyImported: true } satisfies LocalMeta);
    } finally {
      this.importing.delete(account);
    }
  }
}

export const plectrRecords = new PlectrPersistence();
