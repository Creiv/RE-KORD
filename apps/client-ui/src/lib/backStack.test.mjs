/**
 * Back stack: dialoghi chiusi da codice non devono lasciare voci morte nella
 * cronologia (il Back successivo sembrerebbe non fare niente).
 * Il modulo vive in @rekord/ui; history e popstate sono simulati qui, con la
 * navigazione asincrona come nei browser, ma senza timer veri: ogni
 * `history.back()` mette in coda il suo `popstate` e `settle()` li consegna
 * uno alla volta finche' la coda e' vuota (niente attese a tempo, che sotto
 * carico non bastavano e facevano fallire i test a caso).
 */
import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";

function installFakeHistory() {
  const bus = new EventTarget();
  const entries = [{ state: null }];
  let index = 0;
  /** Traversals requested and not delivered yet. */
  const pending = [];
  globalThis.window = {
    addEventListener: (type, fn) => bus.addEventListener(type, fn),
    removeEventListener: (type, fn) => bus.removeEventListener(type, fn),
    dispatchEvent: (event) => bus.dispatchEvent(event),
  };
  globalThis.history = {
    get state() {
      return entries[index].state;
    },
    pushState(state) {
      entries.length = index + 1;
      entries.push({ state: structuredClone(state) });
      index += 1;
    },
    replaceState(state) {
      entries[index] = { state: structuredClone(state) };
    },
    back() {
      // Like browsers: the traversal (and `history.state`) changes later.
      pending.push(() => {
        if (index === 0) return;
        index -= 1;
        const ev = new Event("popstate");
        ev.state = entries[index].state;
        bus.dispatchEvent(ev);
      });
    },
  };
  return {
    pending,
    get index() {
      return index;
    },
    get length() {
      return entries.length;
    },
  };
}

/** Deliver every pending traversal (and those they cause), in order. */
async function settle() {
  for (let i = 0; i < 100; i++) {
    await Promise.resolve();
    const next = fake.pending.shift();
    if (!next) return;
    next();
  }
  throw new Error("history never settled");
}

const { enableBackStack, onHistoryPop, pushBackLayer, backLayerCount } = await import(
  "../../../../packages/ui/src/lib/backStack.ts"
);
const { holdFullscreen } = await import("../../../../packages/ui/src/lib/fullscreenLayer.ts");

let fake;
let teardown;

beforeEach(() => {
  fake = installFakeHistory();
  teardown = enableBackStack();
});

afterEach(() => {
  teardown();
});

test("due dialoghi chiusi insieme (prima quello sopra): si torna alla voce di partenza", async () => {
  const releaseBottom = pushBackLayer(() => {});
  const releaseTop = pushBackLayer(() => {});
  assert.equal(fake.index, 2);
  releaseTop();
  releaseBottom();
  await settle();
  assert.equal(backLayerCount(), 0);
  assert.equal(fake.index, 0);
});

test("dialogo sotto chiuso da codice, poi quello sopra: nessuna voce orfana", async () => {
  const releaseBottom = pushBackLayer(() => {});
  const releaseTop = pushBackLayer(() => {});
  releaseBottom();
  releaseTop();
  await settle();
  assert.equal(fake.index, 0);
});

test("Back chiude il dialogo sopra e salta la voce orfana senza navigare", async () => {
  const pops = [];
  const off = onHistoryPop((s) => pops.push(s));
  let topClosed = 0;
  const releaseBottom = pushBackLayer(() => {});
  pushBackLayer(() => {
    topClosed += 1;
  });
  releaseBottom();
  history.back(); // tasto Back dell'utente
  await settle();
  off();
  assert.equal(topClosed, 1);
  assert.equal(fake.index, 0);
  assert.deepEqual(pops, []);
});

test("un solo dialogo chiuso da codice: una sola voce tolta", async () => {
  const release = pushBackLayer(() => {});
  assert.equal(fake.index, 1);
  release();
  await settle();
  assert.equal(fake.index, 0);
});

/** The page a fullscreen stage (visualizer, karaoke, Nebula) covers. */
function fakeBody() {
  globalThis.document = { body: { style: { overflow: "auto" } } };
  return globalThis.document.body.style;
}

test("fullscreen stage: Back closes it and stays in the section", async () => {
  const body = fakeBody();
  const pops = [];
  const off = onHistoryPop((s) => pops.push(s));
  let open = true;
  // What the component's effect does: cleanup runs once `open` turned false.
  const release = holdFullscreen(() => (open = false));
  assert.equal(body.overflow, "hidden");
  history.back();
  await settle();
  assert.equal(open, false);
  release();
  await settle();
  off();
  assert.deepEqual(pops, [], "no section change");
  assert.equal(fake.index, 0);
  assert.equal(body.overflow, "auto");
});

test("fullscreen stage closed by a tap or Escape leaves no dead history entry", async () => {
  fakeBody();
  let open = true;
  const release = holdFullscreen(() => (open = false));
  const other = Object.assign(new Event("keydown"), { key: "a" });
  window.dispatchEvent(other);
  assert.equal(open, true);
  window.dispatchEvent(Object.assign(new Event("keydown"), { key: "Escape" }));
  assert.equal(open, false);
  release();
  await settle();
  assert.equal(backLayerCount(), 0);
  assert.equal(fake.index, 0);
  // Released: Escape is nobody's business here any more.
  open = true;
  window.dispatchEvent(Object.assign(new Event("keydown"), { key: "Escape" }));
  assert.equal(open, true);
});
