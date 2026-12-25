/**
 * Where Plectr records live.
 *
 * Per account, synced with the hub user-state as `settings.plectr` through the
 * session's synced-settings API when it exists (`session.syncedSetting` /
 * `session.setSyncedSetting`), and always mirrored in per-account localStorage,
 * for when the hub is away. The hub's copy replaces the mirror every time it
 * comes in; a run saved before that, or on a client without the synced API, is
 * noted there as unsent and joined with best-of semantics (`recordSync.ts`).
 * Files renamed on the hub's disk take their records along (`followMovedFiles`).
 *
 * One-shot imports, per account and device: the legacy client's difficulty
 * (`rekord-plectr-difficulty`) and legacy `plectrBests` if the hub still
 * returns them in the user state.
 */
import { ApiError, api } from "../api";
import { localAccountId } from "../hubScope";
import { session } from "../session.svelte";
import { type SongRow, pathNow } from "../trackMoves";
import { sameJsonValue } from "../userStateMerge";
import { readLegacyPlectrPlayMode } from "./difficulty";
import { RecordMoves, movePlectrRecords, recordsWithoutTrack } from "./recordMoves";
import {
  addRun,
  chosenSettings,
  mirrorJson,
  nothingUnsent,
  parseMirror,
  stillUnsent,
  takeHubCopy,
  withUnsent,
  type PlectrMirror,
  type PlectrUnsent,
} from "./recordSync";
import {
  applyRunToStore,
  countPlectrTracksPlayed,
  emptyPlectrStore,
  mergePlectrBests,
  mergePlectrStores,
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
/** First wait for a scan of the hub to end; each one after it is twice as long. */
const FOLLOW_RETRY_MS = 15_000;

type SyncedSettingsApi = {
  syncedSetting: (key: string) => unknown;
  setSyncedSetting: (key: string, value: unknown, madeFrom?: number | null) => void;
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
  return localAccountId();
}

function readRaw(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function readJson(key: string): unknown {
  try {
    return JSON.parse(readRaw(key) ?? "null");
  } catch {
    return null;
  }
}

/** False: quota or private mode. */
function writeJson(key: string, value: unknown): boolean {
  try {
    localStorage.setItem(key, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}

function readSyncedRaw(): unknown {
  return syncedApi()?.syncedSetting(PLECTR_SETTING_KEY) ?? null;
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

class PlectrPersistence {
  /** Bumped on local writes / account switches: views re-read `store`. */
  revision = $state(0);
  private importing = new Set<string>();
  /** Parsed store, reused until the revision, account or synced value changes. */
  private cache: { rev: number; account: string; synced: unknown; store: PlectrStore } | null = null;
  private known: { scope: string; moves: RecordMoves } | null = null;
  /**
   * Mirrors that did not fit in the storage, by account, and what it holds since
   * (`left`): anything else there was written later, by another tab.
   */
  private unstored = new Map<string, { left: string | null; mirror: PlectrMirror }>();
  /** Set while the hub was still scanning (`followMovedFiles`). */
  private lookAgain: ReturnType<typeof setTimeout> | undefined;

  constructor() {
    session.registerSyncedMerge(PLECTR_SETTING_KEY, (local, remote, rev) => this.hubCopyIn(local, remote, rev), {
      always: true,
      onPushed: (value, account, from, now) => this.noteSent(value, account, from, now),
    });
    // Loaded after the account state came in.
    if (session.userStateHydrated) this.hubCopyIn(readSyncedRaw(), readSyncedRaw(), session.revisionOfSettings);
    if (typeof window !== "undefined") {
      window.addEventListener("rekord-account-session-changed", () => {
        this.revision += 1;
      });
      window.addEventListener("storage", (event) => {
        if (event.key?.startsWith(LOCAL_PREFIX)) this.revision += 1;
      });
    }
  }

  /* ── The mirror ── */

  private readMirror(account: string): PlectrMirror | null {
    const key = LOCAL_PREFIX + account;
    const unstored = this.unstored.get(account);
    if (unstored && unstored.left === readRaw(key)) return unstored.mirror;
    return parseMirror(readJson(key));
  }

  private writeMirror(account: string, mirror: PlectrMirror) {
    const key = LOCAL_PREFIX + account;
    if (writeJson(key, mirrorJson(mirror))) this.unstored.delete(account);
    else this.unstored.set(account, { left: readRaw(key), mirror });
  }

  /** What this device knows, under the paths it was told. */
  private mirrorOf(account: string): PlectrMirror {
    const mirror = this.readMirror(account);
    if (mirror && !mirror.old) return mirror;
    const synced = normalizePlectrStore(readSyncedRaw());
    if (!mirror) return { store: synced, unsent: null, old: false, rev: session.revisionOfSettings };
    return { ...mirror, store: mergePlectrStores(synced, mirror.store) };
  }

  /** Pull / 409 rebase: what goes on in the synced setting, the hub's own value if we add nothing. */
  private hubCopyIn(synced: unknown, hub: unknown, rev: number | null): unknown {
    const account = accountKey();
    const mirror = this.readMirror(account);
    // Nothing was ever saved here: the synced setting is all there is to know.
    if (!mirror) return hub;
    const next = { ...takeHubCopy(mirror, synced, hub, this.moves.all), rev };
    if (!sameJsonValue(next, mirror)) {
      this.writeMirror(account, next);
      this.revision += 1;
    }
    return next.unsent ? next.store : hub;
  }

  /** The hub took `value`, sent for `account` (maybe not the one in use any more). */
  private noteSent(value: unknown, account: string, from: number | null, now: number | null) {
    // Read again: another tab may have added a run meanwhile.
    const mirror = this.readMirror(account);
    if (!mirror || mirror.old) return;
    const sent = value !== undefined;
    const unsent = sent ? stillUnsent(mirror.unsent, normalizePlectrStore(value)) : mirror.unsent;
    // Only other things sent: the records there are still those of `from`, if it was checked.
    const rev = mirror.rev === from && (sent || from != null) ? now : mirror.rev;
    this.writeMirror(account, { ...mirror, unsent, rev });
  }

  /** Every change made here: noted as unsent, then handed to the session to be sent. */
  private commit(
    change: (mine: PlectrUnsent) => PlectrUnsent,
    apply: (store: PlectrStore, mine: PlectrUnsent) => PlectrStore = withUnsent,
  ) {
    const account = accountKey();
    const mirror = this.mirrorOf(account);
    const unsent = change(mirror.unsent ?? nothingUnsent(mirror.store));
    this.save(account, { ...mirror, store: apply(mirror.store, unsent), unsent });
  }

  private save(account: string, mirror: PlectrMirror) {
    this.writeMirror(account, mirror);
    syncedApi()?.setSyncedSetting(PLECTR_SETTING_KEY, mirror.store, mirror.rev);
    this.revision += 1;
  }

  /* ── Reading ── */

  /** Moves of files the hub told of; they are of this hub, account and catalog only. */
  private get moves(): RecordMoves {
    const scope = accountKey();
    if (this.known?.scope !== scope) this.known = { scope, moves: new RecordMoves(askMoves) };
    const { moves } = this.known;
    if (moves.startOver(session.catalogTracks)) this.cache = null;
    return moves;
  }

  /** Current records for the active account (reactive). */
  get store(): PlectrStore {
    const rev = this.revision;
    const account = accountKey();
    const syncedRaw = readSyncedRaw();
    const moves = this.moves;
    const c = this.cache;
    if (c && c.rev === rev && c.account === account && c.synced === syncedRaw) return c.store;
    const store = movePlectrRecords(this.mirrorOf(account).store, moves.all);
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

  /* ── Changes ── */

  setDifficulty(id: DifficultyId) {
    if (this.store.difficulty === id) return;
    this.commit((mine) => ({ ...mine, difficulty: id }));
  }

  setLowEnd(on: boolean) {
    this.setSettings({ lightStage: on ? "on" : "off" });
  }

  setSettings(patch: Partial<PlectrSettings>) {
    const chosen = chosenSettings(this.store.settings, patch);
    this.commit((mine) => ({ ...mine, settings: { ...mine.settings, ...chosen } }));
  }

  /**
   * Saves a run; returns whether it set a new record for its difficulty.
   * Runs that do not count (`opts.eligible === false`) change nothing.
   */
  recordRun(
    relPath: string,
    result: GameResult,
    difficulty: DifficultyId,
    opts: RunApplyOptions & { song?: SongRow | null } = {},
  ): { newRecord: boolean; previous: GameResult | null } {
    const current = this.store;
    // The file may have been renamed during the run, and its name be another's now.
    const { catalogTracks } = session;
    const now = opts.song && pathNow(opts.song, catalogTracks);
    const moved = this.moves.all.get(relPath);
    const inUse = () => catalogTracks.some((t) => t.rel_path === relPath);
    const path = now ?? (moved && !inUse() ? moved : relPath);
    const out = applyRunToStore(current, path, result, difficulty, new Date(), opts);
    if (out.store !== current) {
      this.commit((mine) => addRun(mine, current, out.store, path, difficulty));
    }
    return { newRecord: out.newRecord, previous: out.previous };
  }

  resetRecords() {
    const at = new Date();
    this.commit(
      (mine) => ({ ...mine, records: resetPlectrStore(mine.records, at) }),
      (store) => resetPlectrStore(store, at),
    );
  }

  /**
   * Merges legacy records (legacy `plectrBests` map, e.g. from a legacy
   * user-state.json import) into the account's store.
   */
  importLegacyBests(bests: Record<string, unknown> | null | undefined): number {
    if (!bests || typeof bests !== "object") return 0;
    const store = this.store;
    const records = { ...nothingUnsent(store).records, bests: mergePlectrBests({}, bests) };
    const added = stillUnsent({ records }, store)?.records.bests;
    if (!added) return 0;
    this.commit((mine) => ({
      ...mine,
      records: { ...mine.records, bests: mergePlectrBests(mine.records.bests, added) },
    }));
    return countPlectrTracksPlayed(this.store.bests) - countPlectrTracksPlayed(store.bests);
  }

  /* ── In step with the hub ── */

  /**
   * Records whose track is not in the catalog any more: the hub is asked, once,
   * whether the file was renamed or moved, and then they show under the new
   * path. To be called when the catalog changes.
   */
  async followMovedFiles(retryMs = FOLLOW_RETRY_MS): Promise<void> {
    clearTimeout(this.lookAgain);
    const moves = this.moves;
    const account = accountKey();
    const tracks = session.catalogTracks;
    const store = this.store;
    if (!countPlectrTracksPlayed(store.bests) && !Object.keys(store.byDifficulty).length) return;
    const catalog = new Set(tracks.map((track) => track.rel_path));
    const hasTrack = (relPath: string) => catalog.has(relPath);
    const before = moves.all.size;
    try {
      const learnt = await moves.find(recordsWithoutTrack(store, hasTrack), hasTrack);
      if (this.moves !== moves) return;
      if (learnt || moves.all.size !== before) this.revision += 1;
      const behind = () => {
        const mirror = this.mirrorOf(account);
        const moved = movePlectrRecords(mirror.store, moves.all);
        return moved === mirror.store ? null : { ...mirror, store: moved };
      };
      if (!behind()) return;
      // The hub moves its own copy, all of it at once: doing it here too, on a
      // copy from before that or while it still has to, would move some records
      // twice. What is on an old path after that was saved during the move, or
      // put back by a client before 6.0.
      await session.pullUserState();
      if (this.moves !== moves || !behind()) return;
      const { scanning } = await api.stats();
      if (this.moves !== moves) return;
      // Changed again meanwhile: an old name may be in use by now. Called for that too.
      if (session.catalogTracks !== tracks) return;
      if (scanning) {
        // It may change nothing more, and then nobody would call.
        clearTimeout(this.lookAgain);
        this.lookAgain = setTimeout(() => void this.followMovedFiles(retryMs * 2), retryMs);
        return;
      }
    } catch {
      // Hub away: at the next change.
      return;
    }
    const mirror = this.mirrorOf(account);
    const moved = movePlectrRecords(mirror.store, moves.all);
    if (moved === mirror.store) return;
    const { unsent } = mirror;
    const records = unsent && movePlectrRecords(unsent.records, moves.all);
    this.save(account, { ...mirror, store: moved, unsent: records && { ...unsent, records } });
  }

  /**
   * Another try for what could not be sent (a push the hub refused), and the
   * one-shot legacy imports. Call from views on mount; cheap after the first time.
   */
  async ensureReady(): Promise<void> {
    const account = accountKey();
    const mirror = this.readMirror(account);
    if (session.userStateHydrated && mirror?.unsent) {
      syncedApi()?.setSyncedSetting(PLECTR_SETTING_KEY, mirror.store, mirror.rev);
    }

    const metaKey = META_PREFIX + account;
    const meta = (readJson(metaKey) ?? {}) as LocalMeta;
    if (meta.legacyImported || this.importing.has(account)) return;
    this.importing.add(account);
    try {
      const remote = (await api.getUserState()) as unknown as Record<string, unknown>;
      if (accountKey() !== account) return;
      const settings = (remote?.settings ?? {}) as Record<string, unknown>;
      const legacyDifficulty = readLegacyPlectrPlayMode();
      const { difficulty } = emptyPlectrStore();
      const chosen = normalizePlectrStore(settings[PLECTR_SETTING_KEY]).difficulty !== difficulty;
      if (legacyDifficulty && !chosen && this.store.difficulty === difficulty) {
        this.setDifficulty(legacyDifficulty);
      }
      const legacyBests = (remote?.plectrBests ?? settings.plectrBests) as
        | Record<string, unknown>
        | undefined;
      if (legacyBests) this.importLegacyBests(legacyBests);
      writeJson(metaKey, { ...meta, legacyImported: true } satisfies LocalMeta);
    } catch {
      // Hub offline: try again next time.
    } finally {
      this.importing.delete(account);
    }
  }
}

export const plectrRecords = new PlectrPersistence();
