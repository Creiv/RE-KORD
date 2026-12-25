<script lang="ts">
  /**
   * RE-KORD LITE, the first time: one page, one question. The folder is already
   * proposed, so for most people it is one tap and the answer to Android. The same
   * page says why the app could not start, which otherwise nobody sees.
   */
  import { Banner, BrandLogo, Button, Segmented } from "@rekord/ui";
  import { hubStartErrorText } from "../../lib/hubStartError";
  import { i18n, t } from "../../lib/i18n.svelte";
  import { grantsInSettings, placeOf } from "../../lib/lite/phoneStorage";
  import { liteStart } from "../../lib/lite/start.svelte";
  import { phoneStorage } from "../../lib/lite/storage.svelte";
  import { folderName, placeName } from "../../lib/lite/words";
  import { normalizeLocale } from "../../lib/userPrefs";
  import UiIcon from "../icons/UiIcon.svelte";
  import FolderChooser from "./FolderChooser.svelte";

  let { onready }: { onready: () => void } = $props();

  let choosing = $state(false);
  /** Which button is waiting for the system's answer. */
  let wanted = $state<"all" | "listen">("all");

  const access = $derived(phoneStorage.now.access);
  const place = $derived(placeOf(liteStart.folder, phoneStorage.now.roots));
  const failed = $derived(liteStart.step === "failed");

  async function begin(want: "all" | "listen") {
    wanted = want;
    if (await liteStart.begin(want)) onready();
  }

  async function retry() {
    if (await liteStart.open(true)) onready();
  }
</script>

<div class="first">
  <div class="first__lang">
    <Segmented
      ariaLabel={t("settings.language")}
      value={i18n.locale}
      onchange={(v) => i18n.setLocale(normalizeLocale(v))}
      options={[
        { value: "it", label: "Italiano" },
        { value: "en", label: "English" },
        { value: "de", label: "Deutsch" },
      ]}
    />
  </div>

  <main class="first__shell">
    <section class="first__card rk-surface-card">
      <div class="first__brand">
        <BrandLogo size="lg" />
        <p class="first__eyebrow">RE-KORD LITE</p>
      </div>

      {#if failed}
        <h1 class="first__title">{t("lite.start.failedTitle")}</h1>
        <p class="first__lead" role="alert">{hubStartErrorText(liteStart.error, t)}</p>
        <div class="first__actions">
          <Button class="first__cta" disabled={liteStart.busy} onclick={() => void retry()}>
            {t(liteStart.busy ? "ui.splash.status" : "lite.start.retry")}
          </Button>
        </div>
      {:else if liteStart.step === "folder"}
        <h1 class="first__title">{t("lite.start.title")}</h1>
        <p class="first__lead">{t("lite.start.lead")}</p>

        <div class="first__body">
          {#if choosing || !liteStart.folder}
            <FolderChooser value={liteStart.folder} onchoose={(path) => liteStart.choose(path)} />
          {:else}
            <button type="button" class="first__folder" onclick={() => (choosing = true)}>
              <span class="first__folder-ic"><UiIcon name="folder" /></span>
              <span class="first__folder-text">
                <span class="first__folder-name">{folderName(place)}</span>
                {#if place.folder}<span class="first__folder-place">{placeName(place)}</span>{/if}
              </span>
              <span class="first__folder-change">{t("lite.start.change")}</span>
            </button>
          {/if}

          {#if access !== "all"}
            <p class="first__why">
              {t("lite.start.why")}
              {#if grantsInSettings(phoneStorage.now)}{t("lite.start.whyHow")}{/if}
            </p>
          {/if}

          {#if liteStart.problem}
            <Banner tone="error">{liteStart.problem}</Banner>
          {:else if liteStart.refused}
            <Banner tone="error">
              {t(wanted === "all" ? "lite.start.refusedAll" : "lite.start.refusedListen")}
            </Banner>
          {/if}
        </div>

        <div class="first__actions">
          <Button
            class="first__cta"
            disabled={liteStart.busy || !liteStart.folder}
            onclick={() => void begin("all")}
          >
            {#if liteStart.busy && wanted === "all" && access !== "all"}
              {t("lite.start.waiting")}
            {:else}
              {t(access === "all" ? "lite.start.go" : "lite.start.allow")}
            {/if}
          </Button>
          {#if access !== "all"}
            <Button
              class="first__cta"
              variant="ghost"
              disabled={liteStart.busy || !liteStart.folder}
              onclick={() => void begin("listen")}
            >
              {t("lite.start.listen")}
            </Button>
            <p class="first__hint">{t("lite.start.listenHint")}</p>
          {/if}
        </div>
      {/if}
    </section>
  </main>
</div>

<style>
  .first {
    display: flex;
    flex-direction: column;
    min-height: var(--rk-app-vh);
    background:
      radial-gradient(
        ellipse 80% 60% at 50% 0%,
        color-mix(in srgb, var(--rk-accent) 10%, transparent) 0%,
        transparent 60%
      ),
      var(--rk-bg);
  }

  .first__lang {
    display: flex;
    justify-content: flex-end;
    padding: calc(env(safe-area-inset-top, 0px) + var(--rk-space-xl))
      calc(env(safe-area-inset-right, 0px) + var(--rk-space-xl)) 0
      calc(env(safe-area-inset-left, 0px) + var(--rk-space-xl));
  }

  .first__shell {
    flex: 1 1 auto;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--rk-space-xl) calc(env(safe-area-inset-right, 0px) + var(--rk-space-xl))
      calc(env(safe-area-inset-bottom, 0px) + var(--rk-space-2xl))
      calc(env(safe-area-inset-left, 0px) + var(--rk-space-xl));
  }

  .first__card {
    width: 100%;
    max-width: 28rem;
    padding: var(--rk-space-2xl);
  }

  .first__brand {
    display: flex;
    align-items: center;
    gap: var(--rk-space-lg);
  }

  .first__eyebrow {
    margin: 0;
    color: var(--rk-accent-2);
    letter-spacing: 0.16em;
    font-size: var(--rk-fs-eyebrow);
    font-weight: 800;
  }

  .first__title {
    margin: var(--rk-space-lg) 0 0;
    font-family: var(--rk-display);
    font-size: var(--rk-fs-2xl);
    font-weight: 700;
    letter-spacing: -0.02em;
    line-height: var(--rk-lh-tight);
  }

  .first__lead {
    margin: var(--rk-space-sm) 0 0;
    color: var(--rk-muted);
    font-size: var(--rk-fs-md);
    line-height: var(--rk-lh);
    overflow-wrap: anywhere;
  }

  .first__body {
    display: grid;
    gap: var(--rk-space-lg);
    margin-top: var(--rk-space-xl);
  }

  .first__folder {
    display: grid;
    grid-template-columns: 2.5rem minmax(0, 1fr);
    align-items: center;
    column-gap: var(--rk-space-lg);
    row-gap: var(--rk-space-sm);
    width: 100%;
    padding: var(--rk-space-lg);
    border: 1px solid var(--rk-line);
    border-radius: var(--rk-radius-lg);
    background: color-mix(in srgb, var(--rk-surface-2) 78%, transparent);
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .first__folder:hover {
    border-color: var(--rk-line-strong);
  }

  .first__folder-ic {
    display: grid;
    width: 2.5rem;
    height: 2.5rem;
    place-items: center;
    border-radius: var(--rk-radius-round);
    background: color-mix(in srgb, var(--rk-accent) 18%, var(--rk-surface-3) 82%);
    color: var(--rk-accent);
  }

  .first__folder-ic :global(.ui-ic) {
    width: 1.35rem;
    height: 1.35rem;
  }

  .first__folder-text {
    display: grid;
    min-width: 0;
  }

  .first__folder-name {
    overflow-wrap: anywhere;
    font-size: var(--rk-fs-base);
    font-weight: 700;
    letter-spacing: -0.015em;
  }

  .first__folder-place {
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
  }

  .first__folder-change {
    grid-column: 2;
    color: var(--rk-accent);
    font-size: var(--rk-fs-sm);
    font-weight: 650;
  }

  .first__why,
  .first__hint {
    margin: 0;
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
  }

  .first__actions {
    display: grid;
    gap: var(--rk-space-md);
    margin-top: var(--rk-space-xl);
  }

  .first__actions :global(.first__cta) {
    width: 100%;
    min-height: var(--rk-tap-min);
  }

  .first__hint {
    font-size: var(--rk-fs-xs);
    text-align: center;
  }
</style>
