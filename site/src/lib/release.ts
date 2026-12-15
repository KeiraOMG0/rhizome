// Build-time facts about the release the site describes, read from the repository root:
//   version.env   RHIZOME_VERSION=X.Y.Z  (the project's single source of truth for the version)
//   CHANGELOG.md  "## vX.Y.Z (YYYY-MM-DD)" (the release's heading: its GitHub anchor and date)
// Both are imported as text through Vite (`?raw`), so they are read during `astro build` /
// `astro dev` only, and the dev server reloads when they change. Anything missing or unparseable
// throws, so the build fails with a message saying what to fix instead of publishing a wrong
// version or a dead changelog link.
// This file imports nothing from src/data/site.ts (which re-exports from here), to avoid a cycle.
import VERSION_ENV from "../../../version.env?raw";
import CHANGELOG from "../../../CHANGELOG.md?raw";

function fail(msg: string): never {
  throw new Error(`[site] ${msg}`);
}

/** RHIZOME_VERSION from version.env, e.g. "0.14.0". */
function readVersion(env: string): string {
  const m = env.match(/^\s*RHIZOME_VERSION\s*=\s*["']?([^"'\s#]*)["']?\s*(?:#.*)?$/m);
  if (!m) fail("version.env has no RHIZOME_VERSION=X.Y.Z line");
  const v = m[1] ?? "";
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(v)) {
    fail(`version.env: RHIZOME_VERSION=${JSON.stringify(v)} is not a version like 0.14.0`);
  }
  return v;
}

/**
 * GitHub's anchor for a markdown heading: lower case, everything except letters, digits,
 * spaces, hyphens and underscores removed, spaces turned into hyphens.
 * "v0.14.0 (2026-12-15)" -> "v0140-2026-12-15".
 */
export function githubSlug(heading: string): string {
  return heading
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .replace(/\s/g, "-");
}

interface ChangelogEntry {
  /** The anchor GitHub gives the heading, without "#". */
  anchor: string;
  /** The release date from the heading, YYYY-MM-DD, or undefined when it has none. */
  date: string | undefined;
}

/** Finds the CHANGELOG heading of `version` and computes its GitHub anchor and date. */
function readChangelog(md: string, version: string): ChangelogEntry {
  const seen = new Map<string, number>();
  const esc = version.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const want = new RegExp(`^v?${esc}(?![0-9A-Za-z.-])`);
  let inFence = false;
  for (const line of md.split(/\r?\n/)) {
    if (/^\s*(```|~~~)/.test(line)) inFence = !inFence;
    if (inFence) continue;
    const h = line.match(/^#{1,6}\s+(.*?)\s*#*\s*$/);
    if (!h) continue;
    const text = h[1] ?? "";
    // Repeated headings get "-1", "-2", ... on GitHub, so count every heading before ours.
    const base = githubSlug(text);
    const n = seen.get(base) ?? 0;
    seen.set(base, n + 1);
    if (want.test(text)) {
      const date = text.match(/\((\d{4}-\d{2}-\d{2})\)/)?.[1];
      return { anchor: n ? `${base}-${n}` : base, date };
    }
  }
  return fail(`CHANGELOG.md has no heading for v${version} (want "## v${version} (YYYY-MM-DD)")`);
}

/** The released version, from version.env. */
export const VERSION = readVersion(VERSION_ENV);

const entry = readChangelog(CHANGELOG, VERSION);

/** The CHANGELOG.md anchor of this version's entry, e.g. "v0140-2026-12-15". */
export const CHANGELOG_ANCHOR = entry.anchor;

/**
 * The release date from the CHANGELOG heading (YYYY-MM-DD), or the build date when the heading
 * carries none. Used as <lastmod> in sitemap.xml.
 */
export const RELEASE_DATE = entry.date ?? new Date().toISOString().slice(0, 10);
