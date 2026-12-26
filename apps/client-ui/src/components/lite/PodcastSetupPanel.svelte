<script lang="ts">
  /** Settings › Library of RE-KORD LITE: podcasts and radios, off until someone wants them. */
  import { onMount } from "svelte";
  import { Button, IconButton, Panel, TextInput } from "@rekord/ui";
  import UiIcon from "../icons/UiIcon.svelte";
  import { confirmDialog } from "../../lib/confirm.svelte";
  import { hubModules } from "../../lib/hubModules.svelte";
  import { t } from "../../lib/i18n.svelte";
  import { feedAddress, podcastSetup, type PodcastSetup } from "../../lib/lite/podcastSetup";
  import { podcasts } from "../../lib/podcasts/store.svelte";
  import { describeError, toasts } from "../../lib/toasts.svelte";

  let setup = $state<PodcastSetup | null>(null);
  let address = $state("");
  let busy = $state(false);
  let error = $state("");

  onMount(() => void run(async () => take(await podcastSetup.get())));

  async function run(what: () => Promise<void>) {
    busy = true;
    error = "";
    try {
      await what();
    } catch (e) {
      error = describeError(e);
    } finally {
      busy = false;
    }
  }

  function take(next: PodcastSetup) {
    setup = next;
    // Menu, Home and Library learn it here, not at the next refresh.
    const others = (hubModules.list ?? []).filter((m) => m !== "podcasts");
    hubModules.apply({ modules: next.enabled ? [...others, "podcasts"] : others });
  }

  async function changed() {
    take(await podcastSetup.get());
    void podcasts.load();
  }

  function add() {
    const typed = feedAddress(address);
    if ("problem" in typed) {
      error = typed.problem === "youtube" ? t("lite.podcasts.youtube") : "";
      return;
    }
    return run(async () => {
      const source = await podcastSetup.add(typed.url);
      address = "";
      toasts.ok(t("lite.podcasts.added", { name: source.name }));
      await changed();
    });
  }

  async function remove(source: { id: number; name: string }) {
    const sure = await confirmDialog({
      title: t("lite.podcasts.removeTitle", { name: source.name }),
      message: t("lite.podcasts.removeBody"),
      confirmLabel: t("lite.podcasts.removeYes"),
      danger: true,
    });
    if (!sure) return;
    await run(async () => {
      await podcastSetup.remove(source.id);
      await changed();
    });
  }
</script>

<Panel title={t("nav.podcasts")}>
  <p class="hint">{t("lite.podcasts.hint")}</p>
  <label class="settings-glass-toggle">
    <input
      type="checkbox"
      class="settings-checkbox"
      checked={setup?.enabled ?? false}
      disabled={busy || !setup}
      onchange={async (e) => {
        const box = e.currentTarget;
        const on = box.checked;
        await run(async () => take(await podcastSetup.setEnabled(on)));
        // Refused: the saved value is the same as before, so nothing else redraws the box.
        box.checked = setup?.enabled ?? false;
      }}
    />
    <span>{t("lite.podcasts.switch")}</span>
  </label>

  {#if setup?.enabled}
    {#if setup.sources.length}
      <ul class="sources">
        {#each setup.sources as source (source.id)}
          <li>
            <span class="sources__ic"><UiIcon name="podcast" /></span>
            <span class="sources__name">
              {source.name}
              {#if source.kind === "ytdlp"}<small>{t("lite.podcasts.notHere")}</small>{/if}
            </span>
            <IconButton
              label={t("lite.podcasts.remove", { name: source.name })}
              disabled={busy}
              onclick={() => void remove(source)}
            >
              <UiIcon name="close" />
            </IconButton>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="hint hint--none">{t("lite.podcasts.none")}</p>
    {/if}
    <!-- The browser's own check would refuse an address without https://. -->
    <form
      class="add"
      novalidate
      onsubmit={(e) => {
        e.preventDefault();
        void add();
      }}
    >
      <label class="add__label" for="lite-podcast-url">{t("lite.podcasts.urlLabel")}</label>
      <TextInput
        id="lite-podcast-url"
        type="url"
        inputmode="url"
        autocomplete="off"
        bind:value={address}
        oninput={() => (error = "")}
        placeholder="https://"
      />
      <Button type="submit" disabled={busy || !address.trim()}>
        {busy && address.trim() ? t("lite.podcasts.adding") : t("lite.podcasts.add")}
      </Button>
      <p class="hint add__hint">{t("lite.podcasts.urlHint")}</p>
    </form>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</Panel>

<style>
  .hint {
    margin: 0 0 var(--rk-space-lg);
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
  }

  .hint--none {
    margin: var(--rk-space-lg) 0 0;
  }

  .sources {
    display: grid;
    margin: var(--rk-space-lg) 0 0;
    padding: 0;
    list-style: none;
    border: 1px solid var(--rk-line);
    border-radius: var(--rk-radius-lg);
  }

  .sources li {
    display: grid;
    grid-template-columns: 1.25rem minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--rk-space-lg);
    padding: var(--rk-space-xs) var(--rk-space-xs) var(--rk-space-xs) var(--rk-space-lg);
    border-bottom: 1px solid var(--rk-line);
  }

  .sources li:last-child {
    border-bottom: 0;
  }

  .sources__ic {
    color: var(--rk-accent-2);
  }

  .sources__ic :global(.ui-ic) {
    width: 1.25rem;
    height: 1.25rem;
  }

  .sources__name {
    overflow-wrap: anywhere;
    font-size: var(--rk-fs-base);
    font-weight: 650;
  }

  .sources__name small {
    display: block;
    color: var(--rk-muted);
    font-size: var(--rk-fs-xs);
    font-weight: 400;
  }

  .add {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: var(--rk-space-xs) var(--rk-space-sm);
    margin-top: var(--rk-space-lg);
  }

  .add__label {
    grid-column: 1 / -1;
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
    font-weight: 600;
  }

  .add__hint {
    grid-column: 1 / -1;
    margin: 0;
    font-size: var(--rk-fs-xs);
  }

  .error {
    margin: var(--rk-space-md) 0 0;
    color: var(--rk-danger);
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
  }
</style>
