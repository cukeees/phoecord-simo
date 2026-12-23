// The visitor's system, for the download buttons. Runs in the browser.
export type Os = "windows" | "macos" | "linux";

/** The desktop system a user agent names; null for phones and tablets, which PhoeCord has no build for. */
export function osOf(ua: string, touchPoints = 0): Os | null {
  // An iPhone says "like Mac OS X" and Android says "Linux"; an iPad calls itself a Mac, but has touch.
  if (/iPhone|iPad|iPod|Android/i.test(ua)) return null;
  if (/Windows NT/i.test(ua)) return "windows";
  if (/Mac/i.test(ua)) return touchPoints > 1 ? null : "macos";
  return /Linux|X11/i.test(ua) ? "linux" : null;
}
