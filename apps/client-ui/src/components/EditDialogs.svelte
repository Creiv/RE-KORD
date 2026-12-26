<script lang="ts">
  import { untrack } from "svelte";
  import { Button, Field, FileDrop, Modal, TextInput } from "@rekord/ui";
  import { api, coverUrlFor } from "../lib/api";
  import { runAutoLrcQuickSaveForTrack } from "../lib/autoLrc";
  import {
    addGenresToDraft,
    canonicalGenreLabel,
    genreDraftFromField,
    genreLabelChoices,
    genreLabelKey,
    normalizeGenreKey,
    parseTrackGenres,
    serializeTrackGenres,
  } from "../lib/genres";
  import { edition } from "../lib/edition";
  import { i18n, t, tp } from "../lib/i18n.svelte";
  import { phoneStorage } from "../lib/lite/storage.svelte";
  import { changedBoxes, savedAlbumPatch, savedTrackPatch } from "../lib/metaEdits";
  import { session } from "../lib/session.svelte";
  import { toasts } from "../lib/toasts.svelte";
  import { trackLyricsKind, wordsMissing } from "../lib/trackLyrics";
  import {
    resolveTrackLyricsDotStatus,
    type TrackLyricsEphemeralAutoStatus,
  } from "../lib/trackLyricsDotStatus";
  import TrackMoodGlyph from "./TrackMoodGlyph.svelte";
  import UiIcon from "./icons/UiIcon.svelte";
  import {
    GENRE_POOL,
    TRACK_MOOD_COLORS,
    TRACK_MOOD_IDS,
    trackMoodLabelKey,
    resolveTrackMoods,
    toDateInputValue,
    type TrackMoodId,
  } from "../lib/trackMoods";
  import { loadUserPrefs, patchUserPrefs } from "../lib/userPrefs";

  /** RE-KORD LITE with leave to read only: moods are RE-KORD's own, the rest is written in files. */
  const locked = $derived(phoneStorage.listenOnly);

  let draftTitle = $state("");
  let draftMoods = $state<TrackMoodId[]>([]);
  let draftGenres = $state<string[]>([]);
  let draftRelease = $state("");
  let draftLyrics = $state("");
  /** `draftLyrics` is what the track has: until then nothing about it is saved. */
  let lyricsReady = $state(true);
  let lyricsLoading = $state(false);
  let lyricsOpen = $state(false);
  let lyricsDraft = $state("");
  let lyricsErr = $state("");
  let lyricsFetchBusy = $state(false);
  let autoLrcBusy = $state(false);
  let autoLrcStatus = $state<TrackLyricsEphemeralAutoStatus>("idle");
  let genreQuery = $state("");
  let genreListOpen = $state(false);
  let busy = $state(false);
  let editError = $state("");
  let deleteAsk = $state(false);
  let deleteBusy = $state(false);
  let draftAlbumTitle = $state("");
  let draftAlbumRelease = $state("");
  let draftAlbumLabel = $state("");
  let draftAlbumCountry = $state("");
  let coverFile = $state<File | null>(null);

  const trackBoxes = () => ({
    title: draftTitle,
    genre: serializeTrackGenres(draftGenres) ?? "",
    releaseDate: draftRelease,
  });
  const albumBoxes = () => ({
    title: draftAlbumTitle,
    releaseDate: draftAlbumRelease,
    label: draftAlbumLabel,
    country: draftAlbumCountry,
  });
  /** What the boxes said when the dialog opened. */
  let firstTrack = trackBoxes();
  let firstAlbum = albumBoxes();

  /**
   * What is being edited. The drafts are filled when this changes and at no other
   * time: the track and the album are live objects, and lyrics just saved, a
   * change that comes from the hub or its file renamed there must not wipe what
   * is being typed.
   */
  const editing = $derived.by(() => {
    if (session.editDialog === "track") return `track:${session.editTrack?.id ?? ""}`;
    if (session.editDialog === "none") return "";
    return `${session.editDialog}:${session.selectedAlbum?.id ?? ""}`;
  });

  $effect(() => {
    if (editing) untrack(fillDrafts);
  });

  function fillDrafts() {
    // Reopening a dialog must never land on an armed delete button.
    deleteAsk = false;
    deleteBusy = false;
    if (session.editDialog === "track" && session.editTrack) {
      const tr = session.editTrack;
      draftTitle = tr.title;
      draftMoods = resolveTrackMoods(tr.id, tr.rel_path, loadUserPrefs().trackMoods);
      draftGenres = genreDraftFromField(tr.genre);
      draftRelease = toDateInputValue(tr.release_date);
      draftLyrics = tr.lyrics ?? "";
      lyricsReady = !wordsMissing(tr);
      lyricsLoading = false;
      lyricsOpen = false;
      lyricsDraft = "";
      lyricsErr = "";
      autoLrcStatus = "idle";
      genreQuery = "";
      genreListOpen = false;
      editError = "";
      firstTrack = trackBoxes();
      if (!lyricsReady) void readLyrics();
    }
    if (session.editDialog === "album" && session.selectedAlbum) {
      const a = session.selectedAlbum;
      draftAlbumTitle = a.name;
      draftAlbumRelease = toDateInputValue(a.release_date);
      draftAlbumLabel = a.label ?? "";
      draftAlbumCountry = a.country ?? "";
      firstAlbum = albumBoxes();
      editError = "";
    }
    if (session.editDialog === "cover") {
      coverFile = null;
      editError = "";
    }
  }

  /** Lists do not carry the words: read them for the track being edited. */
  async function readLyrics() {
    const tr = session.editTrack;
    if (!tr) return;
    const asked = editing;
    lyricsLoading = true;
    try {
      const full = await api.track(tr.id);
      if (editing !== asked || lyricsReady || full.rel_path !== tr.rel_path) return;
      draftLyrics = full.lyrics ?? "";
      lyricsReady = true;
    } catch (e) {
      if (editing === asked && !lyricsReady) editError = e instanceof Error ? e.message : String(e);
    } finally {
      if (editing === asked) lyricsLoading = false;
    }
  }

  const lyricsDotStatus = $derived(
    resolveTrackLyricsDotStatus({
      lyricsText: draftLyrics,
      kind: lyricsReady ? "off" : trackLyricsKind(session.editTrack),
      fetchBusy: autoLrcBusy || lyricsFetchBusy,
      ephemeralAutoStatus: autoLrcStatus,
    }),
  );

  /*
   * Genres are matched by label (`genreLabelKey`), like the album page: "R&B"
   * and "Rhythm & Blues", or "Hip Hop" and "Hip-Hop", are one genre — one chip,
   * no second entry in the picker, and the + button says it is already there
   * instead of letting the save drop it.
   */
  const GENRE_OPTIONS_SHOWN = 100;

  const draftGenreKeys = $derived(new Set(draftGenres.map(genreLabelKey)));

  function addGenre(input: string) {
    const next = addGenresToDraft(draftGenres, input);
    if (next === draftGenres) return;
    draftGenres = [...next];
    genreQuery = "";
    genreListOpen = false;
  }

  function removeGenre(key: string) {
    draftGenres = draftGenres.filter((g) => genreLabelKey(g) !== key);
  }

  /** Library genres (and the starter pool) not on the track yet. Read only while the list is open. */
  const availableGenres = $derived.by(() => {
    const source = session.catalogTracks.length ? session.catalogTracks : session.tracks;
    return genreLabelChoices(
      source.map((tr) => tr.genre),
      GENRE_POOL,
      draftGenreKeys,
    ).sort((a, b) => a.label.localeCompare(b.label, i18n.sortLocale, { numeric: true }));
  });

  const filteredGenres = $derived.by(() => {
    const q = normalizeGenreKey(genreQuery);
    const list = q
      ? availableGenres.filter((g) => normalizeGenreKey(g.label).includes(q))
      : availableGenres;
    return list.slice(0, GENRE_OPTIONS_SHOWN);
  });

  /** The typed genre is already on the track (maybe as an alias). */
  const genreAlready = $derived.by(() => {
    const tokens = parseTrackGenres(genreQuery);
    return tokens.length > 0 && tokens.every((g) => draftGenreKeys.has(genreLabelKey(g)));
  });

  const canAddGenre = $derived(addGenresToDraft(draftGenres, genreQuery) !== draftGenres);

  function toggleMood(id: TrackMoodId) {
    if (draftMoods.includes(id)) {
      draftMoods = draftMoods.filter((m) => m !== id);
      return;
    }
    if (draftMoods.length >= 3) return;
    draftMoods = [...draftMoods, id];
  }

  async function saveTrack() {
    const tr = session.editTrack;
    if (!tr || busy) return;
    busy = true;
    editError = "";
    try {
      // The words are saved in their own dialog.
      const edit = locked ? {} : changedBoxes(firstTrack, trackBoxes());
      const saved = Object.keys(edit).length ? await api.trackInfoSave(tr.rel_path, edit) : null;
      const prev = { ...loadUserPrefs().trackMoods };
      // Stable key = rel_path (legacy parity / survives a re-scan).
      delete prev[String(tr.id)];
      const trackMoods = { ...prev, [tr.rel_path]: $state.snapshot(draftMoods) };
      patchUserPrefs({ trackMoods });
      session.bumpMoodPrefs();
      // Lists, the queue, the player bar and the OS media controls follow.
      if (saved) session.patchTrack(tr.rel_path, savedTrackPatch(edit, saved.track));
      session.closeEdit();
    } catch (e) {
      editError = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  async function openLyricsDialog() {
    if (!lyricsReady) {
      const asked = editing;
      editError = "";
      await readLyrics();
      if (!lyricsReady || editing !== asked) return;
    }
    lyricsDraft = draftLyrics;
    lyricsErr = "";
    lyricsOpen = true;
  }

  function cancelLyricsDialog() {
    lyricsOpen = false;
    lyricsErr = "";
  }

  async function saveLyricsDialog() {
    const tr = session.editTrack;
    if (!tr || busy || lyricsFetchBusy) return;
    busy = true;
    lyricsErr = "";
    try {
      const edit = { lyrics: lyricsDraft };
      const saved = await api.trackInfoSave(tr.rel_path, edit);
      const patch = savedTrackPatch(edit, saved.track);
      if (patch.lyrics !== undefined) tr.lyrics = patch.lyrics;
      draftLyrics = tr.lyrics ?? "";
      session.patchTrack(tr.rel_path, patch);
      lyricsOpen = false;
    } catch (e) {
      lyricsErr = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  /** Subdialog: fetch LRCLIB into textarea (no auto-save). */
  async function fetchLyricsIntoDialog() {
    const tr = session.editTrack;
    if (!tr || lyricsFetchBusy || busy) return;
    lyricsFetchBusy = true;
    lyricsErr = "";
    try {
      const fetched = await api.trackLyricsFetch(tr.rel_path);
      const synced = String(fetched.syncedLyrics || "").trim();
      const plain = String(fetched.plainLyrics || "").trim();
      const next = synced || plain;
      if (!next) {
        lyricsErr = t("trackMeta.fetchLrcEmpty");
        return;
      }
      lyricsDraft = next;
      if (!synced && plain) lyricsErr = t("trackMeta.fetchLrcPlainFound");
    } catch (e) {
      lyricsErr = e instanceof Error ? e.message : String(e);
    } finally {
      lyricsFetchBusy = false;
    }
  }

  /** Main dialog: Auto LRC quick-save (fetch + persist). */
  async function runAutoLrcQuickSave() {
    const tr = session.editTrack;
    if (!tr || busy || autoLrcBusy || lyricsFetchBusy) return;
    autoLrcBusy = true;
    editError = "";
    autoLrcStatus = "idle";
    try {
      const result = await runAutoLrcQuickSaveForTrack(tr);
      autoLrcStatus = result.status;
      if (result.status === "missing") {
        editError = t("trackMeta.fetchLrcEmpty");
        return;
      }
      draftLyrics = result.lyrics ?? "";
      lyricsReady = true;
      if (result.status === "okPlain") editError = t("trackMeta.fetchLrcPlainFound");
      session.patchTrack(tr.rel_path, { lyrics: result.lyrics ?? tr.lyrics });
    } catch (e) {
      autoLrcStatus = "error";
      editError = e instanceof Error ? e.message : String(e);
    } finally {
      autoLrcBusy = false;
    }
  }

  async function saveAlbum() {
    const a = session.selectedAlbum;
    if (!a || busy) return;
    busy = true;
    editError = "";
    try {
      const edit = changedBoxes(firstAlbum, albumBoxes());
      if (Object.keys(edit).length) {
        const saved = await api.albumInfoSave(a.folder_key, edit);
        // Album page, grids, its tracks (album name) and the player bar follow.
        const patch = savedAlbumPatch(edit, saved.libraryAlbum);
        session.applyLibraryChange({ albums: [{ ...patch, id: a.id }] });
      }
      session.closeEdit();
    } catch (e) {
      editError = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  /**
   * Deleting is a machine operation: from a phone on the LAN the hub answers
   * 403 unless remote admin is on, and the message says so.
   */
  async function deleteTrackFromDisk() {
    const tr = session.editTrack;
    if (!tr || deleteBusy) return;
    deleteBusy = true;
    editError = "";
    try {
      const res = await api.deleteTrackFiles([tr.rel_path]);
      if (!res.deleted.length) {
        editError = t("trackMeta.deleteFailed");
        return;
      }
      session.closeEdit();
      toasts.ok(t("trackMeta.deleteDone", { title: tr.title }));
      await session.forgetDeletedTracks(res.deleted, [tr.id]);
    } catch (e) {
      editError = e instanceof Error ? e.message : String(e);
    } finally {
      deleteBusy = false;
      deleteAsk = false;
    }
  }

  /** The question opens under what the dialog shows, and its buttons with it. */
  function intoView(node: HTMLElement) {
    node.scrollIntoView({ block: "nearest" });
  }

  async function deleteAlbumFromDisk() {
    const a = session.selectedAlbum;
    if (!a || deleteBusy) return;
    deleteBusy = true;
    editError = "";
    try {
      const res = await api.deleteAlbumFolder(a.folder_key);
      if (!res.deleted.length) {
        editError = t("albumMeta.deleteFailed");
        return;
      }
      const goneIds = session.tracks
        .filter((tr) => res.deleted.includes(tr.rel_path))
        .map((tr) => tr.id);
      session.closeEdit();
      toasts.ok(t("albumMeta.deleteDone", { name: a.name }));
      await session.forgetDeletedTracks(res.deleted, goneIds);
      // Its page is now a dead end.
      if (session.selectedAlbum?.folder_key === res.deletedFolder) {
        await session.backLibrary();
      }
    } catch (e) {
      editError = e instanceof Error ? e.message : String(e);
    } finally {
      deleteBusy = false;
      deleteAsk = false;
    }
  }

  async function uploadCover() {
    const a = session.selectedAlbum;
    if (!a || !coverFile || busy) return;
    busy = true;
    editError = "";
    try {
      const res = await api.artworkUpload(a.folder_key, coverFile);
      // New `?v=` on every cover URL of the album: tiles, rows, bar, OS controls.
      session.noteAlbumCoverChanged(a.id, res?.coverVersion);
      session.closeEdit();
    } catch (e) {
      editError = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  const albumSeed = $derived(
    session.selectedAlbum
      ? `${session.selectedAlbum.artist_name}/${session.selectedAlbum.name}`
      : "",
  );

  const albumHasDiscogs = $derived.by(() => {
    const a = session.selectedAlbum;
    if (!a) return false;
    return Boolean(a.discogs_release_id || a.discogs_uri || a.discogs_extra);
  });

  const albumDiscogsUri = $derived.by(() => {
    const a = session.selectedAlbum;
    if (!a) return "";
    const uri = (a.discogs_uri || a.discogs_extra?.discogsUri || "").trim();
    if (uri) return uri;
    const id = String(a.discogs_release_id || "").trim();
    return id ? `https://www.discogs.com/release/${id}` : "";
  });
</script>

{#snippet listenOnly()}
  {#if edition.musicFolder}
    {#await import("./lite/ListenOnlyNotice.svelte") then notice}<notice.default />{/await}
  {/if}
{/snippet}

<Modal
  open={session.editDialog === "track"}
  eyebrow={t("trackMeta.editEyebrow")}
  title={t("trackMeta.editHeading")}
  lede={session.editTrack?.rel_path ?? ""}
  onclose={() => {
    if (lyricsOpen) return;
    // Esc with the genre list open closes the list, not the dialog around it.
    if (genreListOpen) {
      genreListOpen = false;
      return;
    }
    session.closeEdit();
  }}
>
  {#if session.editTrack}
    {@render listenOnly()}
    <Field label={t("trackMeta.fieldTitle")}>
      <TextInput bind:value={draftTitle} autocomplete="off" disabled={locked} />
    </Field>
    <Field label={t("trackMeta.fieldReleaseDate")}>
      <TextInput type="date" bind:value={draftRelease} disabled={locked} />
    </Field>
    <fieldset class="meta-field" disabled={locked}>
      <span class="meta-label">{t("trackMeta.fieldGenre")}</span>
      <div class="genre-chips" role="list">
        {#each draftGenres as g (genreLabelKey(g))}
          {@const label = canonicalGenreLabel(g)}
          <span class="genre-chip" role="listitem">
            <span class="genre-chip__text" title={label !== g ? g : undefined}>{label}</span>
            <button
              type="button"
              class="genre-chip__x"
              onclick={() => removeGenre(genreLabelKey(g))}
              aria-label={t("trackMeta.fieldGenreRemoveAria", { g: label })}
            >
              <UiIcon name="close" class="genre-chip__x-ic" />
            </button>
          </span>
        {/each}
      </div>
      <div
        class="genre-search"
        onfocusout={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) genreListOpen = false;
        }}
      >
        <div class="genre-search__row">
          <TextInput
            class="genre-search__input"
            bind:value={genreQuery}
            placeholder={t("editDialogs.genreSearchPh")}
            autocomplete="off"
            role="combobox"
            aria-expanded={genreListOpen}
            aria-autocomplete="list"
            onfocus={() => (genreListOpen = true)}
            oninput={() => (genreListOpen = true)}
            onkeydown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                if (canAddGenre) addGenre(genreQuery);
              }
            }}
          />
          <button
            type="button"
            class="genre-search__add"
            disabled={!canAddGenre}
            aria-label={t("trackMeta.fieldGenreAdd")}
            title={t("trackMeta.fieldGenreAdd")}
            onclick={() => addGenre(genreQuery)}
          >
            <UiIcon name="add" class="genre-search__add-ic" />
          </button>
        </div>
        {#if genreListOpen && (filteredGenres.length > 0 || genreQuery.trim())}
          {#if filteredGenres.length > 0}
            <ul class="genre-search__list rk-scroll" role="listbox" aria-label={t("editDialogs.genreAddFromLibrary")}>
              {#each filteredGenres as g (g.key)}
                <li>
                  <button
                    type="button"
                    class="genre-search__option"
                    role="option"
                    aria-selected="false"
                    onmousedown={(e) => e.preventDefault()}
                    onclick={() => addGenre(g.label)}
                  >
                    {g.label}
                  </button>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="genre-search__empty">
              {genreAlready
                ? t("trackMeta.fieldGenreAlready")
                : canAddGenre
                  ? t("editDialogs.genreNoMatch")
                  : t("trackMeta.fieldGenreListEmpty")}
            </p>
          {/if}
        {/if}
      </div>
    </fieldset>
    <div class="meta-field">
      <span class="meta-label meta-label--row">
        <span>{t("trackMeta.fieldMood")}</span>
        <span class="meta-label__count">
          {t("ui.editDialogs.moodCount", { n: draftMoods.length, max: 3 })}
        </span>
      </span>
      <div class="mood-grid" role="group" aria-label={t("trackMeta.fieldMood")}>
        {#each TRACK_MOOD_IDS as id (id)}
          {@const on = draftMoods.includes(id)}
          <button
            type="button"
            class="mood-btn"
            class:on
            style:--mood-c={TRACK_MOOD_COLORS[id]}
            aria-pressed={on}
            title={t(trackMoodLabelKey(id))}
            aria-label={t(trackMoodLabelKey(id))}
            disabled={!on && draftMoods.length >= 3}
            onclick={() => toggleMood(id)}
          >
            <span class="mood-btn__glyph"><TrackMoodGlyph mood={id} inheritColor /></span>
          </button>
        {/each}
      </div>
    </div>
    <div class="meta-field lyrics-row">
      <span class="meta-label">{t("trackMeta.fieldLyrics")}</span>
      <div class="lyrics-actions">
        <Button
          variant="ghost"
          class="lyrics-btn"
          disabled={locked || busy || autoLrcBusy || lyricsFetchBusy || lyricsLoading}
          onclick={() => void openLyricsDialog()}>{t("trackMeta.lyricsEditBtn")}</Button
        >
        <Button
          variant="ghost"
          class="lyrics-btn"
          disabled={locked || busy || autoLrcBusy || lyricsFetchBusy}
          onclick={() => void runAutoLrcQuickSave()}
          >{autoLrcBusy ? t("trackMeta.fetchLrcBusy") : t("trackMeta.fetchLrc")}</Button
        >
        <span
          class="lyrics-dot lyrics-dot--{lyricsDotStatus}"
          title={t(`trackMeta.lyricsAutoStatus.${lyricsDotStatus}`)}
          aria-label={t(`trackMeta.lyricsAutoStatus.${lyricsDotStatus}`)}
        ></span>
      </div>
    </div>
    {#if deleteAsk}
      <div class="meta-danger" role="alert" use:intoView>
        <p class="meta-danger__text">{t("trackMeta.deleteWarn")}</p>
        <p class="meta-danger__path">{session.editTrack.rel_path}</p>
        <div class="meta-danger__actions">
          <Button variant="ghost" disabled={deleteBusy} onclick={() => (deleteAsk = false)}
            >{t("trackMeta.editCancel")}</Button
          >
          <Button tone="danger" disabled={deleteBusy} onclick={() => void deleteTrackFromDisk()}
            >{deleteBusy ? t("trackMeta.deleteBusy") : t("trackMeta.deleteConfirm")}</Button
          >
        </div>
      </div>
    {/if}
    {#if editError}<p class="warnline" role="alert">{editError}</p>{/if}
  {/if}
  {#snippet footer()}
    {#if session.editTrack && session.canManageMachine && !deleteAsk && !locked}
      <Button
        variant="ghost"
        tone="danger"
        disabled={busy || autoLrcBusy || deleteBusy}
        onclick={() => (deleteAsk = true)}>{t("trackMeta.delete")}</Button
      >
    {/if}
    <span class="rk-modal-foot-spacer" aria-hidden="true"></span>
    <Button variant="ghost" onclick={() => session.closeEdit()}>{t("trackMeta.editCancel")}</Button>
    <Button disabled={busy || autoLrcBusy || deleteBusy} onclick={() => void saveTrack()}
      >{busy ? t("trackMeta.editSaving") : t("trackMeta.editSave")}</Button
    >
  {/snippet}
</Modal>

<Modal
  open={lyricsOpen && session.editDialog === "track"}
  eyebrow={t("trackMeta.fieldLyrics")}
  title={t("trackMeta.editLyrics")}
  panelClass="meta-edit-lyrics-dialog"
  onclose={cancelLyricsDialog}
>
  <textarea
    class="lyrics-editor lyrics-editor--dialog"
    rows="14"
    bind:value={lyricsDraft}
    placeholder={t("trackMeta.lyricsPlaceholder")}
  ></textarea>
  {#if lyricsErr}<p class="warnline" role="alert">{lyricsErr}</p>{/if}
  {#snippet footer()}
    <Button variant="ghost" disabled={busy || lyricsFetchBusy} onclick={cancelLyricsDialog}
      >{t("trackMeta.editCancel")}</Button
    >
    <Button
      variant="ghost"
      disabled={busy || lyricsFetchBusy}
      onclick={() => void fetchLyricsIntoDialog()}
      >{lyricsFetchBusy ? t("trackMeta.fetchLrcBusy") : t("trackMeta.fetchLrc")}</Button
    >
    <span class="rk-modal-foot-spacer" aria-hidden="true"></span>
    <Button disabled={busy || lyricsFetchBusy} onclick={() => void saveLyricsDialog()}
      >{busy ? t("trackMeta.editSaving") : t("trackMeta.saveLyrics")}</Button
    >
  {/snippet}
</Modal>

<Modal
  open={session.editDialog === "album"}
  eyebrow={t("albumMeta.editEyebrow")}
  title={t("albumMeta.editHeading")}
  lede={session.selectedAlbum?.folder_key ?? ""}
  onclose={() => session.closeEdit()}
>
  {#if session.selectedAlbum}
    {@const a = session.selectedAlbum}
    {@render listenOnly()}
    <Field label={t("albumMeta.fieldTitle")}>
      <TextInput bind:value={draftAlbumTitle} autocomplete="off" disabled={locked} />
    </Field>
    <Field label={t("albumMeta.fieldReleaseDate")}>
      <TextInput type="date" bind:value={draftAlbumRelease} disabled={locked} />
    </Field>
    <Field label={t("albumMeta.fieldLabel")}>
      <TextInput bind:value={draftAlbumLabel} autocomplete="off" disabled={locked} />
    </Field>
    <Field label={t("albumMeta.fieldCountry")}>
      <TextInput bind:value={draftAlbumCountry} autocomplete="off" disabled={locked} />
    </Field>
    <Field label={t("albumMeta.fieldTrackCount")}>
      <TextInput value={String(a.track_count)} readonly />
    </Field>
    {#if albumHasDiscogs}
      <div class="meta-edit-discogs">
        <p class="meta-edit-discogs__eyebrow">{t("albumMeta.discogsSection")}</p>
        {#if a.discogs_extra?.formatSummary}
          <p>
            {t("albumMeta.discogsFormat")}: {a.discogs_extra.formatSummary}
          </p>
        {/if}
        {#if a.discogs_extra?.catalogNo}
          <p>
            {t("albumMeta.discogsCatalog")}: {a.discogs_extra.catalogNo}
          </p>
        {/if}
        {#if a.discogs_release_id}
          <p>
            {t("albumMeta.discogsReleaseId")}: {a.discogs_release_id}
          </p>
        {/if}
        {#if albumDiscogsUri}
          <p>
            <a href={albumDiscogsUri} target="_blank" rel="noopener noreferrer">
              {t("albumMeta.discogsOpen")}
            </a>
          </p>
        {/if}
      </div>
    {/if}
    {#if deleteAsk}
      <div class="meta-danger" role="alert" use:intoView>
        <p class="meta-danger__text">
          {tp("albumMeta.deleteWarn", a.track_count)}
        </p>
        <!-- In LITE an album is what the tags say: there may be no such folder. -->
        {#if !edition.musicFolder}<p class="meta-danger__path">{a.folder_key}</p>{/if}
        <div class="meta-danger__actions">
          <Button variant="ghost" disabled={deleteBusy} onclick={() => (deleteAsk = false)}
            >{t("trackMeta.editCancel")}</Button
          >
          <Button tone="danger" disabled={deleteBusy} onclick={() => void deleteAlbumFromDisk()}
            >{deleteBusy ? t("trackMeta.deleteBusy") : t("albumMeta.deleteConfirm")}</Button
          >
        </div>
      </div>
    {/if}
    {#if editError}<p class="warnline" role="alert">{editError}</p>{/if}
  {/if}
  {#snippet footer()}
    {#if session.selectedAlbum && !session.selectedAlbum.loose && session.canManageMachine && !deleteAsk && !locked}
      <Button
        variant="ghost"
        tone="danger"
        disabled={busy || deleteBusy}
        onclick={() => (deleteAsk = true)}>{t("albumMeta.delete")}</Button
      >
    {/if}
    <span class="rk-modal-foot-spacer" aria-hidden="true"></span>
    <Button variant="ghost" onclick={() => session.closeEdit()}>{t("trackMeta.editCancel")}</Button>
    <Button disabled={locked || busy || deleteBusy} onclick={() => void saveAlbum()}
      >{busy ? t("trackMeta.editSaving") : t("trackMeta.editSave")}</Button
    >
  {/snippet}
</Modal>

<Modal
  open={session.editDialog === "cover"}
  eyebrow={t("editDialogs.coverEyebrow")}
  title={session.selectedAlbum?.name ?? t("editDialogs.coverFallbackTitle")}
  onclose={() => session.closeEdit()}
>
  {#if session.selectedAlbum}
    {@render listenOnly()}
    <div class="cover-preview">
      {#if session.selectedAlbum.has_cover}
        <img src={coverUrlFor(session.selectedAlbum) ?? ""} alt="" />
      {:else}
        <div class="ph">{t("editDialogs.coverNone")}</div>
      {/if}
    </div>
    <FileDrop
      accept="image/jpeg,image/png,image/webp,image/gif"
      label={t("ui.editDialogs.coverDrop")}
      hint={t("editDialogs.coverHint")}
      buttonLabel={t("ui.editDialogs.coverChoose")}
      fileName={coverFile?.name ?? ""}
      onfiles={(files) => (coverFile = files[0] ?? null)}
    />
    {#if editError}<p class="warnline" role="alert">{editError}</p>{/if}
  {/if}
  {#snippet footer()}
    <Button variant="ghost" onclick={() => session.closeEdit()}>{t("ui.close")}</Button>
    <Button disabled={locked || busy || !coverFile} onclick={() => void uploadCover()}>{t("editDialogs.coverUpload")}</Button>
  {/snippet}
</Modal>

<style>
  .meta-field {
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
    display: flex;
    flex-direction: column;
    gap: 0.28rem;
    font-size: var(--rk-fs-sm);
  }

  .meta-label {
    color: var(--rk-muted);
    font-weight: 600;
  }

  .meta-danger {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    padding: 0.7rem 0.8rem;
    border-radius: var(--rk-radius-sm);
    border: 1px solid color-mix(in srgb, var(--rk-danger) 55%, var(--rk-line) 45%);
    background: var(--rk-danger-soft);
  }

  .meta-danger__text {
    margin: 0;
    font-size: var(--rk-fs-sm);
    font-weight: 600;
    color: var(--rk-danger);
  }

  .meta-danger__path {
    margin: 0;
    font-size: var(--rk-fs-xs);
    color: var(--rk-muted);
    overflow-wrap: anywhere;
  }

  .meta-danger__actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.45rem;
    justify-content: flex-end;
  }

  .genre-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
    margin-bottom: 0.15rem;
    min-width: 0;
  }

  .genre-chip {
    display: inline-flex;
    align-items: center;
    gap: 0.2rem;
    max-width: 100%;
    padding: 0.2rem 0.2rem 0.2rem 0.5rem;
    border-radius: var(--rk-radius);
    border: 1px solid var(--rk-line);
    background: color-mix(in srgb, var(--rk-surface-3) 92%, var(--rk-line) 8%);
    font-size: var(--rk-fs-sm);
    color: var(--rk-ink);
  }

  .genre-chip__text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 14rem;
  }

  .genre-chip__x {
    flex-shrink: 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 1.5rem;
    min-height: 1.5rem;
    border: none;
    border-radius: var(--rk-radius-sm);
    background: transparent;
    color: var(--rk-muted);
    cursor: pointer;
    padding: 0;
  }

  .genre-chip__x:hover {
    color: var(--rk-ink);
    background: color-mix(in srgb, var(--rk-line) 35%, transparent);
  }

  :global(.genre-chip__x-ic) {
    width: 1rem;
    height: 1rem;
    display: block;
  }

  .genre-search {
    position: relative;
    min-width: 0;
  }

  .genre-search__row {
    display: flex;
    align-items: stretch;
    gap: 0.4rem;
  }

  .genre-search__row :global(.genre-search__input) {
    flex: 1 1 auto;
    min-width: 0;
  }

  .genre-search__add {
    flex: 0 0 auto;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--rk-control-h);
    min-height: var(--rk-control-h);
    padding: 0;
    border-radius: var(--rk-radius);
    border: 1px solid color-mix(in srgb, var(--rk-accent) 32%, var(--rk-line) 68%);
    background: color-mix(in srgb, var(--rk-accent) 10%, var(--rk-surface-3) 90%);
    color: var(--rk-accent);
    cursor: pointer;
  }

  .genre-search__add:hover:not(:disabled) {
    background: color-mix(in srgb, var(--rk-accent) 16%, var(--rk-surface-3) 84%);
    border-color: color-mix(in srgb, var(--rk-accent) 44%, var(--rk-line) 56%);
  }

  .genre-search__add:disabled {
    opacity: 0.42;
    cursor: not-allowed;
  }

  :global(.genre-search__add-ic) {
    width: 1.05rem;
    height: 1.05rem;
    display: block;
  }

  .genre-search__list {
    position: absolute;
    z-index: 4;
    left: 0;
    right: 0;
    top: calc(100% + 0.35rem);
      max-height: 10rem;
      overflow: auto;
      overscroll-behavior: contain;
      margin: 0;
    padding: 0.25rem 0;
    list-style: none;
    border-radius: var(--rk-radius);
    border: 1px solid var(--rk-line);
    background: var(--rk-surface-2);
    box-shadow: var(--rk-shadow-2);
  }

  .genre-search__option {
    display: block;
    width: 100%;
    text-align: left;
    padding: 0.45rem 0.65rem;
    border: none;
    background: transparent;
    color: var(--rk-ink);
    font: inherit;
    font-size: var(--rk-fs-sm);
    cursor: pointer;
  }

  .genre-search__option:hover {
    background: color-mix(in srgb, var(--rk-accent) 10%, var(--rk-surface-3) 90%);
  }

  .genre-search__empty {
    position: absolute;
    z-index: 4;
    left: 0;
    right: 0;
    top: calc(100% + 0.35rem);
    margin: 0;
    padding: 0.55rem 0.65rem;
    border-radius: var(--rk-radius);
    border: 1px solid var(--rk-line);
    background: var(--rk-surface-2);
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
  }

  .meta-label--row {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 0.5rem;
  }

  .meta-label__count {
    font-weight: 550;
    font-variant-numeric: tabular-nums;
    font-size: var(--rk-fs-1);
  }

  /* Mood picker (legacy): icon-only squares, the name in the tooltip. Off
     moods are ghosted in their own hue, on moods are filled. */
  .mood-grid {
    display: grid;
    grid-template-columns: repeat(7, minmax(0, 1fr));
    gap: 0.4rem;
    margin-top: 0.1rem;
    max-width: 100%;
  }

  .mood-btn {
    --mood-c: var(--rk-muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    min-width: 0;
    min-height: var(--rk-control-h);
    padding: 0.3rem;
    border-radius: var(--rk-radius-lg);
    border: 1px solid color-mix(in srgb, var(--rk-line) 82%, var(--mood-c) 18%);
    background: color-mix(in srgb, var(--rk-surface-2) 97%, var(--rk-muted) 3%);
    color: color-mix(in srgb, var(--rk-muted) 58%, var(--mood-c) 42%);
    font: inherit;
    line-height: 0;
    cursor: pointer;
    opacity: 0.45;
    transition:
      border-color 0.12s ease,
      background 0.12s ease,
      opacity 0.12s ease;
  }

  .mood-btn__glyph {
    display: inline-flex;
    flex-shrink: 0;
  }

  .mood-btn__glyph :global(svg) {
    width: 1.1rem;
    height: 1.1rem;
    display: block;
  }

  .mood-btn:hover:not(.on):not(:disabled) {
    opacity: 0.8;
    border-color: color-mix(in srgb, var(--rk-line) 58%, var(--mood-c) 42%);
    background: color-mix(in srgb, var(--mood-c) 9%, var(--rk-surface-2));
    color: color-mix(in srgb, var(--mood-c) 70%, var(--rk-ink));
  }

  .mood-btn.on {
    opacity: 1;
    border-color: color-mix(in srgb, var(--mood-c) 68%, var(--rk-line));
    background: color-mix(in srgb, var(--mood-c) 30%, var(--rk-surface-2));
    box-shadow: 0 0 0 1px color-mix(in srgb, var(--mood-c) 35%, transparent);
    color: color-mix(in srgb, var(--mood-c) 92%, var(--rk-ink));
  }

  .mood-btn:disabled {
    cursor: not-allowed;
    opacity: 0.22;
  }

  .mood-btn:focus-visible {
    opacity: 1;
  }

  .lyrics-row {
    margin-top: -0.05rem;
  }

  .lyrics-actions {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    width: 100%;
  }

  .lyrics-actions :global(.lyrics-btn) {
    flex: 1 1 0;
    width: 100%;
    min-width: 0;
  }

  .lyrics-dot {
    width: 0.72rem;
    height: 0.72rem;
    border-radius: var(--rk-radius-round);
    border: 1px solid transparent;
    display: inline-block;
    flex: 0 0 auto;
  }

  .lyrics-dot--idle {
    background: color-mix(in srgb, var(--rk-muted) 35%, transparent);
    border-color: color-mix(in srgb, var(--rk-muted) 45%, transparent);
  }

  .lyrics-dot--busy {
    background: color-mix(in srgb, var(--rk-accent) 55%, transparent);
    border-color: color-mix(in srgb, var(--rk-accent) 65%, transparent);
    animation: lyrics-dot-pulse 0.9s ease-in-out infinite;
  }

  .lyrics-dot--okLrc {
    background: color-mix(in srgb, var(--rk-success) 70%, transparent);
    border-color: color-mix(in srgb, var(--rk-success) 80%, transparent);
  }

  .lyrics-dot--okPlain {
    background: color-mix(in srgb, #3b82f6 70%, transparent);
    border-color: color-mix(in srgb, #3b82f6 80%, transparent);
  }

  .lyrics-dot--missing {
    background: color-mix(in srgb, var(--rk-warning) 70%, transparent);
    border-color: color-mix(in srgb, var(--rk-warning) 80%, transparent);
  }

  .lyrics-dot--error {
    background: color-mix(in srgb, var(--rk-danger) 70%, transparent);
    border-color: color-mix(in srgb, var(--rk-danger) 80%, transparent);
  }

  @keyframes lyrics-dot-pulse {
    50% {
      opacity: 0.45;
    }
  }

  .meta-edit-discogs {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    margin: 0.15rem 0 0.25rem;
    padding: 0.55rem 0.65rem;
    border-radius: var(--rk-radius);
    border: 1px solid var(--rk-line);
    background: color-mix(in srgb, var(--rk-surface-2) 88%, transparent);
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh-snug);
  }

  .meta-edit-discogs__eyebrow {
    margin: 0 0 0.1rem;
    font-size: var(--rk-fs-3xs);
    font-weight: 700;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--rk-muted);
  }

  .meta-edit-discogs p {
    margin: 0;
  }

  .meta-edit-discogs a {
    color: var(--rk-accent);
    text-decoration: underline;
    text-underline-offset: 0.12em;
  }

  .cover-preview {
    width: 180px;
    height: 180px;
    margin-inline: auto;
    border-radius: var(--rk-radius-lg);
    overflow: hidden;
    border: 1px solid var(--rk-line);
  }

  .cover-preview img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }

  .ph {
    width: 100%;
    height: 100%;
    display: grid;
    place-items: center;
    background: var(--rk-surface-3);
    color: var(--rk-muted);
    font-size: var(--rk-fs-sm);
    text-align: center;
    padding: 0.5rem;
  }

  .drop {
    border: 1px dashed var(--rk-line-strong);
    border-radius: var(--rk-radius);
    padding: 1.25rem;
    text-align: center;
    color: var(--rk-muted);
    opacity: 0.65;
  }

  .lyrics-editor {
    width: 100%;
    min-height: 7rem;
    border: 1px solid var(--rk-line);
    border-radius: var(--rk-radius);
    background: var(--rk-surface-3);
    color: var(--rk-ink);
    font: inherit;
    padding: 0.5rem 0.65rem;
    resize: vertical;
  }

  .lyrics-editor--dialog {
    min-height: 16rem;
    font-family: var(--rk-mono, ui-monospace, monospace);
    font-size: var(--rk-fs-sm);
    line-height: var(--rk-lh);
  }

  /* Song lyrics read better wide — but only where the dialog is a
     panel: on the phone it is a full-width sheet and must not be narrowed. */
  @media (min-width: 1000px) {
    :global(.meta-edit-lyrics-dialog) {
      max-width: min(42rem, 96vw);
    }
  }

  .warnline {
    color: var(--rk-warning);
    font-size: var(--rk-fs-sm);
  }

  @media (max-width: 379.98px) {
    .mood-grid {
      grid-template-columns: repeat(5, minmax(0, 1fr));
    }
  }
</style>
