// The feature cards on the Features page, grouped as shown there.
// `desc` is HTML (it may contain <code class="nb">); `cmd` is plain text (escaped when rendered).
// `status` is the card's one test status (see src/data/status.ts). It is hand-set but checked at
// build time against README.md "## What works": `readme` names the README rows (their Area text,
// as plain text) that the card stands for, and every one must have the same status.
import type { StatusKind } from "./status";
import { worksRow } from "../lib/readme";

export interface Feature {
  title: string;
  desc: string;
  cmd: string;
  status: StatusKind;
  /** The README "What works" rows (Area, plain text) this card corresponds to; at least one. */
  readme: string[];
}

// README Area texts, named once so several cards can share a row.
const R_DAEMON = "Daemon, app access approvals, manager app";
const R_CORE = "Apps, processes, files (incl. writes), diagnostics, performance + Perfetto";
const R_MODULES = "Modules (normal + root workers, enable/disable, module logs)";
const R_BACKUP = "App backup & restore (.rzb)";
const R_SHIZUKU = "Shizuku-compatible server (Shizuku apps get shell or root through Rhizome; steps aside for the real Shizuku)";
const R_TERMINAL = "Terminal (rhizome shell, advanced tier, off by default)";
const R_RESCUE = "Boot report and rescue";
const R_STORE = "Module store (signed repositories)";
const R_SETUP = "Setup screen, bundled module zip, bug reports (rhizome report)";
const R_NOROOT = "No-root mode (rhizome noroot start)";
const R_SETTINGS = "Settings screen / rhizome settings, update check, multi-user backup";
const R_SETTINGS_APPLY = "Settings apply when saved, hand edits of the config apply by themselves (settings reload)";

export const FEATURE_GROUPS: { title: string; features: Feature[] }[] = [
  {
    title: "Inspect",
    features: [
      {
        title: "Device diagnostics",
        desc: "Security, properties, mounts, services, battery, thermal, display, storage and network, each saying which source answered.",
        cmd: "rhizome device security",
        status: "device",
        readme: [R_CORE],
      },
      {
        title: "Performance and Perfetto",
        desc: "CPU per core with frequencies, memory, GPU, disks, power, thermals and busiest processes; live view and system traces with the device's own Perfetto.",
        cmd: "rhizome perf trace --duration 10s",
        status: "device",
        readme: [R_CORE],
      },
      {
        title: "Processes",
        desc: "List, filter and sort, tree, details and a live monitor. Kill works on app processes only.",
        cmd: "rhizome process list --sort cpu",
        status: "device",
        readme: [R_CORE],
      },
      {
        title: "Logs",
        desc: "Operation, daemon, crash, supervisor, helper and module logs through the daemon, or over adb when the daemon is down.",
        cmd: "rhizome logs daemon",
        status: "device",
        readme: [R_DAEMON, R_MODULES],
      },
    ],
  },
  {
    title: "Manage",
    features: [
      {
        title: "Apps",
        desc: "List and inspect packages, permissions and storage; install, uninstall, enable, disable and force-stop. Listing, inspecting and stopping also work for other Android users.",
        cmd: "rhizome apps info <pkg>",
        status: "device",
        readme: [R_CORE],
      },
      {
        title: "Files",
        desc: "Browse with mode, owner, SELinux context and mount; pull and atomic push. System partitions and other sensitive paths are refused for writes.",
        cmd: "rhizome fs ls /data/local/tmp",
        status: "device",
        readme: [R_CORE],
      },
      {
        title: "Backup and restore",
        desc: "Apps with their data as <code class=\"nb\">.rzb</code> archives, optionally with external data and OBB; inspect a backup offline.",
        cmd: "rhizome backup <pkg> -o dir",
        status: "emu",
        readme: [R_BACKUP],
      },
      {
        title: "Settings",
        desc: "Change the daemon's settings from any front-end. Changes apply as soon as they are saved, including edits made to the file by hand.",
        cmd: "rhizome settings set <key> <value>",
        status: "emu",
        readme: [R_SETTINGS, R_SETTINGS_APPLY],
      },
      {
        title: "Terminal",
        desc: "A shell or root shell on the device. Advanced tier: off unless the daemon config enables it, audited, never grantable to apps.",
        cmd: "rhizome shell --root",
        status: "emu",
        readme: [R_TERMINAL],
      },
    ],
  },
  {
    title: "Extend and share",
    features: [
      {
        title: "App access grants",
        desc: "Apps get nothing unless you approve them. The manager shows a prompt; grant and revoke per app from any front-end.",
        cmd: "rhizome grant <pkg> --caps ...",
        status: "device",
        readme: [R_DAEMON],
      },
      {
        title: "Plugin modules",
        desc: "APKs that add operations, enabled per app with their own capabilities and optional root worker; no code hooking.",
        cmd: "rhizome modules enable <pkg> --confirm",
        status: "device",
        readme: [R_MODULES],
      },
      {
        title: "Shizuku-compatible server",
        desc: "Apps built on the Shizuku API get shell or root through Rhizome, approved per app; steps aside for the real Shizuku. Tested with a test client.",
        cmd: "rhizome shizuku allow <pkg>",
        status: "emu",
        readme: [R_SHIZUKU],
      },
      {
        title: "Module store",
        desc: "Install and update modules from signed repositories, and publish your own. There is no public repository yet, so it cannot be used today.",
        cmd: "rhizome store search",
        status: "wip",
        readme: [R_STORE],
      },
    ],
  },
  {
    title: "Set up and recover",
    features: [
      {
        title: "Module install over adb",
        desc: "Release builds carry the module of their own version: install or update it through the root provider over adb, no daemon needed, then choose whether to reboot. Tested with Magisk, KernelSU, KernelSU Next and SukiSU.",
        cmd: "rhizome install-module --dry-run",
        status: "emu",
        readme: [R_SETUP],
      },
      {
        title: "Boot and rescue",
        desc: "Boot timeline and reasons, earlier boots' logs, disabling bad modules, undoing rescue changes and a kill switch, all working even when the daemon is down. The boot report is verified on real hardware, the rescue actions on the emulator.",
        cmd: "rhizome rescue status",
        status: "device",
        readme: [R_RESCUE],
      },
      {
        title: "No-root mode",
        desc: "On an unrooted phone, a reduced daemon runs as shell, started from a computer (or through Shizuku, still untested).",
        cmd: "rhizome noroot start",
        status: "emu",
        readme: [R_NOROOT],
      },
    ],
  },
];

// Build-time check: a card must not contradict the README rows it stands for.
for (const group of FEATURE_GROUPS) {
  for (const feature of group.features) {
    if (feature.readme.length === 0) throw new Error(`features.ts: card "${feature.title}" names no README row`);
    for (const area of feature.readme) {
      const row = worksRow(area);
      if (row.status !== feature.status) {
        throw new Error(
          `features.ts: card "${feature.title}" has status "${feature.status}" but README.md "What works" row "${area}" says "${row.status}" (${row.detail}); update the card`,
        );
      }
    }
  }
}
