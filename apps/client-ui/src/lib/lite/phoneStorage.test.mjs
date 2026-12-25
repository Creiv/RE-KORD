import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  folderChoices,
  grantsInSettings,
  parseStorage,
  placeOf,
  rootOf,
  storageProblem,
  writeLock,
} from "./phoneStorage.ts";

const PHONE = { path: "/storage/emulated/0", label: "Memoria condivisa interna", removable: false };
const CARD = { path: "/storage/1A2B-3C4D", label: "Scheda SD SanDisk", removable: true };
const storage = (over = {}) => ({ access: "all", sdk: 34, roots: [PHONE], ...over });

describe("what the bridge says", () => {
  test("the text of state() and the detail of the event are read alike", () => {
    const said = { access: "listen", sdk: 33, roots: [{ ...PHONE, path: `${PHONE.path}/` }] };
    const want = { storage: { access: "listen", sdk: 33, roots: [PHONE] }, picked: null };
    assert.deepEqual(parseStorage(JSON.stringify(said)), want);
    assert.deepEqual(parseStorage(said), want);
  });

  test("an answer of the folder picker comes along", () => {
    const { picked } = parseStorage({ access: "all", sdk: 30, roots: [], picked: { path: "/storage/emulated/0/Musica" } });
    assert.deepEqual(picked, { path: "/storage/emulated/0/Musica" });
    assert.deepEqual(parseStorage({ picked: { error: "not_local" } }).picked, { error: "not_local" });
  });

  test("whatever cannot be read is no access, never a broken page", () => {
    for (const raw of ["", "{", null, undefined, 7, "null", { access: "ALL", roots: "x" }]) {
      const { storage: s, picked } = parseStorage(raw);
      assert.equal(s.access, "none");
      assert.deepEqual(s.roots, []);
      assert.equal(picked, null);
    }
  });
});

describe("folders", () => {
  test("Music on the phone is proposed first; Download and the whole of it need no picker", () => {
    assert.deepEqual(folderChoices([PHONE, CARD]), [
      "/storage/emulated/0/Music",
      "/storage/emulated/0/Download",
      "/storage/emulated/0",
      "/storage/1A2B-3C4D/Music",
      "/storage/1A2B-3C4D",
    ]);
    assert.deepEqual(folderChoices([]), []);
  });

  test("a path is said as a place and a folder", () => {
    const roots = [PHONE, CARD];
    assert.deepEqual(placeOf("/storage/emulated/0/Music/Rock", roots), { place: "phone", label: "", folder: "Music/Rock" });
    assert.deepEqual(placeOf("/storage/emulated/0", roots), { place: "phone", label: "", folder: "" });
    assert.deepEqual(placeOf("/storage/1A2B-3C4D/Music/", roots), { place: "card", label: "Scheda SD SanDisk", folder: "Music" });
    // The card is out: nobody knows its name any more.
    assert.deepEqual(placeOf("/storage/1A2B-3C4D/Music", [PHONE]), { place: "card", label: "", folder: "Music" });
    assert.deepEqual(placeOf("/storage/emulated/10/Music", [PHONE]), { place: "phone", label: "", folder: "Music" });
  });

  test("a card whose name starts like another is not the same card", () => {
    assert.equal(rootOf("/storage/1A2B-3C4D-X/Music", [PHONE, CARD]), null);
    assert.equal(rootOf("/storage/1A2B-3C4D", [PHONE, CARD]), CARD);
  });
});

describe("what keeps from writing", () => {
  test("a card that no app can write on is not a matter of access", () => {
    const card = { ...CARD, readOnly: true };
    const old = parseStorage({ access: "all", sdk: 28, roots: [PHONE, card] }).storage;
    assert.deepEqual(old.roots, [PHONE, card]);
    assert.equal(writeLock(old, `${CARD.path}/Music`), "card");
    assert.equal(writeLock({ ...old, access: "listen" }, `${CARD.path}/Music`), "card");
    assert.equal(writeLock(old, `${PHONE.path}/Music`), null);
  });

  test("elsewhere it is the access", () => {
    assert.equal(writeLock(storage({ access: "listen" }), `${PHONE.path}/Music`), "access");
    assert.equal(writeLock(storage({ roots: [PHONE, CARD] }), `${CARD.path}/Music`), null);
    assert.equal(writeLock(storage(), null), null);
  });
});

describe("what keeps the music away", () => {
  test("all is well, also when only listening", () => {
    assert.equal(storageProblem(storage(), "/storage/emulated/0/Music", false), null);
    assert.equal(storageProblem(storage({ access: "listen" }), "/storage/emulated/0/Music", false), null);
  });

  test("access taken back comes before anything else", () => {
    assert.equal(storageProblem(storage({ access: "none", roots: [] }), "/storage/1A2B-3C4D/Music", true), "access");
  });

  test("a card that is out is not a folder that disappeared", () => {
    assert.equal(storageProblem(storage(), "/storage/1A2B-3C4D/Music", true), "card");
    assert.equal(storageProblem(storage(), "/storage/1A2B-3C4D/Music", false), "card");
    assert.equal(storageProblem(storage({ roots: [PHONE, CARD] }), "/storage/1A2B-3C4D/Music", false), null);
    assert.equal(storageProblem(storage({ roots: [PHONE, CARD] }), "/storage/1A2B-3C4D/Music", true), "folder");
  });

  test("a folder renamed on the phone", () => {
    assert.equal(storageProblem(storage(), "/storage/emulated/0/Musica", true), "folder");
  });

  test("before a folder is chosen only the access can be missing", () => {
    assert.equal(storageProblem(storage(), null, false), null);
    assert.equal(storageProblem(storage({ access: "none" }), null, false), "access");
  });
});

test("from Android 11 on the access to all files is given in the system settings", () => {
  assert.equal(grantsInSettings(storage({ sdk: 30 })), true);
  assert.equal(grantsInSettings(storage({ sdk: 29 })), false);
});
