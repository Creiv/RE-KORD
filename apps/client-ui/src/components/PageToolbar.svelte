<script lang="ts">
  import SectionNavTabs from "./SectionNavTabs.svelte";
  import UiIcon from "./icons/UiIcon.svelte";

  type Tab = { id: string; label: string };

  let {
    back,
    eyebrow = "",
    title = "",
    summary = "",
    tabs,
    activeTab = "",
    tabsAriaLabel = "",
    ontab,
    tools,
  }: {
    /**
     * Drill-down pages (an artist, a genre, the search): back button and heading.
     * A page of the menu has no heading of its own: the top bar already names it.
     */
    back?: { label: string; onclick: () => void };
    /** Small caps line above the title of a drill-down page. */
    eyebrow?: string;
    /** Title of a drill-down page: the name of what it shows. */
    title?: string;
    /** What a page of the menu holds, in one quiet line (counts, totals). */
    summary?: string;
    /** Sections of the page, on the same row as the rest where there is room. */
    tabs?: Tab[];
    activeTab?: string;
    tabsAriaLabel?: string;
    ontab?: (id: string) => void;
    tools?: import("svelte").Snippet;
  } = $props();
</script>

<header class="view-page__toolbar-band">
  <section class="rk-surface-card surface-card--toolbar-only page-toolbar-card">
    {#if back}
      <div class="section-head section-head--page-toolbar page-toolbar">
        <div class="section-head__lead page-toolbar__lead--backrow">
          <button
            type="button"
            class="page-toolbar-back-ic"
            aria-label={back.label}
            title={back.label}
            onclick={back.onclick}
          >
            <UiIcon name="chevronLeft" class="page-toolbar-back-ic__ic" />
          </button>
          <div class="section-head__text">
            {#if eyebrow}
              <p class="rk-eyebrow">{eyebrow}</p>
            {/if}
            <h2>{title}</h2>
          </div>
        </div>
        {#if tools}
          <div class="section-head__tools page-toolbar__actions">
            {@render tools()}
          </div>
        {/if}
      </div>
    {:else}
      <div class="page-toolbar-bar" class:page-toolbar-bar--tabs={!!tabs?.length}>
        {#if tabs?.length}
          <nav class="page-toolbar-bar__tabs">
            <SectionNavTabs
              {tabs}
              active={activeTab}
              size="nav"
              ariaLabel={tabsAriaLabel}
              onselect={(id) => ontab?.(id)}
            />
          </nav>
        {/if}
        {#if summary}
          <p class="page-toolbar-bar__summary">{summary}</p>
        {/if}
        {#if tools}
          <div class="section-head__tools page-toolbar__actions">
            {@render tools()}
          </div>
        {/if}
      </div>
    {/if}
  </section>
</header>
