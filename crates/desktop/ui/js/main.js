// @ts-check
// Rhizome Desktop: navigation and the device picker. Screens live in screens_*.js.
import { state, cli, h, set } from "./lib.js";
import * as A from "./screens_device.js";
import * as B from "./screens_manage.js";
import * as C from "./screens_system.js";

/** @typedef {{id: string, name: string, render: (el: HTMLElement) => void}} Screen */

/** @type {[string, Screen[]][]} */
const GROUPS = [
  ["Device", [A.overview, A.device, A.perf, A.processes, A.logs, A.capabilities, A.users]],
  ["Manage", [B.apps, B.files, B.grants, B.modules, B.store, B.backup, B.terminal, B.shizuku]],
  ["System", [C.settings, C.manager, C.noroot, C.rescue, C.installModule, C.report, C.about]],
];

const nav = /** @type {HTMLElement} */ (document.getElementById("nav"));
const main = /** @type {HTMLElement} */ (document.getElementById("main"));
const picker = /** @type {HTMLSelectElement} */ (document.getElementById("device"));
const status = /** @type {HTMLElement} */ (document.getElementById("device-status"));
/** @type {Screen} */
let current = A.overview;
/** @type {Map<string, HTMLElement>} */
const links = new Map();

function show(/** @type {Screen} */ s) {
  current = s;
  links.forEach((a, id) => a.classList.toggle("active", id === s.id));
  // Leaving a screen ends its live views (they stop when their element leaves the page).
  set(main);
  const el = h("section");
  main.append(el);
  s.render(el);
}

for (const [group, screens] of GROUPS) {
  nav.append(h("div", { class: "group" }, group));
  for (const s of screens) {
    const a = h("a", { onclick: () => show(s) }, s.name);
    links.set(s.id, a);
    nav.append(a);
  }
}

/** Looks for devices (`rhizome devices`) and keeps the selection when it is still there. */
async function refreshDevices() {
  set(status, "looking for devices ...");
  try {
    const rows = await cli(["devices"], { noDevice: true });
    state.devices = Array.isArray(rows) ? rows : [];
  } catch (e) {
    state.devices = [];
    set(status, h("span", { class: "status-bad" }, `adb: ${/** @type {any} */ (e).reason || e}`));
    fillPicker();
    return;
  }
  fillPicker();
}

function fillPicker() {
  const before = state.serial;
  set(
    picker,
    state.devices.length ? null : h("option", { value: "" }, "(no device)"),
    state.devices.map((d) => h("option", { value: d.id }, `${d.model || d.id} (${d.id})${d.adb_state !== "device" ? ` [${d.adb_state}]` : ""}`)),
  );
  const keep = state.devices.find((d) => d.id === before);
  const online = state.devices.find((d) => d.adb_state === "device");
  state.serial = keep ? keep.id : online ? online.id : state.devices[0] ? state.devices[0].id : "";
  picker.value = state.serial;
  describe();
  if (before !== state.serial) show(current);
}

function describe() {
  const d = state.devices.find((x) => x.id === state.serial);
  if (!d) return set(status, state.devices.length ? "" : "Connect a phone with USB debugging (adb) on.");
  if (d.adb_state !== "device") return set(status, h("span", { class: "status-warn" }, `adb: ${d.adb_state}`));
  if (d.daemon_version) return set(status, h("span", { class: "status-ok" }, `● Rhizome ${d.daemon_version}`), ` · ${d.backend} · Android ${d.android || "?"}`);
  return set(status, h("span", { class: "status-warn" }, "● no Rhizome daemon"), " · plain adb (install the module: System › Install module)");
}

picker.addEventListener("change", () => {
  state.serial = picker.value;
  describe();
  show(current);
});
/** @type {HTMLElement} */ (document.getElementById("refresh-devices")).addEventListener("click", refreshDevices);

// Screens can ask for a refresh of the device list (after installing the module, no-root, ...).
window.addEventListener("rhizome-devices", () => refreshDevices());

show(current);
refreshDevices();
