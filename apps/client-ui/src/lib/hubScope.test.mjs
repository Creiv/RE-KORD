/** Which local data a hub gets: by the id it declares, by address without one. */
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { otherTabWrites, readJson, storage } from "../../test-client-harness.mjs";

const { hubScope, localAccountId, noteHub } = await import("./hubScope.ts");
const { setServerBaseUrl } = await import("./config.ts");

const [A, B, C] = ["1", "2", "3"].map((c) => c.repeat(32));
const LAN = "http://192.168.1.2:7420";
const TUNNEL = "https://music.example";
const OTHER = "http://192.168.1.9:7420";
/** Straight to a hub that says it is `id`. */
const go = (base, id = null) => (noteHub(base, id), setServerBaseUrl(base), hubScope());

beforeEach(() => {
  storage.clear();
  otherTabWrites("rekord.next.hubs", null);
  setServerBaseUrl(LAN);
});

test("the first hub has no suffix, before and after it says who it is", () => {
  assert.equal(hubScope(), "");
  assert.equal(localAccountId("default"), "default");
  assert.equal(go(LAN, A), "");
  assert.deepEqual(readJson("rekord.next.hubs"), [{ scope: "", id: A, origins: [LAN] }]);
});

test("another hub gets its own, the same one at another address does not", () => {
  go(LAN, A);
  assert.equal(go(OTHER, B), "h2");
  assert.equal(localAccountId("default"), "default@h2");
  assert.equal(go(TUNNEL, A), "");
  assert.equal(go(LAN, null), "", "without its id (access key missing) the address is enough");
  assert.equal(go("HTTP://192.168.1.9:7420/", null), "h2");
});

test("a known hub under an address first used without knowing it", () => {
  go(LAN, A);
  assert.equal(go(TUNNEL), "h2");
  assert.equal(go(TUNNEL, A), "");
  assert.equal(readJson("rekord.next.hubs").length, 1, "nothing was kept for it: forgotten");
  // With data left there the suffix is not given to someone else.
  assert.equal(go(OTHER), "h2");
  storage.setItem("rekord.next.userPrefs.default@h2", "{}");
  go(OTHER, A);
  assert.equal(go("http://192.168.1.77:7420", B), "h3");
});

test("another machine takes the address of a hub, which keeps its data", () => {
  go(LAN, A);
  assert.equal(go(LAN, C), "h2");
  assert.equal(go(TUNNEL, A), "");
  assert.equal(go(LAN), "h2");
});

test("what another tab learns counts here too", () => {
  go(LAN, A);
  otherTabWrites(
    "rekord.next.hubs",
    JSON.stringify([{ scope: "", id: A, origins: [] }, { scope: "h2", id: B, origins: [LAN] }]),
  );
  assert.equal(hubScope(), "h2");
  otherTabWrites("rekord.next.hubs", "not json");
  assert.equal(hubScope(), "");
});

test("in a native app with no hub chosen yet, its own page is not a hub", () => {
  window.__TAURI_INTERNALS__ = {};
  try {
    setServerBaseUrl("");
    assert.equal(hubScope(), "");
    assert.equal(readJson("rekord.next.hubs"), null);
    assert.equal(go(LAN, A), "", "the first real one keeps what is there");
  } finally {
    delete window.__TAURI_INTERNALS__;
  }
});
