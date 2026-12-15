// The feature cards on the Features page, grouped as shown there.
// `desc` is HTML (it may contain <code class="nb">); `cmd` is plain text (escaped when rendered).
// `status` lists the test-status tags, in order (see src/data/status.ts).
import type { StatusKind } from "./status";

export interface Feature {
  title: string;
  desc: string;
  cmd: string;
  status: StatusKind[];
}

export const FEATURE_GROUPS: { title: string; features: Feature[] }[] = [
  {
    title: "Inspect",
    features: [
      {
        title: "Device diagnostics",
        desc: "Security, properties, mounts, services, battery, thermal, display, storage and network, each saying which source answered.",
        cmd: "rhizome device security",
        status: ["device"],
      },
      {
        title: "Performance and Perfetto",
        desc: "CPU per core with frequencies, memory, GPU, disks, power, thermals and busiest processes; live view and system traces with the device's own Perfetto.",
        cmd: "rhizome perf trace --duration 10s",
        status: ["device"],
      },
      {
        title: "Processes",
        desc: "List, filter and sort, tree, details and a live monitor. Kill works on app processes only.",
        cmd: "rhizome process list --sort cpu",
        status: ["device"],
      },
      {
        title: "Logs",
        desc: "Operation, daemon, crash, supervisor, helper and module logs through the daemon, or over adb when the daemon is down.",
        cmd: "rhizome logs daemon",
        status: ["device"],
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
        status: ["device"],
      },
      {
        title: "Files",
        desc: "Browse with mode, owner, SELinux context and mount; pull and atomic push. System partitions and other sensitive paths are refused for writes.",
        cmd: "rhizome fs ls /data/local/tmp",
        status: ["device"],
      },
      {
        title: "Backup and restore",
        desc: "Apps with their data as <code class=\"nb\">.rzb</code> archives, optionally with external data and OBB; inspect a backup offline.",
        cmd: "rhizome backup <pkg> -o dir",
        status: ["emu"],
      },
      {
        title: "Settings",
        desc: "Change the daemon's settings from any front-end. Changes apply as soon as they are saved, including edits made to the file by hand.",
        cmd: "rhizome settings set <key> <value>",
        status: ["emu"],
      },
      {
        title: "Terminal",
        desc: "A shell or root shell on the device. Advanced tier: off unless the daemon config enables it, audited, never grantable to apps.",
        cmd: "rhizome shell --root",
        status: ["emu"],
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
        status: ["device"],
      },
      {
        title: "Plugin modules",
        desc: "APKs that add operations, enabled per app with their own capabilities and optional root worker; no code hooking.",
        cmd: "rhizome modules enable <pkg> --confirm",
        status: ["device"],
      },
      {
        title: "Shizuku-compatible server",
        desc: "Apps built on the Shizuku API get shell or root through Rhizome, approved per app; steps aside for the real Shizuku. Tested with a test client.",
        cmd: "rhizome shizuku allow <pkg>",
        status: ["emu"],
      },
      {
        title: "Module store",
        desc: "Install and update modules from signed repositories, and publish your own. There is no public repository yet, so it cannot be used today.",
        cmd: "rhizome store search",
        status: ["wip"],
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
        status: ["emu"],
      },
      {
        title: "Boot and rescue",
        desc: "Boot timeline and reasons, earlier boots' logs, disabling bad modules, undoing rescue changes and a kill switch, all working even when the daemon is down. The boot report is verified on a real phone, the rescue actions on the emulator.",
        cmd: "rhizome rescue status",
        status: ["device", "emu"],
      },
      {
        title: "No-root mode",
        desc: "On an unrooted phone, a reduced daemon runs as shell, started from a computer (or through Shizuku, still untested).",
        cmd: "rhizome noroot start",
        status: ["emu"],
      },
    ],
  },
];
