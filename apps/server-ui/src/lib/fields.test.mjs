import assert from "node:assert/strict";
import { test } from "node:test";
import { inRange, showSaved } from "./fields.ts";

test("a switch the hub refused goes back to the saved value", async () => {
  const box = { checked: true };
  let saved = false;
  await showSaved(box, Promise.resolve(), () => saved);
  assert.equal(box.checked, false);
  box.checked = true;
  await showSaved(box, Promise.resolve().then(() => (saved = true)), () => saved);
  assert.equal(box.checked, true, "read after the save, not before");
});

test("a list goes back too, and nothing saved leaves the control alone", async () => {
  const select = { value: "flat" };
  await showSaved(select, Promise.resolve(), () => "tags");
  assert.equal(select.value, "tags");
  await showSaved(select, Promise.resolve(), () => 5);
  assert.equal(select.value, "5");
  await showSaved(select, Promise.resolve(), () => undefined);
  assert.equal(select.value, "5");
});

test("an empty number field sends nothing, the others stay in the limits", () => {
  assert.equal(inRange(null, 1, 120), null);
  assert.equal(inRange(undefined, 1, 120), null);
  assert.equal(inRange(Number.NaN, 1, 120), null);
  assert.equal(inRange(0, 1, 120), 1);
  assert.equal(inRange(-5, 1, 120), 1);
  assert.equal(inRange(500, 1, 120), 120);
  assert.equal(inRange(10.4, 1, 120), 10);
});
