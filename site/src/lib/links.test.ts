import { test } from "node:test";
import assert from "node:assert/strict";
import { page } from "./links.ts";
import { inline } from "./richtext.ts";

test("page links name the folder GitHub Pages serves, so nothing redirects", () => {
  assert.equal(page("/plugins"), "/plugins/");
  assert.equal(page("/ru/wiki#build"), "/ru/wiki/#build");
  assert.equal(page("/plugins?status=done"), "/plugins/?status=done");
  for (const same of ["/", "/ru/", "/wiki/#build", "#install"]) assert.equal(page(same), same);
  assert.equal(inline("[Wiki](/wiki#build)"), '<a href="/wiki/#build">Wiki</a>');
  assert.equal(inline("[x](https://a.b/c)"), '<a href="https://a.b/c" rel="noopener">x</a>');
});
