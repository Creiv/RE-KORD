/**
 * The panel's real store in node, for the tests: `.svelte.ts` modules compiled as
 * Vite would, a stand-in for the event stream and a hub that answers `fetch` from
 * `hub.answers`. Timers are mocked: a test moves time with `tick`.
 */
import { existsSync, readFileSync } from "node:fs";
import { registerHooks, stripTypeScriptTypes } from "node:module";
import { mock } from "node:test";
import { fileURLToPath } from "node:url";
import { compileModule } from "svelte/compiler";

const UI = new URL("../../packages/ui/src/lib/", import.meta.url);

registerHooks({
  resolve(specifier, context, next) {
    // The package's index brings in the components: the store needs its texts only.
    if (specifier === "@rekord/ui") return { url: "rekord-ui:texts", shortCircuit: true };
    if (/^(\.|file:)/.test(specifier) && !/\.([cm]?[jt]s|json)$/.test(specifier)) {
      const guess = new URL(`${specifier}.ts`, context.parentURL);
      if (existsSync(fileURLToPath(guess))) return next(guess.href, context);
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    const module = (source) => ({ format: "module", source, shortCircuit: true });
    if (url === "rekord-ui:texts") {
      const files = ["hubText.ts", "plural.ts", "uiLabels.svelte.ts"];
      return module(files.map((f) => `export * from "${new URL(f, UI)}";`).join("\n"));
    }
    const read = () => readFileSync(fileURLToPath(url), "utf8");
    if (url.endsWith(".svelte.ts")) {
      const options = { generate: "client", filename: fileURLToPath(url) };
      return module(compileModule(stripTypeScriptTypes(read()), options).js.code);
    }
    if (url.endsWith(".json")) return module(`export default ${read()};`);
    return next(url, context);
  },
});

const stored = new Map([["rekord-admin-locale", "en"]]);
Object.assign(globalThis, {
  window: globalThis,
  location: new URL("http://127.0.0.1:7420/admin/"),
  localStorage: {
    getItem: (k) => stored.get(k) ?? null,
    setItem: (k, v) => void stored.set(k, String(v)),
    removeItem: (k) => void stored.delete(k),
  },
  document: Object.assign(new EventTarget(), { visibilityState: "visible", documentElement: {} }),
});

export const hub = {
  /** Path (without `/api/v1`) → the `data` of the answer. */
  answers: {},
  /** `METHOD path` of what was asked, in order. */
  asked: [],
};
globalThis.fetch = async (path, init) => {
  const name = String(path).replace("/api/v1", "").replace(/\?.*/, "");
  hub.asked.push(`${init?.method ?? "GET"} ${name}`);
  const data = hub.answers[name];
  if (data === undefined) throw new Error(`the test hub has no ${name}`);
  return new Response(JSON.stringify({ ok: true, data: structuredClone(data) }), {
    headers: { "Content-Type": "application/json" },
  });
};

export const stream = {
  source: null,
  /** The hub sends an event. */
  send(kind, data = {}) {
    const event = Object.assign(new Event(kind), { data: JSON.stringify(data) });
    this.source.dispatchEvent(event);
  },
  /** The connection fell; the browser will try again. */
  drop() {
    this.source.onerror?.();
  },
};
globalThis.EventSource = class extends EventTarget {
  constructor() {
    super();
    stream.source = this;
  }
  close() {}
};

export function setVisible(visible) {
  document.visibilityState = visible ? "visible" : "hidden";
  document.dispatchEvent(new Event("visibilitychange"));
}

mock.timers.enable({ apis: ["setTimeout", "setInterval", "Date"], now: 1_800_000_000_000 });
const answered = () => new Promise((resolve) => setImmediate(resolve));

/** Let time pass, and the answers arrive. */
export async function tick(ms = 0) {
  for (let left = ms; left > 0; left -= 100) {
    mock.timers.tick(Math.min(100, left));
    await answered();
    await answered();
  }
  for (let i = 0; i < 4; i++) await answered();
}
