<script lang="ts" module>
  import { applyPlatformCapsToDom } from "./lib/platformCaps";

  // Before the first paint: CSS needs `data-rk-lowfx` on WebKitGTK from frame one.
  applyPlatformCapsToDom();
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import AccessKeyScreen from "./components/AccessKeyScreen.svelte";
  import AppShell from "./components/AppShell.svelte";
  import BootSplash from "./components/BootSplash.svelte";
  import ConnectScreen from "./components/ConnectScreen.svelte";
  import { setSelectedAccountId } from "./lib/account";
  import { connectGate } from "./lib/connect.svelte";
  import { getServerBaseUrl, setServerBaseUrl } from "./lib/config";
  import { edition } from "./lib/edition";
  import { noteHub } from "./lib/hubScope";
  import { t } from "./lib/i18n.svelte";
  import { player } from "./lib/player";
  import { session } from "./lib/session.svelte";

  /** The app boots only once, even when going through the connection flow. */
  let started = $state(false);

  function start() {
    if (started) return;
    started = true;
    // The gate may have just picked the local hub: the field in Settings must
    // show the address we are actually talking to.
    session.serverUrl = getServerBaseUrl();
    void session.bootstrap();
  }

  onMount(() => {
    const unbindPlayer = session.bindPlayer();
    const unbindWindow = session.bindWindow();
    // The hub inside the app has no address yet: `bootstrap` does it once it has.
    if (edition.remoteHub) session.restoreOnDevice();
    void connectGate.decideOnStart().then((ready) => {
      // A hub that wants an access key starts the app once it is accepted.
      if (ready && connectGate.phase === "app") start();
    });
    return () => {
      unbindPlayer();
      unbindWindow();
    };
  });

  function onConnected(base: string, accountId: string, hubId: string | null) {
    connectGate.close();
    if (!started) {
      noteHub(base, hubId);
      setServerBaseUrl(base);
      setSelectedAccountId(accountId);
      start();
      return;
    }
    // Flow reopened with the app running: another hub or account is not just
    // writing an address or an id (see `connectTo`).
    void session.connectTo(base, accountId, hubId);
  }

  function onKeyAccepted() {
    connectGate.keyAccepted();
    if (connectGate.phase !== "app") return;
    if (!started) start();
    else {
      void session.refreshAll();
      // A track that stopped on the refused key reloads with the new one.
      player.resumeAfterOutage();
    }
  }
</script>

{#if connectGate.phase === "connect" && !started}
  {@render connectScreen()}
{:else if connectGate.phase === "access-key" && !started}
  {@render keyScreen()}
{:else if connectGate.phase === "probing"}
  <!-- Startup probe, usually a few milliseconds: at first only the logo;
       bar and hints appear if the wait gets longer. -->
  <BootSplash />
{:else if connectGate.phase === "first-start"}
  {#await import("./components/lite/FirstStart.svelte") then { default: FirstStart }}
    <FirstStart
      onready={() => {
        connectGate.close();
        start();
      }}
    />
  {/await}
{:else}
  <!-- A key asked for while the app runs (rotated on the hub, Settings ›
       Change), or another hub to choose, covers the app instead of replacing
       it: view, queue and player are still there afterwards. -->
  {@const overlay = connectGate.phase === "access-key" || connectGate.phase === "connect"}
  <div class="app-root" inert={overlay} aria-hidden={overlay ? "true" : undefined}>
    <AppShell />
  </div>
  {#if overlay}
    <div class="gate-overlay">
      {#if connectGate.phase === "connect"}
        {@render connectScreen()}
      {:else}
        {@render keyScreen()}
      {/if}
    </div>
  {/if}
{/if}

{#snippet connectScreen()}
  <ConnectScreen
    savedBase={connectGate.savedBase}
    dismissible={started}
    onconnected={onConnected}
    ondismiss={() => connectGate.close()}
  />
{/snippet}

{#snippet keyScreen()}
  {#key connectGate.keyBase + connectGate.keyReason + connectGate.keyNotice}
    <AccessKeyScreen
      base={connectGate.keyBase}
      reason={connectGate.keyReason}
      noticeKey={connectGate.keyNotice}
      onaccepted={onKeyAccepted}
      oncancel={connectGate.keyCancellable ? () => connectGate.cancelKey() : undefined}
      cancelLabel={connectGate.keyCancellable ? t("connect.cancel") : undefined}
    />
  {/key}
{/snippet}

<style>
  .app-root {
    display: contents;
  }

  .gate-overlay {
    position: fixed;
    inset: 0;
    z-index: 10000;
    overflow-y: auto;
  }
</style>
