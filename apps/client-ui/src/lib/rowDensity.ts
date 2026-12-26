/**
 * Height of the track rows (Settings › Interface), saved per device.
 *
 * "normal" is the built-in look; "compact" fits about half as many tracks again
 * in the same space. Like the widths (`layoutWidth.ts`) it stays in this device's
 * localStorage: the same account wants close rows on a desk and roomy ones on a
 * phone. It reaches the page as an attribute on <html> read only by
 * `styles/library/track-row.css`: no script lays anything out.
 */

export type RowDensity = "normal" | "compact";

export const ROW_DENSITY_ATTR = "data-rk-rows";

const STORAGE_KEY = "rekord.next.device.rowDensity";

export function normalizeRowDensity(raw: unknown): RowDensity {
  return raw === "compact" ? "compact" : "normal";
}

export function loadRowDensity(): RowDensity {
  try {
    return normalizeRowDensity(localStorage.getItem(STORAGE_KEY));
  } catch {
    return "normal";
  }
}

export function saveRowDensity(density: RowDensity): void {
  try {
    if (density === "normal") localStorage.removeItem(STORAGE_KEY);
    else localStorage.setItem(STORAGE_KEY, density);
  } catch {
    /* private mode / quota: it still applies to this page */
  }
}

export function applyRowDensity(
  density: RowDensity,
  root: HTMLElement | undefined = typeof document !== "undefined"
    ? document.documentElement
    : undefined,
): void {
  if (!root) return;
  if (density === "normal") root.removeAttribute(ROW_DENSITY_ATTR);
  else root.setAttribute(ROW_DENSITY_ATTR, density);
}

let storageBound = false;

/** Boot: apply this device's choice and follow changes made in other tabs. */
export function initRowDensity(): void {
  applyRowDensity(loadRowDensity());
  if (storageBound || typeof window === "undefined") return;
  storageBound = true;
  window.addEventListener("storage", (event: StorageEvent) => {
    if (event.key == null || event.key === STORAGE_KEY) applyRowDensity(loadRowDensity());
  });
}
