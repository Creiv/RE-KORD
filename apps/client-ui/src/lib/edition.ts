/**
 * What this edition of the app offers. RE-KORD LITE (Android) is the player for
 * the music on the phone: its hub is inside the app and serves nobody else, so
 * whatever is about reaching a hub, sharing it or feeding it from a computer has
 * no place there. The one spot that knows: everything else asks `edition` for the
 * thing it is about to show, and in every other client the answer is yes.
 *
 * No Svelte and no other module here: `config.ts` and `accessKey.ts` need it first.
 */

/** The Kotlin bridge that only LITE has (`RekordLite.kt`), there before the page runs. */
export const LITE_BRIDGE = "RekordLiteNative";

export type Edition = {
  /** RE-KORD LITE. Ask for one of the things below instead, where one fits. */
  lite: boolean;
  /**
   * The hub is somewhere else: an address and an access key to type and to
   * remember, a panel of its own, versions that may not match, people it serves.
   */
  remoteHub: boolean;
  /** Several people, each with their own favorites, and what the others listen to. */
  accounts: boolean;
  /** yt-dlp on the hub: Studio › Library and Download, YouTube cookies, podcasts from YouTube. */
  downloads: boolean;
  /** ffmpeg on the hub: a format this device cannot play arrives converted. */
  transcode: boolean;
  /** Chromecast and Google Home. */
  cast: boolean;
  /** The old RE-KORD's `.kord` folder, picked on this device. */
  legacyImport: boolean;
  /** The music folder is on this device and is chosen in this app. */
  musicFolder: boolean;
  /** Podcasts are switched on and chosen here, not in the hub's panel. */
  podcastSetup: boolean;
};

export function editionOf(lite: boolean): Edition {
  return {
    lite,
    remoteHub: !lite,
    accounts: !lite,
    downloads: !lite,
    transcode: !lite,
    cast: !lite,
    legacyImport: !lite,
    musicFolder: lite,
    podcastSetup: lite,
  };
}

export const edition: Readonly<Edition> = editionOf(
  typeof window !== "undefined" && LITE_BRIDGE in window,
);
