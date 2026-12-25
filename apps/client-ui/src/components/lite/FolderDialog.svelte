<script lang="ts">
  /** Another music folder, from the settings, from the empty Home and when the old one is gone. */
  import { Button, Modal } from "@rekord/ui";
  import { t } from "../../lib/i18n.svelte";
  import { folderError } from "../../lib/lite/start.svelte";
  import { phoneStorage } from "../../lib/lite/storage.svelte";
  import { toasts } from "../../lib/toasts.svelte";
  import FolderChooser from "./FolderChooser.svelte";

  let { onchanged }: { onchanged: () => void } = $props();

  let value = $state("");
  let busy = $state(false);
  let error = $state("");

  $effect(() => {
    if (!phoneStorage.choosing) return;
    value = phoneStorage.problem ? "" : (phoneStorage.folder ?? "");
    error = "";
  });

  function close() {
    phoneStorage.choosing = false;
  }

  async function use() {
    if (busy || !value) return;
    busy = true;
    error = "";
    try {
      await phoneStorage.setFolder(value);
      close();
      toasts.ok(t("lite.settings.folderSaved"));
      onchanged();
    } catch (e) {
      error = folderError(e, value);
    } finally {
      busy = false;
    }
  }
</script>

<Modal open={phoneStorage.choosing} title={t("lite.settings.changeFolderTitle")} onclose={close}>
  <p class="folder-dialog__lead">{t("lite.settings.changeFolderBody")}</p>
  <FolderChooser
    {value}
    onchoose={(path) => {
      value = path;
      error = "";
    }}
  />
  {#if error}<p class="folder-dialog__error" role="alert">{error}</p>{/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={close}>{t("ui.close")}</Button>
    <Button disabled={busy || !value} onclick={() => void use()}>{t("lite.settings.useFolder")}</Button>
  {/snippet}
</Modal>

<style>
  .folder-dialog__lead,
  .folder-dialog__error {
    margin: 0;
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
  }

  .folder-dialog__lead {
    color: var(--rk-muted);
  }

  .folder-dialog__error {
    color: var(--rk-danger);
  }
</style>
