/** The hub inside the desktop app: asked why it did not start when none answers. */
import { hubStartErrorText, type HubStartError } from "./hubStartError";
import { t } from "./i18n.svelte";
import { isDesktopShell } from "./platform/env";

class EmbeddedHub {
  private error = $state<HubStartError | null>(null);

  /** Why this computer has no hub, in the user's language; empty when it is fine. */
  readonly problem = $derived(hubStartErrorText(this.error, t));

  /** Only the server flavor has something to say; elsewhere this changes nothing. */
  async check() {
    if (!isDesktopShell()) return;
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      this.error = await invoke<HubStartError | null>("embedded_hub_error");
    } catch {
      /* a shell without the command */
    }
  }
}

export const embeddedHub = new EmbeddedHub();
