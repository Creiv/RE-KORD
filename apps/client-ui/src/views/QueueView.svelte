<script lang="ts">
  import { Button, EmptyState } from "@rekord/ui";
  import PageToolbar from "../components/PageToolbar.svelte";
  import TrackRow from "../components/TrackRow.svelte";
  import UiIcon from "../components/icons/UiIcon.svelte";
  import { collectionSubtitle } from "../lib/collectionInfo";
  import { dragReorder, keepGripFocus } from "../lib/dragReorder";
  import { t } from "../lib/i18n.svelte";
  import { player } from "../lib/player";
  import { prefsRevision } from "../lib/prefsRevision.svelte";
  import { session } from "../lib/session.svelte";
  import {
    virtualList,
    type VirtualListApi,
    type VirtualWindow,
  } from "../lib/virtualList";

  const VIRTUAL_FROM = 40;

  /** First window before the action measures anything: about one viewport. */
  let win = $state<VirtualWindow>({
    start: 0,
    end: VIRTUAL_FROM,
    padTop: 0,
    padBottom: 0,
    rowPx: 0,
  });
  let dragging = $state(false);
  let rowsApi: VirtualListApi | null = null;

  const queue = $derived(session.queue);
  const empty = $derived(queue.length === 0);
  const virtualized = $derived(queue.length >= VIRTUAL_FROM);
  const windowQueue = $derived(virtualized ? queue.slice(win.start, win.end) : queue);
  const currentOffscreen = $derived(
    virtualized &&
      session.currentIndex >= 0 &&
      (session.currentIndex < win.start || session.currentIndex >= win.end),
  );
  const summary = $derived(
    empty
      ? ""
      : collectionSubtitle(queue, {
          position: session.currentIndex >= 0 ? session.currentIndex + 1 : null,
        }),
  );
  /**
   * Rows re-derive play counts / moods / exclusions only when those change,
   * not on every player tick (every row is "in queue" here anyway).
   */
  const rowRevision = $derived(prefsRevision.any);
</script>

<div class="view-page view-page--split queue-page">
  {#if !empty}
    <PageToolbar {summary}>
      {#snippet tools()}
        {#if currentOffscreen}
          <Button variant="ghost" size="sm" onclick={() => rowsApi?.scrollToIndex(session.currentIndex)}>
            {t("page.queue.goToCurrent")}
          </Button>
        {/if}
        <input
          class="ghost-input queue-name-input"
          bind:value={session.queuePlaylistName}
          placeholder={t("page.queue.namePlaceholder")}
          aria-label={t("page.queue.namePlaceholder")}
        />
        <!-- Phone: the field beside it says already what the name is for. -->
        <Button class="queue-save" onclick={() => void session.saveQueueAsPlaylist()}>
          <UiIcon name="queueMusic" />
          <span class="queue-save__long">{t("page.queue.save")}</span>
          <span class="queue-save__short">{t("page.queue.saveShort")}</span>
        </Button>
        <Button variant="ghost" tone="danger" onclick={() => session.clearQueue()}>
          {t("page.queue.clear")}
        </Button>
      {/snippet}
    </PageToolbar>
  {/if}

  <section class="rk-surface-card queue-page__list view-page__body">
    {#if empty}
      <EmptyState title={t("core.queue.emptyTitle")} body={t("core.queue.emptyBody")}>
        {#snippet icon()}<UiIcon name="list" />{/snippet}
        {#snippet action()}
          <div class="empty-actions">
            <Button onclick={() => session.navigate("library")}>
              <UiIcon name="disc" />
              {t("core.queue.emptyCta")}
            </Button>
            <Button variant="ghost" onclick={() => void session.shuffleLibrary()}>
              <UiIcon name="shuffle" />
              {t("core.queue.emptyShuffle")}
            </Button>
          </div>
        {/snippet}
      </EmptyState>
    {:else}
      <ul
        class="list"
        style:padding-top={virtualized ? `${win.padTop}px` : null}
        style:padding-bottom={virtualized ? `${win.padBottom}px` : null}
        use:dragReorder={{
          onmove: (from, to) => player.moveQueueItem(from, to),
          enabled: queue.length > 1,
          ondragstate: (active) => (dragging = active),
        }}
        use:virtualList={{
          count: queue.length,
          threshold: VIRTUAL_FROM,
          frozen: dragging,
          onwindow: (next) => (win = next),
          onready: (api) => (rowsApi = api),
        }}
      >
        {#each windowQueue as track, offset (track.id + "-" + (virtualized ? win.start + offset : offset))}
          {@const index = virtualized ? win.start + offset : offset}
          <TrackRow
            {track}
            {index}
            reorderIndex={index}
            autoFocusActive={!virtualized}
            onreorderStep={(delta) => {
              const to = Math.max(0, Math.min(queue.length - 1, index + delta));
              void keepGripFocus(to);
              player.moveQueueItem(index, to);
            }}
            revision={rowRevision}
            favorited={session.favoriteIds.has(track.id)}
            active={index === session.currentIndex}
            playlistOptions={session.playlistOptions}
            onplay={() => session.playQueueIndex(index)}
            ontoggleFavorite={() => void session.toggleFavorite(track)}
            onaddToPlaylist={(playlistId) => void session.addToPlaylist(playlistId, track.id)}
            showQueueActions={false}
            ontoggleExclude={() => player.toggleExcludeTrack(track)}
            onremove={() => player.removeFromQueue(index)}
            removeLabel={t("trackRow.removeQueue")}
          />
        {/each}
      </ul>
    {/if}
  </section>
</div>

<style>
  .list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--rk-space-lg);
  }

  /* Phone: as in every other list of tracks. */
  @media (max-width: 999.98px) {
    .list {
      gap: var(--rk-space-sm);
    }
  }

  .empty-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    justify-content: center;
  }
</style>
