// Writes site/public/contributors.json: login, avatar, profile and commit count per contributor.
//   node scripts/contributors.mjs            (GITHUB_TOKEN from the environment, or `gh auth token`)
// On any failure the existing file is left alone and the exit code is 0: the site then builds
// with the last good copy, or without the list at all.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const REPO = "Nanda070/phoecord";
const OUT = fileURLToPath(new URL("../public/contributors.json", import.meta.url));

function token() {
  if (process.env.GITHUB_TOKEN) return process.env.GITHUB_TOKEN;
  try {
    return execFileSync("gh", ["auth", "token"], { encoding: "utf8" }).trim();
  } catch {
    return "";
  }
}

// The team is on the credits page already, and `claude` is the Co-Authored-By line of AI commits:
// none of them goes in "everyone else".
const TEAM = new Set(
  ["Nanda070", "Kennurken", "matveee", "Buslan07", "meeeooooowwwwwww", "Jinjer07", "ctyzc", "ibryew", "claude"].map((l) =>
    l.toLowerCase(),
  ),
);

const auth = token();
const headers = {
  Accept: "application/vnd.github+json",
  "User-Agent": "phoecord-site",
  ...(auth ? { Authorization: `Bearer ${auth}` } : {}),
};

try {
  const r = await fetch(`https://api.github.com/repos/${REPO}/contributors?per_page=100&anon=0`, { headers });
  if (!r.ok) throw new Error(`HTTP ${r.status}`);
  const list = (await r.json())
    .filter((p) => p.type === "User" && !p.login.endsWith("[bot]") && !TEAM.has(p.login.toLowerCase()))
    .map((p) => ({ login: p.login, avatar: p.avatar_url, url: p.html_url, commits: p.contributions }))
    .sort((a, b) => b.commits - a.commits || a.login.localeCompare(b.login));
  const next = JSON.stringify({ contributors: list }, null, 2) + "\n";
  let prev = "";
  try { prev = readFileSync(OUT, "utf8"); } catch {}
  if (next !== prev) writeFileSync(OUT, next);
  console.log(`contributors.json: ${list.length} contributors${next === prev ? " (unchanged)" : ""}`);
} catch (e) {
  console.warn(`contributors.json not refreshed: ${e.message}`);
}
