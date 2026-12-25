import type { LyricsKind } from "./api";
import { lyricsKind } from "./trackMoods";

export type TrackLyricsDotStatus =
  | "busy"
  | "idle"
  | "okLrc"
  | "okPlain"
  | "missing"
  | "error";

export type TrackLyricsEphemeralAutoStatus =
  | "idle"
  | "okLrc"
  | "okPlain"
  | "missing"
  | "error";

/** Auto LRC status dot — legacy parity `resolveTrackLyricsDotStatus`. */
export function resolveTrackLyricsDotStatus(opts: {
  lyricsText?: string | null;
  /** What the track has, while its words are not here. */
  kind?: LyricsKind;
  fetchBusy?: boolean;
  ephemeralAutoStatus?: TrackLyricsEphemeralAutoStatus;
}): TrackLyricsDotStatus {
  if (opts.fetchBusy) return "busy";

  const lyrics = String(opts.lyricsText ?? "").trim();
  const ephemeral = opts.ephemeralAutoStatus ?? "idle";

  const kind = lyrics ? lyricsKind(lyrics) : (opts.kind ?? "off");
  if (kind !== "off") return kind === "lrc" ? "okLrc" : "okPlain";
  if (ephemeral === "error") return "error";
  if (ephemeral === "missing") return "missing";
  return "idle";
}
