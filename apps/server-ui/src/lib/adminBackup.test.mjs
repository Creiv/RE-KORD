/** Backups have no size limit: what moves them must not give up on a timer. */
import assert from "node:assert/strict";
import { test } from "node:test";
import { hub, tick } from "../../test-admin-store.mjs";

const { admin } = await import("./admin.svelte.ts");

test("a backup that takes half an hour to go up is still restored", async () => {
  Object.assign(hub.answers, {
    "/health": { service: "RE-KORD", version: "6.0.0", accessKey: "off" },
    "/library/stats": { track_count: 12, scanning: false },
    "/library/path": { music_root: "/music" },
    "/system/machine-access": { canManageMachine: true },
    "/diagnostics": { jobs: { active: 0 }, scanning: false, library: {} },
    "/activity-log": { entries: [] },
    "/backup/kord-restore": { version: 3, scanned_tracks: 12, favorites: 1, playlists: 0 },
  });
  const answerAtOnce = globalThis.fetch;
  globalThis.fetch = async (path, init) => {
    if (String(path).includes("kord-restore")) {
      await new Promise((resolve, reject) => {
        setTimeout(resolve, 30 * 60_000);
        init.signal.addEventListener("abort", () => reject(new Error("given up")));
      });
    }
    return answerAtOnce(path, init);
  };
  const done = admin.restoreBackup(new File(["PK"], "backup.zip"));
  await tick(31 * 60_000);
  await done;
  globalThis.fetch = answerAtOnce;
  assert.equal(admin.error, "");
  assert.match(admin.message, /12 tracks/);
});
