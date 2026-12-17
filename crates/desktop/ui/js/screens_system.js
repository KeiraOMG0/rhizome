// @ts-check
// System screens: daemon settings, manager app, no-root mode, boot & rescue, installing the root
// module, bug report, and About (this app's version and update; the CLI's update check).
import { h, set, header, runInto, kv, table, tabs, field, checkbox, select, confirmArgs, dialog, pick, invoke, channel, state, setTimeoutSecs } from "./lib.js";

/** @typedef {import("./main.js").Screen} Screen */

/** The CLI's settings::needs_confirm rule (crates/cli/src/settings.rs). */
function needsConfirm(/** @type {string} */ key, /** @type {string} */ value) {
  const v = value.trim();
  const on = ["true", "1", "yes", "on"].includes(v);
  const off = ["false", "0", "no", "off"].includes(v);
  if (["terminal.enabled", "terminal.root", "files.allow_protected"].includes(key)) return on;
  if (["daemon.enabled", "daemon.autostart"].includes(key)) return off;
  return false;
}

/** @type {Screen} */
export const settings = {
  id: "settings",
  name: "Settings",
  render(el) {
    const out = h("div");
    const msg = h("div");
    const change = async (/** @type {any} */ s, /** @type {string} */ value) => {
      const danger = needsConfirm(s.key, value);
      const args = ["settings", "set", s.key, value];
      if (danger) args.push("--confirm");
      const ok = await dialog({ title: `Set ${s.key} to ${value}?`, body: h("div", null, s.description ? h("p", null, s.description) : null, danger ? h("p", { class: "status-warn" }, "A dangerous setting (advanced tier) or switching the daemon off.") : null), confirm: "Set", danger, args });
      if (ok) draw(await runInto(msg, args, { render: () => "" }));
    };
    const editor = (/** @type {any} */ s) => {
      if (!s.settable) return h("span", { class: "muted" }, "read-only");
      // kind: bool, enum (allowed "a,b,c"), int (allowed "min-max"), string.
      const choices = s.kind === "bool" ? ["true", "false"] : s.kind === "enum" && s.allowed ? String(s.allowed).split(",") : null;
      const input = choices ? select("", choices, String(s.value)).input : /** @type {HTMLInputElement} */ (h("input", { type: "text", value: s.value, size: 12, title: s.allowed || "" }));
      return h("span", { class: "row", style: "margin:0" }, input, h("button", { class: "small", onclick: () => change(s, /** @type {any} */ (input).value) }, "Set"));
    };
    const draw = (/** @type {any} */ v) => {
      if (!v) return;
      set(
        out,
        h(
          "div",
          { class: "card" },
          kv({ config_path: v.config_path, writable: v.writable, live_apply: v.live_apply, watching: v.watching, restart_required: v.restart_required, reload_pending: v.reload_pending, problems: v.problems, changed_key: v.changed_key, applied: v.applied }),
        ),
        table(
          (v.settings || []).map((/** @type {any} */ s) => ({ ...s, about: [s.description, s.note, s.allowed ? `Allowed: ${s.allowed}` : "", s.set_in_file === false ? "Not set in the config file (default in use)." : ""].filter(Boolean).join("\n") })),
          { cols: ["key", "value", "running", "default", "class", "applies", "about"], actions: editor },
        ),
      );
    };
    const load = async () => draw(await runInto(msg, ["settings"], { render: () => "" }));
    set(
      el,
      header("Settings", "The daemon's settings: value in the config file, value in use, who may change them. A change applies when saved (v0.13+ daemon).", "rhizome settings / settings set / settings reload / daemon restart"),
      h(
        "div",
        { class: "row" },
        h("button", { class: "primary", onclick: load }, "Refresh"),
        h("button", { onclick: async () => draw(await runInto(msg, ["settings", "reload"], { render: () => "" })) }, "Reload config file"),
        h(
          "button",
          {
            onclick: async () => {
              if (await dialog({ title: "Restart the daemon?", body: "Ends every open session, terminals included. A v0.13+ daemon does not need it for settings.", confirm: "Restart", danger: true, args: ["daemon", "restart"] })) await runInto(msg, ["daemon", "restart"]);
            },
          },
          "Restart daemon",
        ),
      ),
      msg,
      out,
    );
    load();
  },
};

const ADVANCED_CAPS = ["packages.manage", "files.write", "process.control", "system.control", "kernel.interface", "rescue", "backup", "terminal", "terminal.root", "settings.advanced", "mod.*"];

/** @type {Screen} */
export const manager = {
  id: "manager",
  name: "Manager app",
  render(el) {
    const adv = h("div");
    const net = h("div");
    const boxes = ADVANCED_CAPS.map((c) => checkbox(c, false));
    const on = async () => {
      const caps = ADVANCED_CAPS.filter((_, i) => boxes[i].input.checked);
      const args = ["manager", "advanced", "on", ...(caps.length ? ["--caps", caps.join(",")] : [])];
      if (await dialog({ title: "Turn on manager advanced mode?", body: caps.length ? `The manager app may then be granted: ${caps.join(", ")} (per action).` : "All dangerous capabilities except the terminal and settings.advanced (the CLI's default).", confirm: "Turn on", danger: true, args })) runInto(adv, args);
    };
    set(
      el,
      header("Manager app", "Manager advanced mode (off by default: while on, the manager app may be granted dangerous capabilities per action) and the manager's own network access.", "rhizome manager advanced / manager network"),
      h("h2", null, "Advanced mode"),
      h("div", { class: "row" }, boxes.map((b) => b.label)),
      h("div", { class: "row" }, h("button", { onclick: () => runInto(adv, ["manager", "advanced"]) }, "Status"), h("button", { class: "danger", onclick: on }, "Turn on"), h("button", { onclick: () => runInto(adv, ["manager", "advanced", "off"]) }, "Turn off")),
      adv,
      h("h2", null, "Network access"),
      h("p", { class: "muted" }, "Some ROMs block apps' network per app; Allow removes that block for the manager only (it uses the network for the store and updates)."),
      h(
        "div",
        { class: "row" },
        h("button", { onclick: () => runInto(net, ["manager", "network"]) }, "Status"),
        h("button", { onclick: async () => (await dialog({ title: "Allow the manager app's network?", confirm: "Allow", args: ["manager", "network", "allow"] })) && runInto(net, ["manager", "network", "allow"]) }, "Allow"),
      ),
      net,
    );
    runInto(adv, ["manager", "advanced"]);
    runInto(net, ["manager", "network"]);
  },
};

/** @type {Screen} */
export const noroot = {
  id: "noroot",
  name: "No-root mode",
  render(el) {
    const out = h("div");
    const restart = checkbox("Restart if running (push again)", false);
    const force = checkbox("Even with the root daemon running", false);
    const purge = checkbox("Delete its files too (--purge)", false);
    const start = async () => {
      const zip = await pick("file", { title: "Module zip (rhizome-module-*.zip) with the daemon for this phone", filters: [["Module zip", ["zip"]]] });
      if (!zip) return;
      const args = ["noroot", "start", "--from", String(zip)];
      if (restart.input.checked) args.push("--restart");
      if (force.input.checked) args.push("--force");
      if (await runInto(out, args)) window.dispatchEvent(new Event("rhizome-devices"));
    };
    set(
      el,
      header("No-root mode", "Rhizome without root: the daemon runs as the shell user (uid 2000) until the phone reboots, with what adb itself may do (docs/NOROOT.md).", "rhizome noroot start / stop / status"),
      h(
        "div",
        { class: "row" },
        h("button", { onclick: () => runInto(out, ["noroot", "status"]) }, "Status"),
        h("button", { class: "primary", onclick: start }, "Start from zip ..."),
        restart.label,
        force.label,
      ),
      h(
        "div",
        { class: "row" },
        h(
          "button",
          {
            onclick: async () => {
              const args = ["noroot", "stop", ...(purge.input.checked ? ["--purge"] : [])];
              if (await dialog({ title: "Stop the no-root daemon?", confirm: "Stop", args })) if (await runInto(out, args)) window.dispatchEvent(new Event("rhizome-devices"));
            },
          },
          "Stop",
        ),
        purge.label,
      ),
      out,
    );
    runInto(out, ["noroot", "status"]);
  },
};

/** @type {Screen} */
export const rescue = {
  id: "rescue",
  name: "Boot & rescue",
  render(el) {
    set(
      el,
      header("Boot & rescue", "Recover from bad modules (works over adb with root when the daemon is down) and read the boot report.", "rhizome rescue ... / rhizome boot"),
      tabs([
        {
          name: "Rescue",
          render: (b) => {
            const out = h("div");
            const offline = checkbox("Offline (skip the daemon: adb + root)", false);
            const off = () => (offline.input.checked ? ["--offline"] : []);
            const act = async (/** @type {string} */ what, /** @type {string[]} */ args, /** @type {string} */ body) => {
              const full = await confirmArgs(what, [...args, ...off()], { body });
              if (full) runInto(out, full);
            };
            set(
              b,
              h(
                "div",
                { class: "row" },
                h("button", { class: "primary", onclick: () => runInto(out, ["rescue", "status", ...off()]) }, "Status"),
                offline.label,
              ),
              h(
                "div",
                { class: "row" },
                h("button", { class: "danger", onclick: () => act("Disable every Rhizome module?", ["rescue", "disable-modules"], "Takes effect at once; Restore undoes it. Needs the running daemon (not Offline).") }, "Disable Rhizome modules"),
                h("button", { class: "danger", onclick: () => act("Disable the root provider's modules?", ["rescue", "disable-modules", "--provider"], "Every KernelSU/Magisk/APatch module except Rhizome's own gets its disable marker (next reboot).") }, "Disable provider modules"),
                h("button", { onclick: () => act("Undo what rescue disabled?", ["rescue", "restore"], "Re-enables exactly what rescue disabled since the last restore.") }, "Restore"),
                h("button", { class: "danger", onclick: () => act("Turn the kill switch ON?", ["rescue", "killswitch", "on"], "The daemon will not be started or restarted until you turn it off (/data/adb/rhizome/disable). The running one keeps working until it stops or the phone reboots; after that, use Offline here to turn it off.") }, "Kill switch on"),
                h("button", { onclick: () => act("Turn the kill switch off?", ["rescue", "killswitch", "off"], "The daemon starts again at the next boot (one that is still running simply keeps running).") }, "Kill switch off"),
              ),
              out,
            );
            runInto(out, ["rescue", "status"]);
          },
        },
        {
          name: "Boot report",
          render: (b) => {
            const out = h("div");
            const prev = field("Boot", { type: "number", value: "0", min: "0", max: "5", style: "width:60px", title: "0 = this boot, 1 = the previous one" });
            const kmsg = checkbox("Last kernel log", false);
            const max = field("KiB per log", { type: "number", min: "1", max: "1024", placeholder: "64", style: "width:70px", title: "How much of the end of each log to show (--max-bytes)" });
            const go = () => {
              const args = ["boot", "--previous", prev.input.value || "0", ...(kmsg.input.checked ? ["--kmsg"] : [])];
              if (max.input.value.trim()) args.push("--max-bytes", String(Math.round(Number(max.input.value) * 1024)));
              runInto(out, args);
            };
            set(b, h("div", { class: "row" }, prev.label, kmsg.label, max.label, h("button", { class: "primary", onclick: go }, "Show")), out);
            go();
          },
        },
      ]),
    );
  },
};

/** @type {Screen} */
export const installModule = {
  id: "install-module",
  name: "Install module",
  render(el) {
    const out = h("div");
    const provider = select("Root provider", ["", "kernelsu", "magisk", "apatch"]);
    const version = field("Release", { size: 10, placeholder: "newest" });
    const force = checkbox("Allow a downgrade", false);
    /** @type {string | null} */
    let zip = null;
    /** The module built into this app (release builds), else null. */
    /** @type {string | null} */
    let builtin = null;
    /** Use GitHub even though a built-in module exists. */
    let download = false;
    const RELEASE = "newest release from GitHub (checked against SHA256SUMS.txt)";
    const zipLabel = h("span", { class: "mono muted" }, RELEASE);
    const sourceText = () => (zip ? zip : version.input.value.trim() ? `release ${version.input.value.trim()} from GitHub` : builtin && !download ? `the module built into this app (${builtin}), no download` : RELEASE);
    const showSource = () => set(zipLabel, sourceText());
    version.input.addEventListener("input", showSource);
    const base = () => {
      const a = ["install-module"];
      if (zip) a.push(zip);
      else if (version.input.value.trim()) a.push("--version", version.input.value.trim());
      else if (builtin && download) a.push("--download");
      if (provider.input.value) a.push("--provider", provider.input.value);
      if (force.input.checked) a.push("--force");
      return a;
    };
    const go = async () => {
      // 1. Dry run: detect the provider, fetch and check the zip, compare versions.
      const plan = await runInto(out, [...base(), "--dry-run"]);
      if (!plan) return;
      const verb = plan.action || "install";
      const ok = await dialog({
        title: `${verb[0].toUpperCase()}${verb.slice(1)} Rhizome ${(plan.zip && plan.zip.module && plan.zip.module.version) || ""} with ${(plan.provider && plan.provider.name) || "the root provider"}?`,
        body: h("div", null, kv({ provider: plan.provider, installed: plan.installed, pending: plan.pending, zip: plan.zip && { source: plan.zip.source, verified_sha256sums: plan.zip.verified_sha256sums, module: plan.zip.module } }), h("p", { class: "muted" }, "The phone may show a root prompt for the shell: accept it.")),
        confirm: "Install",
        args: [...base(), "--yes", "--no-reboot"],
      });
      if (!ok) return;
      // 2. Install (no reboot), then ask about the reboot here.
      const done = await runInto(out, [...base(), "--yes", "--no-reboot"], { render: (v) => [h("p", { class: "status-ok" }, "Installed. It takes effect after a reboot."), kv(v)] });
      if (!done || !done.installed_ok) return;
      if (await dialog({ title: "Reboot the phone now?", body: "The new module starts after a reboot.", confirm: "Reboot now", cancel: "Later" })) {
        try {
          await invoke("reboot", { serial: state.serial || null });
          out.prepend(h("p", { class: "status-ok" }, "Rebooting ..."));
        } catch (e) {
          out.prepend(h("div", { class: "error" }, /** @type {any} */ (e).reason || String(e)));
        }
      }
    };
    // Shown once `about` says this build carries a module (release builds).
    const builtinBtn = h("button", { hidden: true, onclick: () => ((zip = null), (download = false), (version.input.value = ""), showSource()) }, "Built-in");
    set(
      el,
      header("Install module", "Install or update the Rhizome root module through the phone's root provider (KernelSU / Magisk / APatch), over adb without the daemon; then reboot. Not the same as Modules (Rhizome's APK modules).", "rhizome install-module"),
      h(
        "div",
        { class: "row" },
        h(
          "button",
          {
            onclick: async () => {
              const f = await pick("file", { title: "Module zip", filters: [["Module zip", ["zip"]]] });
              zip = f ? String(f) : null;
              showSource();
            },
          },
          "Local zip ...",
        ),
        builtinBtn,
        h("button", { onclick: () => ((zip = null), (download = true), showSource()) }, "Use a release"),
        zipLabel,
      ),
      h("div", { class: "row" }, version.label, provider.label, force.label),
      h("div", { class: "row" }, h("button", { class: "primary", onclick: go }, "Check and install ...")),
      out,
    );
    invoke("about").then((v) => {
      builtin = v.builtin_module || null;
      builtinBtn.hidden = !builtin;
      if (builtin) set(builtinBtn, `Built-in (${builtin})`);
      showSource();
    });
  },
};

/** @type {Screen} */
export const report = {
  id: "report",
  name: "Bug report",
  render(el) {
    const out = h("div");
    set(
      el,
      header("Bug report", "A redacted report (device, root provider, Rhizome versions, capabilities, daemon / crash / supervisor / helper logs) to attach to an issue. Works when the daemon is down. Read it before you share it.", "rhizome report"),
      h(
        "div",
        { class: "row" },
        h(
          "button",
          {
            class: "primary",
            onclick: async () => {
              const f = await pick("save", { title: "Save the report", name: `rhizome-report-${new Date().toISOString().replace(/[:.]/g, "-")}.txt` });
              if (f) runInto(out, ["report", "-o", String(f), "--force"]);
            },
          },
          "Write report ...",
        ),
      ),
      out,
    );
  },
};

/** @type {Screen} */
export const about = {
  id: "about",
  name: "About & updates",
  render(el) {
    const me = h("div");
    const upd = h("div");
    const cliOut = h("div");
    const check = async () => {
      set(upd, h("div", { class: "spinner" }, "asking GitHub ..."));
      try {
        const v = await invoke("app_update_check");
        set(
          upd,
          h("div", { class: v.update_available ? "status-warn" : "status-ok" }, v.update_available ? `Update available: ${v.latest} (this app is ${v.current})` : `Up to date (${v.current}; latest ${v.latest})`),
          v.update_hint ? h("p", null, v.update_hint) : null,
          v.can_install && v.update_available ? h("button", { class: "primary", onclick: install }, `Update to ${v.latest}`) : null,
          v.can_run_installer ? h("button", { class: "primary", onclick: () => viaInstaller(v) }, `Install ${v.latest} and restart`) : null,
          v.url ? h("p", { class: "mono muted" }, v.url) : null,
          v.changelog ? h("pre", null, v.changelog) : null,
        );
      } catch (e) {
        set(upd, h("div", { class: "error" }, /** @type {any} */ (e).reason || String(e)));
      }
    };
    /** Installed by a package: the app downloads the new installer, closes, runs it and reopens. */
    const viaInstaller = async (/** @type {any} */ v) => {
      const how = {
        msi: "The Windows installer runs with a progress bar (no admin needed) and keeps the parts you chose.",
        pkg: "The macOS Installer opens and asks for your password.",
        deb: "Your system asks for your password to install the package.",
        rpm: "Your system asks for your password to install the package.",
      }[/** @type {"msi"|"pkg"|"deb"|"rpm"} */ (v.installed_by)] || "";
      const body = `Downloads ${v.installer_asset} from the ${v.latest} release, checks it against SHA256SUMS.txt, closes Rhizome Desktop, runs the installer, then opens the app again. ${how} Open terminal sessions end.`;
      if (!(await dialog({ title: `Update to ${v.latest}?`, body, confirm: "Install and restart" }))) return;
      const prog = h("div", { class: "progress" });
      set(upd, h("div", { class: "spinner" }, "downloading the installer ..."), prog);
      try {
        const r = await invoke("app_update_installer", { progress: channel((t) => (prog.textContent += `${t}\n`)) });
        set(upd, h("p", { class: r.started ? "status-ok" : null }, r.started ? "Closing; the installer runs next and reopens the app." : r.reason || "Not started."), prog);
      } catch (e) {
        set(upd, h("div", { class: "error" }, /** @type {any} */ (e).reason || String(e)), prog);
      }
    };
    const install = async () => {
      if (!(await dialog({ title: "Update Rhizome Desktop?", body: "Downloads this platform's app from the release, checks it against SHA256SUMS.txt, tries it, then replaces this app. Restart afterwards.", confirm: "Update" }))) return;
      const prog = h("div", { class: "progress" });
      set(upd, h("div", { class: "spinner" }, "updating ..."), prog);
      try {
        const v = await invoke("app_update_install", { version: null, force: false, progress: channel((t) => (prog.textContent += `${t}\n`)) });
        set(upd, v.updated ? [h("p", { class: "status-ok" }, `Updated ${v.from} -> ${v.to}.`), h("button", { class: "primary", onclick: () => invoke("app_restart") }, "Restart now")] : h("p", null, v.reason || "Not updated."), prog);
      } catch (e) {
        set(upd, h("div", { class: "error" }, /** @type {any} */ (e).reason || String(e)), prog);
      }
    };
    /**
     * A button that shows a panel on the first click (running `load`) and hides it on the next.
     * @param {string} label @param {HTMLElement} out @param {() => any} load
     */
    const toggle = (label, out, load) => {
      const b = h("button", {}, label);
      b.onclick = () => {
        if (b.dataset.open) {
          delete b.dataset.open;
          set(out);
          set(b, label);
          return;
        }
        b.dataset.open = "1";
        set(b, "Hide");
        load();
      };
      return b;
    };
    const timeout = field("Daemon wait", { type: "number", min: "1", max: "600", value: String(state.timeout), style: "width:70px" });
    timeout.input.addEventListener("change", () => {
      setTimeoutSecs(Number(timeout.input.value));
      timeout.input.value = String(state.timeout);
    });
    set(
      el,
      header("About & updates", "Rhizome Desktop runs the same code as the rhizome command (one version for both). It contacts the network only when you check for or install an update (GitHub's release API)."),
      me,
      h("h2", null, "This app"),
      h("div", { class: "row" }, timeout.label, h("span", { class: "muted" }, "seconds to wait for the phone's daemon (the CLI's --timeout; default 5). Raise it for a slow phone or connection.")),
      h("div", { class: "row" }, toggle("Check for updates", upd, check)),
      upd,
      h("h2", null, "Latest Rhizome release"),
      h("p", { class: "muted" }, "The phone side updates separately: System › Install module (or the manager app)."),
      h("div", { class: "row" }, toggle("Show the latest release", cliOut, () => runInto(cliOut, ["update", "check"], { noDevice: true }))),
      cliOut,
    );
    invoke("about").then((v) => set(me, kv(v)));
  },
};


