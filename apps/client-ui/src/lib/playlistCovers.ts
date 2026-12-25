/**
 * Thumbnails of the playlists list: the cover of each playlist's first track.
 *
 * Hubs ≥ 6.0 send it with the list (`Playlist.cover`). Older ones do not, and
 * only answer whole playlists: for those the first track is read once per
 * playlist, for the rows on screen only, and kept here, keyed by the track count
 * (a count change means the first track may have changed too). Shared across
 * mounts of the page.
 */
import { api, coverUrlFor, isOfflineError, type CoverSize, type Playlist, type Track } from "./api";

const MAX_REQUESTS = 2;

const firstTracks = new Map<string, { count: number; track: Track | null }>();

/** `Playlist.cover` for a playlist that starts with `first`. */
export function playlistCoverOf(first: Track | null | undefined): NonNullable<Playlist["cover"]> | null {
  if (first?.album_id == null || first.has_cover === false) return null;
  return { album_id: first.album_id, cover_version: first.cover_version ?? null };
}

function cachedFirst(pl: Playlist): Track | null | undefined {
  const hit = firstTracks.get(pl.id);
  return hit && hit.count === pl.track_count ? hit.track : undefined;
}

export function noteFirstTrack(pl: Playlist, first: Track | null | undefined) {
  firstTracks.set(pl.id, { count: pl.track_count, track: first ?? null });
}

export function playlistCoverUrl(pl: Playlist, size: CoverSize): string | null {
  if (pl.cover === undefined) {
    const first = cachedFirst(pl);
    return first ? coverUrlFor(first, size) : null;
  }
  if (!pl.cover) return null;
  const { album_id: id, cover_version } = pl.cover;
  return coverUrlFor({ id, folder_key: "", has_cover: true, cover_version }, size);
}

/**
 * Older hubs: the playlists whose first track is wanted (their row is on
 * screen), read two at a time. A failure is not remembered: the row asks again
 * when it comes back on screen or the list is refreshed.
 */
export class FirstTrackLookUp {
  private waiting = new Map<string, Playlist>();
  private asking = new Set<string>();
  private onfound: () => void;

  constructor(onfound: () => void) {
    this.onfound = onfound;
  }

  want(pl: Playlist) {
    if (pl.cover !== undefined || !pl.track_count || cachedFirst(pl) !== undefined) return;
    if (this.asking.has(pl.id)) return;
    this.waiting.set(pl.id, pl);
    this.next();
  }

  /** Scrolled away before its turn. */
  drop(id: string) {
    this.waiting.delete(id);
  }

  private next() {
    for (const [id, pl] of this.waiting) {
      if (this.asking.size >= MAX_REQUESTS) return;
      this.waiting.delete(id);
      this.asking.add(id);
      void this.ask(pl);
    }
  }

  private async ask(pl: Playlist) {
    try {
      const data = await api.playlistTracks(pl.id);
      noteFirstTrack(pl, data.tracks[0]);
      this.onfound();
    } catch (e) {
      // Not worth asking about the others while the hub does not answer.
      if (isOfflineError(e)) this.waiting.clear();
    }
    this.asking.delete(pl.id);
    this.next();
  }
}
