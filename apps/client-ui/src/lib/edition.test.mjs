import assert from "node:assert/strict";
import { test } from "node:test";
import { edition, editionOf } from "./edition.ts";

test("without the bridge of LITE nothing changes: every other client offers all it did", () => {
  assert.deepEqual(edition, editionOf(false));
  const { lite, musicFolder, podcastSetup, ...rest } = edition;
  assert.deepEqual([lite, musicFolder, podcastSetup], [false, false, false]);
  assert.ok(Object.values(rest).every((v) => v === true), JSON.stringify(rest));
});

test("LITE: no other hub, no other people, nothing that needs a computer's tools", () => {
  const { lite, musicFolder, podcastSetup, ...rest } = editionOf(true);
  assert.deepEqual([lite, musicFolder, podcastSetup], [true, true, true]);
  assert.ok(Object.values(rest).every((v) => v === false), JSON.stringify(rest));
});
