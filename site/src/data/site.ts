// Site-wide facts used by the layout, the pages and sitemap.xml. Change them here only.

/** Public origin of the site, without a trailing slash (same as `site` in astro.config.mjs). */
export const SITE_URL = "https://rhizome.idlesys.xyz";

/** The release the site describes. */
export const VERSION = "0.14.0";

export const REPO = "https://github.com/KeiraOMG0/rhizome";
export const RELEASE_URL = `${REPO}/releases/tag/v${VERSION}`;

/** Shared Open Graph card. */
export const OG_IMAGE = `${SITE_URL}/img/og-card.png`;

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

/** Every indexable page, for sitemap.xml (404 is left out on purpose). */
export const SITEMAP: { path: string; lastmod?: string }[] = [
  { path: "/", lastmod: "2026-12-15" },
  { path: "/features", lastmod: "2026-12-15" },
  { path: "/install", lastmod: "2026-12-15" },
  { path: "/safety", lastmod: "2026-12-15" },
  { path: "/faq", lastmod: "2026-12-15" },
  { path: "/privacy.html" },
  { path: "/terms.html" },
];
