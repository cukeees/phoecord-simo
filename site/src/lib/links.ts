// Pages are folders on GitHub Pages: `/plugins` answers 301 to `/plugins/`. Every link and canonical
// address names the final one, so no click pays for a redirect and search engines see one address.

/** A site path with its closing slash, before any `?query` or `#anchor`: `/wiki#build` → `/wiki/#build`. */
export function page(path: string): string {
  return path.replace(/^([^?#]*[^/?#])(?=[?#]|$)/, "$1/");
}
