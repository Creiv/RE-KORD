<script lang="ts">
  /** Settings › Library of RE-KORD LITE: which folder, what Android allows, when it was read. */
  import { onMount } from "svelte";
  import { ActionRow, Button, Panel } from "@rekord/ui";
  import DiskSpaceMeter from "../DiskSpaceMeter.svelte";
  import UiIcon from "../icons/UiIcon.svelte";
  import { api, formatBytes, type LibrarySelectionV1 } from "../../lib/api";
  import { fmtDate, fmtNumber, fmtRelative, t } from "../../lib/i18n.svelte";
  import { placeOf } from "../../lib/lite/phoneStorage";
  import { phoneStorage } from "../../lib/lite/storage.svelte";
  import { folderName, placeName } from "../../lib/lite/words";
  import { session } from "../../lib/session.svelte";
  import { toasts } from "../../lib/toasts.svelte";

  const access = $derived(phoneStorage.now.access);
  const place = $derived(placeOf(phoneStorage.folder ?? "", phoneStorage.now.roots));
  const stats = $derived(session.stats);
  const lastScan = $derived(
    stats?.last_scan_at
      ? `${fmtDate(stats.last_scan_at, "datetime")} (${fmtRelative(stats.last_scan_at)})`
      : t("lite.settings.neverScanned"),
  );

  /** A restored backup may show only the part of the library its owner had chosen. */
  let selection = $state<LibrarySelectionV1 | null>(null);
  const partial = $derived(selection != null && !selection.includeAll);
  let busy = $state(false);

  onMount(() => {
    void api.myLibrarySelection().then(
      (s) => (selection = s),
      () => {},
    );
  });

  async function showAll() {
    busy = true;
    try {
      selection = await api.patchMyLibrarySelection({ includeAll: true });
      await session.librarySelectionChanged();
    } catch (e) {
      toasts.fail(e);
    } finally {
      busy = false;
    }
  }
</script>

<Panel title={t("lite.settings.musicTitle")}>
  <div class="item">
    <span class="item__label">{t("lite.start.folder")}</span>
    <div class="folder">
      <span class="folder__ic"><UiIcon name="folder" /></span>
      <span class="folder__text">
        <strong>{folderName(place)}</strong>
        {#if place.folder}<span>{placeName(place)}</span>{/if}
      </span>
      <Button variant="secondary" onclick={() => (phoneStorage.choosing = true)}>
        {t("lite.settings.changeFolder")}
      </Button>
    </div>
  </div>
  <div class="item">
    <span class="item__label">{t("lite.settings.access")}</span>
    <p class="line">
      {t(
        access === "all"
          ? phoneStorage.lock === "card"
            ? "lite.listenOnly.cardBody"
            : "lite.settings.accessAll"
          : access === "listen"
            ? "lite.settings.accessListen"
            : "lite.settings.accessNone",
      )}
    </p>
    {#if access !== "all"}
      <ActionRow>
        <Button
          disabled={phoneStorage.asking === "all"}
          onclick={() => void phoneStorage.requestAll()}>{t("lite.problem.allow")}</Button
        >
      </ActionRow>
    {/if}
  </div>
  {#if partial}
    <div class="item">
    <span class="item__label">{t("lite.settings.showAll")}</span>
      <p class="line">
        {t("lite.settings.showAllBody", {
          shown: fmtNumber(stats?.track_count ?? 0),
          all: fmtNumber(stats?.catalog_track_count ?? stats?.track_count ?? 0),
        })}
      </p>
      <ActionRow>
        <Button disabled={busy} onclick={() => void showAll()}>{t("lite.settings.showAll")}</Button>
      </ActionRow>
    </div>
  {/if}
  {#if stats?.disk_total_bytes != null && stats?.disk_available_bytes != null}
    <div class="item">
    <span class="item__label">{t("settings.libraryDisk")}</span>
      <DiskSpaceMeter
        freeBytes={stats.disk_available_bytes}
        totalBytes={stats.disk_total_bytes}
        label={t("settings.libraryDisk")}
        valueText={t("settings.libraryDiskValue", {
          free: formatBytes(stats.disk_available_bytes),
          total: formatBytes(stats.disk_total_bytes),
        })}
      />
    </div>
  {/if}
  <p class="line line--last">{t("lite.settings.lastScan", { at: lastScan })}</p>
  <ActionRow>
    <Button variant="ghost" onclick={() => void session.refreshAll({ rescan: true, notify: true })}>
      {t("lite.settings.scanNow")}
    </Button>
  </ActionRow>
</Panel>

<style>
  .item {
    display: grid;
    gap: 0.35rem;
    margin-bottom: 0.85rem;
  }

  .item__label {
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
    font-weight: 600;
  }

  .folder {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--rk-space-lg);
  }

  .folder__ic {
    display: grid;
    width: 2.5rem;
    height: 2.5rem;
    place-items: center;
    border-radius: var(--rk-radius-round);
    background: color-mix(in srgb, var(--rk-accent) 18%, var(--rk-surface-3) 82%);
    color: var(--rk-accent);
  }

  .folder__ic :global(.ui-ic) {
    width: 1.35rem;
    height: 1.35rem;
  }

  .folder__text {
    display: grid;
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .folder__text strong {
    color: var(--rk-ink);
    font-size: var(--rk-fs-base);
  }

  .folder__text span,
  .line {
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
  }

  .line {
    margin: 0;
    font-weight: 400;
  }

  .line--last {
    margin-bottom: var(--rk-space-md);
  }

  @media (max-width: 419.98px) {
    .folder {
      grid-template-columns: auto minmax(0, 1fr);
    }

    .folder :global(.rk-btn) {
      grid-column: 1 / -1;
    }
  }
</style>
