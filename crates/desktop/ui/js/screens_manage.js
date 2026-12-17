// @ts-check
// Management screens: apps, files, app access (grants), modules, store, backup & restore,
// terminal, Shizuku. Changes ask first (the CLI's --confirm) and show the equivalent command.
import { h, set, header, runInto, kv, table, tabs, field, checkbox, select, confirmArgs, dialog, pick, invoke, channel, state, cli } from "./lib.js";

/** @typedef {import("./main.js").Screen} Screen */

/**
 * What the daemon allows right now: the running values of terminal.enabled / terminal.root
 * (`rhizome settings --json`). `null` when they can't be read (old daemon, no access): then the
 * app asks before a root shell like the CLI's warning, and the daemon still decides.
 * @returns {Promise<{shell: boolean, root: boolean} | null>}
 */
async function terminalAllowed() {
  try {
    const v = await cli(["settings"]);
    /** @type {Record<string, string>} */
    const run = {};
    for (const s of (v && v.settings) || []) run[s.key] = String(s.running);
    if (!("terminal.enabled" in run)) return null;
    const shell = run["terminal.enabled"] === "true";
    return { shell, root: shell && run["terminal.root"] === "true" };
  } catch {
    return null;
  }
}

// ------------------------------------------------------------------ apps

/** @type {Screen} */
export const apps = {
  id: "apps",
  name: "Apps",
  render(el) {
    const out = h("div");
    const detail = h("div");
    const system = checkbox("System apps", false);
    const user = field("User", { type: "number", value: "0", style: "width:60px" });
    const filter = field("Filter", { size: 22 });
    /** @type {any[]} */
    let all = [];
    const draw = () => {
      const f = filter.input.value.trim().toLowerCase();
      const rows = all.filter((a) => !f || `${a.package} ${a.label}`.toLowerCase().includes(f));
      set(out, h("p", { class: "muted" }, `${rows.length} apps`), table(rows, { cols: ["package", "label", "version_name", "system", "enabled", "installer"], onRow: (a) => open(a.package) }));
    };
    filter.input.addEventListener("input", draw);
    const load = async () => {
      const args = ["apps", "list", "--user", user.input.value || "0"];
      if (system.input.checked) args.push("--system");
      const v = await runInto(out, args, { render: () => "" });
      if (Array.isArray(v)) {
        all = v;
        draw();
      }
    };
    const open = (/** @type {string} */ pkg) => appDetail(detail, pkg, user.input.value || "0", load);
    set(
      el,
      header("Apps", "Installed apps: details, permissions, storage, and install / uninstall / enable / disable / force stop.", "rhizome apps ..."),
      h(
        "div",
        { class: "row" },
        system.label,
        user.label,
        filter.label,
        h("button", { class: "primary", onclick: load }, "Refresh"),
        h("button", { onclick: () => install(detail, load) }, "Install APK ..."),
      ),
      detail,
      out,
    );
    load();
  },
};

async function install(/** @type {HTMLElement} */ out, /** @type {() => void} */ after) {
  const apk = await pick("file", { title: "Choose an APK", filters: [["APK", ["apk"]]] });
  if (!apk) return;
  const down = checkbox("Allow a downgrade", false);
  const yes = await dialog({ title: "Install this APK?", body: h("div", null, h("p", { class: "mono" }, apk), down.label), confirm: "Install", args: ["apps", "install", apk, "--confirm"] });
  if (!yes) return;
  const args = ["apps", "install", String(apk), "--confirm"];
  if (down.input.checked) args.push("--downgrade");
  if (await runInto(out, args)) after();
}

function appDetail(/** @type {HTMLElement} */ box, /** @type {string} */ pkg, /** @type {string} */ user, /** @type {() => void} */ reload) {
  const body = h("div");
  const act = async (/** @type {string} */ what, /** @type {string[]} */ args, /** @type {any} */ extra = {}) => {
    const full = await confirmArgs(what, args, extra);
    if (full && (await runInto(msg, full))) reload();
  };
  const msg = h("div");
  const keep = checkbox("Keep data", false);
  // Only info, permissions (reading) and force stop carry an Android user in the protocol; the
  // rest acts on user 0, so it is off while another user's apps are shown (docs/DESKTOP.md).
  const main = Number(user) === 0;
  const only0 = main ? {} : { disabled: true, title: "Works for Android user 0 only" };
  set(
    box,
    h(
      "div",
      { class: "card" },
      h("h2", null, main ? pkg : `${pkg} (Android user ${user})`),
      main ? null : h("p", { class: "status-warn" }, "Storage, Enable, Disable, Uninstall and permission changes work for Android user 0 only. Info, Permissions and Force stop are for the user shown."),
      h(
        "div",
        { class: "row" },
        h("button", { onclick: () => runInto(body, ["apps", "info", pkg, "--user", user]) }, "Info"),
        h("button", { onclick: () => perms() }, "Permissions"),
        h("button", { ...only0, onclick: () => runInto(body, ["apps", "storage", pkg]) }, "Storage"),
        h("button", { onclick: () => act(`Force stop ${pkg}?`, ["apps", "stop", pkg, "--user", user]) }, "Force stop"),
        h("button", { ...only0, onclick: () => act(`Enable ${pkg}?`, ["apps", "enable", pkg]) }, "Enable"),
        h("button", { ...only0, onclick: () => act(`Disable ${pkg}?`, ["apps", "disable", pkg], { body: "Reversible with Enable." }) }, "Disable"),
        h("button", { ...only0, class: "danger", onclick: () => act(`Uninstall ${pkg}?`, keep.input.checked ? ["apps", "uninstall", pkg, "--keep-data"] : ["apps", "uninstall", pkg]) }, "Uninstall"),
        keep.label,
        h("button", { onclick: () => set(box) }, "Close"),
      ),
      msg,
      body,
    ),
  );
  runInto(body, ["apps", "info", pkg, "--user", user]);
  async function perms() {
    const v = await runInto(body, ["apps", "permissions", pkg, "--user", user], { render: () => "" });
    if (!v) return;
    const rows = Array.isArray(v) ? v : v.permissions || [];
    const name = (/** @type {any} */ r) => r.name || r.permission;
    set(
      body,
      h("p", { class: "muted" }, `${rows.length} requested, ${rows.filter((/** @type {any} */ r) => r.granted).length} granted. Only runtime (dangerous) permissions can be granted or revoked; the phone refuses the others.`),
      table(rows, {
        actions: (r) =>
          r.granted
            ? h("button", { ...only0, class: "small", onclick: () => act(`Revoke ${name(r)} from ${pkg}?`, ["apps", "perm-revoke", pkg, name(r)]) }, "Revoke")
            : h("button", { ...only0, class: "small", onclick: () => act(`Grant ${name(r)} to ${pkg}?`, ["apps", "perm-grant", pkg, name(r)]) }, "Grant"),
      }),
    );
  }
}

// ------------------------------------------------------------------ files

/** @type {Screen} */
export const files = {
  id: "files",
  name: "Files",
  render(el) {
    let cwd = "/sdcard";
    const out = h("div");
    const msg = h("div");
    const crumbs = h("div", { class: "breadcrumb" });
    const path = field("Path", { size: 40, value: cwd });
    const hidden = checkbox("Hidden files", false);
    const join = (/** @type {string} */ a, /** @type {string} */ b) => (a.endsWith("/") ? a + b : `${a}/${b}`);
    const go = async (/** @type {string} */ p) => {
      cwd = p || "/";
      path.input.value = cwd;
      const parts = cwd.split("/").filter(Boolean);
      set(crumbs, h("a", { onclick: () => go("/") }, "/"), parts.map((s, i) => [h("a", { onclick: () => go("/" + parts.slice(0, i + 1).join("/")) }, s), "/"]));
      const args = ["fs", "ls", cwd];
      if (hidden.input.checked) args.push("-a");
      await runInto(out, args, {
        render: (v) => [
          v.resolved_path ? h("p", { class: "muted" }, `${v.path} -> ${v.resolved_path}`) : null,
          v.truncated ? h("p", { class: "status-warn" }, `Showing ${v.entries.length} of ${v.total} entries.`) : null,
          table((v.entries || []).map((/** @type {any} */ e) => (e.symlink_target ? { ...e, name: `${e.name} -> ${e.symlink_target}`, file: e.name } : { ...e, file: e.name })), {
            cols: ["name", "type", "size", "permissions", "owner", "group", "mtime_ms"],
            onRow: (e) => (e.type === "dir" ? go(join(cwd, e.file)) : e.type === "symlink" && !e.error ? openLink(join(cwd, e.file)) : stat(join(cwd, e.file))),
            actions: (e) => [
              e.type === "file" ? h("button", { class: "small", onclick: () => pull(join(cwd, e.file), e.file, false) }, "Pull") : null,
              h("button", { class: "small", onclick: () => stat(join(cwd, e.file)) }, "Stat"),
              h("button", { class: "small", onclick: () => rename(join(cwd, e.file)) }, "Move"),
              h("button", { class: "small", onclick: () => chmod(join(cwd, e.file), e.mode) }, "Chmod"),
              h("button", { class: "small", onclick: () => chown(join(cwd, e.file)) }, "Chown"),
              h("button", { class: "small danger", onclick: () => rm(join(cwd, e.file), e.type === "dir") }, "Delete"),
            ],
            empty: "Empty directory.",
          }),
        ],
      });
    };
    const refresh = () => go(cwd);
    const stat = (/** @type {string} */ p) => runInto(msg, ["fs", "stat", p]);
    // A symlink: open it when it leads to a folder; otherwise show what it is (and offer Pull).
    const openLink = async (/** @type {string} */ p) => {
      try {
        await cli(["fs", "ls", p]);
        go(p);
      } catch {
        await stat(p);
        msg.append(h("div", { class: "row" }, h("button", { class: "small", onclick: () => pull(p, p.split("/").pop() || "file", true) }, "Pull the file it points to")));
      }
    };
    const pull = async (/** @type {string} */ p, /** @type {string} */ name, /** @type {boolean} */ link) => {
      const dest = await pick("save", { title: "Save as", name });
      if (!dest) return;
      const args = ["fs", "pull", p, String(dest), "--force"];
      if (link) args.push("--follow");
      runInto(msg, args);
    };
    const push = async () => {
      const local = await pick("file", { title: "File to copy to the phone" });
      if (!local) return;
      const force = checkbox("Replace an existing file", false);
      const mode = field("Mode", { size: 5, placeholder: "0644" });
      const target = join(cwd, "");
      const ok = await dialog({ title: `Copy to ${target}?`, body: h("div", null, h("p", { class: "mono" }, local), h("div", { class: "row" }, force.label, mode.label)), confirm: "Copy", args: ["fs", "push", local, target] });
      if (!ok) return;
      const args = ["fs", "push", String(local), target];
      if (force.input.checked) args.push("--force");
      if (mode.input.value.trim()) args.push("--mode", mode.input.value.trim());
      if (await runInto(msg, args)) refresh();
    };
    const mkdir = async () => {
      const name = field("Name", { size: 30 });
      if (!(await dialog({ title: `New folder in ${cwd}`, body: name.label, confirm: "Create" })) || !name.input.value.trim()) return;
      if (await runInto(msg, ["fs", "mkdir", join(cwd, name.input.value.trim())])) refresh();
    };
    const rename = async (/** @type {string} */ from) => {
      const to = field("New path", { size: 50, value: from });
      const force = checkbox("Replace an existing destination", false);
      if (!(await dialog({ title: `Move ${from}`, body: h("div", null, to.label, force.label), confirm: "Move" }))) return;
      const args = ["fs", "mv", from, to.input.value.trim()];
      if (force.input.checked) args.push("--force");
      if (await runInto(msg, args)) refresh();
    };
    const chmod = async (/** @type {string} */ p, /** @type {string} */ mode) => {
      const m = field("Mode (octal)", { size: 6, value: mode || "" });
      if (!(await dialog({ title: `Permissions of ${p}`, body: m.label, confirm: "Change", args: ["fs", "chmod", m.input.value || "MODE", p] }))) return;
      if (await runInto(msg, ["fs", "chmod", m.input.value.trim(), p])) refresh();
    };
    const chown = async (/** @type {string} */ p) => {
      const o = field("Owner", { size: 24, placeholder: "user[:group], e.g. system:media_rw" });
      if (!(await dialog({ title: `Owner of ${p}`, body: h("div", null, o.label, h("p", { class: "muted" }, "Numbers, Android names (root, system, shell, media_rw ...), u0_a123 or a package name.")), confirm: "Change" }))) return;
      if (await runInto(msg, ["fs", "chown", p, o.input.value.trim()])) refresh();
    };
    const rm = async (/** @type {string} */ p, /** @type {boolean} */ dir) => {
      const rec = checkbox("Everything in it (-r)", false);
      const args = await confirmArgs(`Delete ${p}?`, ["fs", "rm", p], { body: dir ? h("div", null, h("p", null, "An empty folder is removed; with -r the whole tree (never across a mount)."), rec.label) : "This cannot be undone." });
      if (!args) return;
      if (dir && rec.input.checked) args.splice(3, 0, "-r");
      if (await runInto(msg, args)) refresh();
    };
    path.input.addEventListener("keydown", (e) => e.key === "Enter" && go(path.input.value.trim()));
    hidden.input.addEventListener("change", refresh);
    set(
      el,
      header("Files", "Browse the phone's file system; pull and push files; create, move, chmod, chown and delete (writes need files.write; protected paths are refused).", "rhizome fs ..."),
      h(
        "div",
        { class: "row" },
        path.label,
        h("button", { class: "primary", onclick: () => go(path.input.value.trim()) }, "Go"),
        h("button", { onclick: () => go(cwd.replace(/\/[^/]*\/?$/, "") || "/") }, "Up"),
        hidden.label,
        h("button", { onclick: push }, "Push file here ..."),
        h("button", { onclick: mkdir }, "New folder"),
      ),
      crumbs,
      msg,
      out,
    );
    go(cwd);
  },
};

// ------------------------------------------------------------------ grants

/** @type {Screen} */
export const grants = {
  id: "grants",
  name: "App access",
  render(el) {
    const out = h("div");
    const msg = h("div");
    const pkg = field("Package", { size: 28 });
    const caps = field("Capabilities", { size: 34, placeholder: "comma-separated; default: all non-dangerous" });
    const grant = async (/** @type {string} */ p, /** @type {string} */ c) => {
      const args = ["grant", p];
      if (c) args.push("--caps", c);
      if (await dialog({ title: `Grant ${p} access to the daemon?`, body: c ? `Capabilities: ${c}` : "All non-dangerous capabilities it may use.", confirm: "Grant", args })) render(await runInto(msg, args));
    };
    const deny = async (/** @type {string} */ p, /** @type {boolean} */ once) => {
      const args = once ? ["deny", p, "--once"] : ["deny", p];
      if (await dialog({ title: `Deny ${p}?`, body: once ? "Only this request: it may ask again after a minute." : "Remembered: it is refused without asking until you revoke the decision.", confirm: "Deny", danger: true, args })) render(await runInto(msg, args));
    };
    const revoke = async (/** @type {string} */ p) => {
      if (await dialog({ title: `Remove the decision for ${p}?`, body: "Its grant (or remembered deny) is removed; it asks again next time.", confirm: "Revoke", danger: true, args: ["revoke", p] })) render(await runInto(msg, ["revoke", p]));
    };
    const render = (/** @type {any} */ v) => {
      if (!v) return;
      set(
        out,
        h("h2", null, "Waiting for approval"),
        table(v.pending || [], { empty: "No app is waiting.", actions: (r) => [h("button", { class: "small primary", onclick: () => grant(r.package, (r.requested_capabilities || []).join(",")) }, "Grant requested"), h("button", { class: "small", onclick: () => grant(r.package, "") }, "Grant default"), h("button", { class: "small danger", onclick: () => deny(r.package, false) }, "Deny"), h("button", { class: "small", onclick: () => deny(r.package, true) }, "Deny once")] }),
        h("h2", null, "Decisions"),
        table(v.grants || [], { empty: "No app has a decision yet.", cols: ["package", "uid", "decision", "capabilities", "decided_at_ms"], onRow: (r) => set(msg, h("div", { class: "card" }, h("h2", null, r.package), kv(r))), actions: (r) => h("button", { class: "small danger", onclick: () => revoke(r.package) }, "Revoke") }),
      );
    };
    set(
      el,
      header("App access", "Apps that use the daemon (grants) and apps waiting for approval. Granting or denying answers a waiting request.", "rhizome grants / grant / deny / revoke"),
      h("div", { class: "row" }, pkg.label, caps.label, h("button", { class: "primary", onclick: () => pkg.input.value.trim() && grant(pkg.input.value.trim(), caps.input.value.trim()) }, "Grant"), h("button", { onclick: async () => render(await runInto(msg, ["grants"], { render: () => "" })) }, "Refresh")),
      msg,
      out,
    );
    runInto(msg, ["grants"], { render: () => "" }).then(render);
  },
};

// ------------------------------------------------------------------ modules

/** @type {Screen} */
export const modules = {
  id: "modules",
  name: "Modules",
  render(el) {
    const out = h("div");
    const msg = h("div");
    const enable = async (/** @type {any} */ m) => {
      const caps = field("Capabilities", { size: 40, value: "", placeholder: `default: requested non-dangerous (${(m.requested_capabilities || []).join(", ")})` });
      const root = checkbox("Allow its root worker (runs as root: full device control)", false);
      const ok = await dialog({ title: `Enable ${m.package}?`, body: h("div", null, caps.label, m.has_root_worker ? root.label : null), confirm: "Enable", danger: !!m.has_root_worker });
      if (!ok) return;
      const args = ["modules", "enable", m.package];
      if (caps.input.value.trim()) args.push("--caps", caps.input.value.trim());
      if (root.input.checked) args.push("--allow-root");
      args.push("--confirm");
      if (await runInto(msg, args)) load();
    };
    const disable = async (/** @type {any} */ m) => {
      const args = await confirmArgs(`Disable ${m.package}?`, ["modules", "disable", m.package], { body: "Revokes its grant and stops its root worker." });
      if (args && (await runInto(msg, args))) load();
    };
    const call = async (/** @type {any} */ m) => {
      const op = select("Operation", m.operations && m.operations.length ? m.operations : [""]);
      const payload = field("Payload (UTF-8)", { size: 40 });
      if (!(await dialog({ title: `Call an operation of ${m.package}`, body: h("div", null, op.label, payload.label), confirm: "Call" }))) return;
      const args = ["mod", m.package, op.input.value];
      if (payload.input.value) args.push("--payload", payload.input.value);
      runInto(msg, args);
    };
    const logsOf = (/** @type {any} */ m) => runInto(msg, ["logs", "module", m.package, "-n", "200"], { render: (v) => h("pre", null, (v || []).map((/** @type {any} */ x) => (typeof x === "string" ? x : JSON.stringify(x))).join("\n") || "(empty)") });
    const load = () =>
      runInto(out, ["modules"], {
        render: (v) =>
          table((v && v.modules) || [], {
            cols: ["package", "name", "version_name", "state", "problem", "granted_capabilities", "has_root_worker", "root_enabled"],
            empty: "No Rhizome modules installed (the Store installs them).",
            onRow: (m) => set(msg, h("div", { class: "card" }, h("h2", null, m.name || m.package), kv(m))),
            actions: (m) => [
              h("button", { class: "small primary", onclick: () => enable(m) }, "Enable"),
              h("button", { class: "small", onclick: () => disable(m) }, "Disable"),
              h("button", { class: "small", onclick: () => call(m) }, "Call"),
              m.has_root_worker ? h("button", { class: "small", onclick: () => logsOf(m) }, "Logs") : null,
            ],
          }),
      });
    set(el, header("Modules", "Rhizome's APK modules (not the root module): enable with chosen capabilities, disable, call their operations, read their worker logs. Click a module for every detail.", "rhizome modules / mod / logs module"), h("div", { class: "row" }, h("button", { class: "primary", onclick: load }, "Refresh")), msg, out);
    load();
  },
};

// ------------------------------------------------------------------ store

/** @type {Screen} */
export const store = {
  id: "store",
  name: "Store",
  render(el) {
    const msg = h("div");
    set(
      el,
      header("Store", "Signed module repositories: search, details, install (disabled until you enable it), updates; and the repository builder for publishers. Only the repositories you add are contacted.", "rhizome store ..."),
      msg,
      tabs([
        {
          name: "Search",
          render: (b) => {
            const q = field("Search", { size: 30 });
            const out = h("div");
            const go = () => runInto(out, q.input.value.trim() ? ["store", "search", q.input.value.trim()] : ["store", "search"], { onError: (/** @type {any} */ e) => (e && e.error === "NOT_FOUND" && /no repositories/.test(e.reason || "") ? h("p", { class: "muted" }, "No repositories yet: add one on the Repositories tab.") : null), render: (v) => table(Array.isArray(v) ? v : (v && (v.modules || v.results)) || [], { empty: "Nothing found (add a repository first).", actions: (m) => [h("button", { class: "small", onclick: () => runInto(msg, ["store", "info", m.package]) }, "Info"), h("button", { class: "small primary", onclick: () => install(m.package) }, "Install")] }) });
            q.input.addEventListener("keydown", (e) => e.key === "Enter" && go());
            set(b, h("div", { class: "row" }, q.label, h("button", { class: "primary", onclick: go }, "Search")), out);
            go();
          },
        },
        {
          name: "Updates",
          render: (b) => {
            const out = h("div");
            const load = () => runInto(out, ["store", "updates"], { onError: (/** @type {any} */ e) => (e && e.error === "NOT_FOUND" && /no repositories/.test(e.reason || "") ? h("p", { class: "muted" }, "No repositories yet: add one on the Repositories tab.") : null), render: (v) => table(Array.isArray(v) ? v : (v && (v.updates || v.modules)) || [], { empty: "Everything is up to date.", actions: (m) => h("button", { class: "small primary", onclick: () => update([m.package]) }, "Update") }) });
            set(b, h("div", { class: "row" }, h("button", { onclick: load }, "Check"), h("button", { class: "primary", onclick: () => update([]) }, "Update all")), out);
            load();
          },
        },
        {
          name: "Repositories",
          render: (b) => {
            const out = h("div");
            const url = field("URL", { size: 40 });
            const key = field("Public key (hex)", { size: 40 });
            const load = () => runInto(out, ["store", "repos"], { render: (v) => table(Array.isArray(v) ? v : (v && v.repos) || [], { empty: "No repositories yet.", actions: (r) => h("button", { class: "small danger", onclick: () => remove(r.url || r.name) }, "Remove") }) });
            const add = async () => {
              const args = ["store", "add", url.input.value.trim(), "--key", key.input.value.trim()];
              if (await dialog({ title: "Add this repository?", body: "Its index is fetched and checked with the key before it is saved.", confirm: "Add", args })) if (await runInto(msg, args)) load();
            };
            const remove = async (/** @type {string} */ r) => {
              if (await dialog({ title: `Remove ${r}?`, confirm: "Remove", danger: true, args: ["store", "remove", r] })) if (await runInto(msg, ["store", "remove", r])) load();
            };
            set(b, h("div", { class: "row" }, url.label, key.label, h("button", { class: "primary", onclick: add }, "Add")), out);
            load();
          },
        },
        {
          name: "Publish",
          render: (b) => {
            const out = h("div");
            const newKey = checkbox("Create the key file if missing", false);
            set(
              b,
              h("p", { class: "muted" }, "For module authors: make a signing key, then build a publishable folder (index.json, signature, apks/) from a folder of module APKs."),
              h(
                "div",
                { class: "row" },
                h(
                  "button",
                  {
                    onclick: async () => {
                      const p = await pick("save", { title: "New signing key file", name: "store.key" });
                      if (p) runInto(out, ["store", "repo", "keygen", String(p)]);
                    },
                  },
                  "New key ...",
                ),
                h(
                  "button",
                  {
                    onclick: async () => {
                      const apks = await pick("dir", { title: "Folder with module APKs" });
                      if (!apks) return;
                      const key = await pick(newKey.input.checked ? "save" : "file", { title: "Signing key file", name: "store.key" });
                      if (!key) return;
                      const outDir = await pick("dir", { title: "Output folder (empty, or a previous build)" });
                      if (!outDir) return;
                      const args = ["store", "repo", "build", String(apks), "--key", String(key), "--out", String(outDir)];
                      if (newKey.input.checked) args.push("--new-key");
                      runInto(out, args);
                    },
                  },
                  "Build repository ...",
                ),
                newKey.label,
              ),
              out,
            );
          },
        },
      ]),
    );
    async function install(/** @type {string} */ pkg) {
      const args = await confirmArgs(`Install ${pkg}?`, ["store", "install", pkg], { body: "Downloaded, verified against the repository's signature, installed disabled.", danger: false });
      if (args) runInto(msg, args);
    }
    async function update(/** @type {string[]} */ pkgs) {
      const args = await confirmArgs(pkgs.length ? `Update ${pkgs.join(", ")}?` : "Install every update?", pkgs.length ? ["store", "update", ...pkgs] : ["store", "update", "--all"], { danger: false });
      if (args) runInto(msg, args);
    }
  },
};

// ------------------------------------------------------------------ backup & restore

/** @type {Screen} */
export const backup = {
  id: "backup",
  name: "Backup & restore",
  render(el) {
    const out = h("div");
    set(
      el,
      header("Backup & restore", "Back up apps (APK + data) into .rzb archives on this computer; restore them; check an archive offline. Needs the backup capability.", "rhizome backup / restore / backup inspect"),
      tabs([
        {
          name: "Back up",
          render: (b) => {
            const pkgs = field("Packages", { size: 50, placeholder: "com.a com.b (or tick all user apps)" });
            const allUser = checkbox("All user apps", false);
            const ext = checkbox("Android/data (external)", false);
            const obb = checkbox("OBB", false);
            const cache = checkbox("Cache", false);
            const noStop = checkbox("Don't force-stop", false);
            const sys = checkbox("Allow system apps", false);
            const user = field("User", { type: "number", value: "0", style: "width:60px" });
            const level = select("Compression", ["", "0", "1", "3", "6", "9"], "");
            const go = async () => {
              const dir = await pick("dir", { title: "Folder for the archives" });
              if (!dir) return;
              const args = ["backup", ...pkgs.input.value.split(/[\s,]+/).filter(Boolean), "-o", String(dir), "--user", user.input.value || "0"];
              if (allUser.input.checked) args.push("--all-user");
              if (ext.input.checked) args.push("--external");
              if (obb.input.checked) args.push("--obb");
              if (cache.input.checked) args.push("--include-cache");
              if (noStop.input.checked) args.push("--no-stop");
              if (sys.input.checked) args.push("--allow-system");
              if (level.input.value) args.push("--level", level.input.value);
              runInto(out, args);
            };
            set(b, h("div", { class: "row" }, pkgs.label, allUser.label), h("div", { class: "row" }, ext.label, obb.label, cache.label, noStop.label, sys.label, user.label, level.label), h("div", { class: "row" }, h("button", { class: "primary", onclick: go }, "Back up to folder ...")), out);
          },
        },
        {
          name: "Restore",
          render: (b) => {
            const flags = [checkbox("Reinstall APKs", false), checkbox("Different signer (--force)", false), checkbox("Data only", false), checkbox("APKs only", false), checkbox("Allow downgrade", false), checkbox("Allow system apps", false)];
            const names = ["--reinstall", "--force", "--data-only", "--apk-only", "--allow-downgrade", "--allow-system"];
            const user = field("User", { type: "number", value: "0", style: "width:60px" });
            const go = async () => {
              const files = await pick("files", { title: "Archives to restore", filters: [["Rhizome backup", ["rzb"]]] });
              if (!files || !files.length) return;
              const args = ["restore", ...files, "--user", user.input.value || "0", ...names.filter((_, i) => flags[i].input.checked)];
              const full = await confirmArgs(`Restore ${files.length} archive(s)?`, args, { body: "Installs the APKs when needed and replaces the apps' data on the phone." });
              if (full) runInto(out, full);
            };
            set(b, h("div", { class: "row" }, flags.map((f) => f.label), user.label), h("div", { class: "row" }, h("button", { class: "primary", onclick: go }, "Choose archives and restore ...")), out);
          },
        },
        {
          name: "Inspect",
          render: (b) => {
            const entries = field("List entries (up to)", { type: "number", value: "0", style: "width:80px" });
            const go = async () => {
              const f = await pick("file", { title: "Archive", filters: [["Rhizome backup", ["rzb"]]] });
              if (f) runInto(out, ["backup", "inspect", String(f), "--entries", entries.input.value || "0"], { noDevice: true });
            };
            set(b, h("div", { class: "row" }, entries.label, h("button", { class: "primary", onclick: go }, "Choose archive ...")), out);
          },
        },
      ]),
    );
  },
};

// ------------------------------------------------------------------ terminal

/** @type {Screen} */
export const terminal = {
  id: "terminal",
  name: "Terminal",
  render(el) {
    const wrap = h("div", { class: "term-wrap" });
    const msg = h("div");
    const info = h("span", { class: "muted" });
    /** @type {number | null} */
    let id = null;
    /** @type {any} */
    let term = null;
    /** @type {any} */
    let fit = null;
    /** @type {{shell: boolean, root: boolean} | null} */
    let allowed = null;
    const start = async (/** @type {boolean} */ root) => {
      // Switching terminal.root on in the daemon's settings is the consent (it is a dangerous
      // setting, confirmed when it was set), so an allowed root shell opens straight away. Only
      // when the settings can't be read does the app ask first.
      if (root && allowed === null && !(await dialog({ title: "Open a ROOT shell?", body: "Full control of the phone (uid 0). Needs terminal.root switched on in the daemon's settings.", confirm: "Open root shell", danger: true }))) return;
      await stop();
      set(msg);
      // @ts-ignore: xterm.js globals (vendor/xterm)
      term = new window.Terminal({ cursorBlink: true, fontFamily: "ui-monospace, Consolas, 'DejaVu Sans Mono', monospace", fontSize: 13, theme: { background: "#000000" }, scrollback: 5000 });
      // @ts-ignore
      fit = new window.FitAddon.FitAddon();
      term.loadAddon(fit);
      set(wrap);
      term.open(wrap);
      fit.fit();
      term.write("connecting ...\r\n");
      const events = channel((/** @type {any} */ e) => {
        if (e.kind === "output") term.write(e.data);
        else if (e.kind === "opened") set(info, `${e.root ? "ROOT shell" : "shell"} · uid ${e.uid} · ${e.context || "-"}${e.note ? ` · ${e.note}` : ""} · ${state.serial}`);
        else if (e.kind === "exit") {
          term.write(`\r\n[session ended: ${e.reason}, exit code ${e.code}]\r\n`);
          id = null;
        } else if (e.kind === "error") {
          term.write(`\r\n[disconnected: ${e.reason}]\r\n`);
          id = null;
        }
      });
      try {
        id = await invoke("term_open", { serial: state.serial || null, root, rows: term.rows, cols: term.cols, events });
      } catch (e) {
        term.write("\r\n");
        set(msg, h("div", { class: "error" }, h("b", null, /** @type {any} */ (e).error || "ERROR"), " ", /** @type {any} */ (e).reason || String(e), h("div", { class: "muted" }, "Settings: terminal.enabled (and terminal.root for a root shell); the Settings screen switches them.")));
        return;
      }
      term.onData((/** @type {string} */ d) => id !== null && invoke("term_input", { id, data: d }).catch(() => {}));
      term.onResize((/** @type {{rows: number, cols: number}} */ s) => id !== null && invoke("term_resize", { id, rows: s.rows, cols: s.cols }).catch(() => {}));
      term.focus();
    };
    const stop = async () => {
      if (id !== null) await invoke("term_close", { id }).catch(() => {});
      id = null;
    };
    const onResize = () => {
      if (!wrap.isConnected) {
        window.removeEventListener("resize", onResize);
        stop();
        return;
      }
      if (fit) fit.fit();
    };
    window.addEventListener("resize", onResize);
    // Leaving the screen ends the session.
    const watch = new MutationObserver(() => {
      if (!wrap.isConnected) {
        watch.disconnect();
        window.removeEventListener("resize", onResize);
        stop();
      }
    });
    watch.observe(document.getElementById("main") || document.body, { childList: true, subtree: true });
    const shellBtn = h("button", { class: "primary", onclick: () => start(false) }, "Shell");
    const rootBtn = h("button", { class: "danger", onclick: () => start(true) }, "Root shell");
    const allow = h("div", { class: "muted" }, "checking what the daemon allows ...");
    set(
      el,
      header("Terminal", "A shell on the phone (uid 2000, or root) with a pty. Advanced tier: off until terminal.enabled is switched on (docs/TERMINAL.md). Leaving this screen ends the session.", "rhizome shell [--root]"),
      h("div", { class: "row" }, shellBtn, rootBtn, h("button", { onclick: stop }, "Disconnect"), info),
      allow,
      msg,
      wrap,
    );
    terminalAllowed().then((a) => {
      allowed = a;
      if (!a) {
        set(allow, "Could not read the daemon's terminal settings; the daemon decides when a session opens.");
        return;
      }
      shellBtn.toggleAttribute("disabled", !a.shell);
      rootBtn.toggleAttribute("disabled", !a.root);
      set(
        allow,
        a.root
          ? "Shell and root shell are switched on in the daemon's settings: they open without asking."
          : a.shell
            ? "Shell is switched on. Root shell is off: switch terminal.root on in System › Settings (it applies at once)."
            : "The terminal is off: switch terminal.enabled (and terminal.root for a root shell) on in System › Settings (it applies at once).",
      );
    });
  },
};

// ------------------------------------------------------------------ shizuku

/** @type {Screen} */
export const shizuku = {
  id: "shizuku",
  name: "Shizuku",
  render(el) {
    const msg = h("div");
    const out = h("div");
    const appsOut = h("div");
    const run = async (/** @type {string[]} */ args) => {
      if (await runInto(msg, args)) load();
    };
    const loadApps = () =>
      runInto(appsOut, ["shizuku", "apps"], {
        render: (v) => {
          const rows = Array.isArray(v) ? v : (v && (v.apps || v.clients)) || [];
          return [
            table(rows, {
              empty: "No Shizuku apps installed.",
              actions: (a) => [
                h("button", { class: "small primary", onclick: () => run(["shizuku", "allow", a.package]) }, "Allow (shell)"),
                h(
                  "button",
                  {
                    class: "small danger",
                    onclick: async () => {
                      const args = await confirmArgs(`Allow ${a.package} at ROOT level?`, ["shizuku", "allow", a.package, "--root"], { body: "Root level (uid 0): the app can do anything." });
                      if (args) run(args);
                    },
                  },
                  "Allow root",
                ),
                h("button", { class: "small", onclick: () => run(["shizuku", "deny", a.package]) }, "Deny"),
                h("button", { class: "small", onclick: () => run(["shizuku", "revoke", a.package]) }, "Revoke"),
                h("button", { class: "small", onclick: () => run(["shizuku", "prefer", a.package]) }, "Prefer"),
                h("button", { class: "small", onclick: () => run(["shizuku", "prefer", a.package, "--off"]) }, "Unprefer"),
              ],
            }),
            v && !Array.isArray(v) ? kv(Object.fromEntries(Object.entries(v).filter(([k]) => k !== "apps" && k !== "clients"))) : null,
          ];
        },
      });
    const load = () => {
      runInto(out, ["shizuku", "status"]);
      loadApps();
    };
    const mode = select("Coexistence mode", ["auto", "always"]);
    set(
      el,
      header("Shizuku", "Rhizome's Shizuku-compatible servers: status, apps and their approval, coexistence with the Shizuku app / Sui.", "rhizome shizuku ..."),
      h(
        "div",
        { class: "row" },
        h("button", { class: "primary", onclick: load }, "Refresh"),
        h("button", { onclick: () => run(["shizuku", "enable"]) }, "Enable servers"),
        h("button", { onclick: async () => (await dialog({ title: "Stop Rhizome's Shizuku servers?", body: "Apps lose access (the Shizuku app's server takes over if it runs).", confirm: "Disable", danger: true, args: ["shizuku", "disable"] })) && run(["shizuku", "disable"]) }, "Disable servers"),
        mode.label,
        h("button", { onclick: () => run(["shizuku", "mode", mode.input.value]) }, "Set mode"),
        h("button", { onclick: () => runInto(msg, ["shizuku", "mode"]) }, "Show mode"),
      ),
      msg,
      out,
      h("h2", null, "Apps"),
      appsOut,
    );
    load();
  },
};

