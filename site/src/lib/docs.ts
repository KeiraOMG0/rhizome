// Build-time facts about the repository's docs/*.md: title and intro of each, for the /docs index
// and the meta descriptions of the on-site doc pages. The files are imported as text (`?raw`), so
// they are read during `astro build` / `astro dev` only and the dev server reloads on edits.
import { DOC_GROUPS, DOC_INDEX, DOC_PAGES } from "../data/docs";
import { plainText } from "./readme";

const RAW = import.meta.glob<string>("../../../docs/*.md", { query: "?raw", import: "default", eager: true });

export const REPO_BLOB = "https://github.com/KeiraOMG0/rhizome/blob/master";

export interface DocInfo {
  /** File name in docs/, e.g. "BACKUP.md". */
  file: string;
  /** The doc's "# " heading as plain text. */
  title: string;
  /** The doc's name in the index: DOC_INDEX's label, else the title. */
  label: string;
  /** The first paragraph after the title as plain text ("" when the doc starts with a table or a section). */
  intro: string;
  /**
   * One line for the index: the intro's first sentences, else the doc's first section headings;
   * a summary in DOC_INDEX or a description in DOC_PAGES (src/data/docs.ts) takes precedence.
   */
  summary: string;
  /** "/docs/<slug>" when the doc has an on-site page. */
  page: string | undefined;
  /** The doc on GitHub. */
  github: string;
}

/** Lines of markdown outside fenced code blocks. */
function lines(md: string): string[] {
  const out: string[] = [];
  let fenced = false;
  for (const line of md.split(/\r?\n/)) {
    if (/^\s*(```|~~~)/.test(line)) {
      fenced = !fenced;
      out.push("```");
      continue;
    }
    if (!fenced) out.push(line);
  }
  return out;
}

/** The first plain paragraph after the "# " heading, skipping blockquotes (status notes). */
function intro(md: string): string {
  const ls = lines(md);
  const start = ls.findIndex((l) => /^#\s/.test(l));
  const para: string[] = [];
  for (const line of ls.slice(start + 1)) {
    const t = line.trim();
    if (!t) {
      if (para.length) break;
      continue;
    }
    if (/^(#|\||```|>|[-*+]\s|\d+\.\s)/.test(t)) {
      if (para.length) break;
      if (t.startsWith("#")) return ""; // a section before any paragraph: no intro
      if (t.startsWith(">")) continue;
      // a table, list or code block before any paragraph: no intro
      if (t.startsWith("|") || t.startsWith("```")) return "";
      continue;
    }
    para.push(t);
  }
  return plain(para.join(" "));
}

/** Markdown inline text to plain text; unlike plainText, `<tags>` inside code spans are kept. */
function plain(md: string): string {
  const code: string[] = [];
  const masked = md.replace(/`([^`]*)`/g, (_, c: string) => `${code.push(c) - 1}`);
  return plainText(masked).replace(/(\d+)/g, (_, i: string) => code[Number(i)] ?? "");
}

/** Sentences of plain text (split after ". ", "! ", "? " before a capital, digit or quote). */
function sentences(text: string): string[] {
  return text.split(/(?<=[.!?])\s+(?=[A-Z0-9"(`])/).filter(Boolean);
}

/** Up to `max` characters of whole sentences; a single longer sentence is cut at a word. */
export function clip(text: string, max: number): string {
  let out = "";
  for (const s of sentences(text)) {
    const next = out ? `${out} ${s}` : s;
    if (next.length > max) break;
    out = next;
  }
  if (out) return out;
  const cut = text.slice(0, max - 1);
  return `${cut.slice(0, cut.lastIndexOf(" ")).replace(/[,;:]$/, "")}…`;
}

function info(file: string, md: string): DocInfo {
  const title = plain(md.match(/^#\s+(.*)$/m)?.[1] ?? file.replace(/\.md$/, ""));
  const text = intro(md);
  const sections = lines(md).flatMap((l) => (/^##\s/.test(l) ? [plain(l.replace(/^##\s+/, ""))] : []));
  // Whole sentences until the line says something (60+ characters), at most 200 characters.
  let first = "";
  for (const sentence of sentences(text)) {
    if (first.length >= 60) break;
    const next = first ? `${first} ${sentence}` : sentence;
    if (first && next.length > 200) break;
    first = next;
  }
  const override = DOC_INDEX[file]?.summary ?? DOC_PAGES.find((p) => p.file === file)?.description;
  const summary = override
    ? override
    : first
    ? clip(first, 200)
    : `Sections: ${sections.slice(0, 4).join("; ")}${sections.length > 4 ? "; and more" : ""}.`;
  const slug = DOC_PAGES.find((p) => p.file === file)?.slug;
  return {
    file, title, label: DOC_INDEX[file]?.label ?? title, intro: text, summary,
    page: slug ? `/docs/${slug}` : undefined,
    github: `${REPO_BLOB}/docs/${file}`,
  };
}

/** Every docs/*.md, by file name. */
export const DOCS: ReadonlyMap<string, DocInfo> = new Map(
  Object.entries(RAW)
    .map(([p, md]) => {
      const file = p.split("/").pop() ?? p;
      return [file, info(file, md)] as const;
    })
    .sort(([a], [b]) => a.localeCompare(b)),
);

/** The /docs index: DOC_GROUPS with each doc's facts, plus "More" for docs no group names. */
export function docGroups(): { title: string; id: string; contributors: boolean; docs: DocInfo[] }[] {
  const named = new Set(DOC_GROUPS.flatMap((g) => g.files));
  const groups = DOC_GROUPS.map((g) => ({
    title: g.title,
    id: g.id,
    contributors: g.contributors ?? false,
    docs: g.files.flatMap((f) => {
      const d = DOCS.get(f);
      return d ? [d] : [];
    }),
  }));
  const rest = [...DOCS.values()].filter((d) => !named.has(d.file));
  if (rest.length) groups.splice(groups.length - 1, 0, { title: "More", id: "more", contributors: false, docs: rest });
  return groups.filter((g) => g.docs.length);
}

/** The meta description (50-170 characters) of an on-site doc page. */
export function docDescription(file: string): string {
  const page = DOC_PAGES.find((p) => p.file === file);
  const d = DOCS.get(file);
  const fromIntro = d?.intro ? clip(d.intro, 170) : "";
  const desc = fromIntro.length >= 50 ? fromIntro : page?.description ?? "";
  if (desc.length < 50 || desc.length > 170) {
    throw new Error(`[site] docs/${file}: no intro paragraph of 50-170 characters for the meta description; add a description to its DOC_PAGES entry in src/data/docs.ts`);
  }
  return desc;
}
