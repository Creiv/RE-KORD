<script lang="ts">
  /**
   * The music cannot be reached: the access was taken back, the card is out, the folder
   * is gone. Said at the top of every page, with the button that fixes it, until it is
   * fixed; the library stays as it was. The same for many tracks gone at once: whoever
   * deleted them says so. Also holds the dialog that changes folder.
   */
  import { onMount } from "svelte";
  import { Button } from "@rekord/ui";
  import { api } from "../../lib/api";
  import { t, tp } from "../../lib/i18n.svelte";
  import { placeOf } from "../../lib/lite/phoneStorage";
  import { phoneStorage } from "../../lib/lite/storage.svelte";
  import { folderName } from "../../lib/lite/words";
  import { session } from "../../lib/session.svelte";
  import { toasts } from "../../lib/toasts.svelte";
  import FolderDialog from "./FolderDialog.svelte";
  import Notice from "./Notice.svelte";

  const problem = $derived(phoneStorage.problem);
  const folder = $derived(
    phoneStorage.folder ? folderName(placeOf(phoneStorage.folder, phoneStorage.now.roots)) : "",
  );

  const reload = () => void session.musicFolderChanged();
  onMount(() => phoneStorage.onMusicBack(reload));

  const lost = $derived(phoneStorage.lost);
  let removing = $state(false);

  async function removeLost() {
    removing = true;
    try {
      const report = await api.scanLibrary("full");
      phoneStorage.noteScan(report);
      await session.refreshAll();
      toasts.ok(tp("lite.lost.removed", report.removedTracks));
    } catch (e) {
      toasts.fail(e);
    } finally {
      removing = false;
    }
  }
</script>

{#if problem === "access"}
  <Notice title={t("lite.problem.accessTitle")} body={t("lite.problem.accessBody")}>
    {#snippet actions()}
      <Button onclick={() => void phoneStorage.requestAll()}>{t("lite.problem.allow")}</Button>
      <Button variant="ghost" onclick={() => void phoneStorage.requestListen()}>
        {t("lite.start.listen")}
      </Button>
    {/snippet}
  </Notice>
{:else if problem}
  <Notice
    title={t(problem === "card" ? "lite.problem.cardTitle" : "lite.problem.folderTitle")}
    body={problem === "card" ? t("lite.problem.cardBody") : t("lite.problem.folderBody", { folder })}
  >
    {#snippet actions()}
      <Button onclick={() => (phoneStorage.choosing = true)}>{t("lite.problem.chooseFolder")}</Button>
    {/snippet}
  </Notice>
{:else if lost}
  <Notice
    title={lost.empty ? t("lite.lost.emptyTitle") : tp("lite.lost.title", lost.tracks)}
    body={lost.empty ? t("lite.lost.emptyBody", { folder }) : t("lite.lost.body")}
  >
    {#snippet actions()}
      {#if lost.empty}
        <Button onclick={() => (phoneStorage.choosing = true)}>{t("lite.problem.chooseFolder")}</Button>
      {:else}
        <Button disabled={removing} onclick={() => void removeLost()}>{t("lite.lost.remove")}</Button>
      {/if}
      <Button variant="ghost" disabled={removing} onclick={() => phoneStorage.noteScan(null)}>
        {t("lite.lost.keep")}
      </Button>
    {/snippet}
  </Notice>
{/if}

<FolderDialog onchanged={reload} />
