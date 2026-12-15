// CHANGELOG.md as rendered by the "changelog" content collection (src/content.config.ts), split
// into its "## " sections for /changelog and the Atom feed /changelog.xml. Heading ids are
// GitHub's anchors (Astro uses the same slugger; githubSlug in release.ts is the same rule), so
// "/changelog#v0140-2026-12-15" matches the GitHub link.
import { getEntry } from "astro:content";
import { adaptRepoHtml } from "./repo-html";

export interface ChangelogSection {
  /** The heading's id (its GitHub anchor), e.g. "v0140-2026-12-15" or "unreleased". */
  id: string;
  /** The heading text, e.g. "v0.14.0 (2026-12-15)". */
  heading: string;
  /** "0.14.0" for a release heading, undefined for "Unreleased". */
  version: string | undefined;
  /** YYYY-MM-DD from the heading, when it has one. */
  date: string | undefined;
  /** The section's HTML after its heading. */
  html: string;
}

export interface Changelog {
  /** HTML before the first "## " heading (the "# Changelog" title and the intro). */
  head: string;
  sections: ChangelogSection[];
}

function decode(s: string): string {
  return s.replace(/<[^>]+>/g, "").replace(/&#x([0-9a-f]+);/gi, (_, h: string) => String.fromCodePoint(parseInt(h, 16)))
    .replace(/&#(\d+);/g, (_, d: string) => String.fromCodePoint(Number(d)))
    .replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&");
}

export async function loadChangelog(): Promise<Changelog> {
  const entry = await getEntry("changelog", "CHANGELOG.md");
  const rendered = entry?.rendered?.html;
  if (!rendered) throw new Error("[site] CHANGELOG.md: not found or not rendered (src/content.config.ts)");
  const html = adaptRepoHtml(rendered, "CHANGELOG.md", "/changelog");
  const parts = html.split(/(?=<h2 id="[^"]*">)/);
  const head = parts[0]?.startsWith("<h2") ? "" : (parts.shift() ?? "");
  const sections = parts.map((part) => {
    const m = /^<h2 id="([^"]*)">([\s\S]*?)<\/h2>/.exec(part);
    if (!m) throw new Error(`[site] CHANGELOG.md: unexpected section start ${part.slice(0, 60)}`);
    const heading = decode(m[2] ?? "").trim();
    return {
      id: m[1] ?? "",
      heading,
      version: /^v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)/.exec(heading)?.[1],
      date: /\((\d{4}-\d{2}-\d{2})\)/.exec(heading)?.[1],
      html: part.slice(m[0].length).trim(),
    };
  });
  return { head, sections };
}
