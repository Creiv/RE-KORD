import assert from "node:assert/strict";
import test from "node:test";
import { changedBoxes, savedAlbumPatch, savedTrackPatch } from "./metaEdits.ts";

test("an editor sends the boxes that changed, empty for the ones emptied", () => {
  const first = { title: "One", genre: "Rock; Pop", releaseDate: "", label: "Lab" };
  assert.deepEqual(changedBoxes(first, { ...first }), {});
  assert.deepEqual(
    changedBoxes(first, { title: " One ", genre: "", releaseDate: "", label: "  " }),
    { genre: "", label: "" },
  );
  assert.deepEqual(changedBoxes(first, { ...first, title: " Two" }), { title: "Two" });
});

test("a saved track reaches the lists as the hub has it", () => {
  const saved = {
    id: 1,
    rel_path: "a.mp3",
    title: "File title",
    genres: [],
    lyrics: "words",
    lyrics_kind: "plain",
  };
  // Emptied title and genre: the file's title, and no genre at all.
  assert.deepEqual(savedTrackPatch({ title: "", genre: "" }, saved), {
    id: 1,
    rel_path: "a.mp3",
    title: "File title",
    genre: null,
    genres: [],
    release_date: null,
    lyrics_kind: "plain",
  });
  const { lyrics: _, ...without } = saved;
  const emptied = savedTrackPatch({ lyrics: "" }, { ...without, lyrics_kind: "off" });
  assert.equal(emptied.lyrics, null);
  assert.equal(emptied.lyrics_kind, "off");
  assert.equal(savedTrackPatch({ lyrics: "words" }, saved).lyrics, "words");
});

test("a hub before 6.0 keeps what was emptied", () => {
  assert.deepEqual(
    savedTrackPatch({ title: "Typed", genre: "", lyrics: "", releaseDate: "2001-02-03" }, undefined),
    { title: "Typed", release_date: "2001-02-03" },
  );
  assert.deepEqual(savedTrackPatch({ genre: "R&B; Rock", lyrics: "la" }, undefined), {
    genre: "R&B; Rock",
    genres: ["R&B", "Rock"],
    lyrics: "la",
  });
  assert.deepEqual(savedAlbumPatch({ title: "", label: "Lab", country: "" }, undefined), {
    label: "Lab",
    has_album_meta: true,
  });
});

test("an album field that was emptied is gone from its page", () => {
  const saved = { id: 4, name: "Folder", country: "IT", genres: [] };
  assert.deepEqual(savedAlbumPatch({ title: "", label: "" }, saved), {
    id: 4,
    name: "Folder",
    release_date: null,
    genre: null,
    genres: [],
    label: null,
    country: "IT",
  });
});
