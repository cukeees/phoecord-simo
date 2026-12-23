import { test } from "node:test";
import assert from "node:assert/strict";
import { osOf } from "./os.ts";

test("the visitor's system: desktops by name, phones and tablets none", () => {
  assert.equal(osOf("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36"), "windows");
  assert.equal(osOf("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15", 0), "macos");
  assert.equal(osOf("Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0"), "linux");
  assert.equal(osOf("Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15", 5), null);
  assert.equal(osOf("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15", 5), null);
  assert.equal(osOf("Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36", 5), null);
});
