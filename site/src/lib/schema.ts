// Structured data (schema.org JSON-LD) for every page: who PhoeCord's authors are.
// The people come from TEAM in credits.ts, the one list the credits page and README follow.

import { TEAM } from "./credits.ts";
import { REPO } from "./release.ts";

const SITE = "https://phoecord.dev";
const DISCORD_INVITE = "https://discord.gg/dV3pVd2aDY";

/** The GitHub profile of a member, if they have one. */
export function githubOf(m: { links: { label: string; href: string }[] }): string | undefined {
  return m.links.find((l) => l.label === "GitHub")?.href;
}

export function structuredData(version?: string | null) {
  // Members without a public profile stay off the machine-readable list.
  const people = TEAM.flatMap((m) => {
    const url = githubOf(m);
    return url ? [{ "@type": "Person", name: m.name, url, sameAs: [url] }] : [];
  });
  const founder = people[0];
  const org = {
    "@type": "Organization",
    "@id": `${SITE}/#org`,
    name: "PhoeCord",
    url: SITE,
    logo: `${SITE}/favicon.svg`,
    sameAs: [REPO, DISCORD_INVITE],
    founder,
    member: people,
  };
  const team = {
    "@type": "Organization",
    "@id": `${SITE}/#team`,
    name: "PhoeCord team",
    url: `${SITE}/credits/`,
    parentOrganization: { "@id": `${SITE}/#org` },
    member: people,
  };
  const app = {
    "@type": "SoftwareApplication",
    "@id": `${SITE}/#app`,
    name: "PhoeCord",
    url: SITE,
    applicationCategory: "CommunicationApplication",
    operatingSystem: "Windows, macOS, Linux",
    license: "https://www.gnu.org/licenses/gpl-3.0.html",
    offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
    downloadUrl: `${SITE}/download/`,
    ...(version ? { softwareVersion: version.replace(/^v/, "") } : {}),
    author: { "@id": `${SITE}/#team` },
    publisher: { "@id": `${SITE}/#org` },
    contributor: people,
  };
  return { "@context": "https://schema.org", "@graph": [org, team, app] };
}
