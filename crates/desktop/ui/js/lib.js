// @ts-check
// Shared helpers for Rhizome Desktop's screens: calling the app (which runs the CLI's code),
// building elements, tables, dialogs. No framework, no build step.

/** @typedef {{error: string, operation?: string, reason?: string, target?: string, required_capability?: string, backend?: string}} CliError */

// @ts-ignore: injected by Tauri (app.withGlobalTauri)
const T = window.__TAURI__;

/** The selected device (serial) and what we know about it. */
export const state = {
  /** @type {string} */ serial: "",
  /** @type {any[]} */ devices: [],
  /** Seconds to wait for the daemon (the CLI's --timeout; 5 is its default). Kept between runs. */
  timeout: Math.max(1, Math.min(600, Number(localStorage.getItem("rhizome.timeout")) || 5)),
};

/** Sets {@link state}.timeout and remembers it. */
export function setTimeoutSecs(/** @type {number} */ n) {
  state.timeout = Math.max(1, Math.min(600, Math.round(n) || 5));
  localStorage.setItem("rhizome.timeout", String(state.timeout));
}

/** The global options the app adds to every command (only what differs from the CLI's defaults). */
function globals() {
  return state.timeout !== 5 ? ["--timeout", String(state.timeout)] : [];
}

/**
 * Calls an app command (src/main.rs).
 * @param {string} cmd
 * @param {Record<string, any>} [args]
 * @returns {Promise<any>}
 */
export function invoke(cmd, args = {}) {
  return T.core.invoke(cmd, args);
}

/**
 * A channel the app streams into (progress text, terminal output).
 * @param {(msg: any) => void} onMessage
 */
export function channel(onMessage) {
  const ch = new T.core.Channel();
  ch.onmessage = onMessage;
  return ch;
}

/** The CLI command line an argument list stands for (shown in dialogs and errors). */
export function cmdline(/** @type {string[]} */ args) {
  const q = (/** @type {string} */ a) => (/^[\w@%+=:,./-]+$/.test(a) ? a : `'${a.replace(/'/g, "'\\''")}'`);
  const dev = state.serial ? ["-s", state.serial] : [];
  return ["rhizome", ...dev, ...globals(), ...args].map(q).join(" ");
}

/**
 * Runs `rhizome <args> --json` through the CLI's code on the selected device.
 * @param {string[]} args
 * @param {{progress?: (text: string) => void, noDevice?: boolean}} [opts]
 * @returns {Promise<any>} the JSON the CLI printed; throws the CLI's JSON error
 */
export async function cli(args, opts = {}) {
  const progress = channel((t) => opts.progress && opts.progress(String(t)));
  return invoke("run", { args: [...globals(), ...args], serial: opts.noDevice ? null : state.serial || null, progress });
}

/**
 * Element builder: h("div", {class: "x", onclick: f}, "text", child, ...).
 * @param {string} tag
 * @param {Record<string, any> | null} [attrs]
 * @param {...any} children
 * @returns {HTMLElement}
 */
export function h(tag, attrs, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2), v);
    else if (k === "class") el.className = v;
    else if (k === "value") /** @type {any} */ (el).value = v;
    else if (k === "checked") /** @type {any} */ (el).checked = !!v;
    else el.setAttribute(k, v === true ? "" : String(v));
  }
  append(el, children);
  return el;
}

/** @param {HTMLElement} el @param {any[]} children */
function append(el, children) {
  for (const c of children.flat(Infinity)) {
    if (c === undefined || c === null || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
}

/** Replaces an element's content. @param {HTMLElement} el @param {...any} children */
export function set(el, ...children) {
  el.replaceChildren();
  append(el, children);
  return el;
}

/** A text input with a label. */
export function field(/** @type {string} */ label, /** @type {Record<string, any>} */ attrs = {}) {
  const input = /** @type {HTMLInputElement} */ (h("input", { type: "text", ...attrs }));
  return { label: h("label", null, label, input), input };
}

export function checkbox(/** @type {string} */ label, checked = false, /** @type {string} */ title = "") {
  const input = /** @type {HTMLInputElement} */ (h("input", { type: "checkbox", checked }));
  return { label: h("label", { title: title || null }, input, label), input };
}

/** @param {string} label @param {string[]} options @param {string} [value] */
export function select(label, options, value) {
  const s = /** @type {HTMLSelectElement} */ (h("select", null, options.map((o) => h("option", { value: o }, o || "(default)"))));
  if (value !== undefined) s.value = value;
  return { label: h("label", null, label, s), input: s };
}

/** Human-readable value for a table cell or key/value row. */
export function show(/** @type {any} */ v) {
  if (v === null || v === undefined || v === "") return "-";
  if (typeof v === "boolean") return v ? "yes" : "no";
  if (typeof v === "number" && !Number.isInteger(v)) return String(Math.round(v * 100) / 100);
  if (Array.isArray(v)) return !v.length ? "-" : v.every((x) => typeof x !== "object" || x === null) ? v.join(", ") : JSON.stringify(v);
  if (typeof v === "object") return JSON.stringify(v);
  return String(v);
}

/** A local date and time for epoch milliseconds. */
export function when(/** @type {number} */ ms) {
  const d = new Date(ms);
  const p = (/** @type {number} */ n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

/** A duration in milliseconds, readable. */
export function duration(/** @type {number} */ ms) {
  if (ms < 1000) return `${ms} ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} min ${Math.round(s % 60)} s`;
  const hrs = Math.floor(m / 60);
  return hrs < 48 ? `${hrs} h ${m % 60} min` : `${Math.floor(hrs / 24)} d ${hrs % 24} h`;
}

// `_ms` keys that are lengths of time; every other `_ms` key is a point in time (epoch ms, 0 = none).
const DURATION = /(^|_)(cpu|duration|elapsed|since_boot|window|uptime|interval|timeout|wait)(_|$)/;

/** Unit suffixes in the CLI's JSON and how to show them (headings drop the suffix, see `title`). */
const UNITS = /** @type {[RegExp, (v: number, k: string) => string][]} */ ([
  [/_bytes_per_s$/, (v) => `${bytes(v)}/s`],
  [/(_bytes|^size)$/, (v) => bytes(v)],
  [/_kb$/, (v) => bytes(v * 1024)],
  [/_ms$/, (v, k) => (DURATION.test(k) ? (v < 0 ? "-" : duration(v)) : v > 0 ? when(v) : "-")],
  [/^(b?time)_s$/, (v) => (v > 0 ? when(v * 1000) : "-")],
  [/_khz$/, (v) => `${Math.round(v / 1000)} MHz`],
  [/_ua$/, (v) => `${Math.round(v / 1000)} mA`],
  [/_mv$/, (v) => `${v} mV`],
  [/_mw$/, (v) => `${Math.round(v)} mW`],
  [/_decicelsius$/, (v) => `${(v / 10).toFixed(1)} °C`],
  [/_millicelsius$/, (v) => `${(v / 1000).toFixed(1)} °C`],
]);

/** A value shown under its key: numbers with a unit suffix converted, multi-line text kept, else {@link show}. */
export function cell(/** @type {string} */ k, /** @type {any} */ v) {
  if (typeof v === "number" && isFinite(v)) for (const [re, f] of UNITS) if (re.test(k)) return f(v, k);
  if (typeof v === "string" && v.includes("\n")) return h("pre", null, v);
  return show(v);
}

/** A key as a heading: "temperature_decicelsius" -> "Temperature". */
const title = (/** @type {string} */ k) =>
  k
    .replace(/_bytes_per_s$/, "_per_s")
    .replace(/_(bytes|kb|ms|ua|mv|mw|khz|decicelsius|millicelsius)$/, "")
    .replace(/^(b?time)_s$/, "$1")
    .replace(/_/g, " ")
    .replace(/^./, (c) => c.toUpperCase());

/**
 * A key/value table of an object (nested objects become nested tables).
 * @param {Record<string, any>} obj
 * @param {string[]} [skip]
 * @returns {HTMLElement}
 */
export function kv(obj, skip = []) {
  if (obj === null || typeof obj !== "object") return h("pre", null, show(obj));
  /** @type {HTMLElement[]} */
  const rows = Object.entries(obj)
    .filter(([k]) => !skip.includes(k))
    .map(([k, v]) => {
      /** @type {any} */
      let c;
      if (v && typeof v === "object" && !Array.isArray(v)) c = kv(v);
      else if (Array.isArray(v) && v.length && v.every((x) => x && typeof x === "object" && !Array.isArray(x))) c = table(v);
      else c = cell(k, v);
      return h("tr", null, h("td", null, title(k)), h("td", null, c));
    });
  return h("table", { class: "data kv" }, h("tbody", null, rows));
}

/**
 * A table of objects. Columns: the given keys, or every key of the rows.
 * @param {any[]} rows
 * @param {{cols?: string[], actions?: (row: any) => any, onRow?: (row: any) => void, empty?: string}} [opts]
 * @returns {HTMLElement}
 */
export function table(rows, opts = {}) {
  if (!Array.isArray(rows) || rows.length === 0) return h("p", { class: "muted" }, opts.empty || "Nothing to show.");
  if (rows.every((r) => r === null || typeof r !== "object")) return h("pre", null, rows.map(show).join("\n"));
  const cols = opts.cols || [...new Set(rows.flatMap((r) => Object.keys(r)))];
  const head = h("tr", null, cols.map((c) => h("th", null, title(c))), opts.actions ? h("th") : null);
  const body = rows.map((r) =>
    h(
      "tr",
      { class: opts.onRow ? "clickable" : null, onclick: opts.onRow ? () => opts.onRow && opts.onRow(r) : null },
      cols.map((c) => h("td", null, cell(c, r[c]))),
      opts.actions ? h("td", { class: "actions", onclick: (/** @type {Event} */ e) => e.stopPropagation() }, opts.actions(r)) : null,
    ),
  );
  return h("table", { class: "data" }, h("thead", null, head), h("tbody", null, body));
}

/** Renders whatever a command returned: tables for lists, key/values for objects. */
export function auto(/** @type {any} */ v) {
  if (Array.isArray(v)) return table(v);
  if (v && typeof v === "object") return kv(v);
  if (v === null || v === undefined) return h("p", { class: "muted" }, "Done.");
  return h("pre", null, String(v));
}

/** An error box for a CLI error (or anything thrown). */
export function errorBox(/** @type {any} */ e, /** @type {string[]} */ args = []) {
  if (e && typeof e === "object" && "error" in e) {
    const ce = /** @type {CliError} */ (e);
    return h(
      "div",
      { class: "error" },
      h("b", null, ce.error),
      " ",
      ce.reason || "",
      ce.operation ? h("div", { class: "muted" }, `operation ${ce.operation}`, ce.target ? ` · ${ce.target}` : "", ce.required_capability ? ` · needs ${ce.required_capability}` : "", ce.backend ? ` · ${ce.backend}` : "") : null,
      args.length ? h("div", { class: "muted mono" }, cmdline(args)) : null,
    );
  }
  return h("div", { class: "error" }, h("b", null, "ERROR"), " ", String(e));
}

/**
 * Runs a command into `out`: a spinner (and progress lines), then the rendered result or the
 * error. Returns the result, or undefined after an error.
 * @param {HTMLElement} out
 * @param {string[]} args
 * @param {{render?: (v: any) => any, quiet?: boolean, noDevice?: boolean, keep?: boolean, refresh?: boolean, onError?: (e: any) => any}} [opts]
 */
export async function runInto(out, args, opts = {}) {
  const prog = h("div", { class: "progress" });
  const spin = h("div", { class: "spinner" }, cmdline(args));
  // refresh: a repeat of what is on screen (live views); keep it until the new result is in.
  if (opts.refresh && out.childNodes.length) spin.remove();
  else if (!opts.keep) set(out, spin, prog);
  else out.prepend(spin);
  try {
    const v = await cli(args, {
      noDevice: opts.noDevice,
      progress: (t) => {
        // Carriage returns redraw a progress line; keep the last state of each line.
        const lines = (prog.textContent + t).split("\n").map((l) => l.split("\r").pop());
        prog.textContent = lines.slice(-30).join("\n");
      },
    });
    spin.remove();
    if (!opts.keep) set(out, opts.render ? opts.render(v) : auto(v), prog.textContent ? prog : null);
    return v;
  } catch (e) {
    spin.remove();
    // onError: something better to show for an expected error (e.g. an empty state), or nothing.
    const alt = opts.onError && opts.onError(e);
    if (alt) set(out, alt);
    else if (opts.keep) out.prepend(errorBox(e, args));
    else set(out, errorBox(e, args), prog.textContent ? prog : null);
    return undefined;
  }
}

/**
 * A dialog. Resolves true (confirmed) or false.
 * @param {{title: string, body?: any, confirm?: string, danger?: boolean, args?: string[], cancel?: string | null}} o
 */
export function dialog(o) {
  return new Promise((resolve) => {
    const root = /** @type {HTMLElement} */ (document.getElementById("modal-root"));
    const done = (/** @type {boolean} */ v) => {
      set(root);
      document.removeEventListener("keydown", key);
      resolve(v);
    };
    const key = (/** @type {KeyboardEvent} */ e) => {
      if (e.key === "Escape") done(false);
    };
    document.addEventListener("keydown", key);
    const ok = h("button", { class: o.danger ? "danger" : "primary", onclick: () => done(true) }, o.confirm || "OK");
    set(
      root,
      h(
        "div",
        { class: "backdrop" },
        h(
          "div",
          { class: "modal", role: "dialog" },
          h("h3", null, o.title),
          o.body ? (typeof o.body === "string" ? h("p", null, o.body) : o.body) : null,
          o.args ? h("div", { class: "cmd mono" }, "Same as: ", cmdline(o.args)) : null,
          h("div", { class: "buttons" }, o.cancel === null ? null : h("button", { onclick: () => done(false) }, o.cancel || "Cancel"), ok),
        ),
      ),
    );
    ok.focus();
  });
}

/**
 * Asks before a change, like the CLI's --confirm: adds `--confirm` when the user agrees.
 * Resolves the argument list to run, or null.
 * @param {string} what
 * @param {string[]} args without --confirm
 * @param {{body?: any, danger?: boolean, flag?: string}} [o]
 */
export async function confirmArgs(what, args, o = {}) {
  const full = o.flag === "" ? args : [...args, o.flag || "--confirm"];
  const yes = await dialog({ title: what, body: o.body || "This changes the device.", confirm: "Confirm", danger: o.danger !== false, args: full });
  return yes ? full : null;
}

/** Native file dialogs. kind: file | files | save | dir. Resolves a path (or paths) or null. */
export function pick(/** @type {"file"|"files"|"save"|"dir"} */ kind, /** @type {{title?: string, name?: string, filters?: [string, string[]][]}} */ o = {}) {
  return invoke("pick", { kind, title: o.title || null, name: o.name || null, filters: o.filters || null });
}

/** A screen's heading and intro. */
export function header(/** @type {string} */ name, /** @type {string} */ lead, /** @type {string} */ cli = "") {
  return [h("h1", null, name), h("p", { class: "lead" }, lead, cli ? h("span", { class: "mono" }, ` (CLI: ${cli})`) : null)];
}

/** Tabs: [{name, render(el)}]; the first is shown. */
export function tabs(/** @type {{name: string, render: (el: HTMLElement) => void}[]} */ list) {
  const body = h("div");
  const bar = h("div", { class: "tabs" });
  const buttons = list.map((t, i) =>
    h(
      "button",
      {
        onclick: () => {
          buttons.forEach((b) => b.classList.remove("active"));
          buttons[i].classList.add("active");
          set(body);
          t.render(body);
        },
      },
      t.name,
    ),
  );
  set(bar, buttons);
  if (buttons.length) buttons[0].click();
  return h("div", null, bar, body);
}

/**
 * Repeats `fn` (waiting `ms` after each run) while `el` is on screen, between start() and stop().
 * @param {HTMLElement} el
 * @param {number | (() => number)} ms
 * @param {() => Promise<any>} fn
 */
export function every(el, ms, fn) {
  let on = false;
  let timer = 0;
  const tick = async () => {
    if (!on || !el.isConnected) return;
    await fn();
    if (on && el.isConnected) timer = window.setTimeout(tick, typeof ms === "function" ? ms() : ms);
  };
  return {
    start() {
      if (on) return;
      on = true;
      tick();
    },
    stop() {
      on = false;
      clearTimeout(timer);
    },
  };
}

/** Bytes, human readable. */
export function bytes(/** @type {number} */ n) {
  if (typeof n !== "number" || !isFinite(n)) return show(n);
  const u = ["B", "KiB", "MiB", "GiB", "TiB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) {
    n /= 1024;
    i++;
  }
  return `${i ? n.toFixed(1) : n} ${u[i]}`;
}
