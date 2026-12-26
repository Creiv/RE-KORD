<script lang="ts">
  import { Field, Select } from "@rekord/ui";
  import { t } from "../../lib/i18n.svelte";
  import {
    applyRowDensity,
    loadRowDensity,
    normalizeRowDensity,
    saveRowDensity,
  } from "../../lib/rowDensity";

  /** Height of the track rows, per device: Settings › Interface. */
  let density = $state(loadRowDensity());

  const options = $derived([
    { value: "normal", label: t("appearance.rows.normal") },
    { value: "compact", label: t("appearance.rows.compact") },
  ]);

  function onChoice(ev: Event) {
    density = normalizeRowDensity((ev.currentTarget as HTMLSelectElement).value);
    applyRowDensity(density);
    saveRowDensity(density);
  }
</script>

<Field label={t("appearance.rows.label")}>
  <Select {options} value={density} aria-label={t("appearance.rows.label")} onchange={onChoice} />
</Field>
