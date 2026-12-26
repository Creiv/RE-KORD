/**
 * Height of the track rows (per device): normalisation, attribute, storage.
 *
 * Run with `pnpm test` (node --experimental-strip-types).
 */
import assert from "node:assert/strict";
import { beforeEach, describe, test } from "node:test";

const store = new Map();
globalThis.localStorage = {
  getItem: (k) => (store.has(k) ? store.get(k) : null),
  setItem: (k, v) => store.set(k, String(v)),
  removeItem: (k) => store.delete(k),
};

const { applyRowDensity, loadRowDensity, normalizeRowDensity, ROW_DENSITY_ATTR, saveRowDensity } =
  await import("./rowDensity.ts");

function fakeRoot() {
  const attrs = new Map();
  return {
    attrs,
    setAttribute: (k, v) => attrs.set(k, v),
    removeAttribute: (k) => attrs.delete(k),
  };
}

describe("row density", () => {
  beforeEach(() => store.clear());

  test("anything but compact is the built-in look", () => {
    assert.equal(normalizeRowDensity("compact"), "compact");
    for (const raw of [null, undefined, "", "normal", "tiny", 3, {}]) {
      assert.equal(normalizeRowDensity(raw), "normal");
    }
    assert.equal(loadRowDensity(), "normal");
  });

  test("the choice is kept, and the default leaves nothing behind", () => {
    saveRowDensity("compact");
    assert.equal(loadRowDensity(), "compact");
    saveRowDensity("normal");
    assert.equal(loadRowDensity(), "normal");
    assert.equal(store.size, 0);
  });

  test("the page carries the attribute only while compact", () => {
    const root = fakeRoot();
    applyRowDensity("compact", root);
    assert.equal(root.attrs.get(ROW_DENSITY_ATTR), "compact");
    applyRowDensity("normal", root);
    assert.equal(root.attrs.has(ROW_DENSITY_ATTR), false);
  });

  test("a storage that refuses does not stop the page", () => {
    const real = globalThis.localStorage;
    const refuse = () => {
      throw new Error("denied");
    };
    globalThis.localStorage = { getItem: refuse, setItem: refuse, removeItem: refuse };
    try {
      assert.equal(loadRowDensity(), "normal");
      assert.doesNotThrow(() => saveRowDensity("compact"));
    } finally {
      globalThis.localStorage = real;
    }
  });
});
