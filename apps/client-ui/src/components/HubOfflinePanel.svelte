<script lang="ts">
  /**
   * The hub does not answer: said in the middle of the screen, over everything, with
   * the two ways out (try now, another hub). It never takes the app away: closed, the
   * app stays usable and "Hub offline" in the top bar brings it back. It goes away by
   * itself when the hub answers. Replaces the banner at the top of the page and the
   * connect screen that opened on its own (issues #100, #117).
   */
  import { Button, modalSurface, uiLabels } from "@rekord/ui";
  import { connectGate } from "../lib/connect.svelte";
  import { edition } from "../lib/edition";
  import { embeddedHub } from "../lib/embeddedHub.svelte";
  import { isThisComputer } from "../lib/hubAddress";
  import { t } from "../lib/i18n.svelte";
  import { pageInBackground } from "../lib/nativeMedia";
  import { session } from "../lib/session.svelte";

  /** A network that changes hands (Wi-Fi to mobile) is back before this. */
  const SHOW_AFTER_S = 3;

  let offlineFor = $state(0);
  /** Seconds of outage with the app in view: a phone in a pocket does not count. */
  let seenFor = $state(0);

  $effect(() => {
    const since = session.hubDownSince;
    offlineFor = 0;
    seenFor = 0;
    if (since == null) return;
    const tick = () => {
      offlineFor = Math.max(0, Math.round((Date.now() - since) / 1000));
      if (!pageInBackground()) seenFor += 1;
    };
    const timer = window.setInterval(tick, 1000);
    return () => window.clearInterval(timer);
  });

  const open = $derived(
    session.hubDownSince != null &&
      seenFor >= SHOW_AFTER_S &&
      !session.hubPanelHidden &&
      connectGate.phase === "app",
  );

  // In RE-KORD Server the missing hub may be the app's own: it says why it did not
  // start, at times only seconds after this panel is up. Asked again at every attempt.
  $effect(() => {
    if (open && !session.hubProbing) void embeddedHub.check();
  });
  const problem = $derived(isThisComputer(session.serverUrl) ? embeddedHub.problem : "");

  function duration(s: number): string {
    if (s < 60) return `${s}s`;
    const m = Math.floor(s / 60);
    return s % 60 ? `${m}min ${s % 60}s` : `${m}min`;
  }

  /** A retry asked by hand is shown for a moment even when the refusal is instant. */
  const RETRY_SHOWN_MS = 700;
  let retrying = $state(false);
  let shownLongEnough = $state(true);

  function retry() {
    if (retrying) return;
    retrying = true;
    shownLongEnough = false;
    window.setTimeout(() => (shownLongEnough = true), RETRY_SHOWN_MS);
    if (!session.hubProbing) session.retryHubNow();
  }

  $effect(() => {
    if (retrying && shownLongEnough && !session.hubProbing) retrying = false;
  });

  function hide() {
    session.hubPanelHidden = true;
  }

  function portal(node: HTMLElement) {
    document.body.appendChild(node);
    return { destroy: () => node.remove() };
  }
</script>

{#if open}
  <div class="back" role="presentation" use:portal>
    <div
      class="panel"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="hub-offline-title"
      aria-describedby="hub-offline-text"
      tabindex="-1"
      use:modalSurface={{ onclose: hide, focusPanelOnly: true }}
    >
      <button type="button" class="close" onclick={hide} aria-label={uiLabels.close} title={uiLabels.close}>
        <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
          <path
            fill="currentColor"
            d="M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"
          />
        </svg>
      </button>
      <span class="badge" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="30" height="30">
          <path
            fill="currentColor"
            d="M19.35 10.04A7.49 7.49 0 0 0 12 4c-1.48 0-2.85.43-4.01 1.17l1.46 1.46A5.5 5.5 0 0 1 17.5 11.5v.5H19a3 3 0 0 1 1.78 5.4l1.42 1.42A4.98 4.98 0 0 0 24 15a5 5 0 0 0-4.65-4.96zM3 5.27l2.75 2.74A6 6 0 0 0 6 20h11.73l2 2L21 20.73 4.27 4 3 5.27zM7.73 10l8 8H6a4 4 0 0 1 0-8h1.73z"
          />
        </svg>
      </span>
      <h2 id="hub-offline-title">{t("core.hub.offlineTitle")}</h2>
      <p id="hub-offline-text" class:problem>{problem || t("core.hub.offlineText")}</p>
      <!-- Not announced every second. -->
      <p class="since" aria-hidden="true">{t("core.hub.offlineSince", { time: duration(offlineFor) })}</p>
      <div class="actions">
        <!-- Never disabled: it would drop the keyboard focus. -->
        <Button variant="primary" onclick={retry}>
          {retrying ? t("core.hub.retrying") : t("core.hub.retryNow")}
        </Button>
        {#if edition.remoteHub}
          <Button variant="secondary" onclick={() => connectGate.open()}>
            {t("settings.changeHub")}
          </Button>
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .back {
    position: fixed;
    inset: 0;
    /* Over open dialogs too: whatever they are doing needs the hub. */
    z-index: calc(var(--rk-z-modal, 120) + 1);
    display: grid;
    place-items: center;
    padding: max(1rem, env(safe-area-inset-top, 0px)) max(1rem, env(safe-area-inset-right, 0px))
      max(1rem, env(safe-area-inset-bottom, 0px)) max(1rem, env(safe-area-inset-left, 0px));
    background: rgba(4, 10, 18, 0.72);
  }

  .panel {
    position: relative;
    width: min(24rem, 100%);
    max-height: calc(var(--rk-app-vh) * 0.9);
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--rk-space-sm);
    padding: 1.75rem 1.4rem 1.4rem;
    text-align: center;
    background: var(--rk-surface);
    border: 1px solid var(--rk-line);
    border-radius: var(--rk-radius-sheet);
    box-shadow: var(--rk-shadow);
    outline: none;
  }

  .close {
    position: absolute;
    top: 0.5rem;
    right: 0.5rem;
    display: grid;
    place-items: center;
    width: 2.5rem;
    height: 2.5rem;
    border: 0;
    border-radius: 999px;
    background: transparent;
    color: var(--rk-muted);
    cursor: pointer;
  }

  .close:hover {
    color: var(--rk-text);
  }

  .badge {
    display: grid;
    place-items: center;
    width: 3.75rem;
    height: 3.75rem;
    margin-bottom: 0.35rem;
    border-radius: 50%;
    color: var(--rk-danger, #ff6b6b);
    background: color-mix(in srgb, var(--rk-danger, #ff6b6b) 14%, transparent);
  }

  h2 {
    margin: 0;
    font-size: 1.2rem;
    line-height: var(--rk-lh-snug);
  }

  p {
    margin: 0;
    color: var(--rk-muted);
    font-size: var(--rk-fs-base);
    line-height: 1.5;
  }

  /* Paths and addresses, at times long. */
  .problem {
    color: var(--rk-text);
    overflow-wrap: anywhere;
  }

  .since {
    font-size: var(--rk-fs-2);
    font-variant-numeric: tabular-nums;
  }

  .actions {
    display: grid;
    gap: var(--rk-space-sm);
    width: 100%;
    margin-top: 0.75rem;
  }
</style>
