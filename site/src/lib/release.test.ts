import { test } from "node:test";
import assert from "node:assert/strict";
import { LATEST, PORTABLE_LATEST } from "./release.ts";

const realFetch = globalThis.fetch;
let copy = 0;
/** A fresh copy of the module (it remembers its answer) with `fetch` answering `reply`. */
async function withReply(reply: () => Promise<Response>) {
  globalThis.fetch = reply as typeof fetch;
  try {
    const m: typeof import("./release.ts") = await import(`./release.ts?copy=${copy++}`);
    return [await m.getRelease(), await m.getPortableRelease()] as const;
  } finally {
    globalThis.fetch = realFetch;
  }
}

test("without GitHub's answer every button still leads to a release page", async () => {
  for (const reply of [async () => new Response("", { status: 403 }), async () => Promise.reject(new Error("offline"))]) {
    const [r, portable] = await withReply(reply);
    assert.deepEqual(new Set(Object.values(r.assets)), new Set([LATEST]));
    assert.equal(portable.zip, PORTABLE_LATEST);
  }
});

test("only a repository without a release says \"coming soon\"", async () => {
  const [, portable] = await withReply(async () => new Response("", { status: 404 }));
  assert.equal(portable.zip, null);
});

test("each button takes its own file", async () => {
  const names = ["PhoeCord_1.4.4_x64-setup.exe", "PhoeCord_1.4.4_aarch64.dmg", "PhoeCord_1.4.4_amd64.deb", "PhoeCord_1.4.4_x86_64.rpm",
    "phoecord-v1.4.4-linux-x86_64.tar.gz", "phoecord-v1.4.4-windows-x86_64.zip", "PhoeCord-Portable-0.1.1-win-x64.zip"];
  const assets = names.map((name) => ({ name, browser_download_url: name }));
  const [r, portable] = await withReply(async () => Response.json({ tag_name: "v1.4.4", html_url: "u", assets }));
  assert.deepEqual(r.assets, { windows: names[0], macosArm: names[1], deb: names[2], rpm: names[3] });
  assert.equal(portable.zip, names[6]);
});
