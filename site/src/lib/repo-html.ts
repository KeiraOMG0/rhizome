// Adapts the HTML that Astro renders from repository markdown (docs/*.md, CHANGELOG.md; see
// src/content.config.ts) for the site. Astro 7's markdown processor takes plugins only through an
// extra package, so this works on the rendered HTML, whose shape the processor fixes (attributes
// in double quotes, text escaped). It:
//  - rewrites links: a doc with an on-site page -> that page, relative to the page showing it (so
//    the site also works below a base path), "#anchor" kept; any other relative repository link
//    (../README.md, CAPABILITIES.md#x, source files, folders) -> its GitHub URL on master
//  - wraps every <table> in a scrolling container, so wide tables never widen the page
//  - turns remote images into a link with the image's alt text (the CSP loads nothing remote)
//  - shows unknown raw HTML tags as text: CHANGELOG's "diag.<topic>" stays readable (GitHub shows
//    nothing there) instead of opening a <topic> element that never closes
import { onSitePath } from "../data/docs";

const REPO = "https://github.com/KeiraOMG0/rhizome";

/** HTML elements kept as they are (markdown output plus the raw HTML GitHub allows). */
const KNOWN = new Set(
  ("a abbr b blockquote br caption code col colgroup dd del details div dl dt em figcaption figure " +
    "h1 h2 h3 h4 h5 h6 hr i img input ins kbd li mark ol p picture pre q rp rt ruby s samp section " +
    "small source span strong sub summary sup table tbody td tfoot th thead time tr tt u ul var wbr")
    .split(" "),
);

const unescape = (s: string) => s.replace(/&amp;/g, "&").replace(/&quot;/g, '"');
const escape = (s: string) => s.replace(/&/g, "&amp;").replace(/"/g, "&quot;");

/** POSIX path normalisation ("docs/../README.md" -> "README.md"); undefined when it leaves the root. */
function normalize(p: string): string | undefined {
  const out: string[] = [];
  for (const seg of p.split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (!out.length) return undefined;
      out.pop();
    } else out.push(seg);
  }
  return out.join("/");
}

/** The site path `to` relative to the page at `from` (both like "/docs/backup"). */
export function relativeTo(from: string, to: string): string {
  const a = from.split("/").slice(1, -1); // folders of the page
  const b = to.split("/").slice(1);
  let i = 0;
  while (i < a.length && i < b.length - 1 && a[i] === b[i]) i++;
  return "../".repeat(a.length - i) + b.slice(i).join("/");
}

/** The href for a link found in `sourceRepo` (e.g. "docs/SECURITY.md"), shown on page `pagePath`. */
export function rewriteHref(href: string, sourceRepo: string, pagePath: string): string {
  if (/^[a-z][a-z0-9+.-]*:/i.test(href) || href.startsWith("//") || href.startsWith("#") || href === "") return href;
  const hash = href.indexOf("#");
  const rawPath = hash < 0 ? href : href.slice(0, hash);
  const anchor = hash < 0 ? "" : href.slice(hash);
  const dir = sourceRepo.includes("/") ? sourceRepo.slice(0, sourceRepo.lastIndexOf("/") + 1) : "";
  let decoded = rawPath;
  try {
    decoded = decodeURI(rawPath);
  } catch {
    // keep it as written
  }
  const target = normalize(rawPath.startsWith("/") ? decoded : dir + decoded);
  if (target === undefined) return href;
  const page = onSitePath(target);
  if (page) return relativeTo(pagePath, page) + anchor;
  // A folder (trailing slash or no extension) opens as a tree on GitHub, a file as a blob.
  const folder = rawPath.endsWith("/") || target === "" || !/\.[^/]+$/.test(target);
  return `${REPO}/${folder ? "tree" : "blob"}/master/${encodeURI(target)}${anchor}`;
}

/** Applies the adaptations above to `html`, rendered from `sourceRepo` and shown on `pagePath`. */
export function adaptRepoHtml(html: string, sourceRepo: string, pagePath: string): string {
  return html
    .replace(/<\/?([A-Za-z][A-Za-z0-9-]*)(?:\s[^<>]*)?\/?>/g, (tag, name: string) =>
      KNOWN.has(name.toLowerCase()) ? tag : tag.replace(/</g, "&lt;").replace(/>/g, "&gt;"))
    .replace(/<img\s([^>]*?)\/?>/g, (tag, attrs: string) => {
      const src = /\ssrc="([^"]*)"|^src="([^"]*)"/.exec(attrs);
      const url = src?.[1] ?? src?.[2] ?? "";
      if (!/^(https?:)?\/\//.test(url)) return tag;
      const alt = /(?:^|\s)alt="([^"]*)"/.exec(attrs)?.[1] || "image";
      return `<a href="${url}">${alt}</a>`;
    })
    .replace(/<a href="([^"]*)"/g, (_, href: string) => `<a href="${escape(rewriteHref(unescape(href), sourceRepo, pagePath))}"`)
    .replace(/<table>/g, '<div class="table-wrap" tabindex="0" role="region" aria-label="Table"><table>')
    .replace(/<\/table>/g, "</table></div>");
}
