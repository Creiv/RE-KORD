/**
 * Lyrics of a track. Lists come without the words (they would be most of the
 * library's weight on a phone), only with their kind: what shows or edits the
 * words asks the hub for them.
 */
import type { LyricsKind, Track } from "./api";
import { isExternalTrack } from "./externalItems";
import { lyricsKind } from "./trackMoods";

/** For the icon in the lists and the choices that do not need the words. */
export function trackLyricsKind(track: Track | null | undefined): LyricsKind {
  if (track?.lyrics?.trim()) return lyricsKind(track.lyrics);
  return track?.lyrics_kind ?? "off";
}

/**
 * The hub may have words that `track` does not carry. A track with neither
 * words nor kind (queue saved by an older version, hub before 6.0) may too.
 */
export function wordsMissing(track: Track): boolean {
  if (track.lyrics?.trim() || isExternalTrack(track)) return false;
  return track.lyrics_kind ? track.lyrics_kind !== "off" : track.lyrics === undefined;
}

const RETRY_MS = 4_000;
const MAX_TRIES = 3;

/** Last words read, so that coming back to the view shows them at once. */
let last: { version: string; words: string } | null = null;

/** Keeps the words of one track, the playing one, for the view that shows them. */
export class LyricsFollower {
  private path = "";
  private version = "";
  private timer: ReturnType<typeof setTimeout> | undefined;
  private readonly load: (id: number) => Promise<Track>;
  private readonly show: (words: string) => void;

  constructor(load: (id: number) => Promise<Track>, show: (words: string) => void) {
    this.load = load;
    this.show = show;
  }

  /** Call again whenever the track changes, or the hub is back; `null` stops. */
  follow(track: Track | null | undefined) {
    // Edited, here or elsewhere: read again, with the old words on screen meanwhile.
    const version = track
      ? `${track.rel_path}\n${track.updated_at ?? ""}\n${trackLyricsKind(track)}`
      : "";
    const known = track && wordsMissing(track) ? null : (track?.lyrics ?? "");
    if (known === null && version === this.version) return;
    clearTimeout(this.timer);
    if ((track?.rel_path ?? "") !== this.path) this.show("");
    this.path = track?.rel_path ?? "";
    this.version = version;
    if (known !== null) this.show(known);
    else if (last?.version === version) this.show(last.words);
    else void this.read(track!, version, 1);
  }

  private async read(track: Track, version: string, tries: number) {
    let words: string | null = null;
    try {
      const full = await this.load(track.id);
      // The id of a queue saved before a new catalog may be another song's.
      if (full.rel_path === track.rel_path) words = full.lyrics ?? "";
    } catch {
      if (this.version !== version) return;
      // Asked again now and then, or at the next `follow`.
      this.version = "";
      if (tries < MAX_TRIES) {
        this.timer = setTimeout(() => {
          this.version = version;
          void this.read(track, version, tries + 1);
        }, RETRY_MS);
      }
      return;
    }
    if (this.version !== version) return;
    if (words !== null) last = { version, words };
    this.show(words ?? "");
  }
}
