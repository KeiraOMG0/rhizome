// @ts-check
// Device screens: overview, device facts (diagnostics topics + sources), performance, processes,
// logs, capabilities, users. Each one runs the CLI command named in its heading.
import { h, set, header, runInto, kv, table, tabs, field, checkbox, select, every, confirmArgs, pick } from "./lib.js";

/** @typedef {import("./main.js").Screen} Screen */

/** @type {Screen} */
export const overview = {
  id: "overview",
  name: "Overview",
  render(el) {
    const info = h("div");
    set(
      el,
      header("Overview", "The selected phone: device, root and daemon facts.", "rhizome device info"),
      h("div", { class: "row" }, h("button", { onclick: load }, "Refresh")),
      info,
    );
    async function load() {
      await runInto(info, ["device", "info"], {
        render: (v) => [
          h("div", { class: "card" }, h("div", { class: v.root ? "status-ok" : "status-warn" }, v.root ? "● Connected, rooted" : "● Connected, not rooted"), kv(v, ["capabilities", "granted_capabilities"])),
          h("h2", null, "Capabilities"),
          h("p", null, `${(v.granted_capabilities || []).length} of ${(v.capabilities || []).length} detected capabilities are granted to this computer's session.`),
          h("div", null, (v.capabilities || []).map((/** @type {string} */ c) => h("span", { class: `tag ${(v.granted_capabilities || []).includes(c) ? "on" : ""}` }, c))),
        ],
      });
    }
    load();
  },
};

const TOPICS = [
  ["security", "security", "SELinux, verified boot, bootloader, encryption, patches, adb"],
  ["props", "properties", "System properties (filter by prefix)"],
  ["mounts", "mounts", "Mount table"],
  ["services", "services", "Binder services (filter)"],
  ["battery", "battery", "Level, status, health, temperature, voltage, current"],
  ["thermal", "thermal", "Thermal status, headroom, zones"],
  ["display", "display", "Resolution, density, refresh rates"],
  ["storage", "storage", "Volumes, size, free space"],
  ["network", "network", "Transport, interfaces, addresses"],
];

/** @type {Screen} */
export const device = {
  id: "device",
  name: "Device",
  render(el) {
    set(
      el,
      header("Device", "Diagnostics topics, each answered by a chain of sources (Android APIs, sysfs, properties, dumpsys, modules).", "rhizome device <topic> [--source S]"),
      tabs([
        ...TOPICS.map(([word, , lead]) => ({
          name: word,
          render: (/** @type {HTMLElement} */ body) => {
            const out = h("div");
            const src = field("Source", { placeholder: "chain (default)", size: 14 });
            const filter = word === "props" || word === "services" ? field(word === "props" ? "Prefix" : "Filter", { size: 18 }) : null;
            const go = () => {
              const args = ["device", word];
              if (filter && filter.input.value.trim()) args.push(filter.input.value.trim());
              if (src.input.value.trim()) args.push("--source", src.input.value.trim());
              runInto(out, args);
            };
            set(body, h("p", { class: "muted" }, lead), h("div", { class: "row" }, filter && filter.label, src.label, h("button", { class: "primary", onclick: go }, "Show")), out);
            go();
          },
        })),
        { name: "sources", render: sources },
      ]),
    );
  },
};

function sources(/** @type {HTMLElement} */ body) {
  const out = h("div");
  const topic = select("Topic", TOPICS.map((t) => t[1]));
  const chain = field("Chain", { placeholder: "e.g. sysfs,android", size: 24 });
  const load = () => runInto(out, ["device", "sources"]);
  set(
    body,
    h("p", { class: "muted" }, "Which sources answer each topic, in order. A runtime chain overrides the config file until reset (needs grants.manage)."),
    h(
      "div",
      { class: "row" },
      topic.label,
      chain.label,
      h(
        "button",
        {
          onclick: async () => {
            const c = chain.input.value.split(",").map((s) => s.trim()).filter(Boolean);
            if (!c.length) return;
            await runInto(out, ["device", "sources", "set", topic.input.value, c.join(",")]);
          },
        },
        "Set chain",
      ),
      h("button", { onclick: () => runInto(out, ["device", "sources", "reset", topic.input.value]) }, "Reset topic"),
      h("button", { onclick: load }, "List"),
    ),
    out,
  );
  load();
}

/** @type {Screen} */
export const perf = {
  id: "perf",
  name: "Performance",
  render(el) {
    const out = h("div");
    const top = field("Top processes", { type: "number", value: "10", min: "0", max: "50", style: "width:70px" });
    const interval = select("Every", ["1s", "2s", "5s", "10s"], "2s");
    const live = checkbox("Live", false, "Repeat the snapshot (perf watch)");
    const args = () => ["perf", "watch", "--count", "1", "--interval", "500ms", "--top", top.input.value || "10"];
    const loop = every(out, () => parseFloat(interval.input.value) * 1000, async () => {
      await runInto(out, args(), { render: renderPerf });
    });
    live.input.addEventListener("change", () => (live.input.checked ? loop.start() : loop.stop()));
    set(
      el,
      header("Performance", "CPU, memory, GPU, disks, network, power, thermal and the busiest processes. Needs the performance capability.", "rhizome perf / perf watch / perf trace"),
      tabs([
        {
          name: "Snapshot",
          render: (b) => {
            set(b, h("div", { class: "row" }, top.label, h("button", { class: "primary", onclick: () => runInto(out, args(), { render: renderPerf }) }, "Snapshot"), live.label, interval.label), out);
            runInto(out, args(), { render: renderPerf });
          },
        },
        { name: "Trace (Perfetto)", render: trace },
      ]),
    );
  },
};

/** perf JSON: a few known sections as tables, the rest as key/values. */
function renderPerf(/** @type {any} */ v) {
  const s = Array.isArray(v) ? v[v.length - 1] : v;
  if (!s || typeof s !== "object") return kv(s);
  const parts = [];
  const rest = { ...s };
  for (const k of ["top", "processes", "top_processes", "cpus", "cores", "disks", "networks", "interfaces", "thermal", "zones"]) {
    if (Array.isArray(rest[k])) {
      parts.push(h("h2", null, k.replace(/_/g, " ")), table(rest[k]));
      delete rest[k];
    }
  }
  return [kv(rest), ...parts];
}

function trace(/** @type {HTMLElement} */ b) {
  const out = h("div");
  const duration = field("Duration", { value: "10s", size: 6 });
  const preset = select("Preset", ["default", "cpu", "memory", "power"]);
  const buffer = field("Buffer MiB", { size: 4, placeholder: "32" });
  set(
    b,
    h("p", { class: "muted" }, "Records a system trace with the phone's Perfetto (at most 120 s) and saves it on this computer; open it in ui.perfetto.dev."),
    h(
      "div",
      { class: "row" },
      duration.label,
      preset.label,
      buffer.label,
      h(
        "button",
        {
          class: "primary",
          onclick: async () => {
            const file = await pick("save", { title: "Save the trace", name: `rhizome-${Date.now()}.perfetto-trace` });
            if (!file) return;
            const args = ["perf", "trace", "--duration", duration.input.value || "10s", "--preset", preset.input.value, "-o", file, "--force"];
            if (buffer.input.value.trim()) args.push("--buffer-mb", buffer.input.value.trim());
            runInto(out, args);
          },
        },
        "Record and save ...",
      ),
    ),
    out,
  );
}

/** @type {Screen} */
export const processes = {
  id: "processes",
  name: "Processes",
  render(el) {
    const out = h("div");
    const filter = field("Filter", { size: 18, placeholder: "name, package, pid" });
    const sort = select("Sort", ["pid", "cpu", "mem"]);
    const noKernel = checkbox("Hide kernel threads", true);
    const live = checkbox("Live CPU (monitor)", false, "process monitor: CPU% over each interval");
    const actions = (/** @type {any} */ p) => [
      h("button", { class: "small", onclick: () => info(p.pid) }, "Info"),
      h("button", { class: "small", onclick: () => signal(p.pid, "TERM") }, "TERM"),
      h("button", { class: "small danger", onclick: () => signal(p.pid, "KILL") }, "KILL"),
    ];
    const list = () => {
      const a = ["process", "list", "--sort", sort.input.value];
      if (filter.input.value.trim()) a.push("--filter", filter.input.value.trim());
      if (noKernel.input.checked) a.push("--no-kernel");
      return runInto(out, a, { render: (v) => table(v, { actions }) });
    };
    const mon = every(out, 100, async () => {
      const a = ["process", "monitor", "--count", "1", "--interval", "1", "--top", "40"];
      if (filter.input.value.trim()) a.push("--filter", filter.input.value.trim());
      await runInto(out, a, { render: (v) => table(Array.isArray(v) && Array.isArray(v[0]) ? v[v.length - 1] : v, { actions }) });
    });
    live.input.addEventListener("change", () => (live.input.checked ? mon.start() : (mon.stop(), list())));
    async function info(/** @type {number} */ pid) {
      const d = h("div");
      set(detail, h("h2", null, `Process ${pid}`), d);
      runInto(d, ["process", "info", String(pid)]);
    }
    async function signal(/** @type {number} */ pid, /** @type {string} */ sig) {
      const args = await confirmArgs(`Send SIG${sig} to process ${pid}?`, ["process", "signal", String(pid), "--signal", sig], { body: "Only app processes can be signalled; the daemon refuses system processes." });
      if (args) runInto(detail, args);
    }
    const detail = h("div");
    const tree = h("div");
    set(
      el,
      header("Processes", "Running processes; details, signals, a live CPU view and the process tree.", "rhizome process list / info / tree / monitor / signal"),
      tabs([
        {
          name: "List",
          render: (b) => {
            set(b, h("div", { class: "row" }, filter.label, sort.label, noKernel.label, h("button", { class: "primary", onclick: list }, "Refresh"), live.label), detail, out);
            list();
          },
        },
        {
          name: "Tree",
          render: (b) => {
            const pid = field("Below pid", { size: 6 });
            const f = field("Filter", { size: 14 });
            const go = () => {
              const a = ["process", "tree"];
              if (pid.input.value.trim()) a.push("--pid", pid.input.value.trim());
              if (f.input.value.trim()) a.push("--filter", f.input.value.trim());
              runInto(tree, a, { render: renderTree });
            };
            set(b, h("div", { class: "row" }, pid.label, f.label, h("button", { class: "primary", onclick: go }, "Show")), tree);
            go();
          },
        },
      ]),
    );
  },
};

/** The tree view from the flat list `process tree --json` returns. */
function renderTree(/** @type {any[]} */ all) {
  if (!Array.isArray(all)) return kv(all);
  /** @type {Map<number, any[]>} */
  const kids = new Map();
  for (const p of all) {
    if (!kids.has(p.ppid)) kids.set(p.ppid, []);
    /** @type {any[]} */ (kids.get(p.ppid)).push(p);
  }
  const pids = new Set(all.map((p) => p.pid));
  /** @type {string[]} */
  const lines = [];
  const walk = (/** @type {any} */ p, /** @type {string} */ pre) => {
    lines.push(`${pre}${p.pid} ${p.name}${p.package ? ` (${p.package})` : ""}`);
    for (const c of kids.get(p.pid) || []) walk(c, pre + "  ");
  };
  for (const p of all) if (!pids.has(p.ppid) || p.ppid === p.pid) walk(p, "");
  return h("pre", null, lines.join("\n"));
}

const STREAMS = ["daemon", "crash", "supervisor", "device-operations", "helper", "module", "operations", "host"];

/** @type {Screen} */
export const logs = {
  id: "logs",
  name: "Logs",
  render(el) {
    const out = h("div");
    const stream = select("Stream", STREAMS);
    const pkg = field("Module package", { size: 24, placeholder: "for module" });
    const lines = field("Lines", { type: "number", value: "200", style: "width:80px" });
    const follow = checkbox("Follow", false, "Read again every 2 seconds");
    const args = () => {
      const a = ["logs", stream.input.value];
      if (stream.input.value === "module") a.push(pkg.input.value.trim());
      a.push("-n", lines.input.value || "200");
      return a;
    };
    const render = (/** @type {any} */ v) => {
      if (!Array.isArray(v) || !v.length) return h("p", { class: "muted" }, "(log is empty or does not exist yet)");
      if (v.every((x) => typeof x === "string")) return h("pre", null, v.join("\n"));
      return h("pre", null, v.map((x) => (typeof x === "string" ? x : JSON.stringify(x))).join("\n"));
    };
    const load = async () => {
      await runInto(out, args(), { render });
      const pre = out.querySelector("pre");
      if (pre) pre.scrollTop = pre.scrollHeight;
    };
    const loop = every(out, 2000, load);
    follow.input.addEventListener("change", () => (follow.input.checked ? loop.start() : loop.stop()));
    set(
      el,
      header("Logs", "Phone logs through the daemon (over adb with root when the daemon cannot serve them), and this computer's host and operation logs.", "rhizome logs <stream> [package] -n N"),
      h("div", { class: "row" }, stream.label, pkg.label, lines.label, h("button", { class: "primary", onclick: load }, "Show"), follow.label),
      out,
    );
    load();
  },
};

/** @type {Screen} */
export const capabilities = {
  id: "capabilities",
  name: "Capabilities",
  render(el) {
    const out = h("div");
    set(el, header("Capabilities", "Every capability: detected or not (and why), tier, backend, whether this session has it.", "rhizome capabilities"), out);
    runInto(out, ["capabilities"], {
      render: (v) => {
        const rows = Array.isArray(v) ? v : v && (v.capabilities || v.rows);
        return rows ? table(rows, { cols: ["name", "detected", "granted", "tier", "dangerous", "backend", "reason"] }) : kv(v);
      },
    });
  },
};

/** @type {Screen} */
export const users = {
  id: "users",
  name: "Users",
  render(el) {
    const out = h("div");
    set(el, header("Users", "The phone's Android users (for the user option of apps, backup and restore).", "rhizome users"), out);
    runInto(out, ["users"]);
  },
};
