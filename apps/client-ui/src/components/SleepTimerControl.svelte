<script lang="ts">
  import { Button, IconButton, pushBackLayer } from "@rekord/ui";
  import UiIcon from "./icons/UiIcon.svelte";
  import { t } from "../lib/i18n.svelte";
  import { player } from "../lib/player";
  import { sleepCountdown } from "../lib/sleepCountdown.svelte";

  /** Twelve hours, as in Studio › Listen. */
  const MAX_MINUTES = 720;

  let open = $state(false);
  let custom = $state("45");
  let wrapEl: HTMLDivElement | null = $state(null);

  const countdown = sleepCountdown();
  const active = $derived(countdown.active);

  function start(minutes: number) {
    player.setSleepTimer(minutes);
    countdown.refresh();
    open = false;
  }

  const customMinutes = $derived(Math.floor(Number(custom)));
  const customOk = $derived(customMinutes >= 1 && customMinutes <= MAX_MINUTES);

  /** Closes on an outside click, on Esc and on Back, like the player's own menu. */
  $effect(() => {
    if (!open) return;
    const close = () => {
      open = false;
    };
    const onPointerDown = (e: PointerEvent) => {
      if (!(e.target instanceof Node && wrapEl?.contains(e.target))) close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    const releaseBack = pushBackLayer(close);
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKey);
    return () => {
      releaseBack();
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKey);
    };
  });
</script>

<div class="wrap" bind:this={wrapEl}>
  <IconButton
    label={t("listen.sleepTimer")}
    active={active}
    onclick={() => (open = !open)}
  >
    <UiIcon name="history" />
  </IconButton>
  {#if open}
    <div class="pop">
      <strong>
        {active
          ? t("core.sleep.remaining", { time: countdown.label })
          : t("listen.sleepTimer")}
      </strong>
      <div class="row">
        {#each [15, 30, 60] as m}
          <Button variant="ghost" onclick={() => start(m)}>
            {t("core.sleep.minutesShort", { count: m })}
          </Button>
        {/each}
      </div>
      <form
        class="row"
        onsubmit={(e) => {
          e.preventDefault();
          if (customOk) start(customMinutes);
        }}
      >
        <input
          type="number"
          min="1"
          max={MAX_MINUTES}
          bind:value={custom}
          aria-label={t("core.sleep.customMinutes")}
        />
        <Button type="submit" disabled={!customOk}>
          {t("listen.sleepTimerStart")}
        </Button>
      </form>
      {#if active}
        <Button variant="ghost" onclick={() => { player.setSleepTimer(null); open = false; }}>
          {t("listen.sleepTimerCancel")}
        </Button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .wrap {
    position: relative;
  }

  .pop {
    position: absolute;
    right: 0;
    bottom: calc(100% + 8px);
    z-index: var(--rk-z-popover);
    width: 15.5rem;
    display: grid;
    gap: 0.45rem;
    padding: 0.65rem;
    background: var(--rk-surface);
    border: 1px solid var(--rk-line);
    border-radius: var(--rk-radius);
    box-shadow: var(--rk-shadow);
  }

  .row {
    display: flex;
    gap: 0.35rem;
    align-items: center;
  }

  /* Three presets on one line, each with its "min". */
  .row > :global(.rk-btn) {
    flex: 1 1 auto;
    padding-inline: 0.5rem;
    white-space: nowrap;
  }

  input {
    width: 4.5rem;
    min-height: var(--rk-control-h);
    box-sizing: border-box;
    border: 1px solid var(--rk-line);
    background: var(--rk-surface-3);
    color: inherit;
    border-radius: var(--rk-radius-sm);
    padding: 0.3rem;
    font: inherit;
  }

  strong {
    font-size: var(--rk-fs-sm);
  }
</style>
