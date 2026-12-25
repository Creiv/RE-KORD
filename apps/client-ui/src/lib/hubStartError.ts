/**
 * Why the hub inside the desktop app (RE-KORD Server) did not start, as the shell's
 * `embedded_hub_error` command tells it. The codes are those of
 * `crates/core/src/desktop_hub.rs`; no Svelte here, the node tests import this file.
 */

export type HubStartError = {
  code: string;
  /** What goes with the code: a path, an address, the words of the system. */
  detail: string;
};

const KEYS: Record<string, string> = {
  access_key_config: "connect.embeddedHubKeyError",
  hub_config: "connect.embeddedHubConfigError",
  hub_address: "connect.embeddedHubAddressError",
  port_in_use: "connect.embeddedHubPortError",
  data_dir: "connect.embeddedHubDataError",
};

/** Text for the window; a code it does not know still shows what the shell said. */
export function hubStartErrorText(
  error: HubStartError | null,
  t: (key: string, vars?: Record<string, string | number>) => string,
): string {
  if (!error?.code) return "";
  const key = KEYS[error.code] ?? "connect.embeddedHubError";
  return t(key, { detail: error.detail || error.code });
}
