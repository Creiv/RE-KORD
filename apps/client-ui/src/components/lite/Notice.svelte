<script lang="ts">
  /** Something about the phone's storage to know and to fix here, with its buttons. */
  import type { Snippet } from "svelte";
  import UiIcon from "../icons/UiIcon.svelte";

  let {
    title,
    body,
    children,
    actions,
  }: {
    title: string;
    body: string;
    children?: Snippet;
    actions?: Snippet;
  } = $props();
</script>

<section class="notice" aria-label={title}>
  <span class="notice__ic"><UiIcon name="folder" /></span>
  <div class="notice__text">
    <strong>{title}</strong>
    <p>{body}</p>
    {@render children?.()}
  </div>
  {#if actions}<div class="notice__actions">{@render actions()}</div>{/if}
</section>

<style>
  .notice {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--rk-space-md) var(--rk-space-lg);
    padding: var(--rk-space-lg);
    border: 1px solid color-mix(in srgb, var(--rk-warning) 45%, var(--rk-line));
    border-radius: var(--rk-radius-lg);
    background: var(--rk-warning-soft);
  }

  .notice__ic {
    color: var(--rk-warning);
  }

  .notice__ic :global(.ui-ic) {
    width: 1.35rem;
    height: 1.35rem;
  }

  .notice__text {
    display: grid;
    gap: var(--rk-space-2xs);
    min-width: 0;
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
    overflow-wrap: anywhere;
  }

  .notice__text strong {
    font-size: var(--rk-fs-base);
    line-height: var(--rk-lh-snug);
  }

  .notice__text :global(p) {
    margin: 0;
    color: var(--rk-muted-strong, var(--rk-muted));
  }

  .notice__actions {
    grid-column: 1 / -1;
    display: flex;
    flex-wrap: wrap;
    gap: var(--rk-space-sm);
  }

  @media (max-width: 559.98px) {
    .notice__actions :global(.rk-btn) {
      flex: 1 1 auto;
    }
  }
</style>
