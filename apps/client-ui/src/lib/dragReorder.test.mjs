/**
 * Dragging a row near the edge of the page, and the focus of a row moved with the
 * arrow keys. The page is the little of it that the module asks for.
 */
import assert from "node:assert/strict";
import { test } from "node:test";

const ROW_PX = 50;

class El {
  constructor(parentElement = null) {
    this.parentElement = parentElement;
    this.style = {};
    this.classList = { add() {}, remove() {} };
    this.on = {};
  }
  addEventListener(type, fn) {
    this.on[type] = fn;
  }
  removeEventListener(type) {
    delete this.on[type];
  }
  hasPointerCapture() {
    return false;
  }
  setPointerCapture() {}
}
globalThis.HTMLElement = El;
globalThis.document = Object.assign(new El(), { activeElement: null });
globalThis.getComputedStyle = (el) => ({ overflow: "", overflowY: el.overflowY ?? "" });
let frames = [];
globalThis.requestAnimationFrame = (fn) => frames.push(fn);
globalThis.cancelAnimationFrame = () => (frames = []);
const frame = () => frames.splice(0).forEach((fn) => fn());

const { dragReorder, keepGripFocus } = await import("./dragReorder.ts");

/** `count` rows of 50px in a page 500px high that scrolls. */
function page(count) {
  const scroller = Object.assign(new El(), {
    overflowY: "auto",
    clientHeight: 500,
    scrollHeight: count * ROW_PX,
    scrollTop: 0,
    getBoundingClientRect: () => ({ top: 0, bottom: 500 }),
  });
  const list = new El(scroller);
  const rows = Array.from({ length: count }, (_, i) => {
    const row = new El(list);
    row.getAttribute = () => String(i);
    row.getBoundingClientRect = () => ({ top: i * ROW_PX - scroller.scrollTop, height: ROW_PX });
    row.closest = () => row;
    row.grip = new El(row);
    row.grip.closest = (sel) => (sel === "[data-reorder-handle]" ? row.grip : row);
    row.grip.focus = () => (document.activeElement = row.grip);
    return row;
  });
  list.contains = () => true;
  list.querySelectorAll = () => rows;
  list.querySelector = (sel) => rows[Number(/index="(\d+)"/.exec(sel)[1])]?.grip ?? null;
  return { scroller, list, rows };
}

const at = (clientY, target) => ({ clientY, target, pointerId: 1, button: 0, preventDefault() {} });

test("near the edge the row stays under the pointer while the page scrolls", () => {
  const { scroller, list, rows } = page(40);
  const moves = [];
  dragReorder(list, { onmove: (from, to) => moves.push([from, to]) });
  list.on.pointerdown(at(25, rows[0].grip));
  document.on.pointermove(at(440, null));
  frame();
  // Further down inside the edge zone: the scroll that is already going must know.
  document.on.pointermove(at(490, null));
  frame();
  assert.equal(scroller.scrollTop, 24);
  assert.equal(rows[0].style.transform, `translateY(${490 - 25 + 24}px)`);
  document.on.pointerup(at(490, null));
  // Its middle is at 25 + 489 = 514 of the list: past the middle of row 9 (475), not of row 10.
  assert.deepEqual(moves, [[0, 9]]);
  assert.equal(frames.length, 0, "nothing scrolls after the release");
});

test("a press without a move changes nothing", () => {
  const { list, rows } = page(40);
  const moves = [];
  dragReorder(list, { onmove: (from, to) => moves.push([from, to]) });
  list.on.pointerdown(at(125, rows[2].grip));
  document.on.pointerup(at(125, null));
  assert.deepEqual(moves, []);
});

test("arrow keys: the focus follows the moved row", async () => {
  const { rows } = page(5);
  document.activeElement = rows[2].grip;
  await keepGripFocus(3);
  assert.equal(document.activeElement, rows[3].grip);
  // Out of the rendered rows, or no grip in focus: left alone.
  await keepGripFocus(9);
  assert.equal(document.activeElement, rows[3].grip);
  document.activeElement = null;
  await keepGripFocus(1);
  assert.equal(document.activeElement, null);
});
