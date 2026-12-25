/** The shell's reasons for a hub that did not start, in every language of the window. */
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { isThisComputer } from "./hubAddress.ts";
import { hubStartErrorText } from "./hubStartError.ts";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const tables = ["it", "en", "de"].map((l) => [l, JSON.parse(read(`../locales/core/${l}.json`))]);
const rust = read("../../../../crates/core/src/desktop_hub.rs");
const codes = [...rust.matchAll(/pub const [A-Z_]+: &'static str = "([a-z_]+)";/g)].map((m) => m[1]);

test("every code of the hub has its own text, with the detail", () => {
  assert.ok(codes.length >= 6, String(codes));
  for (const [lang, table] of tables) {
    const t = (key, vars) => {
      assert.ok(key in table, `${lang}: missing ${key}`);
      return table[key].replace("{{detail}}", vars.detail);
    };
    const texts = codes.map((code) => hubStartErrorText({ code, detail: "D:\\hub" }, t));
    assert.equal(new Set(texts).size, codes.length, lang);
    for (const [i, text] of texts.entries()) {
      // The key error says what is wrong without quoting anything.
      if (codes[i] !== "access_key_config") assert.ok(text.includes("D:\\hub"), text);
    }
  }
});

test("a code of a newer shell shows what it said; no error, no text", () => {
  const t = (key, vars) => `${key}|${vars.detail}`;
  assert.equal(hubStartErrorText({ code: "new", detail: "x" }, t), "connect.embeddedHubError|x");
  assert.equal(hubStartErrorText({ code: "new", detail: "" }, t), "connect.embeddedHubError|new");
  assert.equal(hubStartErrorText(null, t), "");
});

test("the hub of this computer", () => {
  for (const base of ["http://127.0.0.1:7420", "http://localhost:7430", "http://[::1]:7420"]) {
    assert.ok(isThisComputer(base), base);
  }
  for (const base of ["", "http://192.168.1.20:7420", "https://localhost.example.org"]) {
    assert.ok(!isThisComputer(base), base);
  }
});
