// The generated half of the design tokens: the flame from assets/logo.svg and the surfaces, text
// and states from the installer's theme.rs. Base.astro inlines this rule in every page's <head>;
// the site's own tokens are in src/styles/tokens.css.
import { loadBrand } from "./brand.ts";
import { loadPalette } from "./palette.ts";

export function rootRule(tokens: Record<string, string>): string {
  return `:root{${Object.entries(tokens).map(([k, v]) => `${k}:${v}`).join(";")}}`;
}

export function generatedTokensCss(): string {
  return rootRule({ ...loadBrand(), ...loadPalette() });
}
