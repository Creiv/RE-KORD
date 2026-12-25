<script lang="ts">
  /** Home of RE-KORD LITE with no music yet: being read, or none in that folder. */
  import { Button, EmptyState, Panel } from "@rekord/ui";
  import UiIcon from "../icons/UiIcon.svelte";
  import { t } from "../../lib/i18n.svelte";
  import { placeOf } from "../../lib/lite/phoneStorage";
  import { phoneStorage } from "../../lib/lite/storage.svelte";
  import { folderName } from "../../lib/lite/words";
  import { session } from "../../lib/session.svelte";

  const reading = $derived(session.status !== "online");
  const folder = $derived(folderName(placeOf(phoneStorage.folder ?? "", phoneStorage.now.roots)));
</script>

<!-- What keeps the music away is said at the top of the page. -->
{#if !phoneStorage.problem}
  <Panel class="session-card dashboard-session-card dashboard-empty-card">
    {#if reading}
      <EmptyState title={t("lite.home.readingTitle")} body={t("lite.home.readingBody")}>
        {#snippet icon()}<span class="turning"><UiIcon name="disc" /></span>{/snippet}
      </EmptyState>
    {:else}
      <EmptyState title={t("dashboard.emptyTitle")} body={t("lite.home.nothing", { folder })}>
        {#snippet icon()}<UiIcon name="folder" />{/snippet}
        {#snippet action()}
          <Button onclick={() => (phoneStorage.choosing = true)}>{t("lite.home.chooseFolder")}</Button>
        {/snippet}
      </EmptyState>
    {/if}
  </Panel>
{/if}

<style>
  .turning {
    display: inline-grid;
    animation: turn 2.4s linear infinite;
  }

  @keyframes turn {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .turning {
      animation: none;
    }
  }
</style>
