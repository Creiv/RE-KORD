/**
 * The account state between this device and the hub, on the real session store
 * with a fake hub that announces every change before it answers, like the real
 * one:
 * - a push that comes back as an event is not read again from the hub;
 * - what another device changed meanwhile is.
 */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { FakeHub, tick } from "../../test-client-harness.mjs";

const hub = new FakeHub(location.origin, { accounts: { default: [] } });
const { session } = await import("./session.svelte.ts");
const { loadUserPrefs, patchUserPrefs } = await import("./userPrefs.ts");
session.bindPlayer();
session.bindWindow();
void session.bootstrap();
await tick(1000);
assert.equal(session.userStateHydrated, true);

/** One more play of `path`, as the player counts it. */
const play = (path) => {
  const { playCounts } = loadUserPrefs();
  patchUserPrefs({ playCounts: { ...playCounts, [path]: (playCounts[path] ?? 0) + 1 } });
};
const PATCH = "PATCH /api/v1/user-state";
const GET = "GET /api/v1/user-state";

beforeEach(async () => {
  hub.delay = () => 0;
  await tick(20_000);
  hub.calls = [];
});

for (const wait of [0, 200]) {
  test(`own plays are pushed once each and never read back (answer after ${wait} ms)`, async () => {
    hub.delay = (path, method) => (method === "PATCH" ? wait : 0);
    for (let i = 0; i < 5; i++) {
      play("a.mp3");
      await tick(1000);
    }
    assert.equal(hub.count(PATCH), 5);
    assert.equal(hub.count(GET), 0);
    assert.equal(hub.state().playCounts["a.mp3"], loadUserPrefs().playCounts["a.mp3"]);
  });
}

test("a change from another device is read", async () => {
  hub.write("default", { playCounts: { ...hub.state().playCounts, "b.mp3": 4 } });
  await tick(500);
  assert.equal(hub.count(GET), 1);
  assert.equal(loadUserPrefs().playCounts["b.mp3"], 4);
});

test("a change from another device right after this one's push is read once that push is over", async () => {
  hub.delay = (path, method) => (method === "PATCH" ? 300 : 0);
  play("a.mp3");
  await tick(500);
  assert.equal(hub.count(PATCH), 1);
  // Our push is written, its answer still travels: the other device writes now.
  hub.write("default", { playCounts: { ...hub.state().playCounts, "c.mp3": 2 } });
  await tick(2000);
  assert.equal(hub.count(GET), 1);
  assert.equal(loadUserPrefs().playCounts["c.mp3"], 2);
  assert.equal(hub.count(PATCH), 1);
});

test("a change from another device just before the push is merged by the conflict answer", async () => {
  play("a.mp3");
  const mine = loadUserPrefs().playCounts["a.mp3"];
  const events = hub.publish;
  hub.publish = () => {};
  hub.write("default", { playCounts: { ...hub.state().playCounts, "d.mp3": 7 } });
  hub.publish = events;
  await tick(1500);
  assert.equal(loadUserPrefs().playCounts["d.mp3"], 7);
  assert.equal(hub.state().playCounts["a.mp3"], mine);
  assert.equal(hub.count(GET), 0);
});
