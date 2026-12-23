// The FAQ and the wiki exist in English and Russian: the same questions and sections, in the same
// order, and links between sections that lead somewhere.
import { test } from "node:test";
import assert from "node:assert/strict";
import { FAQ } from "./faq.ts";
import { WIKI } from "./wiki.ts";
import { inline, type Block } from "./richtext.ts";
import { CANARY, MACOS, STABLE, STABLE_OLDER, list } from "./builds.ts";

/** A block's kind and size: `ul3`, `table2x4`. */
const shape = (b: Block): string => {
  if ("ul" in b) return `ul${b.ul.length}`;
  if ("ol" in b) return `ol${b.ol.length}`;
  if ("table" in b) return `table${b.table.head.length}x${b.table.rows.length}`;
  return Object.keys(b)[0];
};

test("the FAQ has the same questions in both languages", () => {
  const of = (lang: "en" | "ru") => FAQ[lang].map((c) => [c.id, c.items.length]);
  assert.deepEqual(of("ru"), of("en"));
});

test("the wiki has the same sections and blocks in both languages", () => {
  const of = (lang: "en" | "ru") => WIKI[lang].flatMap((g) => g.sections.map((s) => [s.id, s.blocks.map(shape)]));
  assert.deepEqual(of("ru"), of("en"));
});

test("links inside the wiki name a section of it", () => {
  for (const lang of ["en", "ru"] as const) {
    const ids = new Set(WIKI[lang].flatMap((g) => g.sections.map((s) => s.id)));
    const used = [...JSON.stringify(WIKI[lang]).matchAll(/\]\(#([^)]+)\)/g)].map((m) => m[1]);
    assert.deepEqual(used.filter((id) => !ids.has(id)), [], lang);
  }
});

test("a link to a section is made a link", () => {
  assert.equal(inline("[Install](#install)"), '<a href="#install">Install</a>');
});

test("the supported builds are listed in both languages", () => {
  assert.equal(list(["1", "2", "3"], "en"), "1, 2 and 3");
  assert.equal(list(["1", "2"], "ru"), "1 и 2");
  for (const lang of ["en", "ru"] as const) {
    for (const page of [JSON.stringify(FAQ[lang]), JSON.stringify(WIKI[lang])]) {
      for (const b of [STABLE, ...STABLE_OLDER, ...CANARY, ...MACOS]) assert.ok(page.includes(b), `${b} (${lang})`);
    }
  }
});
