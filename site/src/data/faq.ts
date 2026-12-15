// Questions and answers: all on the FAQ page, those with `home: true` also on the landing page.
// `q` is plain text, `a` is HTML. `id` (optional) is an anchor other pages link to.

export interface Faq {
  id?: string;
  q: string;
  a: string;
  home?: boolean;
}

export const FAQ: Faq[] = [
  {
    q: "Does Rhizome replace adb?",
    a: "No. It runs on top of the stock adb server and adbd, and every stock <code class=\"nb\">adb</code> command keeps working on its own. Your computer needs Android platform-tools with a running adb server.",
    home: true,
  },
  {
    q: "Do I still need KernelSU, Magisk or APatch?",
    a: "Yes, for full use. Rhizome is never a root provider itself; it is installed as a module through yours. KernelSU (including KernelSU Next) is verified on real hardware, Magisk is verified on the emulator only, and APatch is built, untested. See <a href=\"install#providers\">where it has been tested</a>.",
    home: true,
  },
  {
    q: "How is it different from adb shell scripts?",
    a: "<code class=\"nb\">adb shell</code> runs commands and gives back text that breaks when Android changes its wording. Rhizome's daemon does the work itself and answers with typed data (<code class=\"nb\">--json</code> in the CLI) and clear errors, and each operation needs a permission. Stock adb keeps working next to it. <a href=\"compare\">Side-by-side comparison</a>.",
  },
  {
    q: "How does it compare to Shizuku?",
    a: "Shizuku lets apps call Android system APIs with adb or root rights. Rhizome includes a <a href=\"https://github.com/KeiraOMG0/rhizome/blob/master/docs/SHIZUKU.md\">Shizuku-compatible server</a> (and steps aside if the real Shizuku is installed), and adds its own daemon with a CLI, a desktop app, backups, diagnostics and rescue tools. <a href=\"compare\">Side-by-side comparison</a>.",
  },
  {
    id: "faq-noroot",
    q: "Can I use it without root?",
    a: "Partly. <a href=\"https://github.com/KeiraOMG0/rhizome/blob/master/docs/NOROOT.md\">No-root mode</a> starts a reduced daemon as the adb shell user from your computer (<code class=\"nb\">rhizome noroot start</code>); anything shell cannot do is reported as \"needs root\". It is verified on the emulator, and it stops at the next reboot.",
  },
  {
    q: "Is it safe to install?",
    a: "It is early software, so back up your device first. The guard rails: a capability check on every operation, a UNIX socket only with no network listener, a daemon that never goes online itself, a non-blocking start with a crash-loop guard, no changes to <code class=\"nb\">/system</code>, and a <a href=\"https://github.com/KeiraOMG0/rhizome/blob/master/docs/RESCUE.md\">rescue kill switch</a>. Details in <a href=\"safety\">Safety</a>.",
    home: true,
  },
  {
    q: "Why does Windows or macOS warn about the installer?",
    a: "The installers are not code-signed, because certificates cost money and Rhizome is an independent open-source project. You can check any download against the release's <code class=\"nb\">SHA256SUMS.txt</code> and its GitHub build attestation: <a href=\"install#verify\">how to get past the warning and verify a file</a>.",
  },
  {
    q: "Does it hook apps like Xposed or LSPosed?",
    a: "No. Plugin modules are APKs that add daemon operations, enabled per app, with no code injection. Rhizome will not reimplement LSPosed or Vector; use them alongside it.",
  },
  {
    q: "Which phones does it run on?",
    a: "An arm64 phone with Android 10 (API 29) or newer. It is used daily on a Pixel 8 Pro with Android 16 and SELinux enforcing.",
  },
  {
    q: "Who makes it, and what does \"early\" mean?",
    a: "One developer, <a href=\"https://github.com/KeiraOMG0\">KeiraOMG0</a>, builds Rhizome in the open and uses it daily on a Pixel 8 Pro. Actively developed; frequent releases. Commands and the protocol can still change before 1.0. What stays: the module never modifies <code class=\"nb\">/system</code>, the daemon never goes online, and every commit is built and tested in <a href=\"https://github.com/KeiraOMG0/rhizome/actions\">CI</a>.",
  },
  {
    q: "What does it cost?",
    a: "Nothing. Rhizome is free software under the GPL-3.0 (or any later version), developed in the open on <a href=\"https://github.com/KeiraOMG0/rhizome\">GitHub</a>. Bug reports go to the <a href=\"https://github.com/KeiraOMG0/rhizome/issues\">issue tracker</a>.",
    home: true,
  },
];
