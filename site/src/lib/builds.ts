// The Discord Phoenix builds PhoeCord supports: the one place the FAQ, the wiki and docs/RUNBOOK.md
// take them from. A release that adds or drops a build changes this file and nothing else.

import type { Lang } from "../i18n";

/** Discord's current Stable, also its early-access Phoenix (Windows and Linux). */
export const STABLE = "2.0.101989";
/** Older Stable builds that still work. */
export const STABLE_OLDER = ["2.0.101652", "2.0.101321"];
/** Canary builds with every hook found (Windows). */
export const CANARY = ["2.0.102020", "2.0.102028", "2.0.102037", "2.0.102113", "2.0.102128", "2.0.102155", "2.0.102168"];
/** Stable builds on macOS (Apple Silicon). */
export const MACOS = ["2.0.101652", "2.0.101321"];

/** `a, b and c` in the page's language. */
export function list(builds: string[], lang: Lang): string {
  if (builds.length < 2) return builds.join("");
  return `${builds.slice(0, -1).join(", ")} ${lang === "ru" ? "и" : "and"} ${builds[builds.length - 1]}`;
}
