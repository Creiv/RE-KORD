<script lang="ts">
  /**
   * A backup made by a RE-KORD used by several people: whose favorites and playlists
   * are the ones to use here. Shown only when there is more than one.
   */
  import type { AccountsResponse } from "../../lib/account";
  import { t } from "../../lib/i18n.svelte";
  import { session } from "../../lib/session.svelte";
  import { toasts } from "../../lib/toasts.svelte";

  let { people }: { people: AccountsResponse["accounts"] } = $props();

  let busy = $state(false);

  async function choose(id: string) {
    if (busy || id === session.activeAccountId) return;
    busy = true;
    try {
      await session.switchAccount(id);
    } catch (e) {
      toasts.fail(e);
    } finally {
      busy = false;
    }
  }
</script>

<fieldset class="people" disabled={busy}>
  <legend>{t("lite.settings.people")}</legend>
  <p>{t("lite.settings.peopleBody")}</p>
  {#each people as person (person.id)}
    <label>
      <input
        type="radio"
        name="lite-person"
        checked={person.id === session.activeAccountId}
        onchange={() => void choose(person.id)}
      />
      <span>{person.name || person.id}</span>
    </label>
  {/each}
</fieldset>

<style>
  .people {
    display: grid;
    gap: var(--rk-space-xs);
    margin: var(--rk-space-lg) 0 0;
    padding: var(--rk-space-lg);
    border: 1px solid var(--rk-line);
    border-radius: var(--rk-radius-lg);
  }

  legend {
    padding: 0 var(--rk-space-xs);
    font-weight: 650;
  }

  p {
    margin: 0;
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
  }

  label {
    display: flex;
    align-items: center;
    gap: var(--rk-space-md);
    min-height: var(--rk-tap-min);
    font-weight: 600;
  }

  input {
    accent-color: var(--rk-accent);
  }
</style>
