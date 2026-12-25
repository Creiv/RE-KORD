/**
 * Where the queued tracks and their covers are on this phone. The Android shell
 * plays from the files when a car asks for music and the app is closed: there is
 * no hub to ask then, and its address changes at every start. RE-KORD LITE only.
 */
import { api, type Track } from "../api";

export type TrackFiles = { file: string; cover: string | null };

/** Enough for any queue; past it everything is asked again. */
const MAX_KNOWN = 4000;

/** By track and cover version; null: the hub has no such track. */
const known = new Map<string, TrackFiles | null>();
const asked = new Set<string>();

type Named = Pick<Track, "rel_path" | "has_cover" | "cover_version">;

/** A cover saved since has another version, and maybe another file. */
function keyOf(track: Named): string {
  return [track.rel_path, track.has_cover === false ? "0" : "1", track.cover_version ?? ""].join("\n");
}

/** What is known of this track without asking. */
export function knownFiles(track: Named): TrackFiles | null {
  return known.get(keyOf(track)) ?? null;
}

/**
 * The files of these tracks, in the same order (null: not in the library), or
 * null while some are still to be asked for: `then` runs once they are known.
 */
export function filesOf(tracks: readonly Named[], then: () => void): (TrackFiles | null)[] | null {
  const missing = new Map<string, string>();
  for (const track of tracks) {
    const key = keyOf(track);
    if (!known.has(key)) missing.set(key, track.rel_path);
  }
  if (!missing.size) return tracks.map(knownFiles);
  for (const key of asked) missing.delete(key);
  if (missing.size) void ask(missing, then);
  return null;
}

/** The music is in another folder now. */
export function forgetTrackFiles(): void {
  known.clear();
}

async function ask(missing: Map<string, string>, then: () => void) {
  for (const key of missing.keys()) asked.add(key);
  try {
    const { files } = await api.trackFiles([...new Set(missing.values())]);
    const byPath = new Map(files.map((f) => [f.relPath, f]));
    if (known.size > MAX_KNOWN) known.clear();
    for (const [key, relPath] of missing) {
      const found = byPath.get(relPath);
      known.set(key, found ? { file: found.file, cover: found.cover ?? null } : null);
    }
  } catch {
    // Asked again with the next change of the queue.
    return;
  } finally {
    for (const key of missing.keys()) asked.delete(key);
  }
  then();
}
