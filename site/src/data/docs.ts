// The repository's docs on the website: which docs/*.md files get an on-site page, and how the
// /docs index groups every doc. Pure data (read by src/lib/docs.ts, src/lib/repo-html.ts,
// src/content.config.ts and src/data/site.ts).

/**
 * Docs rendered on the site at /docs/<slug>, generated from docs/<file> at build time.
 * To publish another doc, add one line here. `description` is used only when the doc has no
 * intro paragraph that fits a meta description (50-170 characters); otherwise the intro is used.
 */
export const DOC_PAGES: { slug: string; file: string; description?: string }[] = [
  {
    slug: "troubleshooting",
    file: "TROUBLESHOOTING.md",
    description:
      "Symptoms and fixes for the Rhizome CLI, manager app and phone module: setup screens, connection errors, settings, boot safety, rescue steps and where the logs are.",
  },
  { slug: "backup", file: "BACKUP.md" },
  {
    slug: "security",
    file: "SECURITY.md",
    description:
      "Rhizome's security model: the adb trust boundary, the daemon's own access control, socket placement, hardening, advanced mode, network access and release signing.",
  },
];

/**
 * Index lines for docs whose opening paragraph does not describe the doc (the /docs index otherwise
 * uses the intro's first sentences; docs in DOC_PAGES use their description when they have one).
 */
export const DOC_SUMMARIES: Record<string, string> = {
  "ARCHITECTURE.md": "How Rhizome is built: the daemon, the protocol, capabilities, the host side and the decisions behind them.",
};

/** The on-site path ("/docs/backup", "/changelog") of a repository file, or undefined. */
export function onSitePath(repoPath: string): string | undefined {
  if (repoPath === "CHANGELOG.md") return "/changelog";
  const page = DOC_PAGES.find((p) => `docs/${p.file}` === repoPath);
  return page ? `/docs/${page.slug}` : undefined;
}

/**
 * How the /docs index groups docs/*.md, in order. A doc in docs/ that no group names is listed
 * under "More" so a new doc is never left out; the contributor group links to GitHub only.
 */
export const DOC_GROUPS: { title: string; id: string; files: string[]; contributors?: boolean }[] = [
  {
    title: "Getting started",
    id: "getting-started",
    files: ["INSTALL.md", "ONBOARDING.md", "UPDATES.md", "TROUBLESHOOTING.md", "PROVIDERS.md", "NOROOT.md"],
  },
  {
    title: "Using Rhizome",
    id: "using",
    files: [
      "DESKTOP.md", "MANAGER.md", "CAPABILITIES.md", "SETTINGS.md", "DIAGNOSTICS.md",
      "PERFORMANCE.md", "BACKUP.md", "RESCUE.md", "TERMINAL.md", "SHIZUKU.md",
    ],
  },
  { title: "Modules and the store", id: "modules", files: ["MODULES.md", "MODULE_AUTHORS.md", "STORE.md"] },
  { title: "Security and design", id: "design", files: ["SECURITY.md", "ARCHITECTURE.md", "PROTOCOL.md"] },
  {
    title: "For contributors",
    id: "contributors",
    contributors: true,
    files: [
      "DEVELOPMENT.md", "CI.md", "TESTING_EMULATOR.md", "TESTING_MAGISK_EMULATOR.md",
      "MANAGER_PARITY_CORE.md", "MANAGER_PARITY_EXT.md", "ULTIMATE_ROOT_ECOSYSTEM_PROPOSAL.md",
    ],
  },
];
