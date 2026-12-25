/**
 * Tabelle di traduzione: base (`locales/{it,en}.json`) piu' i frammenti per area
 * (`locales/<area>/{it,en}.json`) che `i18n.svelte.ts` fonde all'avvio.
 *
 * - ogni tabella ha le stesse chiavi in italiano, inglese e tedesco (`de` segue
 *   `en`: stesse chiavi, stesse forme plurali `.one` / `.other`);
 * - nessuna chiave compare in due tabelle (la fusione ne terrebbe una a caso);
 * - i segnaposto `{{var}}` coincidono tra le lingue;
 * - ogni `t("chiave.letterale")` / `tp("chiave", n)` nel codice esiste davvero.
 *   Le chiavi costruite a runtime (template literal, variabili) si saltano.
 *
 * Si lancia con `pnpm test`.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { join, relative } from "node:path";

const SRC = fileURLToPath(new URL("..", import.meta.url));
const LOCALES = join(SRC, "locales");
const LANGS = ["it", "en", "de"];
/** Languages checked against the English table (key set and placeholders). */
const FOLLOW_EN = ["de"];

function readTable(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

/** `{ name: "base" | <area>, it: {...}, en: {...} }` for every table. */
function loadTables() {
  const tables = [{ name: "base", dir: LOCALES }];
  for (const entry of readdirSync(LOCALES)) {
    const dir = join(LOCALES, entry);
    if (statSync(dir).isDirectory()) tables.push({ name: entry, dir });
  }
  return tables.map(({ name, dir }) => {
    const out = { name };
    for (const lang of LANGS) out[lang] = readTable(join(dir, `${lang}.json`));
    return out;
  });
}

const TABLES = loadTables();

function placeholders(text) {
  return [...String(text).matchAll(/\{\{\s*(\w+)\s*\}\}/g)].map((m) => m[1]).sort();
}

describe("locale tables", () => {
  test("every table has an Italian, an English and a German file", () => {
    assert.ok(TABLES.length > 1, "base table plus at least one fragment");
    for (const table of TABLES) {
      for (const lang of LANGS) {
        assert.equal(typeof table[lang], "object", `${table.name}/${lang}.json`);
      }
    }
  });

  for (const table of TABLES) {
    test(`${table.name}: Italian and English have the same keys`, () => {
      const it = Object.keys(table.it).sort();
      const en = Object.keys(table.en).sort();
      const onlyIt = it.filter((k) => !(k in table.en));
      const onlyEn = en.filter((k) => !(k in table.it));
      assert.deepEqual(onlyIt, [], `${table.name}: keys missing in en.json`);
      assert.deepEqual(onlyEn, [], `${table.name}: keys missing in it.json`);
    });

    test(`${table.name}: values are non-empty strings`, () => {
      for (const lang of LANGS) {
        for (const [key, value] of Object.entries(table[lang])) {
          assert.equal(typeof value, "string", `${table.name}/${lang}: ${key}`);
          assert.ok(value.length > 0, `${table.name}/${lang}: ${key} is empty`);
        }
      }
    });

    test(`${table.name}: {{placeholders}} match between the languages`, () => {
      for (const key of Object.keys(table.it)) {
        if (!(key in table.en)) continue;
        assert.deepEqual(
          [...new Set(placeholders(table.en[key]))],
          [...new Set(placeholders(table.it[key]))],
          `${table.name}: placeholders differ for ${key}`,
        );
      }
    });

    for (const lang of FOLLOW_EN) {
      test(`${table.name}: ${lang}.json has exactly the English keys`, () => {
        const onlyEn = Object.keys(table.en).filter((k) => !(k in table[lang])).sort();
        const extra = Object.keys(table[lang]).filter((k) => !(k in table.en)).sort();
        assert.deepEqual(onlyEn, [], `${table.name}: keys missing in ${lang}.json`);
        assert.deepEqual(extra, [], `${table.name}: keys in ${lang}.json but not in en.json`);
      });

      test(`${table.name}: ${lang}.json keeps the English {{placeholders}}`, () => {
        for (const key of Object.keys(table.en)) {
          if (!(key in table[lang])) continue;
          assert.deepEqual(
            placeholders(table[lang][key]),
            placeholders(table.en[key]),
            `${table.name}/${lang}: placeholders differ for ${key}`,
          );
        }
      });
    }
  }

  // RE-KORD LITE lays its own table over the others (see the tests below).
  test("no key is defined in two tables", () => {
    const owner = new Map();
    const dupes = [];
    for (const table of TABLES.filter((t) => t.name !== "lite")) {
      for (const key of Object.keys(table.it)) {
        const prev = owner.get(key);
        if (prev) dupes.push(`${key} (${prev} + ${table.name})`);
        else owner.set(key, table.name);
      }
    }
    assert.deepEqual(dupes, []);
  });
});

/* ── RE-KORD LITE: a phone, its music, and nobody to connect to ── */

/** What the person in front of LITE must not read, in each language. */
const NOT_IN_LITE = {
  it: /\bhub\b|\bserver\b|\baccount\b|\bret[ei]\b|localhost|tunnel|yt-dlp|Studio › (Scopri|Download)/i,
  en: /\bhubs?\b|\bservers?\b|\baccounts?\b|\bnetworks?\b|localhost|tunnel|yt-dlp|Studio › (Discover|Download)/i,
  de: /\bhubs?\b|server|\bkont(o|os|en)\b|\baccounts?\b|netz(werk)?\b|netzwerk|localhost|tunnel|yt-dlp|Studio › (Discover|Entdecken|Download)/i,
};

/**
 * Texts of what LITE does not have (`lib/edition.ts`): a view that starts to show
 * one there needs its own words in `locales/lite`, not a line here.
 */
const NOT_SHOWN_IN_LITE = [
  // Account and Network tabs, YouTube cookies, activity log, `.kord` folder.
  /^settings\.(tab|panel)\.(account|network|server)$/,
  /^settings\.(account|youtubeCookies|network|remote|changeHub|activityLog)/,
  /^settings\.(hubStatus|openHubPanel|hubPanelHint|machineOpsHubOnly|defaultAccountOnly)$/,
  /^settings\.(libraryPath|libraryHint|integrationsReadOnly)$/,
  /^core\.settings\.(hubAddress|libraryHint|ytdlp\w*)$/,
  /^core\.(account|import)\./,
  /^toast\.accountFromTab$/,
  // The hub inside lets its page do everything; it has one account and one key.
  /^core\.api\.(accountRejected|forbidden\w+)$/,
  /^core\.api\.errorCode\.(forbidden_|cross_origin|invalid_account|account_|cannot_delete_default|last_account|access_key_)/,
  /^core\.api\.errorCode\.(cookies_|discogs_token_locked|ytdlp_|cloudflared_|tunnel_)/,
  /^(accessKey|cast|hub\.activity|hub\.kind|platform\.update)\./,
  /^connect\.(?!embeddedHub)/,
  // Empty library: LITE has its own words (`lite.home`).
  /^dashboard\.emptyBody(Hub|Selection)$/,
  // Studio › Library and Download.
  /^studio\.(dl|ytdlp|catalog|access)\./,
  /^studio\.err\.(forbidden|ytdlp|urlHost|noAudioFormat|ageRestricted|signIn|youtubeSearch|discoverFeed|postprocess)/,
];

describe("what RE-KORD LITE says", () => {
  const lite = TABLES.find((t) => t.name === "lite");
  const others = TABLES.filter((t) => t.name !== "lite");
  const everywhere = new Map();
  for (const table of others) for (const key of Object.keys(table.it)) everywhere.set(key, table);

  test("its table has its own keys, and others' to say another way", () => {
    const unknown = Object.keys(lite.it).filter((k) => !k.startsWith("lite.") && !everywhere.has(k));
    assert.deepEqual(unknown, [], "overrides of keys that no longer exist");
    const misplaced = [...everywhere.keys()].filter((k) => k.startsWith("lite."));
    assert.deepEqual(misplaced, [], "lite.* keys belong in locales/lite");
  });

  test("what it says another way takes the same {{placeholders}}", () => {
    for (const [key, text] of Object.entries(lite.it)) {
      const original = everywhere.get(key)?.it[key];
      if (original == null) continue;
      const known = new Set(placeholders(original));
      const extra = placeholders(text).filter((p) => !known.has(p));
      assert.deepEqual(extra, [], `${key}: nobody fills these`);
    }
  });

  test("no hub, server, account or network, in any language", () => {
    const wrong = [];
    const shown = [...everywhere.keys()].filter(
      (k) => !(k in lite.it) && !NOT_SHOWN_IN_LITE.some((rx) => rx.test(k)),
    );
    for (const lang of LANGS) {
      for (const key of shown) {
        const text = everywhere.get(key)[lang][key] ?? "";
        if (NOT_IN_LITE[lang].test(text)) wrong.push(`${lang} ${key}: ${text}`);
      }
      for (const [key, text] of Object.entries(lite[lang])) {
        if (NOT_IN_LITE[lang].test(text)) wrong.push(`lite/${lang} ${key}: ${text}`);
      }
    }
    assert.deepEqual(wrong, []);
  });
});

/* ── Static check: literal keys used in the code ── */

function walk(dir, out = []) {
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) {
      if (entry !== "locales" && entry !== "node_modules") walk(path, out);
    } else if (/\.(svelte|ts)$/.test(entry) && !/\.d\.ts$/.test(entry)) {
      out.push(path);
    }
  }
  return out;
}

/** Comments may quote calls as examples: strip them before scanning. */
function stripComments(src) {
  return src
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/(^|[^:"'`\\])\/\/[^\n]*/g, "$1");
}

const CALL = /(?<![\w$.])(?:i18n\.)?(t|tp)\(\s*(["'])([^"'`\n]+?)\2/g;

describe("keys used in src", () => {
  const all = new Set();
  for (const table of TABLES) for (const key of Object.keys(table.it)) all.add(key);

  test("every t(\"literal\") / tp(\"literal\", n) key exists", () => {
    const missing = [];
    let checked = 0;
    for (const file of walk(SRC)) {
      const src = stripComments(readFileSync(file, "utf8"));
      for (const m of src.matchAll(CALL)) {
        const [, fn, , key] = m;
        if (!/^[\w-]+(\.[\w-]+)+$/.test(key)) continue; // not a key-shaped literal
        checked += 1;
        const ok = fn === "tp" ? all.has(`${key}.other`) : all.has(key);
        if (!ok) missing.push(`${relative(SRC, file)}: ${fn}("${key}")`);
      }
    }
    assert.ok(checked > 500, `expected many literal keys, found ${checked}`);
    assert.deepEqual(missing, []);
  });
});
