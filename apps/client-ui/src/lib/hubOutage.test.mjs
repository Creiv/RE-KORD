/**
 * The hub away, on the real session store: a tunnel that answers for it counts
 * as "unreachable", an app used before opens anyway, and everything comes back
 * by itself with the hub.
 */
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHub, song, tick } from "../../test-client-harness.mjs";

const hub = new FakeHub(location.origin, { accounts: { default: [song(1), song(2)] } });
const { session } = await import("./session.svelte.ts");
const { api } = await import("./api.ts");
const { request } = await import("./api/http.ts");
const { setSelectedAccountId } = await import("./account.ts");
const { connectGate } = await import("./connect.svelte.ts");
session.bindPlayer();
session.bindWindow();

test("the page of a hub that is off asks for an address only to who never used it", async () => {
  const opened = async () => {
    void connectGate.decideOnStart();
    await tick(4000);
    return connectGate.phase;
  };
  hub.gateway = 530;
  assert.equal(await opened(), "connect");
  setSelectedAccountId("default");
  assert.equal(await opened(), "app");
  hub.gateway = 0;
  hub.down = true;
  assert.equal(await opened(), "app");
  hub.down = false;
  // Answering, but not a hub: the address is worth asking about.
  hub.gateway = 404;
  assert.equal(await opened(), "connect");
  hub.gateway = 0;
});

let booted = false;
for (const status of [530, 522, 502]) {
  const how = booted ? "while in use" : "at start";
  test(`a tunnel answering ${status} for a hub that is off (${how}): waiting, then back by itself`, async () => {
    hub.gateway = status;
    if (how === "at start") void session.bootstrap();
    else {
      const message = await api.stats().catch((e) => e.message);
      // (No tables here: a text is its key.) Never the proxy's own page.
      assert.equal(message, "core.api.unreachableStatus");
    }
    await tick(500);
    assert.equal(session.hubOffline, true);
    assert.equal(session.status, "offline");
    hub.gateway = 0;
    await tick(60_000);
    assert.equal(session.hubOffline, false);
    assert.equal(session.catalogTracks.length, 2);
  });
  booted = true;
}

test("a hub that says a site does not answer is there: nothing is reloaded", async () => {
  const answer = hub.handle.bind(hub);
  const error = { ok: false, error: "upstream_unavailable", message: "dns error" };
  hub.handle = (method, url, ...rest) =>
    url.pathname.startsWith("/api/v1/podcasts/")
      ? { status: Number(url.pathname.split("/").at(-1)), body: error }
      : answer(method, url, ...rest);
  for (const status of [502, 503, 504]) {
    const before = hub.calls.length;
    const said = await request(`/api/v1/podcasts/${status}`).catch((e) => e);
    assert.equal(said.status, status);
    assert.equal(said.offline, false);
    await tick(5000);
    assert.equal(session.hubOffline, false, String(status));
    assert.equal(hub.calls.length, before + 1, "asked once, and nothing else");
  }
  hub.handle = answer;
});

// Last: the page left open while the hub is updated is the old one, and the files of
// the sections it has not opened yet are gone.
test("a hub that comes back updated: the open page offers to reload at once", async () => {
  const { compat, watchHubCompat } = await import("./platform/compatState.svelte.ts");
  const stop = watchHubCompat();
  await tick(1000);
  assert.equal(compat.visible, false);
  // Away for long enough to be missed.
  hub.down = true;
  await api.stats().catch(() => {});
  assert.equal(session.hubOffline, true);
  hub.version = "99.0.0";
  hub.down = false;
  await tick(60_000);
  assert.equal(session.hubOffline, false);
  assert.deepEqual({ ...compat.verdict }, { kind: "reload", hubVersion: "99.0.0" });
  assert.equal(compat.visible, true);
  // Restarted before anyone asked it anything: only the event stream knows.
  hub.version = "99.1.0";
  const asked = hub.count("GET /api/v1/health");
  hub.publish("hello", { version: hub.version });
  await tick(100);
  assert.equal(compat.verdict.hubVersion, "99.1.0");
  assert.equal(hub.count("GET /api/v1/health"), asked + 1);
  // The same hub saying hello again (back in view, a drop of the network): no request.
  hub.publish("hello", { version: hub.version });
  await tick(100);
  assert.equal(hub.count("GET /api/v1/health"), asked + 1);
  stop();
});
