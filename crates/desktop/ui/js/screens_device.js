// @ts-check
// Device screens: overview, device facts (diagnostics topics + sources), performance, processes,
// logs, capabilities, users. Each one runs the CLI command named in its heading.
import { h, set, header, runInto, kv, table, tabs, field, checkbox, select, every, confirmArgs, pick, bytes, when } from "./lib.js";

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
          h("p", { class: "muted" }, `${(v.capabilities || []).length} capabilities detected on this phone. Highlighted: the ones this overview's read-only session holds. The Capabilities screen shows everything this computer may use.`),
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
            const args = await confirmArgs(`Set the ${topic.input.value} source chain?`, ["device", "sources", "set", topic.input.value, c.join(",")], { flag: "", danger: false, body: "Overrides the config file's chain on the phone until reset." });
            if (args) await runInto(out, args);
          },
        },
        "Set chain",
      ),
      h(
        "button",
        {
          onclick: async () => {
            const args = await confirmArgs(`Reset the ${topic.input.value} source chain?`, ["device", "sources", "reset", topic.input.value], { flag: "", danger: false, body: "Goes back to the config file's chain." });
            if (args) runInto(out, args);
          },
        },
        "Reset topic",
      ),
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
      await runInto(out, args(), { render: renderPerf, refresh: true });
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

/** One perf sample (`perf watch --json` line): summary cards, then tables. */
function renderPerf(/** @type {any} */ v) {
  const s = Array.isArray(v) ? v[v.length - 1] : v;
  if (!s || typeof s !== "object" || !s.cpu) return kv(s);
  const pct = (/** @type {number} */ x) => (typeof x === "number" ? `${x.toFixed(1)} %` : "-");
  const m = s.memory || {};
  const used = m.total_kb && m.available_kb !== undefined ? m.total_kb - m.available_kb : undefined;
  const p = s.power || {};
  const cards = h(
    "div",
    { class: "card" },
    kv({
      cpu: `${pct(s.cpu.usage_percent)} (user ${pct(s.cpu.user_percent)}, system ${pct(s.cpu.system_percent)}, iowait ${pct(s.cpu.iowait_percent)}, irq ${pct(s.cpu.irq_percent)}) · load ${[s.cpu.load1, s.cpu.load5, s.cpu.load15].map((x) => (typeof x === "number" ? x.toFixed(2) : "-")).join(" ")} · ${s.cpu.total_tasks} tasks (${s.cpu.running} running)`,
      memory: used !== undefined ? `${bytes(used * 1024)} used of ${bytes(m.total_kb * 1024)} (available ${bytes(m.available_kb * 1024)}; cached ${bytes((m.cached_kb || 0) * 1024)}, buffers ${bytes((m.buffers_kb || 0) * 1024)}, zram ${bytes((m.zram_used_kb || 0) * 1024)}; swap ${bytes((m.swap_total_kb - m.swap_free_kb) * 1024)} of ${bytes(m.swap_total_kb * 1024)}; PSI some ${m.psi_some_avg10}, full ${m.psi_full_avg10})` : "-",
      gpu: s.gpu && s.gpu.name ? `${s.gpu.name} ${pct(s.gpu.busy_percent)} at ${s.gpu.freq_mhz} of ${s.gpu.max_freq_mhz} MHz` : "-",
      power: p.level_percent !== undefined ? `${p.level_percent} % · ${(p.current_ua / 1000).toFixed(0)} mA · ${p.voltage_mv} mV · ${Math.round(p.power_mw)} mW · ${(p.temperature_decicelsius / 10).toFixed(1)} °C` : "-",
      sampled_over: `${s.window_ms} ms`,
    }),
  );
  const sec = (/** @type {string} */ name, /** @type {any[]} */ rows, /** @type {string[]} */ cols) => (Array.isArray(rows) && rows.length ? [h("h2", null, name), table(rows, { cols })] : null);
  return [
    cards,
    sec("Busiest processes", s.top, ["pid", "name", "package", "uid", "cpu_percent", "rss_kb"]),
    sec("CPU cores", s.cpu.cores, ["id", "cluster", "online", "usage_percent", "freq_khz", "min_khz", "max_khz", "governor"]),
    sec("Disks", s.disks, ["device", "busy_percent", "read_bytes_per_s", "write_bytes_per_s"]),
    sec("Network", s.network, ["interface", "rx_bytes_per_s", "tx_bytes_per_s"]),
    sec("Thermal", s.thermal, ["name", "kind", "temperature_millicelsius"]),
  ];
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

// The list keeps to the columns that fit the default window; Info shows the rest (ppid, threads,
// CPU time, SELinux context, ...).
const PCOLS = ["pid", "name", "package", "uid", "state", "memory"];
/** Adds a readable `memory` column (from rss_kb) to process rows. */
const withMemory = (/** @type {any[]} */ rows) => (Array.isArray(rows) ? rows.map((p) => ({ ...p, memory: typeof p.rss_kb === "number" ? bytes(p.rss_kb * 1024) : p.rss_kb })) : rows);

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
    const every_ = select("every", ["1", "2", "5"], "1");
    const topN = field("rows", { type: "number", value: "40", min: "1", max: "500", style: "width:60px" });
    const actions = (/** @type {any} */ p) => [
      h("button", { class: "small", onclick: () => info(p.pid) }, "Info"),
      h("button", { class: "small", onclick: () => signal(p.pid, "TERM") }, "TERM"),
      h("button", { class: "small danger", onclick: () => signal(p.pid, "KILL") }, "KILL"),
    ];
    const list = () => {
      const a = ["process", "list", "--sort", sort.input.value];
      if (filter.input.value.trim()) a.push("--filter", filter.input.value.trim());
      if (noKernel.input.checked) a.push("--no-kernel");
      return runInto(out, a, { render: (v) => [h("p", { class: "muted" }, `${v.length} processes`), table(withMemory(v), { actions, cols: PCOLS })] });
    };
    const mon = every(out, 100, async () => {
      const a = ["process", "monitor", "--count", "1", "--interval", every_.input.value, "--top", topN.input.value || "40"];
      if (filter.input.value.trim()) a.push("--filter", filter.input.value.trim());
      await runInto(out, a, { refresh: true, render: (v) => table(withMemory(Array.isArray(v) && Array.isArray(v[0]) ? v[v.length - 1] : v), { actions, cols: ["cpu_percent", ...PCOLS] }) });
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
            set(b, h("div", { class: "row" }, filter.label, sort.label, noKernel.label, h("button", { class: "primary", onclick: list }, "Refresh"), live.label, every_.label, topN.label), detail, out);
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

/** The tree view: `process tree --json` lists processes in tree order with their depth. */
function renderTree(/** @type {any[]} */ all) {
  if (!Array.isArray(all)) return kv(all);
  if (!all.length) return h("p", { class: "muted" }, "No matching processes.");
  const lines = all.map((p) => `${"  ".repeat(p.depth || 0)}${p.pid} ${p.cmdline || p.name}${p.package && !(p.cmdline || "").startsWith(p.package) ? ` (${p.package})` : ""}  ${bytes((p.rss_kb || 0) * 1024)}`);
  return [h("p", { class: "muted" }, `${all.length} processes`), h("pre", null, lines.join("\n"))];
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
      // Phone log lines start with epoch milliseconds.
      if (v.every((x) => typeof x === "string")) return h("pre", null, v.map((l) => l.replace(/^(\d{13}) /, (_, ms) => `${when(Number(ms))} `)).join("\n"));
      return table(v);
    };
    const load = async (/** @type {boolean} */ again = false) => {
      // Following: keep the old text up, and keep the reader's place unless they were at the end.
      const old = out.querySelector("pre");
      const atEnd = !old || old.scrollTop + old.clientHeight >= old.scrollHeight - 4;
      const top = old ? old.scrollTop : 0;
      await runInto(out, args(), { render, refresh: again });
      const pre = out.querySelector("pre");
      if (pre) pre.scrollTop = again && !atEnd ? top : pre.scrollHeight;
    };
    const loop = every(out, 2000, () => load(true));
    follow.input.addEventListener("change", () => (follow.input.checked ? loop.start() : loop.stop()));
    set(
      el,
      header("Logs", "Phone logs through the daemon (over adb with root when the daemon cannot serve them), and this computer's host and operation logs.", "rhizome logs <stream> [package] -n N"),
      h("div", { class: "row" }, stream.label, pkg.label, lines.label, h("button", { class: "primary", onclick: () => load() }, "Show"), follow.label),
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
    set(el, header("Capabilities", "Every capability: detected or not (and why), tier, backend, whether this computer may use it (granted).", "rhizome capabilities"), out);
    runInto(out, ["capabilities"], {
      render: (v) => {
        const rows = Array.isArray(v) ? v : v && (v.capabilities || v.rows);
        const detail = h("div");
        return rows ? [h("p", { class: "muted" }, "Click a capability for its operations."), detail, table(rows, { cols: ["name", "detected", "granted", "tier", "dangerous", "backend", "reason"], onRow: (c) => set(detail, h("div", { class: "card" }, h("h2", null, c.name), kv(c))) })] : kv(v);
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
