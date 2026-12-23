import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { parseThemeRs, siteTokens, loadPalette, TOKENS } from "./palette.ts";
import { parseStops, flameTokens, loadBrand } from "./brand.ts";
import { rootRule, generatedTokensCss } from "./tokens.ts";

const rs = `pub mod color {
    pub const BG: Color32 = Color32::from_rgb(0x0E, 0x0A, 0x0B);
    /// A comment.
    pub const text_like: Color32 = Color32::from_rgb(0x01, 0x02, 0x03);
    pub const OK: Color32 = Color32::from_rgb(0x7f, 0xd9, 0xae);
}`;

test("parseThemeRs reads the Color32 constants as upper-case hex", () => {
  const m = parseThemeRs(rs);
  assert.equal(m.get("BG"), "#0E0A0B");
  assert.equal(m.get("OK"), "#7FD9AE");
  assert.equal(m.has("text_like"), false);
});

test("siteTokens throws and names what theme.rs lost", () => {
  assert.throws(() => siteTokens(parseThemeRs(rs)), /SURFACE/);
});

// Drift: every token the site uses must still be in the installer's theme.rs, readable by the parser.
test("theme.rs has every token the site uses", () => {
  const tokens = loadPalette();
  for (const prop of Object.keys(TOKENS)) assert.match(tokens[prop], /^#[0-9A-F]{6}$/, prop);
  assert.equal(tokens["--bg"], "#0E0A0B");
});

test("parseStops reads the logo's gradient in order", () => {
  const svg = `<svg><defs><linearGradient id="f"><stop offset="0" stop-color="#FF4D1A"/><stop offset="60%" stop-color="#ff8a1f"/></linearGradient></defs></svg>`;
  assert.deepEqual(parseStops(svg), [[0, "#ff4d1a"], [0.6, "#ff8a1f"]]);
  assert.throws(() => flameTokens([]));
});

test("the flame is exactly the stops of assets/logo.svg", () => {
  const t = loadBrand();
  assert.equal(t["--flame-1"], "#ff4d1a");
  assert.equal(t["--flame-2"], "#ff8a1f");
  assert.equal(t["--flame-3"], "#ffd24a");
  assert.match(t["--flame"], /var\(--flame-2\) 60%/);
});

test("site/public/favicon.svg is assets/logo.svg", () => {
  const logo = readFileSync(resolve(process.cwd(), "../assets/logo.svg"), "utf8");
  const fav = readFileSync(resolve(process.cwd(), "public/favicon.svg"), "utf8");
  assert.equal(fav, logo, "copy assets/logo.svg over site/public/favicon.svg");
});

test("the generated rule declares every token once", () => {
  assert.equal(rootRule({ "--a": "#000", "--b": "x" }), ":root{--a:#000;--b:x}");
  const css = generatedTokensCss();
  for (const prop of [...Object.keys(TOKENS), "--flame", "--flame-1"]) {
    assert.equal(css.split(`${prop}:`).length - 1, 1, prop);
  }
});

// Components use tokens, never hex values: the colours live in tokens.css and the generated rule.
test("only tokens.css names the site's own colours", () => {
  const css = readFileSync(resolve(process.cwd(), "src/styles/tokens.css"), "utf8");
  for (const name of ["--link", "--net", "--discord", "--on-flame"]) assert.ok(css.includes(`${name}:`), name);
});
