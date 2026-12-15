// Site-wide facts used by the layout, the pages and sitemap.xml. Change them here only.

/** Public origin of the site, without a trailing slash (same as `site` in astro.config.mjs). */
export const SITE_URL = "https://rhizome.idlesys.xyz";

import { CHANGELOG_ANCHOR, RELEASE_DATE, VERSION } from "../lib/release";

/**
 * The release the site describes. VERSION comes from version.env (RHIZOME_VERSION) at build time,
 * the changelog anchor and release date from that version's CHANGELOG.md heading; the build fails
 * when either is missing (see src/lib/release.ts).
 */
export { VERSION, RELEASE_DATE };

/**
 * Whether VERSION is published as a GitHub pre-release. Neither version.env nor CHANGELOG.md
 * records this and the build has no network, so it is set here by hand.
 * FLIP TO false WHEN A FULL (NON-PRE-RELEASE) VERSION SHIPS. While true, the version badges read
 * "vX.Y.Z (pre-release)".
 */
export const PRERELEASE = true;

/** The version as shown in badges: "v0.14.0" or "v0.14.0 (pre-release)". */
export const VERSION_LABEL = `v${VERSION}${PRERELEASE ? " (pre-release)" : ""}`;

export const REPO = "https://github.com/KeiraOMG0/rhizome";
export const RELEASE_URL = `${REPO}/releases/tag/v${VERSION}`;
/** This version's entry in CHANGELOG.md on GitHub. */
export const CHANGELOG_URL = `${REPO}/blob/master/CHANGELOG.md#${CHANGELOG_ANCHOR}`;

/** Every page title and og:title contains this phrase (scripts/site_check.py enforces it). */
export const TAGLINE = "root-first Android device administration";

/**
 * Shared Open Graph / Twitter card (1200x630 PNG), used by every page unless it passes its own
 * `ogImage` to the layout.
 * TODO(owner): design per-page cards (1200x630 PNG in public/img/, e.g. og-install.png) and pass
 * them from each page as `ogImage={{ src: `${SITE_URL}/img/og-install.png`, alt: "..." }}`.
 * Until then every page uses this one.
 */
export const OG_IMAGE = `${SITE_URL}/img/og-card.png`;
export const OG_IMAGE_ALT =
  "Rhizome: administer a rooted Android phone with typed, permissioned operations, not shell scraping. A terminal line reads rhizome device info --json.";

/** Keys for aria-current="page" in the header and footer. */
export type PageKey = "home" | "features" | "install" | "safety" | "faq" | "privacy" | "terms";

/** Main navigation (header), in order. `key` marks the current page. */
export const NAV: { href: string; label: string; key?: PageKey; className?: string }[] = [
  { href: "features", label: "Features", key: "features" },
  { href: "install", label: "Install", key: "install" },
  { href: "safety", label: "Safety", key: "safety" },
  { href: "faq", label: "FAQ", key: "faq" },
  { href: "features#docs", label: "Docs" },
  { href: REPO, label: "GitHub", className: "nav-gh" },
];

/**
 * Every indexable page, for sitemap.xml (404 is left out on purpose). <lastmod> is the release
 * date of VERSION from CHANGELOG.md (the build date if the heading has none).
 */
export const SITEMAP: { path: string; lastmod: string }[] = [
  "/",
  "/features",
  "/install",
  "/safety",
  "/faq",
  "/privacy.html",
  "/terms.html",
].map((path) => ({ path, lastmod: RELEASE_DATE }));

/** schema.org BreadcrumbList for a page one level below the landing page. */
export function breadcrumb(name: string, path: string): Record<string, unknown> {
  return {
    "@context": "https://schema.org",
    "@type": "BreadcrumbList",
    itemListElement: [
      { "@type": "ListItem", position: 1, name: "Rhizome", item: `${SITE_URL}/` },
      { "@type": "ListItem", position: 2, name, item: `${SITE_URL}${path}` },
    ],
  };
}
