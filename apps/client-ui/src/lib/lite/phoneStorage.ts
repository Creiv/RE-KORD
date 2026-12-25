/**
 * The storage of the phone as `window.RekordLiteNative` tells it (`RekordLite.kt`),
 * and what follows from it: which folders to propose, what stands between the app and
 * the music. No Svelte here; the state is in `storage.svelte.ts`.
 */

/** `all`: read and write everywhere. `listen`: audio files, to read. */
export type StorageAccess = "all" | "listen" | "none";

/** The phone's own memory comes first, then cards and sticks. */
export type StorageRoot = {
  path: string;
  label: string;
  removable: boolean;
  /** Nothing can be written there, whatever access was given: a card up to Android 10. */
  readOnly?: true;
};

export type PhoneStorage = { access: StorageAccess; sdk: number; roots: StorageRoot[] };

/** Answer of the system's folder picker. */
export type Picked = { path: string } | { error: string };

export const NO_STORAGE: PhoneStorage = { access: "none", sdk: 0, roots: [] };

/** From here on the access to all files is a switch in the system settings. */
const ALL_FILES_SDK = 30;

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null;
}

function parsePicked(raw: unknown): Picked | null {
  if (!isRecord(raw)) return null;
  if (typeof raw.path === "string" && raw.path) return { path: raw.path };
  return typeof raw.error === "string" && raw.error ? { error: raw.error } : null;
}

/** The JSON of `state()`, or the `detail` of `rekord:lite-storage`. */
export function parseStorage(raw: unknown): { storage: PhoneStorage; picked: Picked | null } {
  let value = raw;
  if (typeof raw === "string") {
    try {
      value = JSON.parse(raw);
    } catch {
      value = null;
    }
  }
  if (!isRecord(value)) return { storage: NO_STORAGE, picked: null };
  const roots = (Array.isArray(value.roots) ? value.roots : []).filter(isRecord).flatMap((r) =>
    typeof r.path === "string" && r.path
      ? [
          {
            path: trimSlash(r.path),
            label: String(r.label ?? ""),
            removable: r.removable === true,
            ...(r.readOnly === true && { readOnly: true as const }),
          },
        ]
      : [],
  );
  const access = value.access === "all" || value.access === "listen" ? value.access : "none";
  return {
    storage: { access, sdk: Number(value.sdk) || 0, roots },
    picked: parsePicked(value.picked),
  };
}

function trimSlash(path: string): string {
  return path.length > 1 ? path.replace(/\/+$/, "") : path;
}

function isUnder(path: string, root: string): boolean {
  return path === root || path.startsWith(`${root}/`);
}

/** The storage a folder is on, among those that are in now. */
export function rootOf(path: string, roots: readonly StorageRoot[]): StorageRoot | null {
  return roots.find((r) => isUnder(trimSlash(path), r.path)) ?? null;
}

/**
 * What keeps titles, lyrics and covers from being written next to the music, and files
 * from being deleted: the card itself, or the access that was given.
 */
export function writeLock(storage: PhoneStorage, folder: string | null): "card" | "access" | null {
  if (folder && rootOf(folder, storage.roots)?.readOnly) return "card";
  return storage.access === "listen" ? "access" : null;
}

/** Does granting everything go through a page of the system settings? */
export function grantsInSettings(storage: PhoneStorage): boolean {
  return storage.sdk >= ALL_FILES_SDK;
}

export type FolderPlace = {
  /** `phone`: its own memory; `card`: named by `label` (empty when it is out). */
  place: "phone" | "card";
  label: string;
  /** Folder inside it, "" for all of it. */
  folder: string;
};

/** A path in the words of who owns the phone: where, and which folder there. */
export function placeOf(path: string, roots: readonly StorageRoot[]): FolderPlace {
  const clean = trimSlash(path);
  const root = rootOf(clean, roots);
  if (root) {
    return {
      place: root.removable ? "card" : "phone",
      label: root.removable ? root.label : "",
      folder: clean.slice(root.path.length + 1),
    };
  }
  const card = /^\/storage\/(?!emulated\/|self\/)[^/]+\/?(.*)$/.exec(clean);
  if (card) return { place: "card", label: "", folder: card[1] };
  return { place: "phone", label: "", folder: clean.replace(/^\/storage\/emulated\/\d+\/?/, "") };
}

/**
 * The folders offered without the system's picker, which from Android 11 on refuses
 * the most likely ones: `Download`, and the top of the memory or of a card. The first
 * is the one to propose.
 */
export function folderChoices(roots: readonly StorageRoot[]): string[] {
  return roots.flatMap((r) =>
    r.removable
      ? [`${r.path}/Music`, r.path]
      : [`${r.path}/Music`, `${r.path}/Download`, r.path],
  );
}

/**
 * What keeps the music from being played, worst first:
 * - `access`: Android gives no access (never asked, or taken back);
 * - `card`: the folder is on a card or a stick that is not in;
 * - `folder`: the folder is gone or has another name.
 */
export type StorageProblem = "access" | "card" | "folder";

export function storageProblem(
  storage: PhoneStorage,
  folder: string | null,
  /** The hub looked for the folder and it was not there. */
  missing: boolean,
): StorageProblem | null {
  if (storage.access === "none") return "access";
  if (!folder) return null;
  if (!rootOf(folder, storage.roots) && placeOf(folder, storage.roots).place === "card") return "card";
  return missing ? "folder" : null;
}
