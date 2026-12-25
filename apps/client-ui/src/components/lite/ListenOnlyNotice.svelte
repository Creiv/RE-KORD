<script lang="ts">
  /** Where something would be written next to the music and it cannot be: why, and the way out. */
  import { Button } from "@rekord/ui";
  import { t } from "../../lib/i18n.svelte";
  import { grantsInSettings } from "../../lib/lite/phoneStorage";
  import { phoneStorage } from "../../lib/lite/storage.svelte";
  import { toasts } from "../../lib/toasts.svelte";
  import Notice from "./Notice.svelte";

  let refused = $state(false);

  async function allow() {
    refused = false;
    await phoneStorage.requestAll();
    if (phoneStorage.now.access === "all") toasts.ok(t("lite.listenOnly.done"));
    else refused = true;
  }
</script>

{#if phoneStorage.lock === "card"}
  <Notice title={t("lite.listenOnly.cardTitle")} body={t("lite.listenOnly.cardBody")} />
{:else if phoneStorage.lock}
  <Notice title={t("lite.listenOnly.title")} body={t("lite.listenOnly.body")}>
    {#if refused}
      <p role="alert">{t("lite.listenOnly.still")}</p>
    {:else if grantsInSettings(phoneStorage.now)}
      <p>{t("lite.start.whyHow")}</p>
    {/if}
    {#snippet actions()}
      <Button disabled={phoneStorage.asking === "all"} onclick={() => void allow()}>
        {t("lite.problem.allow")}
      </Button>
    {/snippet}
  </Notice>
{/if}
