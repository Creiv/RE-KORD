/**
 * How RE-KORD LITE starts: ask the shell where the hub inside the app is, then, the
 * first time, which folder the music is in. Port and key are new at every start and
 * stay in memory (`config.ts`, `accessKey.ts`).
 */
import { setAccessKey } from "../accessKey";
import { ApiError } from "../api";
import { getServerBaseUrl, setServerBaseUrl } from "../config";
import { embeddedHub } from "../embeddedHub.svelte";
import type { HubStartError } from "../hubStartError";
import { describeError } from "../toasts.svelte";
import { t } from "../i18n.svelte";
import { folderChoices, placeOf } from "./phoneStorage";
import { phoneStorage } from "./storage.svelte";
import { folderName } from "./words";

type HubAnswer = { base: string; accessKey: string } | { error: HubStartError };

/**
 * What the person asked for when the system took over the screen. Android may close
 * the app meanwhile: the page that comes back goes on by itself.
 */
const WISH_KEY = "rekord.lite.start";
type Wish = { folder: string; access: "all" | "listen" };

function savedWish(): Wish | null {
  try {
    const raw = JSON.parse(localStorage.getItem(WISH_KEY) ?? "null") as Partial<Wish> | null;
    if (typeof raw?.folder !== "string" || (raw.access !== "all" && raw.access !== "listen")) return null;
    return { folder: raw.folder, access: raw.access };
  } catch {
    return null;
  }
}

function saveWish(wish: Wish | null) {
  try {
    if (wish) localStorage.setItem(WISH_KEY, JSON.stringify(wish));
    else localStorage.removeItem(WISH_KEY);
  } catch {
    /* only costs a tap */
  }
}

/** Where the hub is, as the shell says; `retry` starts one that failed again. */
async function askShell(retry: boolean): Promise<HubStartError | null> {
  let answer: HubAnswer;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    answer = await invoke<HubAnswer>("lite_hub", { retry });
  } catch (e) {
    return { code: "hub_failed", detail: e instanceof Error ? e.message : String(e) };
  }
  if ("error" in answer) return answer.error;
  if (answer.base !== getServerBaseUrl()) setServerBaseUrl(answer.base);
  setAccessKey(answer.base, answer.accessKey);
  return null;
}

/**
 * The hub does not answer: is it still where it was? One that had to be started
 * again has another port and another key.
 */
export async function findHubAgain(): Promise<void> {
  embeddedHub.tell(await askShell(true));
}

export type StartStep =
  | "starting"
  /** The hub did not start: `error` says why. */
  | "failed"
  /** The music folder is to be chosen. */
  | "folder"
  | "ready";

class LiteStart {
  step = $state<StartStep>("starting");
  error = $state<HubStartError | null>(null);
  /** Folder proposed or chosen. */
  folder = $state("");
  /** The system was asked, and the person came back without what was asked for. */
  refused = $state(false);
  /** Something about the folder, already in the user's language. */
  problem = $state("");
  busy = $state(false);

  /** Picked for a page that Android closed behind the picker. */
  private picked = "";

  /** True when the app can open. Until a `retry` is answered, what went wrong stays said. */
  async open(retry = false): Promise<boolean> {
    if (this.busy) return false;
    this.busy = true;
    try {
      return await this.look(retry);
    } finally {
      this.busy = false;
    }
  }

  private async look(retry: boolean): Promise<boolean> {
    if (!retry) this.step = "starting";
    const picked = phoneStorage.init();
    if (picked && "path" in picked) this.picked = picked.path;
    let error = await askShell(retry);
    let root: string | null = null;
    if (!error) {
      try {
        root = await phoneStorage.loadFolder();
      } catch (e) {
        error = { code: "hub_failed", detail: describeError(e) };
      }
    }
    this.error = error;
    if (error) {
      this.step = "failed";
      return false;
    }
    if (root) {
      if (this.picked) await phoneStorage.setFolder(this.picked).catch(() => {});
      return this.ready();
    }
    const wish = savedWish();
    const choices = folderChoices(phoneStorage.now.roots);
    this.folder = this.picked || wish?.folder || choices[0] || "";
    this.step = "folder";
    if (!wish || this.picked) return false;
    if (this.granted(wish.access)) return this.useFolder();
    this.refused = true;
    return false;
  }

  /** The one button of the first page: get the access if there is none yet, then go. */
  async begin(access: "all" | "listen"): Promise<boolean> {
    if (this.busy) return false;
    this.busy = true;
    this.refused = false;
    this.problem = "";
    try {
      if (!this.granted(access)) {
        saveWish({ folder: this.folder, access });
        await (access === "all" ? phoneStorage.requestAll() : phoneStorage.requestListen());
        if (!this.granted(access)) {
          this.refused = true;
          return false;
        }
      }
      return await this.useFolder();
    } finally {
      this.busy = false;
    }
  }

  choose(path: string) {
    this.folder = path;
    this.problem = "";
  }

  private granted(access: "all" | "listen"): boolean {
    const now = phoneStorage.now.access;
    return now === "all" || now === access;
  }

  private async useFolder(): Promise<boolean> {
    try {
      await phoneStorage.setFolder(this.folder);
    } catch (e) {
      this.problem = folderError(e, this.folder);
      saveWish(null);
      return false;
    }
    return this.ready();
  }

  private ready(): boolean {
    saveWish(null);
    this.step = "ready";
    return true;
  }
}

/** Why a folder cannot be the music folder. */
export function folderError(e: unknown, path: string): string {
  if (e instanceof ApiError && e.code === "music_root_not_directory") {
    return t("lite.folder.notThere", { folder: folderName(placeOf(path, phoneStorage.now.roots)) });
  }
  return describeError(e);
}

export const liteStart = new LiteStart();
