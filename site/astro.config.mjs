// @ts-check
import { defineConfig } from "astro/config";

// Static site: `npm run build` writes plain HTML to dist/. Pages build to features.html etc.
// (build.format "preserve"); the web server maps clean URLs like /features to features.html.
export default defineConfig({
  site: "https://rhizome.idlesys.xyz",
  output: "static",
  trailingSlash: "never",
  build: {
    // "preserve": pages/features.astro -> features.html, pages/docs/index.astro -> docs/index.html
    // (the web server serves /docs from docs/index.html, because the docs/ folder exists).
    format: "preserve",
    // Keep every stylesheet as a file; the production CSP allows only same-origin scripts.
    inlineStylesheets: "never",
  },
  // Readable output, close to the former hand-written pages.
  compressHTML: false,
  devToolbar: { enabled: false },
  // Astro injects no client scripts here: pages use no framework components, no <script>
  // without is:inline, and no view transitions or prefetch.
  prefetch: false,
  // Repository markdown (docs/*.md, CHANGELOG.md; src/content.config.ts), rendered by Astro's
  // built-in processor. No syntax highlighting: code blocks use the site's own colours. Links and
  // tables are adapted for the site afterwards (src/lib/repo-html.ts).
  markdown: {
    syntaxHighlight: false,
  },
});
