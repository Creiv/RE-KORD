/**
 * Small rules shared by the fields of the panel. No Svelte here: the node tests
 * import this file directly.
 */

type Control = HTMLInputElement | HTMLSelectElement;

/**
 * For controls that show a saved value (`checked={saved}`) and save as soon as they
 * change. When the hub refuses, the saved value is the same as before, so Svelte has
 * nothing to redraw and the browser keeps the refused choice: put the saved one back.
 */
export async function showSaved(
  control: Control,
  saving: Promise<unknown>,
  saved: () => boolean | string | number | undefined,
) {
  await saving;
  const value = saved();
  if (value === undefined) return;
  if (typeof value === "boolean") (control as HTMLInputElement).checked = value;
  else control.value = String(value);
}

/** What a number field may send: whole and within the hub's limits; null when it is empty. */
export function inRange(typed: number | null | undefined, min: number, max: number): number | null {
  if (typed == null || !Number.isFinite(typed)) return null;
  return Math.min(max, Math.max(min, Math.round(typed)));
}
