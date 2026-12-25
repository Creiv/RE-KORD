import { getServerBaseUrl } from "../config";

/** Same rel_path on two hubs is not the same file: chart cache keys carry the hub. */
export function chartCacheScopePrefix(): string {
  return `${getServerBaseUrl() || "local"}|`;
}

export type ChartTrack = { rel_path: string; duration_ms?: number };

/**
 * On one hub too a path can be another file's by now: two names swapped, an album
 * renumbered. The length tells them apart.
 */
export function chartTrackKey(track: ChartTrack): string {
  return `${track.rel_path}|${track.duration_ms ?? 0}`;
}

export function chartCacheKey(track: ChartTrack): string {
  return chartCacheScopePrefix() + chartTrackKey(track);
}
