// Reads the flame's gradient stops from assets/logo.svg at build time: the logo is the single
// source of the brand colours (3.3.2, ken's review of step 1).
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const STOP_RE = /<stop\b[^>]*\boffset="([0-9.]+%?)"[^>]*\bstop-color="(#[0-9A-Fa-f]{6})"/g;

/** The first gradient's stops of an SVG, in order, as `[offset 0..1, "#rrggbb"]`. */
export function parseStops(svg: string): [number, string][] {
  const grad = svg.match(/<linearGradient\b[\s\S]*?<\/linearGradient>/)?.[0] ?? "";
  return [...grad.matchAll(STOP_RE)].map((m) => {
    const raw = m[1];
    const offset = raw.endsWith("%") ? parseFloat(raw) / 100 : parseFloat(raw);
    return [offset, m[2].toLowerCase()];
  });
}

export const LOGO_SVG = resolve(process.cwd(), "../assets/logo.svg");

/** The flame tokens: `--flame-1..n` and `--flame`, the gradient itself. */
export function flameTokens(stops: [number, string][]): Record<string, string> {
  if (stops.length < 2) throw new Error("assets/logo.svg: no gradient with at least two stops");
  const out: Record<string, string> = {};
  stops.forEach(([, color], i) => (out[`--flame-${i + 1}`] = color));
  const list = stops.map(([o], i) => `var(--flame-${i + 1}) ${Math.round(o * 100)}%`).join(", ");
  out["--flame"] = `linear-gradient(100deg, ${list})`;
  return out;
}

export function loadBrand(): Record<string, string> {
  return flameTokens(parseStops(readFileSync(LOGO_SVG, "utf8")));
}
