// Reads the plugin tables of docs/PLUGINS.md at build time, so the site's plugin list
// never drifts from the repository's single source of truth.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

export type Section = "vencord" | "core" | "userplugin" | "desktop";
export type Layer = "network" | "network+ui" | "ui" | "theme" | "replaced" | "na";
export type Status = "done" | "partial" | "planned" | "replaced" | "na";
/** The release filter's values: `target` with "—" spelled "none". */
export type Release = "v1.0" | "1.x" | "none";

export interface Plugin {
  name: string;
  description: string;
  layer: Layer;
  /** "v1.0", "1.x" or "—" (not in any release). */
  target: string;
  status: Status;
  /** The "Where" cell as written (Markdown): what is done, by which task, what is left. */
  note: string;
  section: Section;
  /** The page's URL segment: the name with every run of other characters turned into "-". */
  slug: string;
}

/** `target` as a filter value. */
export function releaseOf(target: string): Release {
  return target === "v1.0" || target === "1.x" ? target : "none";
}

/** A plugin name as a URL segment: `ClearURLs` stays, `WebRichPresence (arRPC)` → `WebRichPresence-arRPC`. */
export function slugOf(name: string): string {
  return name.replace(/[^A-Za-z0-9]+/g, "-").replace(/^-|-$/g, "");
}

const SECTIONS: Record<string, Section> = {
  "vencord plugins": "vencord",
  "vencord core modules": "core",
  "owner's userplugins": "userplugin",
  "other desktop plugins": "desktop",
};

/** The section a `##` heading opens; a suffix like "(2.4.23)" is ignored. */
function sectionOf(heading: string): Section | null {
  return SECTIONS[heading.replace(/\s*\([^)]*\)\s*$/, "").trim().toLowerCase()] ?? null;
}

/** Splits a Markdown table row on unescaped pipes; `\|` stays inside its cell. */
function cells(row: string): string[] {
  const inner = row.trim().replace(/^\|/, "").replace(/\|$/, "");
  return inner.split(/(?<!\\)\|/).map((c) => c.replace(/\\\|/g, "|").trim());
}

function layerOf(text: string): Layer {
  if (text.includes("⛔")) return "na";
  if (text.includes("♻️")) return "replaced";
  if (text.includes("🖌️")) return "theme";
  if (text.includes("🌐") && text.includes("🎨")) return "network+ui";
  if (text.includes("🌐")) return "network";
  return "ui";
}

function statusOf(layer: Layer, target: string, where: string): Status {
  if (layer === "na") return "na";
  if (layer === "replaced") return "replaced";
  // "✅ 2.4.14 (…)" marks a row done as well as "done: …".
  const w = where.replace(/^✅\s*/, "done ").toLowerCase();
  if (w.startsWith("done")) return "done";
  if (w.startsWith("partial")) return "partial";
  if (target === "—") return "na";
  return "planned";
}

/** Strips Markdown code ticks and links from a description cell. */
function plain(text: string): string {
  return text.replace(/`([^`]*)`/g, "$1").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1");
}

export function parsePluginsMd(md: string): Plugin[] {
  const out: Plugin[] = [];
  let section: Section | null = null;
  for (const line of md.split(/\r?\n/)) {
    const heading = /^##\s+(.+)$/.exec(line);
    if (heading) {
      section = sectionOf(heading[1]);
      continue;
    }
    if (!section || !line.startsWith("|")) continue;
    const c = cells(line);
    if (c.length < 5 || /^:?-+/.test(c[0]) || c[0] === "Plugin" || c[0] === "Module") continue;
    const layer = layerOf(c[2]);
    out.push({
      name: c[0],
      description: plain(c[1]),
      layer,
      target: c[3],
      status: statusOf(layer, c[3], c[4]),
      note: c[4],
      section,
      slug: slugOf(c[0]),
    });
  }
  return out;
}

// Resolved from the working directory (site/), which holds for `astro build` and `npm test`;
// import.meta.url would point into the bundle at build time.
const PLUGINS_MD = resolve(process.cwd(), "../docs/PLUGINS.md");

export function loadPlugins(): Plugin[] {
  return parsePluginsMd(readFileSync(PLUGINS_MD, "utf8"));
}

/**
 * A note's relative links (`[plan](phase-1/ai/plan.md)`, relative to docs/) made absolute
 * against `docsBase` (the repository's docs/ folder on GitHub), so they work on the site.
 */
export function absoluteLinks(md: string, docsBase: string): string {
  return md.replace(/\]\((?!https?:\/\/|\/|#)([^)\s]+)\)/g, (_m, href: string) => `](${docsBase}/${href})`);
}
