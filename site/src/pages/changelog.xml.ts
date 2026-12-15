import type { APIRoute } from "astro";
import { SITE_URL } from "../data/site";
import { loadChangelog } from "../lib/changelog";

// changelog.xml: Atom feed with one entry per released version in CHANGELOG.md (not Unreleased),
// newest first. Links in the entries' HTML are made absolute (feed readers have no page URL).
// A release heading without a date (the early ones) takes the date of the next newer dated
// release: it shipped no later than that.

const PAGE = `${SITE_URL}/changelog`;

function xml(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

/** Relative href/src values resolved against the changelog page. */
function absolute(html: string): string {
  return html.replace(/\s(href|src)="([^"]*)"/g, (_, attr: string, url: string) => {
    const raw = url.replace(/&amp;/g, "&");
    return ` ${attr}="${new URL(raw, PAGE).href.replace(/&/g, "&amp;")}"`;
  });
}

export const GET: APIRoute = async () => {
  const { sections } = await loadChangelog();
  const releases = sections.filter((s) => s.version);
  let newer: string | undefined;
  const dated = releases.map((s) => {
    const date = s.date ?? newer;
    if (s.date) newer = s.date;
    return { ...s, date };
  });
  // Undated headings older than every dated one still need a date: the oldest known.
  const oldest = [...dated].reverse().find((s) => s.date)?.date;
  const entries = dated.map((s) => {
    const updated = `${s.date ?? oldest ?? "1970-01-01"}T00:00:00Z`;
    const title = `Rhizome ${s.heading.replace(/\s*\(\d{4}-\d{2}-\d{2}\)\s*$/, "")}`;
    const link = `${PAGE}#${s.id}`;
    return [
      "  <entry>",
      `    <id>${xml(link)}</id>`,
      `    <title>${xml(title)}</title>`,
      `    <updated>${updated}</updated>`,
      `    <link rel="alternate" type="text/html" href="${xml(link)}"/>`,
      `    <content type="html">${xml(absolute(s.html))}</content>`,
      "  </entry>",
    ].join("\n");
  });
  const updated = `${dated[0]?.date ?? oldest ?? "1970-01-01"}T00:00:00Z`;
  const body = [
    '<?xml version="1.0" encoding="utf-8"?>',
    '<feed xmlns="http://www.w3.org/2005/Atom">',
    `  <id>${PAGE}</id>`,
    "  <title>Rhizome releases</title>",
    "  <subtitle>Every Rhizome release and what changed in it, from CHANGELOG.md.</subtitle>",
    `  <link rel="self" type="application/atom+xml" href="${SITE_URL}/changelog.xml"/>`,
    `  <link rel="alternate" type="text/html" href="${PAGE}"/>`,
    `  <updated>${updated}</updated>`,
    "  <author><name>KeiraOMG0</name><uri>https://github.com/KeiraOMG0</uri></author>",
    `  <icon>${SITE_URL}/img/icon-128.png</icon>`,
    ...entries,
    "</feed>",
    "",
  ].join("\n");
  return new Response(body, { headers: { "Content-Type": "application/atom+xml; charset=utf-8" } });
};
