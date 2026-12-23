// Reads the installer's palette from crates/phoecord-installer-gui/src/theme.rs at build time,
// so the site and the app share one set of surface, text and state colours (3.3.2, ken's review).
// Nobody edits these colours on the site: change theme.rs and the site follows.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

/** Site custom property → the `theme.rs` constant it is generated from. */
export const TOKENS = {
  "--bg": "BG",
  "--surface": "SURFACE",
  "--raised": "RAISED",
  "--raised-hover": "RAISED_HOVER",
  "--line": "LINE",
  "--rim": "FAINT",
  "--text": "TEXT",
  "--muted": "MUTED",
  "--ok": "OK",
  "--warn": "WARN",
  "--danger": "DANGER",
} as const;

const CONST_RE = /pub const ([A-Z][A-Z0-9_]*): Color32 = Color32::from_rgb\(\s*0x([0-9A-Fa-f]{2}),\s*0x([0-9A-Fa-f]{2}),\s*0x([0-9A-Fa-f]{2})\s*\)/g;

/** Every `pub const NAME: Color32 = Color32::from_rgb(0x.., 0x.., 0x..)` in the file, as `#RRGGBB`. */
export function parseThemeRs(source: string): Map<string, string> {
  const out = new Map<string, string>();
  for (const m of source.matchAll(CONST_RE)) {
    out.set(m[1], `#${m[2]}${m[3]}${m[4]}`.toUpperCase());
  }
  return out;
}

/** The site's tokens from the parsed palette; throws if one of them is missing (drift). */
export function siteTokens(theme: Map<string, string>): Record<string, string> {
  const out: Record<string, string> = {};
  const missing: string[] = [];
  for (const [prop, name] of Object.entries(TOKENS)) {
    const hex = theme.get(name);
    if (hex) out[prop] = hex;
    else missing.push(name);
  }
  if (missing.length > 0) {
    throw new Error(`theme.rs no longer has ${missing.join(", ")}: update site/src/lib/palette.ts`);
  }
  return out;
}

export const THEME_RS = resolve(process.cwd(), "../crates/phoecord-installer-gui/src/theme.rs");

/** The tokens read from the repository's theme.rs. */
export function loadPalette(): Record<string, string> {
  return siteTokens(parseThemeRs(readFileSync(THEME_RS, "utf8")));
}
