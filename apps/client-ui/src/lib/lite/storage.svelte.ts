/**
 * The music folder of RE-KORD LITE and the access to it: what Android grants
 * (`window.RekordLiteNative`) and what the hub has of the folder. Nothing polls:
 * the shell tells when access or cards change, and the folder is looked up when the
 * app comes back in front.
 */
import { api, ApiError, type ScanReport } from "../api";
import { LITE_BRIDGE } from "../edition";
import {
  NO_STORAGE,
  parseStorage,
  storageProblem,
  writeLock,
  type PhoneStorage,
  type Picked,
} from "./phoneStorage";
import { forgetTrackFiles } from "./trackFiles";

type Bridge = {
  state(): string;
  requestAllFiles(): void;
  requestListen(): void;
  pickFolder(): void;
};

type Asked = "all" | "listen" | "folder";

const EVENT = "rekord:lite-storage";

function bridge(): Bridge {
  return (window as unknown as Record<string, Bridge>)[LITE_BRIDGE];
}

class Storage {
  /** What Android grants now, and which memories are in. */
  now = $state.raw<PhoneStorage>(NO_STORAGE);
  /** The music folder, as the hub has it; null until one is chosen. */
  folder = $state<string | null>(null);
  /** The hub does not find it. */
  private missing = $state(false);
  /**
   * The last look somebody asked for did not find many tracks, or any at all
   * (`empty`): the hub keeps them until it is told that they are really gone.
   */
  lost = $state.raw<{ tracks: number; empty: boolean } | null>(null);
  /** Something of the system is open because of us, and has not answered yet. */
  asking = $state<Asked | null>(null);
  /** The dialog to choose another music folder is open (`StorageNotice` holds it). */
  choosing = $state(false);

  readonly problem = $derived(storageProblem(this.now, this.folder, this.missing));
  /** Why titles, lyrics and covers cannot be written next to the music, nor files deleted. */
  readonly lock = $derived(writeLock(this.now, this.folder));
  readonly listenOnly = $derived(this.lock != null);

  private waiting: ((picked: Picked | null) => void) | null = null;
  private heard: (() => void)[] = [];
  private bound = false;

  /**
   * First look, and from here on the shell tells what changes. Returns the folder
   * picked for a page that Android destroyed meanwhile, if there is one.
   */
  init(): Picked | null {
    const { storage, picked } = parseStorage(bridge().state());
    this.now = storage;
    if (!this.bound) {
      this.bound = true;
      window.addEventListener(EVENT, (e) => this.onAnswer((e as CustomEvent).detail));
      document.addEventListener("visibilitychange", () => {
        if (document.visibilityState === "visible" && this.folder) void this.checkFolder();
      });
    }
    return picked;
  }

  /** Runs when the music can be read again. Returns how to stop. */
  onMusicBack(fn: () => void): () => void {
    this.heard = [...this.heard, fn];
    return () => {
      this.heard = this.heard.filter((f) => f !== fn);
    };
  }

  private onAnswer(detail: unknown) {
    const before = this.problem;
    const access = this.now.access;
    const { storage, picked } = parseStorage(detail);
    this.now = storage;
    this.asking = null;
    const waiting = this.waiting;
    this.waiting = null;
    waiting?.(picked);
    // Access given or widened, a card put back: the hub looks at the folder again.
    if (this.folder && (this.problem !== before || storage.access !== access)) void this.lookAgain();
  }

  private ask(what: Asked, open: () => void): Promise<Picked | null> {
    // An answer that will never come (the page of the settings was already open).
    this.waiting?.(null);
    this.asking = what;
    return new Promise((resolve) => {
      this.waiting = resolve;
      open();
    });
  }

  /** Resolves once the person is back, whatever they decided: look at `now`. */
  async requestAll(): Promise<void> {
    await this.ask("all", () => bridge().requestAllFiles());
  }

  async requestListen(): Promise<void> {
    await this.ask("listen", () => bridge().requestListen());
  }

  /** The system's folder picker. */
  pick(): Promise<Picked | null> {
    return this.ask("folder", () => bridge().pickFolder());
  }

  /** Which folder the hub has, from the hub. */
  async loadFolder(): Promise<string | null> {
    const { music_root } = await api.musicPath();
    if (music_root !== this.folder) forgetTrackFiles();
    this.folder = music_root;
    if (this.folder) void this.checkFolder();
    return this.folder;
  }

  /**
   * Make `path` the music folder: the hub starts reading it. Throws the hub's
   * `music_root_not_directory` when there is no such folder.
   */
  async setFolder(path: string): Promise<void> {
    const { music_root } = await api.setMusicPath(path);
    forgetTrackFiles();
    this.folder = music_root;
    this.missing = false;
    this.lost = null;
  }

  noteScan(report: ScanReport | null) {
    this.lost = report?.pruneSkipped
      ? { tracks: report.missingTracks ?? 0, empty: report.scannedFiles === 0 }
      : null;
  }

  async checkFolder(): Promise<void> {
    try {
      const watch = await api.watchStatus();
      const was = this.problem;
      this.missing = watch.rootMissing === true;
      if (was && !this.problem) this.tell();
    } catch {
      /* the hub is not answering: that is said elsewhere */
    }
  }

  /** A track did not open: is it the whole music that cannot be reached? Looks now. */
  async outOfReach(): Promise<boolean> {
    this.now = parseStorage(bridge().state()).storage;
    // A folder that was gone may be there again, and only the hub knows.
    if (!this.problem || this.problem === "folder") await this.checkFolder();
    return this.problem != null;
  }

  /** The same folder once more: the hub compares it with what it knows, now. */
  private async lookAgain(): Promise<void> {
    if (!this.folder || this.now.access === "none") return;
    try {
      await this.setFolder(this.folder);
    } catch (e) {
      this.missing = e instanceof ApiError && e.code === "music_root_not_directory";
      return;
    }
    if (!this.problem) this.tell();
  }

  private tell() {
    for (const fn of this.heard) fn();
  }
}

export const phoneStorage = new Storage();
