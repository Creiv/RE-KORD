import assert from "node:assert/strict";
import { test } from "node:test";
import "../../../test-client-harness.mjs";

const { feedAddress } = await import("./podcastSetup.ts");

test("an address typed by hand gets its https", () => {
  assert.deepEqual(feedAddress("  example.org/feed.xml "), { url: "https://example.org/feed.xml" });
  assert.deepEqual(feedAddress("//example.org/feed"), { url: "https://example.org/feed" });
  assert.deepEqual(feedAddress("http://radio.example:8000/live"), { url: "http://radio.example:8000/live" });
});

test("nothing typed, and YouTube, are said before asking anybody", () => {
  assert.deepEqual(feedAddress("   "), { problem: "empty" });
  for (const url of ["youtube.com/@x", "https://www.youtube.com/playlist?list=1", "https://youtu.be/abc", "m.YouTube.com/c/x"]) {
    assert.deepEqual(feedAddress(url), { problem: "youtube" }, url);
  }
  assert.deepEqual(feedAddress("notyoutube.com/feed"), { url: "https://notyoutube.com/feed" });
});
