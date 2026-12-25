/** The podcast sources, chosen in the app itself: in LITE there is no panel for it. */
import { request } from "../api/http";

export type PodcastSource = {
  id: number;
  name: string;
  /** `ytdlp`: from the backup of a computer, which hears it in a way a phone cannot. */
  kind?: string;
  live?: boolean;
  error?: string | null;
};
export type PodcastSetup = { enabled: boolean; sources: PodcastSource[] };

const BASE = "/api/v1/podcasts/admin";
/** A feed is read before it is added, and its site may be slow. */
const FEED_TIMEOUT_MS = 60_000;

export const podcastSetup = {
  get: () => request<PodcastSetup>(BASE),
  setEnabled: (enabled: boolean) =>
    request<PodcastSetup>(`${BASE}/settings`, { method: "PUT", body: JSON.stringify({ enabled }) }),
  add: (url: string) =>
    request<PodcastSource>(`${BASE}/sources`, {
      method: "POST",
      body: JSON.stringify({ url }),
      timeoutMs: FEED_TIMEOUT_MS,
    }),
  remove: (id: number) => request<unknown>(`${BASE}/sources/${id}`, { method: "DELETE" }),
};

/** What was typed, as an address; `youtube` needs yt-dlp, which a phone does not have. */
export function feedAddress(typed: string): { url: string } | { problem: "empty" | "youtube" } {
  const text = typed.trim();
  if (!text) return { problem: "empty" };
  const url = /^[a-z][a-z0-9+.-]*:\/\//i.test(text) ? text : `https://${text.replace(/^\/+/, "")}`;
  let host = "";
  try {
    host = new URL(url).hostname.toLowerCase();
  } catch {
    /* the hub says what is wrong with it */
  }
  if (/(^|\.)(youtube\.com|youtu\.be|youtube-nocookie\.com)$/.test(host)) return { problem: "youtube" };
  return { url };
}
