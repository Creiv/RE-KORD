import type { Album, Track } from "./api";
import { trackGenres } from "./genres";

/** Fields of the track editor, as `track-info/save` names them. */
export type TrackEdit = { title?: string; genre?: string; releaseDate?: string; lyrics?: string };

/** Fields of the album editor, as `album-info/save` names them. */
export type AlbumEdit = { title?: string; releaseDate?: string; label?: string; country?: string };

/**
 * What an editor sends: only the boxes that no longer say what they said at
 * first, `""` for one the person emptied (the hub removes the value for good).
 * Sent back unchanged, a value would count as typed by a person.
 */
export function changedBoxes<K extends string>(
  first: Record<K, string>,
  now: Record<K, string>,
): Partial<Record<K, string>> {
  const out: Partial<Record<K, string>> = {};
  for (const key of Object.keys(now) as K[]) {
    const value = now[key].trim();
    if (value !== first[key].trim()) out[key] = value;
  }
  return out;
}

/**
 * What a save changes in the lists. `saved` is the track as the hub has it now
 * (hub ≥ 6.0), where a field left out is empty. An older hub does not answer
 * with it, and keeps the values that were emptied.
 */
export function savedTrackPatch(sent: TrackEdit, saved: Track | null | undefined): Partial<Track> {
  if (!saved) {
    return {
      ...(sent.title ? { title: sent.title } : {}),
      // Views read the hub's `genres` list first: keep it in step.
      ...(sent.genre ? { genre: sent.genre, genres: trackGenres({ genre: sent.genre }) } : {}),
      ...(sent.releaseDate ? { release_date: sent.releaseDate } : {}),
      ...(sent.lyrics ? { lyrics: sent.lyrics } : {}),
    };
  }
  // Lists do without the words, unless they are what was saved.
  const { lyrics, ...row } = saved;
  return {
    genre: null,
    release_date: null,
    ...row,
    ...(sent.lyrics === undefined ? {} : { lyrics: lyrics ?? null }),
  };
}

/** The same for an album. */
export function savedAlbumPatch(sent: AlbumEdit, saved: Album | null | undefined): Partial<Album> {
  if (!saved) {
    return {
      ...(sent.title ? { name: sent.title } : {}),
      ...(sent.releaseDate ? { release_date: sent.releaseDate } : {}),
      ...(sent.label ? { label: sent.label } : {}),
      ...(sent.country ? { country: sent.country } : {}),
      has_album_meta: true,
    };
  }
  return { release_date: null, genre: null, label: null, country: null, ...saved };
}
