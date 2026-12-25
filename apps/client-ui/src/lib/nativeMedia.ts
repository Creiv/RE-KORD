/**
 * Bridge to the Android shell's media notification.
 *
 * Android's WebView has no Media Session API: `navigator.mediaSession`
 * does not exist, so nothing that `mediaSession.ts` writes reaches the
 * system. The shell therefore exposes `window.RekordMediaNative`, and from here we
 * tell it the same state the other clients send to the operating system.
 * The audio stays in the page: over there only the notification is drawn, which sends the
 * commands back with the `rekord:media-action` event.
 *
 * Outside Android the bridge is absent and every function here does nothing.
 */

/** State the Kotlin side can read (`NowPlaying.fromJson`). */
type NativeSnapshot = {
  title: string;
  artist: string;
  album: string;
  artworkUrl: string;
  /** The same picture as a file on this device (RE-KORD LITE): used instead. */
  artworkFile?: string;
  playing: boolean;
  durationMs: number;
  positionMs: number;
  /**
   * The player means to play even while nothing sounds yet (loading, retrying,
   * reconnecting): the shell keeps its foreground service, CPU and Wi-Fi awake.
   */
  wantsPlay: boolean;
  /** Why it is paused: `external` (another app took the audio), `user`, `""`. */
  pauseReason: string;
};

type NativeMediaBridge = {
  update: (json: string) => void;
  stop: () => void;
  /** Diagnostics into the shell's logcat (`RekordMedia` tag). Older shells lack it. */
  log?: (message: string) => void;
  /** The queue, for the shell to play by itself when this page is gone (5.5+). */
  queue?: (json: string) => void;
  /** The shell's kept log (5.5+): the last few hundred lines, oldest first. */
  recentLog?: () => string;
  /** Is the app on the screen (5.5+)? See `pageInBackground`. */
  inFront?: () => boolean;
};

/**
 * Metadata, state and position arrive from three separate calls on every
 * track change: wait a moment and cross the bridge only once.
 */
const PUSH_DELAY_MS = 80;

function bridge(): NativeMediaBridge | null {
  if (typeof window === "undefined") return null;
  const raw = (window as unknown as { RekordMediaNative?: NativeMediaBridge })
    .RekordMediaNative;
  if (!raw || typeof raw.update !== "function") return null;
  return raw;
}

let snapshot: NativeSnapshot | null = null;
/** Last intent, kept for the snapshot that the next track's metadata starts. */
const intent = { wantsPlay: false, pauseReason: "" };
let pending: ReturnType<typeof setTimeout> | null = null;
let lastSent = "";
/** Last queue left with the shell (see `pushNativeQueue`). */
let lastQueue = "";

function flush(): void {
  pending = null;
  const target = bridge();
  if (!target) return;
  if (!snapshot) {
    if (lastSent === "") return;
    lastSent = "";
    // `stop` drops the shell's copy of the queue too: the same one must go again.
    lastQueue = "";
    try {
      target.stop();
    } catch {
      /* The shell has gone away: there is nothing to recover. */
    }
    return;
  }
  const json = JSON.stringify(snapshot);
  if (json === lastSent) return;
  lastSent = json;
  try {
    target.update(json);
    // The shell delivers the notification's commands only when this flag is present:
    // it means the player is mounted and listening for `rekord:media-action`
    // (see RekordMediaBridge in MainActivity/RekordMedia.kt).
    (window as unknown as { __rekordNativeMediaReady?: boolean }).__rekordNativeMediaReady = true;
  } catch {
    /* */
  }
}

function schedule(): void {
  if (!bridge()) return;
  if (pending != null) return;
  pending = setTimeout(flush, PUSH_DELAY_MS);
}

export function pushNativeMetadata(
  track: { title: string; artist: string; album: string; coverFile?: string | null } | null,
  artworkUrl: string,
): void {
  if (!bridge()) return;
  if (!track) {
    snapshot = null;
    schedule();
    return;
  }
  snapshot = {
    title: track.title,
    artist: track.artist,
    album: track.album,
    // One of the two: the address carries the access key, the file needs none.
    artworkUrl: track.coverFile ? "" : artworkUrl,
    ...(track.coverFile ? { artworkFile: track.coverFile } : {}),
    // New metadata without a known state yet: keep the previous one,
    // otherwise the track change would make the notification flash to "paused".
    playing: snapshot?.playing ?? false,
    durationMs: 0,
    positionMs: 0,
    wantsPlay: intent.wantsPlay,
    pauseReason: intent.pauseReason,
  };
  schedule();
}

export function pushNativePlaybackState(
  state: "none" | "paused" | "playing",
): void {
  if (!bridge()) return;
  if (state === "none") {
    snapshot = null;
    schedule();
    return;
  }
  if (!snapshot) return;
  snapshot = { ...snapshot, playing: state === "playing" };
  schedule();
}

/**
 * What the player means to do, beyond what it does: see `wantsPlay` and
 * `pauseReason` in NativeSnapshot. Crosses the bridge only when it changes.
 */
export function pushNativeIntent(wantsPlay: boolean, pauseReason: string): void {
  if (!bridge()) return;
  intent.wantsPlay = wantsPlay;
  intent.pauseReason = pauseReason;
  if (!snapshot) return;
  if (snapshot.wantsPlay === wantsPlay && snapshot.pauseReason === pauseReason) return;
  snapshot = { ...snapshot, wantsPlay, pauseReason };
  schedule();
}

/**
 * A play from outside was taken: say how things stand even if nothing changed (already
 * waiting for the hub, a track already loading). To the shell silence means a frozen
 * page, and after a few seconds it plays by itself; a frozen page never gets to run this.
 */
export function answerNativePlay(): void {
  lastSent = "";
  schedule();
}

/**
 * Playback diagnostics (stalls, retries, reconnects) into the Android logcat,
 * next to the shell's own lines: `adb logcat -s RekordMedia`. Elsewhere a no-op,
 * so callers need not check the platform; keep it to transitions, never per frame.
 */
export function nativeLog(message: string): void {
  const target = bridge();
  if (!target || typeof target.log !== "function") return;
  try {
    target.log(message);
  } catch {
    /* */
  }
}

/**
 * Nobody is looking at the page. `visibilityState` alone is not enough on Android: the
 * shell tells a frozen page that it is visible, phone in the pocket, so that it can
 * run a play from the car (RekordMediaBridge.wake).
 */
export function pageInBackground(): boolean {
  if (typeof document === "undefined") return false;
  if (document.visibilityState === "hidden") return true;
  const target = bridge();
  if (typeof target?.inFront !== "function") return false;
  try {
    return !target.inFront();
  } catch {
    return false;
  }
}

/**
 * Tells when the page comes into view or leaves it. The shell says so too: a page it was
 * keeping awake believes it is visible already, and gets no `visibilitychange`.
 */
export function onPageInView(fn: (inView: boolean) => void): () => void {
  if (typeof document === "undefined") return () => {};
  const tell = () => fn(!pageInBackground());
  document.addEventListener("visibilitychange", tell);
  window.addEventListener("rekord:in-front", tell);
  return () => {
    document.removeEventListener("visibilitychange", tell);
    window.removeEventListener("rekord:in-front", tell);
  };
}

/**
 * One queued track as the shell needs it to play without the page: with its
 * address on the hub or, in RE-KORD LITE, with its file on this device.
 */
export type NativeQueueTrack = {
  path: string;
  title: string;
  artist: string;
  album: string;
  durationMs: number;
} & ({ url: string; artwork: string } | { file: string; cover: string });

/** Whether the shell can play by itself: no need to build the list otherwise. */
export function nativeQueueWanted(): boolean {
  return typeof bridge()?.queue === "function";
}

/**
 * Leaves the queue with the Android shell. Android closes apps in the background,
 * page included; a play from the car then finds only the media service, which
 * goes on from this list (RekordStandby.kt) until the app is opened again.
 */
export function pushNativeQueue(tracks: NativeQueueTrack[], index: number, repeat: string): void {
  const target = bridge();
  if (typeof target?.queue !== "function" || !tracks.length) return;
  const json = JSON.stringify({ tracks, index, repeat });
  if (json === lastQueue) return;
  lastQueue = json;
  try {
    target.queue(json);
  } catch {
    /* */
  }
}

/** The shell may have refused the last list (it had news of its own): send it again. */
export function forgetNativeQueue(): void {
  lastQueue = "";
}

/**
 * The Android shell's kept media log (survives the process), for the diagnostics
 * report: the story of a play from the car without a cable. Null elsewhere.
 */
export function nativeRecentLog(): string | null {
  const target = bridge();
  if (!target || typeof target.recentLog !== "function") return null;
  try {
    const text = target.recentLog();
    return text ? text : null;
  } catch {
    return null;
  }
}

export function pushNativePosition(duration: number, position: number): void {
  if (!bridge()) return;
  if (!snapshot) return;
  const durationMs = Number.isFinite(duration) && duration > 0
    ? Math.round(duration * 1000)
    : 0;
  const positionMs = Number.isFinite(position) && position > 0
    ? Math.round(position * 1000)
    : 0;
  snapshot = {
    ...snapshot,
    durationMs,
    positionMs: durationMs > 0 ? Math.min(positionMs, durationMs) : positionMs,
  };
  schedule();
}
