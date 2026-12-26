<script lang="ts">
  import { IconButton } from "@rekord/ui";
  import { t } from "../lib/i18n.svelte";
  import type { RepeatMode } from "../lib/player";
  import UiIcon from "./icons/UiIcon.svelte";

  /** What drives the playback; what concerns the track sits beside its title. */
  let {
    playing = false,
    shuffle = false,
    repeat = "off" as RepeatMode,
    ontoggle,
    onprev,
    onnext,
    ontoggleShuffle,
    oncycleRepeat,
  }: {
    playing?: boolean;
    shuffle?: boolean;
    repeat?: RepeatMode;
    ontoggle: () => void;
    onprev: () => void;
    onnext: () => void;
    ontoggleShuffle: () => void;
    oncycleRepeat: () => void;
  } = $props();
</script>

<div class="transport">
  <IconButton bare label={t("player.shuffle")} active={shuffle} onclick={ontoggleShuffle}>
    <UiIcon name="shuffle" />
  </IconButton>
  <IconButton bare label={t("player.prev")} onclick={onprev}>
    <UiIcon name="prev" />
  </IconButton>
  <IconButton label={t("player.playPause")} emphasis onclick={ontoggle}>
    <UiIcon name={playing ? "pause" : "play"} />
  </IconButton>
  <IconButton bare label={t("player.next")} onclick={onnext}>
    <UiIcon name="next" />
  </IconButton>
  <IconButton
    bare
    label={t("player.repeat")}
    active={repeat !== "off"}
    onclick={oncycleRepeat}
  >
    <UiIcon name="repeat" />
    {#if repeat === "one"}<span class="one">1</span>{/if}
  </IconButton>
</div>

<style>
  .transport {
    display: inline-flex;
    flex-wrap: nowrap;
    align-items: center;
    justify-content: center;
    gap: 0.42rem;
    min-width: 0;
    position: relative;
  }

  /* "Ripeti uno": a small numeral tucked under the icon's right corner. */
  .one {
    position: absolute;
    font-size: var(--rk-fs-1);
    font-weight: 800;
    line-height: 1;
    margin-left: 1.05rem;
    margin-top: 0.85rem;
    font-variant-numeric: tabular-nums;
    pointer-events: none;
  }
</style>
