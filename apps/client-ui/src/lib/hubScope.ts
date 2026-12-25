/**
 * Whose data is what this device keeps. Accounts are told apart by an id that
 * repeats from hub to hub ("default" is on every one), so everything local
 * (preferences, queue, what was agreed with the hub, records) is kept per hub
 * and account.
 *
 * The first hub ever used here has no suffix: its data are where versions
 * before 6.0 left them. The others get `<account>@<scope>`. A hub is known by
 * the id it declares (`hubId` in `/health`, hub ≥ 6.0), so its addresses (home
 * network, tunnel) share the same data; one that declares none is known by its
 * address alone. RE-KORD LITE has one hub, its own, under a new address at every
 * start: no suffix, and no addresses to remember.
 */
import { hubOrigin } from "./accessKey";
import { getSelectedAccountId } from "./account";
import { getServerBaseUrl } from "./config";
import { edition } from "./edition";
import { isTauri } from "./platform/env";

const STORAGE_KEY = "rekord.next.hubs";
/** Addresses remembered per hub: a quick tunnel has a new one at every start. */
const MAX_ORIGINS = 20;

type KnownHub = {
  /** "" for the first one. */
  scope: string;
  id: string | null;
  origins: string[];
};

/** In-memory copies: every read of the preferences goes through here. */
let hubs: KnownHub[] | undefined;
let here: { base: string; scope: string } | null = null;

function knownHubs(): KnownHub[] {
  if (hubs) return hubs;
  let list: unknown = null;
  try {
    list = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
  } catch {
    /* unreadable: start over */
  }
  hubs = (Array.isArray(list) ? (list as Partial<KnownHub>[]) : [])
    .filter((h) => typeof h?.scope === "string" && Array.isArray(h.origins))
    .map((h) => ({
      scope: h.scope!,
      id: typeof h.id === "string" ? h.id : null,
      origins: h.origins!.filter((o) => typeof o === "string"),
    }));
  return hubs;
}

function save() {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(hubs));
  } catch {
    /* private mode: kept for this page */
  }
}

/** Null while no hub is chosen: the page of a native shell is not one. */
function originOf(base: string): string | null {
  if (!edition.remoteHub) return null;
  return base.trim() || !isTauri() ? hubOrigin(base) : null;
}

function hasData(scope: string): boolean {
  try {
    for (let i = 0; i < localStorage.length; i++) {
      if (localStorage.key(i)?.endsWith(`@${scope}`)) return true;
    }
  } catch {
    /* nothing stored */
  }
  return false;
}

/** The hub at `origin`, noted as such: known by `id` first, by address otherwise. */
function hubAt(origin: string, id: string | null): KnownHub {
  const list = knownHubs();
  const atOrigin = list.find((h) => h.origins.includes(origin));
  let hub = id ? list.find((h) => h.id === id) : atOrigin;
  if (hub && hub === atOrigin) return hub;
  if (!hub && atOrigin && atOrigin.id == null) {
    atOrigin.id = id;
    save();
    return atOrigin;
  }
  if (atOrigin) {
    // Another hub answers here now, or a known one under one more address.
    atOrigin.origins = atOrigin.origins.filter((o) => o !== origin);
    const unused = !atOrigin.origins.length && atOrigin.id == null;
    if (unused && atOrigin.scope && !hasData(atOrigin.scope)) list.splice(list.indexOf(atOrigin), 1);
  }
  if (!hub) {
    const last = Math.max(1, ...list.map((h) => Number(h.scope.slice(1)) || 0));
    hub = { scope: list.length ? `h${last + 1}` : "", id, origins: [] };
    list.push(hub);
  }
  hub.origins = [...hub.origins, origin].slice(-MAX_ORIGINS);
  save();
  return hub;
}

/** Suffix of the hub in use; "" for the first one (and before there is any). */
export function hubScope(): string {
  const base = getServerBaseUrl();
  if (here?.base !== base) {
    const origin = originOf(base);
    here = { base, scope: origin ? hubAt(origin, null).scope : "" };
  }
  return here.scope;
}

/** A hub's `hubId`, or null (hub < 6.0, access key missing). */
export function cleanHubId(raw: unknown): string | null {
  return typeof raw === "string" && /^[\w-]{8,64}$/.test(raw) ? raw : null;
}

/**
 * The hub at `base` declares this id: note it. Its suffix may differ from what
 * the address alone said; for the hub in use, `localAccountId` follows at once.
 */
export function noteHub(base: string, id: string | null): string {
  const origin = originOf(base);
  if (!origin) return "";
  const { scope } = hubAt(origin, id);
  here = null;
  return scope;
}

/** Key of an account's data on this device: `account`, or `account@scope`. */
export function localAccountId(account: string | null = getSelectedAccountId(), scope = hubScope()): string {
  const id = (account || "").trim() || "default";
  return scope ? `${id}@${scope}` : id;
}

if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
  window.addEventListener("storage", (event: StorageEvent) => {
    if (event.key != null && event.key !== STORAGE_KEY) return;
    hubs = undefined;
    here = null;
  });
}
