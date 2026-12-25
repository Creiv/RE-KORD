/**
 * In-app navigation ↔ browser history.
 *
 * The client has no URL routing: the visible section lives in `session.view`,
 * plus the page opened inside it (library artist / album / search, and on a
 * phone the open playlist). On Android the hardware Back key only does something
 * useful when there are history entries to go back to, so every change of page
 * leaves one, and Back / popstate walks the app back through them. Overlays
 * (Modal, sheets) sit on top through `pushBackLayer` from `@rekord/ui`, which
 * owns `popstate` and hands us only the pops they don't claim.
 *
 * Loop guards: we only push when the visible location differs from the entry
 * we're on; a pop first records the target as "current", so the change it
 * causes is not pushed again; an in-app "back" to the previous location steps
 * history back silently instead of piling up entries.
 */

import { untrack } from "svelte";
import {
  enableBackStack,
  historyBackSilently,
  onHistoryPop,
  pushHistoryEntry,
  replaceHistoryEntry,
} from "@rekord/ui";
import { matchesDown, watchDown } from "./breakpoints";
import { hubModules } from "./hubModules.svelte";
import { session, type LibraryPlace, type ViewId } from "./session.svelte";

const VIEWS: ReadonlySet<string> = new Set<ViewId>([
  "dashboard",
  "studio",
  "library",
  "plectr",
  "favorites",
  "playlists",
  "queue",
  "recent",
  "statistics",
  "achievements",
  "settings",
  "podcasts",
]);

/** `library:album:12`: two albums are two places, each with its own entry. */
function libraryKey(): string {
  const level = session.libraryLevel;
  const id =
    level === "album"
      ? session.selectedAlbum?.id
      : level === "artist"
        ? session.selectedArtist?.id
        : null;
  return id == null ? `library:${level}` : `library:${level}:${id}`;
}

function entry(key: string, idx: number): Record<string, unknown> {
  const prev = history.state && typeof history.state === "object" ? history.state : {};
  return { ...prev, rkNav: key, rkIdx: idx, rkLayer: undefined };
}

/** Call once from the shell's script (needs an effect context). */
export function bindNavHistory(): () => void {
  const teardown = enableBackStack();

  /** Phones show one playlist page at a time; wider screens list and detail together. */
  let onePage = $state(matchesDown("xl"));
  $effect(() => watchDown("xl", (matches) => (onePage = matches)));

  function currentKey(): string {
    if (session.view === "library") return libraryKey();
    if (session.view === "playlists" && onePage && session.playlistPageId) {
      return `playlists:${session.playlistPageId}`;
    }
    return session.view;
  }

  /**
   * Pages by history index, as far as this page load knows them. The library
   * keeps what it showed too: ids alone could not open it again at once.
   */
  const pages: { key: string; library: LibraryPlace | null }[] = [];

  function note(key: string) {
    pages[idx] = { key, library: session.view === "library" ? session.libraryPlace : null };
  }

  const initialState = history.state as Record<string, unknown> | null;
  let idx = typeof initialState?.rkIdx === "number" ? initialState.rkIdx : 0;
  note(currentKey());
  replaceHistoryEntry(entry(currentKey(), idx));

  function apply(target: string, place: LibraryPlace | null, forward: boolean) {
    const [view, level] = target.split(":");
    if (!view || !VIEWS.has(view)) return;
    // A module switched off meanwhile: not even its view's code is loaded.
    if (view === "podcasts" && hubModules.list != null && !hubModules.podcasts) return;
    const cameFrom = session.view;
    if (cameFrom !== view) session.navigate(view as ViewId);
    // Often enough: a section is found as it was left.
    if (currentKey() === target) return;
    if (view === "library") {
      if (place) session.showLibraryPlace(place);
      // Before this page load: only "up" can be rebuilt without the item.
      else if (cameFrom === view && !forward && level !== session.libraryLevel) {
        void session.backLibrary();
      }
    } else if (view === "playlists") {
      const id = target.slice("playlists:".length);
      if (session.playlists.some((p) => p.id === id)) void session.openPlaylist(id);
      else session.closePlaylistPage();
    }
  }

  const offPop = onHistoryPop((state) => {
    const target = typeof state?.rkNav === "string" ? state.rkNav : null;
    if (!target) return;
    const nextIdx = typeof state?.rkIdx === "number" ? state.rkIdx : 0;
    const forward = nextIdx > idx;
    idx = nextIdx;
    const place = pages[idx]?.key === target ? pages[idx]!.library : null;
    if (idx > 0 && target !== currentKey() && place && session.libraryPlaceGone(place)) {
      // Deleted meanwhile: nothing to show there, step over it.
      history.back();
      return;
    }
    if (target !== currentKey()) apply(target, place, forward);
    const now = currentKey();
    note(now);
    if (now !== target) {
      // Couldn't land exactly there: describe where we really are.
      replaceHistoryEntry(entry(now, idx));
    }
  });

  $effect(() => {
    const key = currentKey();
    untrack(() => {
      if (pages[idx]?.key === key) return;
      if (idx > 0 && pages[idx - 1]?.key === key) {
        // In-app "back" (library ‹, same place as before): reuse the entry.
        idx -= 1;
        historyBackSilently();
        return;
      }
      idx += 1;
      pages.length = idx;
      note(key);
      pushHistoryEntry(entry(key, idx));
    });
  });

  return () => {
    offPop();
    teardown();
  };
}
