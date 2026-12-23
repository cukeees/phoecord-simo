// sitemap.xml: every page in English and Russian, found from the pages folder at build time.
import type { APIRoute } from "astro";
import { page } from "../lib/links";
import { loadPlugins } from "../lib/plugins";

export const GET: APIRoute = ({ site }) => {
  const base = site ?? new URL("https://phoecord.dev");
  const files = Object.keys(import.meta.glob("./**/*.astro")).filter(
    (f) => !f.includes("[") && !f.includes("404"),
  );
  const paths = files
    .map((f) => f.slice(1).replace(/\.astro$/, "").replace(/\/index$/, "/"))
    .concat(loadPlugins().flatMap((p) => [`/plugins/${p.slug}`, `/ru/plugins/${p.slug}`]))
    .sort();
  const urls = paths.map((p) => `  <url><loc>${new URL(page(p), base).href}</loc></url>`).join("\n");
  const xml = `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${urls}\n</urlset>\n`;
  return new Response(xml, { headers: { "Content-Type": "application/xml" } });
};
