// Build-time reader for the project's README.md (the repository root, next to site/).
// The README is the single source of truth for how far each part of Rhizome is tested:
//   "## What works"           Area | Status   (✅ real phone, 🧪 emulator, 🚧 built, not usable/untested)
//   "## Root provider support" Provider | Status (✅ verified, ⚠️ needs testing)
// Everything here runs during `astro build` / `astro dev` only. Any drift that the site cannot
// represent (a missing section or table, an unknown status marker) throws, so the build fails
// with a message saying what to fix instead of publishing a wrong or empty table.
// The README is imported as text through Vite (`?raw`): read at build time from the repository
// root (site/../README.md) and watched by the dev server, so edits to it show up live.
import README from "../../../README.md?raw";
import type { StatusKind } from "../data/status";

/** One parsed markdown table: header cells and body rows, as raw cell text (markdown kept). */
export interface MarkdownTable {
  header: string[];
  rows: string[][];
}

/** A row of "## What works". */
export interface WorksRow {
  /** The Area cell as plain text (links, code and bold removed). */
  area: string;
  /** From the leading marker: ✅ device, 🧪 emu, 🚧 wip. */
  status: StatusKind;
  /** The Status cell after the marker, as plain text: the README's own wording. */
  detail: string;
  /** True when the detail says more than the plain "Verified on device / on the emulator". */
  qualified: boolean;
}

export type ProviderStatus = "verified" | "needs-testing";

/** A row of "## Root provider support". */
export interface ProviderRow {
  /** The Provider cell as plain text, e.g. "KernelSU (incl. KernelSU Next)". */
  provider: string;
  /** From the leading marker: ✅ verified, ⚠️ needs testing. */
  status: ProviderStatus;
  /** The Status cell after the marker, as plain text. */
  detail: string;
}

const WORKS_HEADING = "What works";
const PROVIDERS_HEADING = "Root provider support";

const WORKS_MARKERS: Record<string, StatusKind> = {
  "✅": "device", // ✅
  "\u{1F9EA}": "emu", // 🧪
  "\u{1F6A7}": "wip", // 🚧
};
const PROVIDER_MARKERS: Record<string, ProviderStatus> = {
  "✅": "verified", // ✅
  "⚠": "needs-testing", // ⚠️ (with or without the U+FE0F variation selector)
};

/** The detail that adds nothing to the marker; anything else is shown as "with limits". */
const PLAIN_DETAIL: Partial<Record<StatusKind, string>> = {
  device: "verified on device",
  emu: "verified on the emulator",
};

class ReadmeError extends Error {
  constructor(message: string) {
    super(`README.md: ${message} (the website's maturity table is generated from it; fix the README or site/src/lib/readme.ts)`);
    this.name = "ReadmeError";
  }
}

/**
 * The body of the section whose heading is exactly `heading` (any level), up to the next heading
 * of the same or a higher level. Headings inside fenced code blocks are ignored.
 */
export function findSection(markdown: string, heading: string): string {
  const lines = markdown.split(/\r?\n/);
  let level = 0;
  let start = -1;
  let fenced = false;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i] ?? "";
    if (/^\s*(```|~~~)/.test(line)) fenced = !fenced;
    if (fenced) continue;
    const m = /^(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line);
    if (!m) continue;
    const hashes = m[1] ?? "";
    if (start < 0) {
      if (m[2] === heading) {
        level = hashes.length;
        start = i + 1;
      }
    } else if (hashes.length <= level) {
      return lines.slice(start, i).join("\n");
    }
  }
  if (start < 0) throw new ReadmeError(`section "${heading}" not found`);
  return lines.slice(start).join("\n");
}

/** Splits one table line into cells; `\|` and pipes inside `code` stay in the cell. */
function splitRow(line: string): string[] {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  if (s.endsWith("|") && !s.endsWith("\\|")) s = s.slice(0, -1);
  const cells: string[] = [];
  let cell = "";
  let inCode = false;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (ch === "\\" && s[i + 1] === "|") {
      cell += "|";
      i++;
    } else if (ch === "`") {
      inCode = !inCode;
      cell += ch;
    } else if (ch === "|" && !inCode) {
      cells.push(cell.trim());
      cell = "";
    } else {
      cell += ch;
    }
  }
  cells.push(cell.trim());
  return cells;
}

/** The first markdown table in `text`. Throws when there is none or a row has the wrong width. */
export function parseTable(text: string, where: string): MarkdownTable {
  const lines = text.split(/\r?\n/);
  for (let i = 0; i + 1 < lines.length; i++) {
    const head = lines[i] ?? "";
    const sep = lines[i + 1] ?? "";
    if (!head.trim().startsWith("|") || !/^\s*\|?\s*:?-{3,}:?\s*(\|\s*:?-{3,}:?\s*)*\|?\s*$/.test(sep)) continue;
    const header = splitRow(head);
    const rows: string[][] = [];
    for (let j = i + 2; j < lines.length; j++) {
      const line = lines[j] ?? "";
      if (!line.trim().startsWith("|")) break;
      const cells = splitRow(line);
      if (cells.length !== header.length) {
        throw new ReadmeError(`${where}: table row ${j - i - 1} has ${cells.length} cells, expected ${header.length}: ${line.trim()}`);
      }
      rows.push(cells);
    }
    if (rows.length === 0) throw new ReadmeError(`${where}: the table has no rows`);
    return { header, rows };
  }
  throw new ReadmeError(`${where}: no markdown table found`);
}

/** Markdown inline text to plain text: links keep their text; code, bold and italics lose markers. */
export function plainText(md: string): string {
  return md
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/`([^`]*)`/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/__([^_]+)__/g, "$1")
    .replace(/(^|[^\w*])\*([^*\s][^*]*)\*(?!\w)/g, "$1$2")
    .replace(/<[^>]+>/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

/** Splits a Status cell into its leading marker's value and the plain-text rest. */
function splitMarker<T>(cell: string, markers: Record<string, T>, where: string): { status: T; detail: string } {
  const text = cell.trim();
  for (const [marker, status] of Object.entries(markers)) {
    if (text.startsWith(marker)) {
      const detail = plainText(text.slice(marker.length).replace(/^️/, ""));
      if (!detail) throw new ReadmeError(`${where}: status "${text}" has no text after the marker`);
      return { status, detail };
    }
  }
  const known = Object.keys(markers).join(" ");
  throw new ReadmeError(`${where}: unknown status marker in "${text}" (known: ${known})`);
}

function checkHeader(table: MarkdownTable, expected: string[], where: string): void {
  const got = table.header.map((h) => plainText(h));
  if (got.join("|") !== expected.join("|")) {
    throw new ReadmeError(`${where}: table header is "${got.join(" | ")}", expected "${expected.join(" | ")}"`);
  }
}

/** Parses "## What works". */
export function parseWorks(markdown: string): WorksRow[] {
  const where = `section "${WORKS_HEADING}"`;
  const table = parseTable(findSection(markdown, WORKS_HEADING), where);
  checkHeader(table, ["Area", "Status"], where);
  return table.rows.map(([areaCell = "", statusCell = ""]) => {
    const area = plainText(areaCell);
    if (!area) throw new ReadmeError(`${where}: a row has an empty Area cell`);
    const { status, detail } = splitMarker(statusCell, WORKS_MARKERS, `${where}, row "${area}"`);
    const plain = PLAIN_DETAIL[status];
    return { area, status, detail, qualified: plain === undefined || detail.toLowerCase() !== plain };
  });
}

/** Parses "## Root provider support". */
export function parseProviders(markdown: string): ProviderRow[] {
  const where = `section "${PROVIDERS_HEADING}"`;
  const table = parseTable(findSection(markdown, PROVIDERS_HEADING), where);
  checkHeader(table, ["Provider", "Status"], where);
  return table.rows.map(([providerCell = "", statusCell = ""]) => {
    const provider = plainText(providerCell);
    if (!provider) throw new ReadmeError(`${where}: a row has an empty Provider cell`);
    const { status, detail } = splitMarker(statusCell, PROVIDER_MARKERS, `${where}, row "${provider}"`);
    return { provider, status, detail };
  });
}

if (typeof README !== "string" || README.length === 0) throw new ReadmeError("empty or not found at the repository root (site/../README.md)");

/** Every row of README "## What works", in order. */
export const WORKS: readonly WorksRow[] = parseWorks(README);

/** Every row of README "## Root provider support", in order. */
export const PROVIDERS: readonly ProviderRow[] = parseProviders(README);

/** The What works row whose Area (plain text) is exactly `area`; throws when there is none. */
export function worksRow(area: string): WorksRow {
  const row = WORKS.find((r) => r.area === area);
  if (!row) throw new ReadmeError(`section "${WORKS_HEADING}" has no row with Area "${area}"`);
  return row;
}

/**
 * The site's test tier for a provider row, so the provider table uses the same labels as the
 * maturity table: ✅ verified -> device; ⚠️ needs testing -> emu when its README detail says it was
 * verified on the emulator, otherwise wip (built, never run).
 */
export function providerKind(row: ProviderRow): StatusKind {
  if (row.status === "verified") return "device";
  return /verified[^.]*emulator/i.test(row.detail) ? "emu" : "wip";
}
