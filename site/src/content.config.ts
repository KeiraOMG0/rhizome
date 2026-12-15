// Content collections: repository markdown rendered on the site at build time (no copies in site/).
//   docs       docs/<file> for every page in DOC_PAGES (src/data/docs.ts) -> /docs/<slug>
//   changelog  CHANGELOG.md -> /changelog and /changelog.xml
// Markdown is rendered by Astro's built-in pipeline; src/lib/repo-html.ts
// rewrites links and wraps tables.
import { defineCollection } from "astro:content";
import { glob } from "astro/loaders";
import { DOC_PAGES } from "./data/docs";

const docs = defineCollection({
  loader: glob({
    pattern: DOC_PAGES.map((p) => p.file),
    base: "../docs",
    generateId: ({ entry }) => entry,
  }),
});

const changelog = defineCollection({
  loader: glob({ pattern: "CHANGELOG.md", base: "..", generateId: ({ entry }) => entry }),
});

export const collections = { docs, changelog };
