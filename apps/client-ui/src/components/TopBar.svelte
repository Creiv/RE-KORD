<script lang="ts">
  import { BrandLogo, IconButton } from "@rekord/ui";
  import { onMount } from "svelte";
  import { edition } from "../lib/edition";
  import { t } from "../lib/i18n.svelte";
  import { session } from "../lib/session.svelte";
  import { APP_VERSION } from "../lib/version";
  import UiIcon from "./icons/UiIcon.svelte";

  let {
    status = "",
  }: {
    status?: string;
  } = $props();

  let syncSpin = $state(false);

  /** online | indexing | offline | busy (a refresh running). */
  const tone = $derived(
    session.hubOffline || status === "offline"
      ? "offline"
      : status === "indexing"
        ? "indexing"
        : status === "online"
          ? "online"
          : "busy",
  );
  const statusLabel = $derived(
    tone === "offline"
      ? t("core.status.offline")
      : tone === "indexing"
        ? t("core.status.indexing")
        : tone === "online"
          ? t("core.status.online")
          : t("core.status.connecting"),
  );

  // With the hub inside the app "online" says nothing, and "connecting" is wrong.
  const showStatus = $derived(
    edition.remoteHub
      ? Boolean(status) || session.hubOffline
      : tone === "offline" || tone === "indexing",
  );

  onMount(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        openSearch();
      }
    };
    const onFocusSearch = () => openSearch();
    window.addEventListener("keydown", onKey);
    window.addEventListener("rekord:focus-search", onFocusSearch);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("rekord:focus-search", onFocusSearch);
    };
  });

  function openSearch() {
    session.focusSearch();
    // Only reaches the field when the search page is already up; on the way in
    // from another section LibraryView focuses it as it mounts.
    queueMicrotask(() => {
      document.getElementById("library-search-input")?.focus();
    });
  }

  async function sync() {
    syncSpin = true;
    try {
      // Rescan disk so deleted artist/album folders disappear (not only API pull).
      await session.refreshAll({ rescan: true, notify: true });
    } finally {
      setTimeout(() => (syncSpin = false), 600);
    }
  }

</script>

<!-- rk-scroll: same (thin) scrollbar metrics as main.content, so the reserved
     gutter on desktop matches the page scrollbar exactly. -->
<header class="top rekord-context-header rk-scroll">
  <div class="row">
    <div class="start">
      <div class="brand-mobile">
        <BrandLogo size="sm" />
      </div>
      <div class="title-block">
        <p class="breadcrumb">RE-KORD</p>
        <h1 class="page-title">{session.pageTitle}</h1>
      </div>
    </div>
    <div class="end">
      {#if showStatus}
        {#if tone === "offline"}
          <!-- Unmissable, and a way out: probe the hub now. -->
          <button
            type="button"
            class="status status--offline"
            title={t("core.status.offlineRetry")}
            aria-label={`${t("topbar.hubStatus")}: ${statusLabel}. ${t("core.status.offlineRetry")}`}
            onclick={() => {
              session.hubPanelHidden = false;
              session.retryHubNow();
            }}
          >
            <span class="status__dot" aria-hidden="true"></span>
            {statusLabel}
          </button>
        {:else}
          <span
            class="status status--{tone}"
            class:status--dot={!edition.remoteHub}
            title={t("topbar.hubStatus")}
            role="status"
            aria-label={`${t("topbar.hubStatus")}: ${statusLabel}`}
          >
            <span class="status__dot" aria-hidden="true"></span>
            <span class="status__text">{statusLabel}</span>
          </span>
        {/if}
      {/if}
      <span class="ver">{APP_VERSION}</span>
      <IconButton surface label={t("topbar.sync")} onclick={() => void sync()}>
        <span class:spin={syncSpin || (edition.musicFolder && tone === "indexing")}><UiIcon name="sync" /></span>
      </IconButton>
      <IconButton surface label={t("topbar.search")} onclick={openSearch}>
        <UiIcon name="search" />
      </IconButton>
    </div>
  </div>
</header>

<style>
  .top {
    position: sticky;
    top: 0;
    z-index: var(--rk-z-sticky);
    isolation: isolate;
    border-bottom: 1px solid var(--rk-line);
    /* Opaque when glass is off (same composite as player dock). */
    background:
      linear-gradient(var(--rk-surface-2), var(--rk-surface-2)),
      var(--rk-bg);
    -webkit-backdrop-filter: none;
    backdrop-filter: none;
    flex-shrink: 0;
    /* Same horizontal channel as .content → .inner: page gutter, notch
       included (see styles/responsive.css). */
    padding-left: var(--rk-page-pad-l);
    padding-right: var(--rk-page-pad-r);
    scrollbar-gutter: stable;
  }

  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--rk-space-lg);
    min-height: var(--rk-header-h);
    max-width: var(--rk-content-max);
    margin: 0 auto;
    padding: max(0.5rem, env(safe-area-inset-top)) 0 0.5rem;
  }

  /* Desktop: aligned with the page content width chosen for this device.
     `scrollbar-gutter` on .top only reserves the page scrollbar's width when
     the box clips (overflow other than visible): without it the row sat half
     a scrollbar to the right of the content. Nothing in the bar pops out. */
  @media (min-width: 1000px) {
    .top {
      overflow: hidden;
    }

    .row {
      max-width: var(--rk-user-content-max, var(--rk-content-max));
    }
  }

  .start {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    min-width: 0;
    flex: 1 1 auto;
  }

  .brand-mobile {
    display: none;
  }

  .title-block {
    min-width: 0;
    display: grid;
    gap: 0.08rem;
  }

  .breadcrumb {
    margin: 0;
    font-size: var(--rk-fs-eyebrow);
    font-weight: 650;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    white-space: nowrap;
    color: color-mix(in srgb, var(--rk-accent-2) 65%, var(--rk-muted) 35%);
    line-height: var(--rk-lh-tight);
  }

  .page-title {
    margin: 0;
    font-size: var(--rk-fs-subtitle);
    font-weight: 800;
    letter-spacing: -0.025em;
    color: var(--rk-ink);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    line-height: var(--rk-lh-tight);
  }

  .end {
    display: flex;
    flex-shrink: 0;
    align-items: center;
    gap: 0.4rem;
  }

  .ver {
    font-size: var(--rk-fs-3xs);
    letter-spacing: 0.06em;
    color: var(--rk-muted);
    font-weight: 650;
    white-space: nowrap;
  }

  .status {
    display: inline-flex;
    align-items: center;
    gap: 0.4rem;
    font: inherit;
    font-size: var(--rk-fs-xs);
    font-weight: 650;
    white-space: nowrap;
    color: var(--rk-muted);
    border: 0;
    background: transparent;
    padding: 0.2rem 0.1rem;
  }

  .status__dot {
    width: 0.5rem;
    height: 0.5rem;
    border-radius: 50%;
    background: var(--rk-muted);
    flex: 0 0 auto;
  }

  .status--online .status__dot {
    background: var(--rk-ok, #3fb97a);
  }

  .status--indexing .status__dot {
    background: var(--rk-warning, #f59e0b);
  }

  .status--offline {
    padding: 0.3rem 0.65rem;
    border-radius: var(--rk-radius-round);
    background: color-mix(in srgb, var(--rk-danger, #e85d5d) 18%, var(--rk-surface-2) 82%);
    border: 1px solid color-mix(in srgb, var(--rk-danger, #e85d5d) 55%, var(--rk-line) 45%);
    color: var(--rk-ink);
    cursor: pointer;
  }

  .status--offline .status__dot {
    background: var(--rk-danger, #e85d5d);
  }

  .status--offline:hover {
    background: color-mix(in srgb, var(--rk-danger, #e85d5d) 28%, var(--rk-surface-2) 72%);
  }

  /* Phones: online is the normal case, the dot alone says it. */
  @media (max-width: 559.98px) {
    .status--online .status__text,
    .status--busy .status__text,
    .status--dot .status__text {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip: rect(0 0 0 0);
      white-space: nowrap;
    }
  }

  /* Phones: the one thing to read is that nobody answers. */
  @media (max-width: 559.98px) {
    .status--offline ~ .ver {
      display: none;
    }
  }

  .ver {
    color: var(--rk-accent-2);
    margin-right: 0.1rem;
  }

  .spin {
    display: inline-grid;
    animation: spin 0.7s linear infinite;
  }

  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (max-width: 999.98px) {
    .brand-mobile {
      display: grid;
    }
  }
</style>
