/** What the panel does with the hub's events: the real store, a stand-in hub. */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { hub, setVisible, stream, tick } from "../../test-admin-store.mjs";

const { admin } = await import("./admin.svelte.ts");

const tunnel = (status, publicUrl = null, error = null) => ({
  status, publicUrl, error, bind: "0.0.0.0:7420", cloudflaredAvailable: true, startedAt: null,
});
const work = (active, scanning = false) => {
  hub.answers["/library/stats"] = { track_count: 12, scanning };
  hub.answers["/diagnostics"] = { jobs: { active }, scanning, library: {} };
};
const URL_UP = "https://one-two.trycloudflare.com";

beforeEach(async () => {
  // Whatever the test before left running ends here.
  work(0);
  Object.assign(hub.answers, {
    "/health": { service: "RE-KORD", version: "6.0.0", accessKey: "off" },
    "/library/path": { music_root: "/music" },
    "/library/layout": {}, "/library/watch": {}, "/library/embedded": {},
    "/system/machine-access": { canManageMachine: true },
    "/activity-log": { entries: [] },
    "/jobs": [],
    "/system/power": {}, "/system/access-key": {},
    "/accounts": { accounts: [], defaultAccountId: "default" },
    "/remote-access": tunnel("stopped"),
    "/remote-access/start": tunnel("starting"),
  });
  setVisible(true);
  stream.send("hello");
  admin.stopPolling();
  await admin.show("network");
  await tick(20_000);
  await admin.show("status");
  hub.asked.length = 0;
});

test("the tunnel's address appears by itself", async () => {
  await admin.show("network");
  await admin.remoteStart();
  assert.equal(admin.remote.status, "starting");
  assert.equal(admin.message, "Tunnel starting…");
  hub.answers["/remote-access"] = tunnel("running", URL_UP);
  stream.send("remoteAccess", { status: "running" });
  await tick(1000);
  assert.equal(admin.remote.publicUrl, URL_UP);
  assert.equal(admin.message, `Tunnel running: ${URL_UP}`);
});

test("a tunnel that fails, or falls later, is shown", async () => {
  await admin.show("network");
  await admin.remoteStart();
  hub.answers["/remote-access"] = tunnel("error", null, "refused");
  stream.send("remoteAccess", { status: "error" });
  await tick(1000);
  assert.equal(admin.remote.error, "refused");
  assert.equal(admin.message, "", "no longer starting");

  hub.answers["/remote-access"] = tunnel("running", URL_UP);
  stream.send("remoteAccess", { status: "running" });
  await tick(1000);
  assert.equal(admin.message, "", "started from elsewhere: shown, not announced");
  // It falls while the page is in the background: no event reaches it.
  setVisible(false);
  hub.answers["/remote-access"] = tunnel("error", null, "lost");
  await tick(5000);
  setVisible(true);
  stream.send("hello");
  await tick(1000);
  assert.equal(admin.remote.error, "lost");
});

test("without the stream a starting tunnel is asked for, and only that one", async () => {
  await admin.show("network");
  stream.drop();
  hub.asked.length = 0;
  await tick(10_000);
  assert.deepEqual(hub.asked, []);
  hub.answers["/remote-access"] = tunnel("starting");
  await admin.remoteStart();
  await tick(5000);
  assert.deepEqual(hub.asked, [
    "POST /remote-access/start", "GET /remote-access", "GET /remote-access",
  ]);
  hub.answers["/remote-access"] = tunnel("running", URL_UP);
  await tick(2500);
  assert.equal(admin.remote.publicUrl, URL_UP);
  hub.asked.length = 0;
  await tick(10_000);
  assert.deepEqual(hub.asked, []);
});

test("an event does not wipe the result on screen", async () => {
  await admin.show("library");
  admin.notify("Layout saved.");
  stream.send("jobs");
  stream.send("library", { indexEpoch: 8 });
  await tick(5000);
  assert.equal(admin.message, "Layout saved.");
});

test("the end of the work started here is still announced", async () => {
  await admin.show("library");
  work(1);
  hub.answers["/library/embedded/reread"] = {};
  await admin.rereadEmbedded();
  stream.send("jobs");
  await tick(5000);
  assert.notEqual(admin.message, "Library ready: 12 tracks.");
  work(0);
  stream.send("jobs");
  await tick(5000);
  assert.equal(admin.message, "Library ready: 12 tracks.");
});

test("a job that reports progress costs no more than the polling of before", async () => {
  await admin.show("status");
  work(1);
  hub.asked.length = 0;
  // The hub lets out one event every 400 ms.
  for (let ms = 0; ms < 30_000; ms += 400) {
    stream.send("jobs");
    await tick(400);
  }
  // 20 rounds in 30 s, statistics and diagnostics each.
  assert.ok(hub.asked.length <= 42, `${hub.asked.length} requests`);
  assert.ok(hub.asked.length >= 30, `${hub.asked.length} requests`);
  // The last event counts too.
  work(0);
  stream.send("jobs");
  await tick(2000);
  assert.equal(admin.diagnostics.jobs.active, 0);
});

test("only what the open section shows is asked for", async () => {
  await admin.show("accounts");
  hub.asked.length = 0;
  hub.answers["/library/stats"] = { track_count: 13, scanning: false };
  stream.send("library");
  await tick(5000);
  assert.deepEqual(hub.asked, []);
  // The numbers are read again when they come back on screen.
  await admin.show("status");
  assert.equal(admin.stats.track_count, 13);

  await admin.show("jobs");
  hub.asked.length = 0;
  stream.send("jobs");
  await tick(1000);
  assert.deepEqual(hub.asked, ["GET /jobs"]);
});
