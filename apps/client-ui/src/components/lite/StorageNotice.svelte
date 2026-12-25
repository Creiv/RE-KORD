<script lang="ts">
  /**
   * The music cannot be reached: the access was taken back, the card is out, the folder
   * is gone. Said at the top of every page, with the button that fixes it, until it is
   * fixed; the library stays as it was. Also holds the dialog that changes folder.
   */
  import { onMount } from "svelte";
  import { Button } from "@rekord/ui";
  import { t } from "../../lib/i18n.svelte";
  import { placeOf } from "../../lib/lite/phoneStorage";
  import { phoneStorage } from "../../lib/lite/storage.svelte";
  import { folderName } from "../../lib/lite/words";
  import { session } from "../../lib/session.svelte";
  import FolderDialog from "./FolderDialog.svelte";
  import Notice from "./Notice.svelte";

  const problem = $derived(phoneStorage.problem);
  const folder = $derived(
    phoneStorage.folder ? folderName(placeOf(phoneStorage.folder, phoneStorage.now.roots)) : "",
  );

  const reload = () => void session.musicFolderChanged();
  onMount(() => phoneStorage.onMusicBack(reload));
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
{/if}

<FolderDialog onchanged={reload} />
