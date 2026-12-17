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
 * Short names and index lines for the /docs index, for docs whose own title or opening paragraph
 * is too long or does not describe the doc. Without an entry the index uses the doc's "# " title
 * and its intro's first sentences (docs in DOC_PAGES use their description when they have one).
 */
export const DOC_INDEX: Record<string, { label?: string; summary?: string }> = {
  "INSTALL.md": { label: "Install", summary: "Installers, one-liners and uninstalling, for the CLI and Rhizome Desktop." },
  "ONBOARDING.md": { label: "First steps", summary: "The setup screen, the phone module and bug reports." },
  "UPDATES.md": { summary: "An opt-in check for new releases, and updating the CLI with one command." },
  "TROUBLESHOOTING.md": { summary: "When something does not connect: symptoms, fixes and where the logs are." },
  "PROVIDERS.md": { label: "Root providers", summary: "KernelSU, Magisk and APatch, and the tester checklist." },
  "NOROOT.md": { label: "No-root mode", summary: "A reduced daemon without root, as the adb shell user." },
  "DESKTOP.md": { summary: "The desktop app: the CLI in a window." },
  "MANAGER.md": { summary: "The app on the phone." },
  "CAPABILITIES.md": { summary: "The full list. Each capability is detected at runtime by the daemon." },
  "SETTINGS.md": { label: "Settings", summary: "The daemon's settings." },
  "DIAGNOSTICS.md": { label: "Diagnostics", summary: "Device topics and where they come from." },
  "PERFORMANCE.md": { label: "Performance", summary: "Snapshots, the live view and Perfetto traces." },
  "BACKUP.md": { label: "Backup and restore", summary: "An app and its data in one .rzb file, and back." },
  "RESCUE.md": { label: "Boot and rescue", summary: "What happened during a boot, and recovering from a bad module." },
  "TERMINAL.md": { label: "Terminal", summary: "The advanced-tier shell, off by default." },
  "SHIZUKU.md": { label: "Shizuku server", summary: "Shizuku apps through Rhizome." },
  "MODULES.md": { label: "Plugin modules", summary: "Adding operations with an APK." },
  "MODULE_AUTHORS.md": { label: "Writing a module", summary: "How to write, build, sign and publish one." },
  "STORE.md": { summary: "Installing and updating modules from signed repositories." },
  "SECURITY.md": { summary: "What Rhizome can and cannot do: access control, hardening and release signing." },
  "ARCHITECTURE.md": { summary: "How Rhizome is built: the daemon, the protocol, capabilities, the host side and the decisions behind them." },
  "PROTOCOL.md": { label: "Protocol", summary: "Framing, sessions and messages between the daemon and its clients." },
  "DEVELOPMENT.md": { summary: "Prerequisites, building from source and running the tests." },
  "CI.md": { label: "CI and releases", summary: "The GitHub Actions workflows and release automation." },
  "TESTING_EMULATOR.md": { label: "Testing on the emulator", summary: "One Android emulator rig per root provider." },
  "TESTING_MAGISK_EMULATOR.md": { label: "Testing Magisk on the emulator", summary: "Rooting the Android emulator with Magisk and testing that path end to end." },
  "MANAGER_PARITY_CORE.md": { label: "Manager parity: core", summary: "Daemon operations and CLI commands, and the manager screen that offers each." },
  "MANAGER_PARITY_EXT.md": { label: "Manager parity: extensions", summary: "The same for modules, store, backup, terminal, Shizuku, no-root mode and rescue." },
  "ULTIMATE_ROOT_ECOSYSTEM_PROPOSAL.md": { label: "Original proposal", summary: "Historical: the design proposal that became Rhizome." },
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
