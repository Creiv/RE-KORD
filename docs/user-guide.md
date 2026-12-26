# RE-KORD user guide

Everything you can do in RE-KORD 6, view by view. Labels are quoted as they appear in the
English interface.

- [Concepts](#concepts)
- [Connecting a device](#connecting-a-device)
- [Getting around](#getting-around)
- [Home](#home)
- [Library](#library)
- [Search](#search)
- [Playing music](#playing-music)
- [Queue, playlists, favorites and recent](#queue-playlists-favorites-and-recent)
- [Studio › Listen: lyrics, visualizers and the sleep timer](#studio--listen-lyrics-visualizers-and-the-sleep-timer)
- [Cast](#cast)
- [Studio](#studio)
- [Plectr](#plectr)
- [Statistics](#statistics)
- [Achievements](#achievements)
- [Podcasts & news](#podcasts--news)
- [Settings](#settings)
- [Accounts and profiles](#accounts-and-profiles)
- [Remote access](#remote-access)
- [Backup and restore](#backup-and-restore)
- [RE-KORD LITE](#re-kord-lite)
- [The admin panel](#the-admin-panel)
- [Troubleshooting](#troubleshooting)

## Concepts

- **The hub** runs on the computer that holds your music. It indexes the music folder,
  stores accounts and personal data, and streams audio to every device. It is either the
  **RE-KORD Server** desktop app or the headless `rekord-server` (see
  [install.md](install.md)).
- **Clients** are the RE-KORD desktop app, the Android app and any web browser. They all
  show the same interface and talk to the hub over your network.
- **RE-KORD LITE** is an Android app that needs no hub: it plays the music stored on the
  phone, for one person. See [RE-KORD LITE](#re-kord-lite).
- **Accounts** (profiles) live on the hub. Each one has its own favorites, playlists,
  moods, statistics, theme and Plectr records. The music folder is shared.
- **The admin panel** at `http://<hub>:7420/admin` manages the hub itself: music folder,
  scans, backups, credentials and network access.

## Connecting a device

### In a browser

Open `http://<hub-ip>:7420/`. The hub serves the client, so there is nothing to set up.
The admin panel shows the hub's address under **Network › Local network access**.

### In the desktop app

On the computer running RE-KORD Server, the window connects to its own hub by itself. The
RE-KORD Client app first tries a hub on the same computer; if nothing answers, it shows the
connect screen.

### In the Android app, or when nothing answers

The connect screen has two steps.

1. **"Connect to the hub"**. Choose the **"Connection type"**:
   - **"Local network"**: enter the hub's **"IP or hostname"** (for example
     `192.168.1.20`) and **"Port"** (`7420`).
   - **"Public URL"**: the tunnel address, such as `https://name.trycloudflare.com`.

   Then choose **"Connect"**. On Android, **"Scan the QR"** opens the camera: scan the QR
   code shown in the admin panel (**Network › Local network access › QR**) or in the
   client's *Settings › Network › Remote access*. The address is filled in for you.
2. **"Choose an account"**: tap your profile. A hub with a single account skips this step.

The language switcher at the top of the screen changes the interface language right away.
To connect to a different hub later, use *Settings › Network › "Change hub"*. Queue,
recent tracks, records and unsent plays of each hub stay apart on this device and are
there again when you come back to it; the same hub reached another way (home network,
tunnel) goes on with the same ones, without stopping the music.

![RE-KORD on a phone](images/screenshots/mobile-dashboard.png)

## Getting around

### Navigation

On a wide window (1000 px or more), the **icon rail** on the left has two groups:

- "Home", "Studio", "Library", "Plectr"
- "Queue", "Playlists", "Favorites", "Recent", "Statistics", "Achievements", "Settings"

At the bottom of the rail, a ring shows your level; click it to open Achievements. The
Studio icon animates while music plays.

On a phone, the **bottom bar** has "Home", "Studio", "Library" and "More". "More" opens a
sheet with the other sections. The Android Back button closes open dialogs first, then
walks back through the sections you visited.

### Top bar

- The page title and the hub status: "Online", "Indexing…", "Connecting…" or "Hub
  offline". When offline, click the status to retry, or use "Change hub".
- **"Sync"** rescans the music folder and refreshes the library.
- **"Search (Ctrl+K)"** opens [Search](#search).

If the hub goes away, playback stops with "Hub unreachable…" and resumes where it stopped
when the hub is back ("Hub reachable again…"). A panel in the middle of the screen says
since when, with *Retry now* and *Change hub*; it closes by itself when the hub answers.
Closed by hand, *Hub offline* in the top bar brings it back.

### Update notices

The desktop and Android apps carry their own copy of the interface, so they can fall out of
step with the hub. A banner tells you what to do:

| Banner | Meaning |
|---|---|
| "Update available" | The hub is newer than this app. Everything works; download the new app when convenient. |
| "Update this app" | The hub needs a newer app; some features may not work until you update. |
| "Update your hub" | The hub is older than this app. Update the hub to get every feature. |
| "New version" | (Browser) the hub was updated: "Reload" to use the new interface. |

### Keyboard shortcuts

The same list is in *Settings › Interface*, on devices that have a mouse or a keyboard.

| Key | Action |
|---|---|
| `/` or `Ctrl+K` | Focus library search |
| `Space` | Play / pause |
| `←` / `→` | Back / forward 15 seconds |
| `I` | Go to Studio › Listen |
| `S` | Toggle shuffle |
| `P` | Open Plectr |

Shortcuts are off while you type, while a dialog is open and during a Plectr run. The list
is also in *Settings › Interface › "Shortcuts"*.

## Home

![Home](images/screenshots/desktop-dashboard.png)

Home is the starting point.

- **Hero card**: **"Listen"** (or **"Resume listening"**) picks up where you left off, or
  starts a library shuffle when nothing is loaded, and opens Studio › Listen. The shuffle
  icon, **"Shuffle everything"**, starts a fresh shuffle.
- **Tiles**: "Artists", "Albums", "Tracks" and "To fix". Click "To fix" to open the list of
  what is missing (below).
- **Smart Radio, "Quick listen"**: large cover tiles picked from your recent tracks, your
  favorites and the rest of the catalog (one per album). Tap a tile to start a radio from
  that track: the seed, then the library ordered by similarity (shared moods and genres,
  with a small bonus for the same artist). Recently played tracks go last and the same
  artist is spread out. The last tile, **"Random"**, shuffles the whole library. Click
  "Home" again for new picks.
- **"Instant playlist", "Genres and moods"**: pick genres and/or moods, then **"Start
  playlist"**, or **"Add to queue"**. Multi-genre tracks count for each of their genres.
- **"Nebula", "The universe of your music"**: a live preview of
  [Sonic Nebula](#nebula). Click it to open the Nebula full screen.
- **"Updated albums"**: the 12 most recently changed albums. Badges flag missing metadata,
  favorites and shuffle blocks.
- **"Favorites", "Quick picks"**: your most played favorites.
- **"Library quality", "To fix"**: albums without cover art or metadata,
  tracks without metadata, and folders with loose tracks. **"Go to Studio"** opens Studio ›
  Metadata to fix them.

The counts cover only your account's library (the artists and albums you selected). A track
"without metadata" has neither a genre nor a release date (placeholders such as "Unknown" or
"Music" are not a genre); an album "without metadata" has no album details from Studio and
no release date, label or country.

**"To fix"**: click the "To fix" tile or a row of "Library quality" to see the items
behind each count, one tab per issue, 60 at a time (**"Show 60 more"** for the rest). Each item
has its fix:

- albums without cover art: **"Cover"** opens Studio › Covers with the album already picked;
- albums without metadata: **"Metadata"** opens Studio › Metadata with the album picked;
- tracks without metadata: **"Edit"** opens the track editor on top of the list;
- every album: **"Open album"** goes to its page.

The counts and the lists update as soon as something is fixed. An empty tab says "All good".

If the library is empty, the dashboard tells you why: either the hub has no music folder yet
(set it in the admin panel), or your account has not selected any artists yet. New accounts
start empty: add artists and albums in Studio › Discover › Local.

## Library

![An album page](images/screenshots/desktop-album.png)

The Library has four tabs: **"Artists"**, **"Genres"**, **"Moods"** and **"Nebula"**.
**"Play everything"** in the toolbar plays the whole library.

### Artists

A grid of artists, sortable by **"Name"** or **"Plays"** (remembered per account).

An **artist page** lists the albums, sortable by **"Date"**, **"Added"**, **"Name"** or
**"Plays"**, with **"Play artist"** and **"Trivia"**.

### Albums

An **album page** shows the cover, the track count and duration, and:

- **"Play album"** and **"Shuffle album"**;
- **"Edit album"**: "Album name", "Release date", "Label", "Country", and a "Discogs"
  section (format, catalog number, release link) when the album was matched on Discogs;
- **"Edit cover"**: drop an image or choose a file (JPEG, PNG or WebP); it is saved as
  `cover.jpg` in the album folder;
- **"Exclude album from shuffle"**: keeps the whole album out of shuffles and radios;
- **"Trivia"**: notes about the album, if any were saved in Studio;
- **genre chips**: a genre present on only some tracks shows how many; click it to add it to
  the rest. Remove a genre with **×**, or add one with **"Add genre"**.

When the hub knows how many tracks an album should have, a hint shows how many are missing.
Albums made of loose files are labelled **"Loose tracks"**.

### Renaming and moving music files

You can rename or move files and folders in the music folder with a file manager or a tag
editor. At the next scan RE-KORD recognises the same files under the new name, and
favourites, playlists, play counts, moods, shuffle exclusions, Plectr records and the details
you typed (or emptied) stay with them, also when names are swapped, tracks are renumbered or
two folders are put together. Files whose tags were rewritten at the same time are recognised
by title and length. With another title too, one that stays in the same album is recognised by
its exact length when something else says so: a name or a number in common, or other files that
moved the same way. One that goes to another album with another title and other tags, or that
cannot be told apart from another, counts as new.

A new file with the very same path as one you deleted takes its place, and finds what was kept
for it. A file you moved there does not: it brings its own.

### Track actions

Every track row has:

| Action | What it does |
|---|---|
| "Play" | Plays from this track |
| "Play next" | Inserts the track after the current one. A tick means it is already queued: click it to take it out |
| "Favorite" | The heart |
| "Playlists" | Adds the track to a playlist |
| "Edit track metadata" | Opens the track editor |
| "Exclude from shuffle" | Keeps the track out of shuffles and radios |

The row also shows the play count, once there is one, and a lyrics indicator ("Synced lyrics (LRC) available" or
"Lyrics available (not LRC)"). On narrow screens these actions are in **"More track
actions"**. For more tracks on the screen, choose the compact rows in *Settings › Interface ›
"Track rows"*.

### Editing a track

**"Edit track details"** has:

- **"Title (display)"**, **"Release date"**;
- **"Genres"**: search your library's genres or type a new one (several at once with `;`,
  `,` or `/`). Spellings of the same genre count as one: with "Hip Hop" on the track,
  "Hip-Hop" or "hiphop" is not added again, and "R&B" / "Rhythm & Blues" show as one chip;
- **"Mood"**: up to three of the fourteen moods (see [Moods](#moods));
- **"Lyrics"**: **"Edit"** to type or paste lyrics, **"Auto LRC"** to fetch synced lyrics
  from LRCLIB. When no synced version exists, plain lyrics are saved instead.

Fields you edit by hand are protected: later rescans, metadata fetches and the tags in the
file never overwrite them (see [Embedded metadata and covers](#the-admin-panel)). The same
goes for a field you empty: lyrics, genres or a date you remove stay removed until you fill
them again, or fetch the metadata of that album in Studio. An emptied title goes back to the
one of the file. Albums work the same way.

**"Delete from disk"** (in the track editor and the album editor) erases the file or the
album folder. Its favorites, playlist entries and play counts go with it. There is no undo.

### Genres

Genre tiles with cover mosaics; **"No genre"** is always first. A genre page has **"Play
genre"** and a sortable tracklist. Genres are normalised, so `hip-hop` and `Hip Hop` are the
same genre, and a track tagged `Hip Hop; Pop Rap` appears in both.

### Moods

Moods are personal tags, at most three per track, set in the track editor:

> Energy / boost · Party / dance · Chill / relax · Focus / study · Romantic / intimacy ·
> Sad / melancholy · Dark / tense · Aggressive / heavy · Dreamy / ethereal · Epic /
> cinematic · Nostalgia / retro · Fun / quirky · Soulful / groovy · Motivational

The Moods tab filters the library: tap one or more moods, choose **"At least one"** or **"All
together"**, then **"Listen"**. Each mood button shows how many of your tracks carry it. Moods
also feed Smart Radio, the instant playlist and the Nebula's colors.

### Nebula

![Sonic Nebula](images/screenshots/desktop-nebula.png)

Sonic Nebula draws your library as a galaxy. Every track is a star:

- **angle**: tempo (BPM, from tags or estimated);
- **distance from the center**: energy, from calm in the middle to energetic at the edge;
- **color**: the first mood, else the genre, else the artist;
- **size**: play count; favorites are a little bigger.

Drag to explore and scroll (or pinch) to zoom. Click a star, then **"Play"** or **"Radio
here"**; double-click plays and Shift+click starts a radio. **"Filter stars…"**, **"Surprise
me"**, **"Reset view"** and **"Fullscreen"** are in the toolbar. On the keyboard, the arrows
pan, `+`/`-` zoom, `Enter` plays the selected star and `Esc` leaves full screen.

### Trivia

Artist and album pages have a **"Trivia"** button when notes were saved for them in
Studio › Metadata › "Info and trivia". Notes are shown in your interface language, with a
link to entries in other languages.

## Search

Press `Ctrl+K` or `/`, or use the search button in the top bar. Type part of an artist,
album, track or genre. Results are grouped into **"Artists"**, **"Albums"** and
**"Tracks"**, with filter tabs for each. Accents are ignored, every word matches as a
prefix, and file paths and leading track numbers never match.

## Playing music

![The player](images/screenshots/desktop-player.png)

### The player dock

The bar at the bottom appears once something is queued. It shows the cover, title, artist
and album (click the artist or album to open it, or the cover to open Studio › Listen). Long
names are cut with "…"; hover them for the full text.

On desktop:

| Control | Notes |
|---|---|
| "Favorite" | The heart beside the title |
| "Shuffle" | See below |
| "Previous" | After 3 seconds, restarts the current track instead |
| "Play/Pause", "Next" | |
| "Repeat" | Cycles all → one → off |
| "Exclude from shuffle" | Shows "Excluded by the album" when the whole album is blocked |
| Cast | See [Cast](#cast) |
| Sleep timer | See [Sleep timer](#sleep-timer) |
| "Radio from track" | Starts a Smart Radio from the current track |

On a phone, the dock shows only Play/Pause: swipe it left or right for next and previous,
and find everything else under **"More track actions"**.

![The player on a phone](images/screenshots/mobile-player.png)

### Shuffle, Smart Radio and exclusions

- **Shuffle** keeps the current track and reorders the rest with smart shuffle: recently
  played tracks move to the end and tracks by the same artist are spread apart.
- **Smart Radio** builds a queue (up to 500 tracks) from a seed track: the most similar
  tracks by moods and genres first. Start one from a Home tile, from **"Radio from
  track"**, or from a Nebula star.
- **Exclusions**: tracks or whole albums blocked from shuffle are left out of shuffles and
  radios, unless you start one of them yourself. Statistics show them as "Kept out of
  shuffle".

### Playback details

- **Crossfade** is "3 seconds" by default; change it in *Settings › Interface › Player*.
  With crossfade off, the next track is preloaded for near-gapless playback.
- **Play counts** go up once you pass half of a track.
- **Formats**: WMA, AIFF and ALAC files are played through a lossless copy the hub
  prepares, so they seek normally. See [supported-formats.md](supported-formats.md).
- **Errors**: a track that will not load is skipped. After three failures in a row,
  playback stops and tells you why.
- **System media controls**: the lock screen, notification shade, keyboard media keys and
  headset buttons control RE-KORD. On Android, a media notification keeps playing with
  the screen off; unplugging headphones or a phone call pauses the music.
- **From the car or a headset with the app closed** (Android): *Play* starts the queue the app
  left behind, without touching the phone. Lyrics, visualizers and crossfade need the app: when
  you open it, it goes on from the same second.

## Queue, playlists, favorites and recent

### Queue

**"Queue"** lists what plays next. Drag rows (or use the up and down arrows) to reorder,
remove tracks, **"Go to current track"**, **"Clear"** (**"Undo"** in the message puts everything
back), or type a name and **"Save as playlist"**. The queue is saved per account on the hub, so
it follows you to other devices. The app opens with the queue, track and position it had on
this device, at once and paused, even while the hub does not answer; a newer queue left by
another device takes its place when the hub answers, unless you started playing in the
meantime.

### Playlists

Type a name under **"New playlist"** and choose **"Create"**. Each playlist has
**"Play"** and, under **"More actions"**, **"Add the playing track"**, **"Rename
playlist"** and **"Delete"**. Open a playlist to reorder its tracks: on a phone it opens as a
page of its own, with an arrow back to the list. Tracks can also be added from any track row
(**"Playlists"**).

### Favorites

Your hearted tracks, most played first, with **"Play favorites"**.

### Recent

Your listening history, newest first, with **"Play recent"** and **"Clear history"**.
Podcast episodes and radio are not part of it.

## Studio › Listen: lyrics, visualizers and the sleep timer

**Studio › Listen** is the full now-playing screen. Open it from the dock, with `I`, or from
"Listen" in Home.

- **Cover and details**: **"Change album cover"**, "Favorite", "Edit metadata",
  "Exclude from shuffle", play count, moods, and the track and album dates.
- **Visualizer**: click to expand it (**"Expand visualizer"**).
- **"Up next"**: the next tracks; **"Manage"** opens the Queue.
- **"Recent plays" / "Lyrics"** tabs. The Lyrics tab opens on its own for tracks with lyrics.

### Lyrics and karaoke

Synced (LRC) lyrics scroll with the music; click a line to jump there. **"KARAOKE"** shows
the lyrics inside the visualizer instead. When a track has no lyrics, **"Edit / Auto LRC"**
opens the editor so you can fetch or type them.

### Visualizers

Choose the visualizer in *Settings › Interface › Player › "Visualizer"*:

| Mode | |
|---|---|
| "Bars" | Spectrum bars (the default) |
| "Mirror" | Mirrored spectrum |
| "Wave" | Oscilloscope |
| "Smooth wave" | Softened waveform |
| "H · M · B waves" | High, mid and bass as separate waves |
| "Signals" | Signal lines |
| "Karaoke" | Synced lyrics on the visualizer |
| "DiscoWall" | A pixel wall that lights up on beats detected in four frequency bands |

Colors follow your theme.

### Sleep timer

From the dock (⏱): **"15 min"**, **"30 min"**, **"60 min"** or **"Custom minutes"**. In
Studio › Listen the sleep timer card offers 15 minutes, 30 minutes, 1 hour, or any duration
from 1 minute to 12 hours. The volume fades out over the last 30 seconds, then playback
pauses. **"Cancel"** stops the timer.

## Cast

RE-KORD casts to **Google Cast** devices: Chromecast, Google Home, Nest speakers and
displays, and TVs with Chromecast built in.

| Where | Cast available |
|---|---|
| Android app | Yes (native; needs Google Play Services) |
| Chrome, Edge or another Chromium browser | Yes, when the page is served over HTTPS or from `localhost` |
| Desktop app, Firefox, Safari, plain `http://<lan-ip>` pages | No: the Cast button is hidden |

Click the Cast button in the dock, choose a device, and the queue continues on it. The dock
shows "Casting to <device>". The play controls, the Android notification and the volume
keys now control the receiver. Disconnect to resume locally at the same position.

- The receiver fetches audio from the hub directly, so it must reach the hub's LAN address
  (or the public tunnel URL). If you opened the client on `localhost`, RE-KORD sends the
  LAN address instead.
- FLAC, OGG, Opus and WAV are converted to MP3 on the fly when the hub has ffmpeg, because
  many receivers cannot play them.

## Studio

Studio is where the library grows and gets tidied. Its tabs are **"Listen"** (above),
**"Discover"**, **"Download"**, **"Metadata"** and **"Covers"**.

![Studio](images/screenshots/desktop-studio.png)

**Who can make changes.** Studio changes the files on the hub, so it is allowed from the hub
computer itself, or from any device once **remote administration** is turned on in the
admin panel (**Network › Machine operations**). Elsewhere the panes stay readable and
explain why actions are off.

### Discover

A switch between **"Local"** and **"Web"**.

- **Local** controls which artists and albums appear in *your* library. The Default
  account always sees the whole library. A new account starts with an empty library:
  search the global catalog and use **"Add to library"** / **"Remove from library"** on
  artists or single albums. An account set to include everything can switch back with
  **"Use manual selection"**. The files on disk are shared; only the selection is
  personal.
- **Web** lists new releases from YouTube Music (albums, EPs and singles) by artists you
  have, that are not in your library yet. **"Preview"** plays the first 30 seconds of a
  track; **"Download"** opens the same confirmation as the Download tab, into the folder
  picked there (with no folder picked yet, **"Pick folder"** opens the Download tab with
  the link filled in). Releases that already match an album or track of your library carry
  an **"In library"** badge. **"Refresh new releases"** checks again.

### Download

**Missing tracks.** When a release is already in the library, the download dialog compares
its track list with the album folder on disk and lists the tracks that are missing, by
number and name. **Download only the missing** fetches just those into that folder;
**Download anyway** takes the whole release as before.

Downloads use yt-dlp on the hub. Only download content you have the rights to.

1. **Choose the save folder** ("Save folder (under Music)"): browse, search or create a
   subfolder. Downloading an album needs an artist or album folder; "Artist Releases" needs
   the artist folder.
2. **Choose a mode**:
   - **"Explore"**: search YouTube Music for an artist, album or track, then
     **"Download"**, or list an artist's **"Releases"** and **"Download selected"**.
   - **"Classic"**: paste a **"Link"** and pick the **"Download type"**: "Single", "Album or
     playlist" or "Artist Releases" (the type is detected when you paste). YouTube,
     YouTube Music, SoundCloud and Bandcamp links work.
3. **"Download and import"**. A confirmation opens straight away with the destination
   folder (**"Change"** goes back to the folder picker); for an album or playlist the
   number of tracks fills in while yt-dlp counts them, and you can confirm without waiting.
   The progress card (releases and tracks, **"Stop"** to cancel) sits between the form and
   the **"Log"**, and stays at the bottom of the screen while you scroll. When it finishes,
   the folder is re-indexed and the new music appears in the library.

Results that are already in your library (same album or track title and artist, ignoring
accents, punctuation and editions such as "Deluxe", "Remastered", "- EP" or "- Single")
show an **"In library"** badge, in Explore, in an artist's releases and in Discover; the
confirmation then offers **"Skip"** or **"Download anyway"**. Searches, release lists and
Discover show a spinner or placeholder rows while they load, and a problem appears next to
the button that caused it, with a copy in the log.

The download keeps running on the hub if you leave the tab; come back to see its progress.
The **"Log"** panel shows a summary of what was downloaded, already present or failed.

#### Tags, cover and track numbers

With **"Embed tags and cover in downloaded files"** on (the default; admin panel,
**Library › Embedded metadata**), the hub writes tags and a cover into every file the
download just saved, after yt-dlp has finished:

- **Album and album artist** are the destination folder's names (`Artist/Album`), the same
  values the library shows, so an album is never tagged with YouTube's playlist title
  ("Album - …"). A disc sub-folder (`CD 2`, `Disc 2`) gives the disc number.
- **Title, artist, date, genre** come from YouTube Music: the main artist (not the
  "Artist - Topic" channel), the release date or year when YouTube gives one (an upload date
  is not used), the genre when the site has one. For a video without music credits the
  title loses upload labels such as "(Official Video)", "[HD]" or "| Lyric Video" and a
  leading "Artist - "; "(Live)", "(Remix)" or "(feat. …)" stay.
- **Track number**: the number in the file name (release order for an album, `03/12`).
- **Cover**: the item's thumbnail, cropped to a centred square (video thumbnails are 16:9;
  YouTube Music album art comes back square) and at most 1200 px. An album download also
  saves it as `cover.jpg` in the album folder when that folder has no cover yet; an existing
  cover (yours, or one saved in Studio) is never replaced.
- Files that were already in the folder are never touched, and nothing else lands in the
  library. M4A files keep their format; a WebM download (YouTube's fallback when no M4A is
  offered) has its Opus audio copied, not re-encoded, into an `.opus` file, which can hold
  tags.

**Singles** saved into an album folder are numbered after the folder's last track: a single
downloaded into a folder holding `01`–`04` becomes `05 - Title`. A single with its own track
number (Bandcamp) keeps it. An existing file is never overwritten: a file with the same name
is reported as already downloaded.

The library reads the new tags and cover when the folder is re-indexed at the end of the
download (with *Read embedded metadata and covers* on); values edited in Studio still win.

The yt-dlp strip shows the version in use and the **JavaScript engine** yt-dlp runs
YouTube's checks with (for example "JS engine QuickJS 0.17.0"). YouTube changes often:
when yt-dlp is old, **"Update yt-dlp"** installs the latest verified release on the hub.
For age-restricted or members-only content, or when YouTube answers "Sign in to confirm
you're not a bot", add YouTube cookies (*Settings › Library › Integrations*, or the admin
panel's **Integrations**). When a download hits that sign-in or age check, the Download
tab says so and links to Settings.

#### YouTube needs cookies and a JavaScript engine

YouTube downloads need two things on the hub:

- **YouTube cookies** (see below): without them YouTube often answers "Sign in to confirm
  you're not a bot".
- **A JavaScript engine for yt-dlp**: without one YouTube answers "The page needs to be
  reloaded", even with valid cookies. The hub uses the one included in the Server
  packages and the Docker image (QuickJS-ng), which is verified and updated with RE-KORD;
  without it, an installed Deno, Node.js or Bun (also from `~/.deno`, `~/.bun`, nvm,
  `/usr/local/bin` or `/opt/homebrew/bin`), provided it is recent enough: for Node.js the
  October 2026 security releases (22.23.4, 24.22.1, 26.12.1) or newer. When there is none,
  the yt-dlp strip warns "YouTube requires a JavaScript engine for yt-dlp".

#### YouTube cookies

- **Export them from a private window**: open one, sign in to YouTube, export the cookies
  in **Netscape format** (`cookies.txt`) with a browser extension, then **close the
  window**. A window left open keeps refreshing them and the exported copy stops working.
- The upload is checked before it replaces anything: a JSON export, an empty file or a file
  that is not a `cookies.txt` is refused with a message, and the cookies you had stay. The
  file is stored in the hub's data folder readable only by the hub's user.
- Settings and the admin panel show whether a file is active, when it was updated and how
  many of its cookies are for YouTube/Google (a warning appears when there are none).
- yt-dlp rewrites the cookie file it is given, so every run (downloads, track counts,
  previews, podcast pages from YouTube) works on its own private copy, deleted when the
  run ends. A cookie file mounted read-only (Docker `:ro`, or `REKORD_YTDLP_COOKIES` on a
  read-only path) therefore works. After a successful download, the cookies YouTube
  refreshed are saved back into an uploaded file (never into one set by the environment,
  and never over a newer upload).

### Metadata

Pick an **"Artist"** and **"Album"**, or **"Fill from playback"** for the current track.

**"Essentials"**

- **Album metadata** from Discogs, MusicBrainz and iTunes, for the **"Selected album"**
  or as an **"Automatic scan"** over the whole library ("Only missing" or "Rescan
  everything"). When several Discogs releases match, choose the right one in **"Choose
  Discogs release"**.
- **Track metadata** (genres and dates) from Deezer, iTunes and TheAudioDB, for the
  selected album or with **"Scan all tracks"**.
- **"Remove metadata of tracks that are gone"** removes stored metadata for files that no longer exist.

Hand-edited fields are never overwritten; the log lists the ones it left alone. Fields you
emptied are filled again only by a fetch for the selected album, not by the automatic scan.

**"Optional"**

- **"File titles"** removes numbering, YouTube tags and artist prefixes from titles.
  **"Preview album"** or **"Preview library"** first, then **"Apply to album"** or **"Apply to
  library"**.
- **"Info and trivia"** searches the web (Wikipedia, Wikiquote, TheAudioDB, Discogs, and
  Last.fm when configured) for stories about an artist and its albums, in your interface
  language. Pick an artist and a scope, **"Find info"**, edit the texts you want, then
  **"Save picked entries"**. Saved entries appear behind the **"Trivia"** button in the
  library. **"Use as artist photo"** turns an entry's image into the artist's picture.

A Discogs token gives better results and higher rate limits (see
[Integrations](#library-1)).

### Covers

Pick the **"Target album"**, then either drop an image (JPG, PNG or WebP, up to 15 MB) or
**"Search covers"** across iTunes, Deezer, Discogs and MusicBrainz, choose one and **"Save
cover"**. The cover is written into the album folder and takes the place of a cover read
from the files.

## Plectr

![Plectr](images/screenshots/plectr-desktop.png)

Plectr turns the song you are listening to into a four-lane rhythm game. The chart is
generated from the song's audio; the music keeps playing while it is prepared.

**Starting.** Open Plectr while a song plays and the game starts at once on that song, from
where it is: the music is never paused, rewound or restarted. When the next song starts, a
new chart follows it. If the song is paused, **"Play"** resumes it and the notes start. The
song is chosen in the library like everywhere else: with nothing in the player Plectr shows
**"Start a song from the library to play"**, with **"Open the library"** and **"Shuffle
play"**. Podcasts and live radio cannot be played.

**Difficulty.** "Easy", "Normal" or "Hard", switched at any time with the buttons on the
stage or the `1` `2` `3` keys: the new chart starts from the current point of the song.

**Playing.** Notes fall down four lanes; hit them when they reach the line, and keep holding
on long notes. The default keys are `D` `F` `J` `K` (presets "S D K L" and "Arrows", or remap
any key); on touch screens, tap the lanes (several fingers at once work). `Space`, `Esc`, the
pause button or Back pause the song; resuming is immediate. Pausing from the player bar or
media keys freezes the notes too.

**On a phone** the game fills the screen, with the player bar kept at the bottom as in 5.0:
the pads sit just above it, in easy reach, separated by a thin guard strip. A press that
starts on the lanes never reaches the bar, and a tap on the bar right after a pad press is
ignored as a stray thumb; a deliberate tap works as usual (pause, next song, the ⋯ menu),
and the game follows it. To leave, tap **✕** at the top, choose **"Exit"** in the pause
menu, or press Back twice (the first press pauses).

| Judgement | Window | Points |
|---|---|---|
| "Perfect" | up to 60 ms | 300 |
| "Good" | up to 105 ms | 180 |
| "Early" / "Late" | up to 150 ms | 90 |
| "Miss" | | 0 |

Points are multiplied by the combo multiplier: ×1, plus one step every 12 hits, up to ×4.
"FC" marks a full combo and "AP" an all-perfect run.

**Results.** Accuracy, max combo, notes hit and the grade: S (95 %+), A (90 %+), B (80 %+),
C (70 %+), D, or F when a challenge run fails. A new best is saved as a record per song and
difficulty, on your account, on every device. Runs where too many notes were skipped do
not count. Then **"Keep playing"** (when the next song already runs), **"Play again"**,
**"Next song"** or **"Exit"**; **"Save result image"** saves a shareable card.

**"Records"** lists your best runs, sortable by recent, score or title; ▶ plays that song and
returns to the game on it. The current song's records per difficulty sit beside the stage
(in the ⓘ sheet on tablets).

**"Settings"** (game settings):

- **"Note speed"** (0.8× to 1.6×);
- **"Latency calibration"** (±150 ms), with a tap-along **timing test**;
- **"Light stage"** for slower devices: automatic, always or never;
- **"Stage backdrop"**: the visualizer (default; the light stage turns it off) or none;
- **"Keys"** and key letters on the pads;
- **"Vibration"** on misses and combo milestones, where supported;
- **"Challenge"**: the run ends if accuracy drops below 30 %;
- **"Reset Plectr records"** for this account.

Plectr results count toward [Statistics](#statistics) and [Achievements](#achievements).

## Statistics

**Statistics** ranks your listening four ways: **"Plays"**, **"Favorites"**, **"Excluded"**
(kept out of shuffle) and **"Plectr"**. Each shows the top 3 tracks, artists, albums and
genres; the Plectr tab also lists all records. **"At a glance"** sums up total plays, tracks
with plays, artists and albums touched, favorites, tracks kept out of shuffle and Plectr
tracks played. Click any row to open it in the library. A tab with nothing to count yet says
so in one line.

## Achievements

Every locked badge shows how far you are ("12 of 30", a thin bar) and a tooltip with its
description; **Next up** lists the closest ones. Badges that measure your library need a
library large enough to be meaningful (for example "half the library played" counts from
1000 tracks, "50 artists played" needs a library with at least 100 artists); until then
the badge says what is missing.

Listening earns experience points (XP):

| Activity | XP |
|---|---|
| Each play | 1 |
| Each favorite | 5 |
| Each playlist | 10 |
| Each artist played | 3 |
| Each track blocked from shuffle | 2 |
| Plectr | 1 per 25 notes hit, 10 per completed run, 20 per full combo, 50 per all-perfect, plus a grade bonus |
| Each badge | its own bonus |

XP raises your **level** and your **rank**, from KICKER through KRAFTER, KURATORE, KEEPER
OF RE-KORD, KONDUCTOR, KOMPONER, KREATOR, KONTROLLER and RE-KORDMASTER to KING OF RE-KORD.
The page also shows your **daily listening streak**.

The badge board has 65 badges in families: plays, favorites, playlists, artists, genres,
distinct tracks, albums, shuffle exclusions, devotion to one artist or one track, library
coverage, daily streaks and Plectr.

## Podcasts & news

An optional module, **off by default**: news bulletins, podcasts and live radio stations,
played in the normal player. While it is off nothing of it exists in the app (no menu
entry, no card) and the hub does no work for it.

**Turning it on and adding sources** happens in the admin panel, section **"Podcasts &
news"** (Default account on the hub computer, or remote administration on):

1. **"Turn on Podcasts & news"**. Clients show it at their next refresh.
2. Paste an address in **"Add a source"**, choose how many episodes to show (1–20,
   default 3) and press **"Test"**: the panel says what it found and lists the latest
   episodes. **"Add"** saves it. The name comes from the feed unless you type one.
3. In **"Sources"** rename a source (empty name: back to the feed's title), change its
   number of episodes, move it up or down, or remove it.

What an address can be:

| Address | Example | Shown as |
|---|---|---|
| A podcast's RSS / Atom feed | `https://feeds.npr.org/500005/podcast.xml` | latest episodes |
| A web page that points to its feed, an Apple Podcasts page, a WordPress site | `https://podcasts.apple.com/…/id1200361736` | latest episodes |
| A play.rtl.it programme archive | `https://play.rtl.it/archivio/1/podcast/info/giornale-orario/` | latest editions |
| A page yt-dlp can read (YouTube channel or playlist, many broadcaster sites) | `https://www.youtube.com/@BBCNews/videos` | latest entries |
| A live radio stream, or an `.m3u` / `.pls` playlist pointing to one | `https://somafm.com/groovesalad.pls` | a single **LIVE** item |

HLS radio streams (`.m3u8`) are not supported: look for an MP3 or AAC address of the same
station. An address on your local network is refused.

**Listening.** With the module on, Home has a **"Podcasts & news"** card and the
navigation a **"Podcasts & news"** section (on the phone under **"More"**). Each episode
shows when it was published ("2 hours ago"), its length and how much is left. Tap it to
play: it starts right after the current track, and the rest of your queue carries on
after it. **"+"** adds it to the queue instead; **"✓"** marks it as listened (or not).
A started episode resumes where you left it, and an episode heard to the end is marked
listened, on every device of your account (the last 200 episodes are remembered).

**From Home.** Tapping a show in the **"Podcasts & news"** card never starts its newest
episode by itself: it opens that show's page, where you pick what to hear. If you left one
of its episodes halfway, it first asks **"Continue "…"?"**: **"Continue"** plays it from
where you stopped, **"Open the podcast"** goes to the show's page. A live station plays at
once, and the episode currently playing just pauses or resumes.

Live radio shows **LIVE** instead of a length and cannot be seeked. Episodes and radio
never count as plays: they stay out of statistics, achievements, the library history,
Smart Radio and Plectr, and crossfade is off around them. Favourites, exclusions and
the album / artist links of the dock do not apply to them. Visualizers work as usual.

**Refreshing.** The hub fetches a source only when someone opens the card or the
section, and reuses what it fetched for 30 minutes (**"Cache lifetime"** in the admin
panel). **"Refresh"** asks again now. Nothing is checked in the background.

## Settings

Settings has five tabs: **"Account"**, **"Interface"**, **"Library"**, **"Network"** and
**"System"**.

### Account

The accounts on this hub, with their level. Switch to another account, **"Rename"**,
**"Delete"** (not the Default account), create a **"New account"**, or **"Export profile"**
to save your personal data as a file. Creating, renaming and deleting accounts is possible
from the hub computer, or anywhere once remote administration is on. See
[Accounts and profiles](#accounts-and-profiles).

### Interface

**Features.** Three switches per account, all on by default: **Sonic Nebula** (the Library
tab and the Home card), the **visualizer** in Studio › Listen (karaoke keeps working) and
**Plectr** (the navigation entry and the game). Off, the entry disappears and the code is
not loaded; the choice is saved with the account and follows you on every device.

- **"Language"**: Italiano, English or Deutsch.
- **"Theme"**:

  | Group | Themes |
  |---|---|
  | Dual color | Midnight (default), Neon, Prism Engine |
  | Dark | Slate, Dark Amethyst, Dark Citrus, Dark Carmine |
  | Color | Sunset, Aurora, Ember, Forest, Ocean, Rose |
  | Light | Slate, Amethyst, Citrus, Carmine |
  | Custom | Your own |

- **"Customize…"** opens the custom theme: four colors (background, sections, accent 1,
  accent 2), and a background color or image (JPEG, PNG, WebP or animated GIF; fit cover,
  contain, fill, repeat or center). **"Extract colors from image"** builds a matching palette
  from the picture, text color included. **"Text color"** sets the main text color (the
  secondary text follows it); **"Automatic"** goes back to the color derived from the
  sections. Below 4.5:1 contrast on the sections (the WCAG AA level) a warning tells you the
  text may be hard to read. **"Accent wash on background"** adds a soft gradient.
- **"Track rows"** (saved on this device): **"Normal"** or **"Compact"**, with smaller covers
  and less space between the tracks, in every list.
- **Glass style**: semi-transparent cards; **"Glass transparency"** shows up once it is on. The top
  bar, the player bar, the sidebar and the first card of each page are frosted (blurred);
  the cards further down are only see-through, which keeps scrolling fast.
- **"Export theme"** saves your look as a `.zip`; **"Upload theme"** applies a theme file
  from anyone, without touching other data.
- **"Content width"** and **"Player bar width"** (desktop only, saved on this device, not
  on your account): how wide the page and the player bar may grow on a large screen.
  Content: **"Default (1360 px)"**, **"Full"**, 1200 / 1440 / 1680 / 1920 px or
  **"Custom…"** (a 960–2560 px slider, previewed live while you drag). Player bar:
  **"Default"**, **"Full"**, **"Match content"**, the same presets or a custom width. Past
  the chosen width the content and the bar stay centered and the header follows the
  content; phones and narrow windows ignore these settings.
- **"Player"**: **"Visualizer"** and **"Crossfade"** (off, 3 or 5 seconds).
- **"Shortcuts"**: the [keyboard shortcuts](#keyboard-shortcuts).

Theme and preferences are saved on the hub, so they follow your account to every device.

### Library

- **"Path (from server)"**, free space on the volume and the time of the last scan.
  **"Reload index"** rescans. The music folder itself is set in the admin panel; saving
  another folder there indexes it at once.
- **"Integrations"**:
  - **"YouTube cookies"**: a `cookies.txt` (Netscape format) for yt-dlp, needed for
    age-restricted or members-only content and when YouTube asks to sign in. The row shows
    when the file was updated and how many YouTube cookies it holds; see
    [YouTube cookies](#youtube-cookies) for how to export them.
  - **"Discogs"**: a personal access token from your Discogs developer settings, for
    richer metadata and artwork and higher rate limits.

  Only the Default account can change integrations, from the hub computer or with remote
  administration on.

### Network

- **"Server / Hub"**: the hub address this device uses, **"Save and connect"**,
  **"Reload"**, and **"Change hub"** to reopen the connect screen. **"Open the hub panel"**
  opens the admin panel.
- **"Remote access"**: see [Remote access](#remote-access).

### System

- **"Backup"**: **"Download backup"**, **"Restore…"**, and **"Import from legacy .kord
  folder…"**. See [Backup and restore](#backup-and-restore).
- **"Activity"**: what happened on the hub (scans, downloads, playlists, settings,
  restores...), filtered by day and source. Day history is reserved for the Default
  account; other accounts see the last 24 hours.
- **"Diagnostics"**: client version, library counts, uptime, active downloads and the
  yt-dlp version, with **"Update yt-dlp"**, **"Check connection"** and **"Copy report"** (to
  paste into a bug report).

## Accounts and profiles

- Every hub has a **Default** account, which cannot be deleted and always sees the whole
  library. You can add as many accounts as you like, for family members or for rooms
  ("Living room"). A new account starts with an empty library and picks its artists and
  albums in Studio › Discover › Local.
- Accounts have **no password or PIN**: anyone who can reach the hub can pick any account.
  Treat them as profiles, not as security.
- **Shared**: the music folder and its files, curated metadata, covers.
- **Per account**: library selection, favorites, playlists, play counts and history, moods,
  shuffle exclusions, theme and interface preferences, the queue, Plectr records,
  achievements and level.
- Changes sync through the hub. Switching accounts in another browser tab is picked up.
- The **Default account on the hub computer** is the administrator: it alone can change the
  music folder, credentials, backups and network access (see [SECURITY.md](../SECURITY.md)).

## Remote access

### On your home network

The hub is reachable at `http://<hub-ip>:7420` from any device on the same network. The
admin panel lists the addresses under **Network › Local network access** ("recommended"
first), each with a **QR** code for the Android app. The client shows the same in *Settings
› Network › Remote access* ("Estimated address on your network"). If phones cannot connect,
check the firewall ([install.md](install.md#network-and-firewall)).

### Away from home: the Cloudflare tunnel

RE-KORD can open a **Cloudflare quick tunnel** with the bundled `cloudflared`: no account,
no router configuration, and HTTPS included.

1. In the admin panel, **Network › Access from outside › Start tunnel** (or in the client,
   *Settings › Network › Remote access › "Start external access"*).
2. After a few seconds a **public address** like `https://<random-words>.trycloudflare.com`
   appears, with a QR code. Click the QR to copy the address.
3. Open that address in any browser, or enter it in the Android app as a **"Public URL"**.

The address changes every time the tunnel starts. **Anyone who knows it can use your hub**
(there are no passwords), so stop the tunnel when you do not need it. Over the tunnel the web
client can be installed as an app, and Cast works in Chrome. Once installed (or used before in
that browser) it also opens while the hub is off: it says so and reconnects by itself when the
hub is back at the same address.

If you already run your own HTTPS reverse proxy, set `REKORD_PUBLIC_URL` and RE-KORD shows
that address instead (see [DEPLOY.md](DEPLOY.md#reverse-proxy-and-https)).

## Backup and restore

A backup is a ZIP with the hub settings, accounts, favorites, playlists, personal data,
podcast sources, library metadata, covers and the library's `.kord` folder. **Audio files are
not included**: back up your music folder separately. The ZIP also contains your Discogs token,
your YouTube cookies and the addresses of your podcasts, so keep it private.

There is no size limit: the covers of a large library can make a backup of several GB. While
one is downloaded or restored, the hub's data folder needs that much free space.

- **Download**: admin panel **Backup › Download backup**, or *Settings › System › Backup ›
  "Download backup"*.
- **Restore**: admin panel **Backup › Restore from ZIP file…**, or *Settings › System ›
  "Restore…"*. The hub's settings, accounts and personal data are replaced; accounts are
  matched by name. Podcast sources are added to the ones already here. Legacy RE-KORD
  backups are recognised automatically. The access key set on this hub stays, and so
  does remote administration; a hub without a key takes the backup's, and asks for it.
- **On another machine**: if the music folder of the backup does not exist there, or one with
  the same name does but the songs are in the hub's own, the hub keeps the one it has, and says
  so when it is done. Favorites, playlists, play counts and
  moods find their songs even in other folders, as long as artist, album and title are the same.
  Those of songs that are not there are kept for when they are. Choose the music folder
  before restoring on a new hub: without one nothing is changed. With Docker, or when
  `REKORD_MUSIC_ROOT` sets the folder, that one is always used.
- **Theme files** exported from *Settings › Interface* are applied with **"Upload theme"**
  by any account; they change only that account's theme.

Backup and restore run from the hub computer with the Default account, or anywhere with
remote administration on. Moving from the legacy app is covered in
[upgrading-from-legacy.md](upgrading-from-legacy.md).

## RE-KORD LITE

A separate Android app for the music **on the phone**: no computer, no accounts, nothing to
connect to. It looks and works like the Client, so the chapters on the library, the player,
playlists, lyrics, Plectr, statistics and achievements hold for it too. It can be installed
next to the Client app.

### The first time

One page asks **"Where is your music?"**. It proposes the `Music` folder; **"Choose another
folder"** offers `Download`, the whole storage, a memory card, or any folder with **"Browse for
a folder…"**. Subfolders are included. Then:

- **"Allow access and start"** opens a page of the Android settings: turn the switch on and
  come back, the app goes on by itself. This is *All files access*: it is what lets RE-KORD
  save titles, lyrics and covers next to the songs, and delete files when you ask for it.
- **"Listen only"** asks for permission to read music and nothing else. Nothing on the phone can
  be changed.

Songs show up on Home as they are found: the first time takes a few minutes with thousands of
them, and you can already play.

### Listening only

Everything about listening works. Where something would be written (titles, lyrics, covers,
deleting) the page says what is missing, with **"Allow access"** next to it. Moods, favorites,
playlists and statistics are kept in the app, so they need no access. Pictures kept in the music
folders are not visible, covers inside the files are.

With the music on a **memory card** and Android 8, 9 or 10 it is always so: those versions do not
let apps write on a card. Move the songs to the internal storage to edit them.

### Your music

**Settings › Library › Your music** shows the folder, the access and when it was last checked.

- **Folders.** Songs may be anywhere in the folder you choose: artists and albums come from
  their tags. Folders already used by RE-KORD on a computer keep their own
  [layout](supported-formats.md#library-layout).
- **"Change folder"** keeps favorites and playlists: songs with the same artist, album and title
  are found again in the new folder.
- **New songs** copied to the phone appear by themselves. If the phone does not announce
  them, the app looks for them when you come back to it after five minutes or more. **"Check
  now"**, or the arrows in the top bar, looks at once.
- **SD card taken out, access taken back, folder moved:** a notice at the top says what
  happened, with the button that fixes it. The library, favorites and playlists stay, and the
  songs play again when they are back.
- **Many files deleted from outside RE-KORD** stay in the library, in case they are only out of
  reach. The next time you check, a notice asks whether to remove them.
- **WMA, AIFF and raw ALAC** need a converter that phones do not have: the songs are listed,
  marked as not playable, and left out when shuffling. ALAC inside an `.m4a` is only found out when
  it is played for the first time. With the
  app closed (a *play* from the car) such a song is passed over in about fifteen seconds.

### Podcasts and radio

Off at first. **Settings › Library › Podcasts & news › "Show podcasts, radio and news"** adds
them to the menu; add each one with the address of its RSS feed, or of the radio station. They
play from the Internet and use data away from Wi-Fi. YouTube channels need a hub on a computer:
those of a restored backup are listed there with a note, and are kept for when it goes back.

### Moving to or from a computer

A backup made on either side can be restored on the other, see
[Backup and restore](#backup-and-restore): choose the music folder first, then *Settings ›
System › "Restore…"*. If the backup holds the data of several people, LITE asks which ones are
yours, and carries the others along in its own backups. If it showed only a part of the library,
**"Show all music"** in *Settings › Library* brings back the rest.

**Your data is in the app.** Uninstalling it deletes favorites, playlists and statistics: make
a backup first (*Settings › System › "Save a backup"*, saved in `Download`).

### What is not there

Everything that needs a computer: Studio › Discover and Download, YouTube, Cast, several
accounts, the admin panel, listening from another device. The Internet is only used to look for
lyrics, covers and album details, and for podcasts if you turn them on.

## The admin panel

Open `http://<hub>:7420/admin` (from the client: *Settings › Network › "Open the hub
panel"*). From another device the panel is read-only, unless remote administration is on.

| Section | What it does |
|---|---|
| **Status** | Service state, track/album/artist counts, last scan, active jobs, free space, uptime, folder watching. **"Update library"** starts a scan. |
| **Library** | **"Music folder"**: set the path (locked when `REKORD_MUSIC_ROOT` sets it, as with Docker), **"Update (changes only)"** or **"Rebuild everything"**. **"Library structure"**: **"Analyse folders"** and choose how folders are organised ("Artist / Album / Track", "Artist / Track", "Single folder", "File tags only"), and whether subfolders such as CD1 / CD2 are separate albums. **"Automatic updates"**: watch the folder and update on its own; what changed while the hub was off, or while the disk was unplugged, is found shortly after it is back. **"Embedded metadata"**: read the tags and covers stored in the files, and their priority (see below). **"Maintenance"**: rebuild cover thumbnails, import data from the previous version, **"Re-read embedded metadata"**. A **scan report** lists what was read, indexed, skipped and removed. |
| **Jobs** | Scans, thumbnails, embedded metadata reads, legacy syncs and restores, with progress and **"Cancel"**. |
| **Diagnostics** | Hub version, uptime, database, disk space, library structure, the external programs found (ffmpeg, yt-dlp, cloudflared) and recent errors. |
| **Activity** | The activity log, by day, for the hub and the accounts. |
| **Backup** | **"Download backup"**, **"Restore from ZIP file…"**, and **"Import from legacy RE-KORD"** (from a legacy `.kord` folder). |
| **Accounts** | Create, rename, export and delete accounts. |
| **Integrations** | YouTube cookies for yt-dlp and the Discogs token. |
| **Podcasts & news** | Turn the optional module on or off, the cache lifetime, and the sources (add with a **"Test"** preview, rename, episodes per source, order, remove). See [Podcasts & news](#podcasts--news). |
| **Network** | **"Local network access"** (addresses and QR codes), **"Access from outside"** (Cloudflare tunnel, public IP), **"Power"** (keep the computer from sleeping), **"Access key"** and **"Machine operations"**. |

**Updating the library safely.** "Update (changes only)" re-reads only what changed and
refuses to drop a large part of the library at once (for example when a disk is not
mounted): missing tracks are kept and reported. "Rebuild everything" re-reads every file
and removes tracks it cannot find, so connect all disks first. Favorites and playlist
entries of a missing file reconnect when the file comes back.

**Embedded metadata and covers.** **Library › Embedded metadata › "Read embedded
metadata and covers"** (on by default) fills title, artist, album artist, album, track and
disc numbers (and totals), date, genres, BPM, lyrics and MusicBrainz ids from the tags in
the files, on the first scan of a file and again whenever it changes. Covers stored in the
files are used for albums with no image in their folder; they are kept in the hub's data
folder, the music folder is never written. **"Priority"**:

- **"Studio > embedded > file name"** (default): what Studio, sidecars, metadata fetches or
  the previous version stored wins; the tags fill the rest; the file name comes last.
- **"Embedded > Studio (filling only)"**: the tags also replace values that were filled in
  automatically (fetches, imports). Values typed by hand still win.

Changing either setting re-reads the library in the background (a *Reading embedded
metadata* job in **Jobs**). **Maintenance › "Re-read embedded metadata"** does the same on
request; with the embedded priority, **"Re-read and replace Studio values too"** also
replaces values typed by hand, after a confirmation. After an upgrade from 5.0 the hub reads
the tags of the existing library once, the same way, without changing anything you
curated. Cover precedence: a cover chosen in Studio or an image in the album folder, then
covers of the previous version, then the embedded picture.

**Access key.** **Network › Access key** protects the hub with one shared key that every
device must present: useful when the hub is reachable from outside, through the tunnel or a
reverse proxy (always over HTTPS). **"Generate"** makes a random key, **"Set the key"** turns
it on at once: this browser keeps it, every other device asks for it on its next request (scan
the panel's QR with *Include the access key in the QR* on, or type it in the app's key screen).
**"Replace"** rotates it and **"Remove the key"** opens the hub again. The hub stores only a digest of the
key, so copy it before saving. It is a machine operation, and a key set with
`REKORD_ACCESS_KEY` can only be changed there. Accounts stay profiles without passwords: the
key is about who can reach the hub, not who you are.

**Machine operations.** **Network › Machine operations** shows whether this session can
control the hub (Default account, local request). The switch **"Also allow these
operations remotely (local network and tunnel)"** lets the Default account manage the hub
from any device, and lets any account use Studio. It can only be changed on the hub
computer. Turn it on only on a network you trust.

**Power: keep the hub computer awake.** A PC that goes to sleep looks switched on but
answers nobody, on the home network or through the tunnel, until someone touches it.
**Network › Power › "Prevent sleep"** has three choices:

- **"Never"** (default): the computer follows its own power settings and the hub does
  nothing at all.
- **"Always"**: the computer does not go to sleep while the hub is running.
- **"Only when in use"**: the computer stays awake while the hub is working (music or
  podcasts playing from it, a Cast transcode, a scan, a download or another job, requests
  through the Cloudflare tunnel) and for a few minutes after the last activity, 10 by
  default (**"Minutes after the last activity"**, 1 to 120). The minutes cover the gaps
  between tracks; after them the computer sleeps as usual.

Only **system sleep** is blocked: the screen can still turn off and lock as usual. The
status line says whether sleep is blocked right now, why and since when, for example
"Sleep blocked (in use, playback) since 12:03", or "The computer can go to sleep". A change
applies at once, without restarting the hub, and is part of the backup.

On Linux, **"Stay awake with the lid closed (laptops)"** also stops a closed lid from
suspending a laptop. Do not put a closed laptop in a bag with this on: it can get very hot.
The system may refuse the lid lock (polkit); the status line then says so and sleep stays
blocked anyway. On Windows and macOS the lid follows the system settings.

How it works: on Linux a systemd-logind inhibitor (`systemd-inhibit --list` shows
"RE-KORD"), plus GNOME's own inhibitor on a GNOME desktop; on Windows the "system
required" power request. It ends with the hub, even if the hub crashes. A hub installed as
a system service needs a polkit rule: see [DEPLOY.md](DEPLOY.md#keeping-the-computer-awake).
In Docker it is not available.

## Troubleshooting

| Problem | What to try |
|---|---|
| The connect screen says "Nothing answered at this address" | Check that the hub is running, that both devices are on the same network, and that port 7420 is open in the hub's firewall. |
| "The built-in hub did not start" (RE-KORD Server) | The message says what to correct; the details are in `hub.log`, next to `hub.json` (see [Where data lives](install.md#where-data-lives)). Then restart the app. |
| "Something answers at this address, but it is not a RE-KORD hub" | Another service uses that address or port, or a captive portal intercepts it. |
| The hub stops answering until someone wakes the computer | The computer goes to sleep: turn on **Network › Power › "Prevent sleep"** in the admin panel ("Only when in use" or "Always"). |
| The library is empty | Set the music folder in the admin panel (**Library › Music folder**), then **Update**. If other accounts see music, check your selection in Studio › Discover › Local. |
| New files do not appear | Files copied while the hub was off are found about 15 seconds after it starts. Otherwise use **Sync** in the top bar, or check **Status › Folder watching** in the admin panel ("waiting for the music folder": the disk is not there). |
| A track will not play | WMA, AIFF and ALAC need ffmpeg on the hub; **Diagnostics** shows whether it was found. |
| Downloads fail with error 403 | **Update yt-dlp**; if it continues, add YouTube cookies. |
| "YouTube asks to sign in: cookies are missing or expired" | Export fresh cookies from a private window and close it, then upload them (see [YouTube cookies](#youtube-cookies)). |
| "The page needs to be reloaded" in the log, or "YouTube requires a JavaScript engine for yt-dlp" | yt-dlp has no JavaScript engine: use a Server package or the Docker image (they include QuickJS), or install Deno or Node.js 22+ on the hub (see [YouTube needs cookies and a JavaScript engine](#youtube-needs-cookies-and-a-javascript-engine)). |
| No Cast button | Use the Android app, or Chrome over HTTPS (the tunnel) or `localhost`. |
| "Only available from the hub's computer" | Do it on the hub computer, or turn on **Network › Machine operations › Also allow these operations remotely**. |
| The desktop app cannot load music from a hub on another machine | See [the mixed-content note](upgrading-from-legacy.md#known-issue-desktop-apps-and-plain-http-hubs). |
| RE-KORD LITE: "RE-KORD cannot read your music" or "The card with your music is not there" | Use the button in the notice; see [Your music](#your-music). Nothing was deleted. |
| Reporting a bug | Copy *Settings › System › Diagnostics › "Copy report"* into a [GitHub issue](https://github.com/Creiv/RE-KORD/issues). |
