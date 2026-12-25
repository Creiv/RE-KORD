/**
 * RE-KORD LITE on the real session and player: a fake phone (`RekordLiteNative`,
 * `RekordMediaNative`, the shell's `lite_hub`) and the hub inside the app, at
 * another address with another key at every start.
 *
 * Each scenario runs in its own process: an app starts once per page.
 */
import assert from "node:assert/strict";
import {
  FakeAudio,
  FakeHub,
  eachInItsOwnApp,
  flush,
  readJson,
  song,
  sounding,
  storage,
  tick,
  writeJson,
} from "../../../test-client-harness.mjs";

const PHONE = { path: "/storage/emulated/0", label: "", removable: false };
const CARD = { path: "/storage/1A2B-3C4D", label: "SanDisk", removable: true };
const MUSIC = `${PHONE.path}/Music`;
const ORIGIN = "http://127.0.0.1:40111";
const KEY = "key-of-this-start";
const QUEUE = "rekord.next.sessionQueue.default";
const POSITION = "rekord.next.sessionPosition.default";
const library = (n) => Array.from({ length: n }, (_, i) => song(i + 1));
const named = (n, ext) => ({ ...song(n), rel_path: song(n).rel_path.replace(/mp3$/, ext) });

/** The hub inside the app: which folder it has, and which files. */
function ownHub({ tracks = library(4), root = null, origin = ORIGIN } = {}) {
  const hub = new FakeHub(origin, { accounts: { default: tracks } });
  hub.root = root;
  hub.gone = false;
  hub.asked = [];
  const answer = hub.handle.bind(hub);
  hub.handle = (method, url, account, body) => {
    const ok = (data) => ({ status: 200, body: { ok: true, data } });
    const path = decodeURIComponent(url.pathname);
    if (path === "/api/v1/library/path") {
      if (method === "PUT") {
        if (body.music_root.endsWith("/Nothing")) {
          return { status: 400, body: { ok: false, error: "no such folder", code: "music_root_not_directory" } };
        }
        hub.root = body.music_root;
      }
      return ok({ music_root: hub.root });
    }
    if (path === "/api/v1/library/watch") return ok({ rootMissing: hub.gone });
    if (path === "/api/v1/library/files") {
      hub.asked.push(body.relPaths);
      const known = tracks.filter((t) => body.relPaths.includes(t.rel_path));
      return ok({ files: known.map((t) => ({ relPath: t.rel_path, file: `${hub.root}/${t.rel_path}`, cover: `/covers/${t.id}.jpg` })) });
    }
    if (path.startsWith("/media/") && hub.gone) return { status: 404, body: { ok: false, error: "not found" } };
    return answer(method, url, account, body);
  };
  return hub;
}

/** The phone: what Android grants, and what the person answers to it. */
function phone({ access = "none", roots = [PHONE], picked, hub = { base: ORIGIN, accessKey: KEY } } = {}) {
  const p = { access, roots, asked: [], queue: null, update: null, hub };
  const state = () => ({ access: p.access, sdk: 34, roots: p.roots });
  p.tell = (more = {}) =>
    dispatchEvent(Object.assign(new Event("rekord:lite-storage"), { detail: { ...state(), ...more } }));
  let first = picked;
  globalThis.RekordLiteNative = {
    state: () => {
      const said = JSON.stringify(first ? { ...state(), picked: first } : state());
      first = undefined;
      return said;
    },
    requestAllFiles: () => p.asked.push("all"),
    requestListen: () => p.asked.push("listen"),
    pickFolder: () => p.asked.push("folder"),
  };
  globalThis.RekordMediaNative = {
    update: (json) => { p.update = JSON.parse(json); },
    queue: (json) => { p.queue = JSON.parse(json); },
    stop() {},
    log() {},
  };
  globalThis.__TAURI_INTERNALS__ = {
    invoke: async (cmd, args) => {
      if (cmd !== "lite_hub") throw new Error(`unexpected ${cmd}`);
      p.asked.push(args.retry ? "hub again" : "hub");
      return p.hub;
    },
  };
  return p;
}

async function start() {
  const { liteStart } = await import("./start.svelte.ts");
  return liteStart;
}

/** Past the first page: session and player, as `connect.svelte.ts` starts them. */
async function app() {
  const { session } = await import("../session.svelte.ts");
  const { player } = await import("../player.ts");
  session.bindPlayer();
  session.bindWindow();
  session.restoreOnDevice();
  void session.bootstrap();
  await tick(3000);
  return { session, player };
}

/** Nothing on this device says where the hub was, or its key. */
function nothingKept() {
  const kept = [...storage.map].map(([k, v]) => `${k}=${v}`).join("\n");
  assert.ok(!kept.includes(KEY), kept);
  assert.ok(!kept.includes("127.0.0.1") && !kept.includes("40111"), kept);
}

/** The deck that has `path` cannot open it. */
function breaks(path, code) {
  const deck = FakeAudio.all.findLast((a) => a.path().includes(path));
  deck.error = { code };
  deck.paused = true;
  deck.fire("error");
}

const scenarios = {
  "the first time: the folder is proposed, access is given, no other tap": async () => {
    const hub = ownHub();
    const android = phone({ roots: [PHONE, CARD] });
    const first = await start();
    assert.equal(await first.open(), false);
    assert.equal(first.step, "folder");
    assert.equal(first.folder, MUSIC);
    const done = first.begin("all");
    await flush();
    assert.deepEqual(android.asked, ["hub", "all"]);
    assert.equal(hub.root, null, "not before the access is there");
    android.access = "all";
    android.tell();
    assert.equal(await done, true);
    assert.equal(first.step, "ready");
    assert.equal(hub.root, MUSIC);
    assert.equal(storage.getItem("rekord.lite.start"), null);
    nothingKept();
  },

  "access refused, then only to listen": async () => {
    const hub = ownHub();
    const android = phone();
    const first = await start();
    await first.open();
    let done = first.begin("all");
    await flush();
    android.tell();
    assert.equal(await done, false);
    assert.equal(first.refused, true);
    assert.equal(first.step, "folder");
    done = first.begin("listen");
    await flush();
    assert.equal(first.refused, false);
    android.access = "listen";
    android.tell();
    assert.equal(await done, true);
    assert.equal(hub.root, MUSIC);
    const { phoneStorage } = await import("./storage.svelte.ts");
    assert.equal(phoneStorage.listenOnly, true);
  },

  "what is on screen before the texts of LITE are in is said its way as they come": async () => {
    phone();
    const { effect_root, flush: paint, render_effect } = await import("svelte/internal/client");
    const { i18n, t } = await import("../i18n.svelte.ts");
    let shown = "";
    const stop = effect_root(() => render_effect(() => void (shown = t("ui.splash.status"))));
    const before = shown;
    await i18n.ready;
    const { default: own } = await import("../../locales/lite/it.json");
    assert.notEqual(before, own["ui.splash.status"]);
    paint();
    assert.equal(shown, own["ui.splash.status"]);
    stop();
  },

  "while the hub inside starts, and on the first page, nobody is asked anything": async () => {
    const hub = ownHub();
    const page = new FakeHub(location.origin);
    const android = phone({ access: "all" });
    let answer;
    const invoke = globalThis.__TAURI_INTERNALS__.invoke;
    globalThis.__TAURI_INTERNALS__.invoke = (...args) =>
      new Promise((resolve) => { answer = () => resolve(invoke(...args)); });
    const { session } = await import("../session.svelte.ts");
    session.bindPlayer();
    session.bindWindow();
    const first = await start();
    const open = first.open();
    const seen = () => ["pageshow", "online", "focus"].forEach((e) => dispatchEvent(new Event(e)));
    seen();
    await tick(5000);
    answer();
    assert.equal(await open, false);
    seen();
    await tick(5000);
    assert.deepEqual(page.calls, [], "the page's own address is not a hub");
    assert.equal(hub.count("GET /api/v1/library/albums"), 0, "no library yet");
    assert.equal(await first.begin("all"), true);
    void session.bootstrap();
    await tick(5000);
    for (const list of ["albums", "artists", "tracks-page"]) {
      assert.equal(hub.count(`GET /api/v1/library/${list}`), 1, list);
    }
    assert.deepEqual(android.asked, ["hub"]);
    // From here on coming back to the app is a reason to look.
    await tick(60_000);
    const before = hub.calls.length;
    seen();
    await tick(2000);
    assert.ok(hub.calls.length > before);
  },

  "Android closed the page behind its settings: the next one goes on by itself": async () => {
    const hub = ownHub();
    phone({ access: "all" });
    writeJson("rekord.lite.start", { folder: `${PHONE.path}/Download`, access: "all" });
    const first = await start();
    assert.equal(await first.open(), true);
    assert.equal(hub.root, `${PHONE.path}/Download`);
    assert.equal(storage.getItem("rekord.lite.start"), null);
  },

  "the same, but the access was not given: the page says so, with the same folder": async () => {
    const hub = ownHub();
    phone();
    writeJson("rekord.lite.start", { folder: `${PHONE.path}/Download`, access: "all" });
    const first = await start();
    assert.equal(await first.open(), false);
    assert.equal(first.refused, true);
    assert.equal(first.folder, `${PHONE.path}/Download`);
    assert.equal(hub.root, null);
  },

  "a folder picked for a page that Android closed": async () => {
    const hub = ownHub();
    phone({ access: "all", picked: { path: `${PHONE.path}/Dischi` } });
    const first = await start();
    assert.equal(await first.open(), false);
    assert.equal(first.folder, `${PHONE.path}/Dischi`, "shown, to be confirmed");
    assert.equal(hub.root, null);
  },

  "a folder that is not there is said, and another can be chosen": async () => {
    const hub = ownHub();
    phone({ access: "all" });
    const first = await start();
    await first.open();
    first.choose(`${PHONE.path}/Nothing`);
    assert.equal(await first.begin("all"), false);
    assert.notEqual(first.problem, "");
    first.choose(MUSIC);
    assert.equal(first.problem, "");
    assert.equal(await first.begin("all"), true);
    assert.equal(hub.root, MUSIC);
  },

  "the hub inside did not start: its reason, then another try": async () => {
    const hub = ownHub({ root: MUSIC });
    const android = phone({ access: "all", hub: { error: { code: "disk_full", detail: "os error 28" } } });
    const first = await start();
    assert.equal(await first.open(), false);
    assert.equal(first.step, "failed");
    assert.equal(first.error.code, "disk_full");
    android.hub = { base: ORIGIN, accessKey: KEY };
    const again = first.open(true);
    assert.deepEqual([first.step, first.error?.code, first.busy], ["failed", "disk_full", true], "still said, while it tries");
    assert.equal(await first.open(true), false, "a second tap does not start another one");
    hub.delay = () => 500;
    await tick(250);
    assert.deepEqual([first.step, first.error?.code], ["failed", "disk_full"], "until the folder is known too");
    await tick(500);
    assert.equal(await again, true);
    assert.deepEqual([first.step, first.error, first.busy], ["ready", null, false]);
    assert.deepEqual(android.asked, ["hub", "hub again"]);
  },

  "opened again on another port with another key: same queue, same position": async () => {
    const tracks = library(4);
    writeJson(QUEUE, { version: 1, tracks: tracks.slice(0, 3), currentIndex: 1, updatedAt: Date.now() - 60_000 });
    writeJson(POSITION, { relPath: tracks[1].rel_path, time: 12, updatedAt: Date.now() - 60_000 });
    const hub = ownHub({ tracks, root: MUSIC });
    phone({ access: "all" });
    assert.equal(await (await start()).open(), true);
    const { player } = await app();
    assert.equal(player.current.title, "Song 2");
    assert.equal(player.currentTime, 12);
    void player.toggle();
    await tick(1000);
    assert.ok(sounding().src.startsWith(`${ORIGIN}/`), sounding().src);
    assert.ok(hub.calls.length > 0);
    assert.equal(readJson(QUEUE).tracks.length, 3, "kept under the same name as before");
    nothingKept();
  },

  "the queue left with the shell: files and covers, without what cannot be played": async () => {
    const tracks = [song(1), named(2, "wma"), song(3), song(4)];
    const hub = ownHub({ tracks, root: MUSIC });
    const android = phone({ access: "all" });
    document.createElement = () => ({ canPlayType: (mime) => (/wma/.test(mime) ? "" : "probably") });
    await (await start()).open();
    const { player } = await app();
    player.playSequence(tracks, 2);
    await tick(1000);
    assert.deepEqual(android.queue.tracks.map((t) => t.file), [1, 3, 4].map((n) => `${MUSIC}/${song(n).rel_path}`));
    assert.equal(android.queue.index, 1, "the one that plays, counted among those left");
    assert.deepEqual(android.queue.tracks.map((t) => t.cover), ["/covers/1.jpg", "/covers/3.jpg", "/covers/4.jpg"]);
    assert.equal(android.update.artworkFile, "/covers/3.jpg");
    const told = JSON.stringify([android.queue, android.update]);
    assert.ok(!told.includes(KEY) && !told.includes("http"), told);
    await player.next();
    await tick(1000);
    assert.equal(android.queue.index, 2);
    assert.equal(hub.asked.length, 1, "asked once");
  },

  "a format found out while playing: said once, skipped, and left out of a shuffle": async () => {
    const tracks = [named(1, "m4a"), song(2), song(3)];
    ownHub({ tracks, root: MUSIC });
    phone({ access: "all" });
    await (await start()).open();
    const { player } = await app();
    const { unplayable } = await import("./unplayable.svelte.ts");
    const { toasts } = await import("../toasts.svelte.ts");
    const said = [];
    const error = toasts.error.bind(toasts);
    toasts.error = (text, ...rest) => { said.push(text); return error(text, ...rest); };
    player.playSequence(tracks, 0);
    await tick(500);
    assert.equal(unplayable.has(tracks[0].rel_path), false);
    breaks("00001", 4);
    await tick(3000);
    assert.equal(player.current.title, "Song 2");
    assert.equal(unplayable.has(tracks[0].rel_path), true);
    assert.equal(player.isLeftOut(tracks[0]), true);
    assert.equal(player.isLeftOut(tracks[1]), false);
    assert.ok(!FakeAudio.requested.some((src) => src.includes("/transcode/")), "nobody converts it here");
    assert.deepEqual(said.map((m) => /lite\.player\.unplayable|Song 1/.test(m)), [true], said.join("\n"));
  },

  "many files gone at once: kept until somebody says they are really gone": async () => {
    const hub = ownHub({ root: MUSIC });
    phone({ access: "all" });
    await (await start()).open();
    const { session } = await app();
    const { phoneStorage } = await import("./storage.svelte.ts");
    const report = { scannedFiles: 10, indexedTracks: 0, removedTracks: 0, missingTracks: 32, pruneSkipped: "…" };
    hub.extra = (_method, path) => (path === "/api/v1/library/scan" ? report : undefined);
    const look = async () => {
      void session.refreshAll({ rescan: true });
      await tick(2000);
      return phoneStorage.lost;
    };
    assert.deepEqual(await look(), { tracks: 32, empty: false });
    report.scannedFiles = 0;
    assert.deepEqual(await look(), { tracks: 32, empty: true });
    delete report.pruneSkipped;
    assert.equal(await look(), null);
  },

  "a look asked for while the card is out: nobody scans, and nothing is said to be done": async () => {
    const root = `${CARD.path}/Music`;
    const hub = ownHub({ root });
    const android = phone({ access: "all", roots: [PHONE, CARD] });
    await (await start()).open();
    const { session } = await app();
    const { toasts } = await import("../toasts.svelte.ts");
    const failed = { status: 500, body: { ok: false, error: "disk I/O error" } };
    const answer = hub.handle.bind(hub);
    let scans = 0;
    hub.handle = (...args) =>
      args[1].pathname === "/api/v1/library/scan" ? (scans++, failed) : answer(...args);
    const look = async () => {
      void session.refreshAll({ rescan: true, notify: true });
      await tick(2000);
      const shown = toasts.items.map((x) => `${x.tone}: ${x.message}`);
      await tick(20_000);
      return shown;
    };
    assert.deepEqual(await look(), ["error: core.refresh.scanFailed"]);
    assert.equal(scans, 1);
    hub.gone = true;
    android.roots = [PHONE];
    const { t } = await import("../i18n.svelte.ts");
    assert.deepEqual(await look(), [`error: ${t("lite.player.outOfReach")}`]);
    assert.equal(scans, 1);
  },

  "a music folder that was gone and is there again: a look finds it": async () => {
    const hub = ownHub({ root: MUSIC });
    phone({ access: "all" });
    await (await start()).open();
    const { session } = await app();
    const { phoneStorage } = await import("./storage.svelte.ts");
    const look = async () => {
      const before = hub.count("POST /api/v1/library/scan");
      void session.refreshAll({ rescan: true, notify: true });
      await tick(20_000);
      return [phoneStorage.problem, hub.count("POST /api/v1/library/scan") - before];
    };
    hub.gone = true;
    assert.deepEqual(await look(), ["folder", 0]);
    assert.deepEqual(await look(), ["folder", 0]);
    hub.gone = false;
    assert.deepEqual(await look(), [null, 1]);
  },

  "the card is taken out: playback stops there, and the queue waits": async () => {
    const root = `${CARD.path}/Music`;
    const hub = ownHub({ root });
    const android = phone({ access: "all", roots: [PHONE, CARD] });
    await (await start()).open();
    const { player } = await app();
    const { phoneStorage } = await import("./storage.svelte.ts");
    player.playSequence(library(4), 1);
    await tick(500);
    assert.equal(player.playing, true);
    assert.equal(phoneStorage.problem, null);
    hub.gone = true;
    android.roots = [PHONE];
    breaks("00002", 2);
    await tick(20_000);
    assert.equal(phoneStorage.problem, "card");
    assert.equal(player.playing, false);
    assert.equal(player.current.title, "Song 2", "not run through the queue");
    // Back in: the hub looks at the folder again, and play goes on.
    hub.gone = false;
    android.roots = [PHONE, CARD];
    android.tell();
    await tick(1000);
    assert.equal(phoneStorage.problem, null);
    assert.equal(hub.root, root);
    void player.toggle();
    await tick(1000);
    assert.equal(player.playing, true);
  },
};

await eachInItsOwnApp(import.meta.url, scenarios);
