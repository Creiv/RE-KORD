<script lang="ts">
  /**
   * Which folder the music is in: the likely ones as a list, because from Android 11
   * on the system's picker refuses `Download` and the top of the memory, and the
   * picker for all the others.
   */
  import { t } from "../../lib/i18n.svelte";
  import { folderChoices, placeOf } from "../../lib/lite/phoneStorage";
  import { phoneStorage } from "../../lib/lite/storage.svelte";
  import { folderName, pickedProblem, placeName } from "../../lib/lite/words";
  import UiIcon from "../icons/UiIcon.svelte";

  let {
    value,
    onchoose,
  }: {
    value: string;
    onchoose: (path: string) => void;
  } = $props();

  let problem = $state("");

  const roots = $derived(phoneStorage.now.roots);
  /** A folder found with the picker stays in the list, chosen. */
  const paths = $derived.by(() => {
    const list = folderChoices(roots);
    return !value || list.includes(value) ? list : [value, ...list];
  });

  async function browse() {
    problem = "";
    const picked = await phoneStorage.pick();
    problem = pickedProblem(picked);
    if (picked && "path" in picked) onchoose(picked.path);
  }
</script>

<div class="folders">
  <div class="folders__list" role="radiogroup" aria-label={t("lite.folder.choicesAria")}>
    {#each paths as path (path)}
      {@const place = placeOf(path, roots)}
      <label class="folders__row" class:is-on={path === value}>
        <input
          type="radio"
          name="music-folder"
          checked={path === value}
          onchange={() => {
            problem = "";
            onchoose(path);
          }}
        />
        <span class="folders__dot" aria-hidden="true"></span>
        <span class="folders__text">
          <span class="folders__name">{folderName(place)}</span>
          {#if place.folder || place.label}<span class="folders__place">{placeName(place)}</span>{/if}
        </span>
      </label>
    {/each}
    <button type="button" class="folders__row folders__row--browse" onclick={() => void browse()}>
      <UiIcon name="folder" />
      <span class="folders__name">{t("lite.folder.browse")}</span>
    </button>
  </div>
  {#if problem}
    <p class="folders__problem" role="alert">{problem}</p>
  {/if}
</div>

<style>
  .folders {
    display: grid;
    gap: var(--rk-space-md);
  }

  .folders__list {
    display: grid;
    overflow: hidden;
    border: 1px solid var(--rk-line);
    border-radius: var(--rk-radius-lg);
    background: color-mix(in srgb, var(--rk-surface-2) 78%, transparent);
  }

  .folders__row {
    position: relative;
    display: grid;
    grid-template-columns: 1.25rem minmax(0, 1fr);
    align-items: center;
    gap: var(--rk-space-lg);
    min-height: calc(var(--rk-tap-min) + 0.25rem);
    padding: var(--rk-space-sm) var(--rk-space-lg);
    border: 0;
    border-bottom: 1px solid var(--rk-line);
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .folders__row:last-child {
    border-bottom: 0;
  }

  .folders__row:hover {
    background: color-mix(in srgb, var(--rk-surface-3) 60%, transparent);
  }

  .folders__row.is-on {
    background: color-mix(in srgb, var(--rk-accent) 11%, transparent);
  }

  .folders__row input {
    position: absolute;
    inset: 0;
    margin: 0;
    opacity: 0;
    cursor: pointer;
  }

  .folders__row:has(input:focus-visible),
  .folders__row:focus-visible {
    outline: 2px solid var(--rk-accent);
    outline-offset: -2px;
  }

  .folders__dot {
    width: 1.15rem;
    height: 1.15rem;
    border: 2px solid var(--rk-muted);
    border-radius: var(--rk-radius-round);
  }

  .is-on .folders__dot {
    border: 0.34rem solid var(--rk-accent);
  }

  .folders__row--browse {
    color: var(--rk-accent);
  }

  .folders__row--browse :global(.ui-ic) {
    width: 1.25rem;
    height: 1.25rem;
  }

  .folders__text {
    display: grid;
    min-width: 0;
  }

  .folders__name {
    overflow-wrap: anywhere;
    font-size: var(--rk-fs-base);
    font-weight: 650;
  }

  .folders__place {
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
  }

  .folders__problem {
    margin: 0;
    color: var(--rk-danger, #e85d5d);
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
  }
</style>
