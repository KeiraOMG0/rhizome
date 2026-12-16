"""Build the website (Astro project in site/) and lint the built pages in site/dist/.

    python scripts/site_check.py              # npm run build in site/, then check site/dist/
    python scripts/site_check.py --no-build   # check the existing site/dist/ only

Installs the npm dependencies first (npm ci) when site/node_modules is missing.
Checks every page in site/dist/ (site/dist/**/*.html; links are resolved relative to the page, so
docs/backup.html linking "../install" means install.html):
  - tags balance, no duplicate ids
  - every internal link resolves: page links (clean URLs like "features" or "/features" map to
    features.html, as the server does) and #anchors on the same or the target page
  - every <img> has an alt attribute, and every image file named in an <img> or <source> src or
    srcset exists in dist/; one <h1> per page; heading levels never skip (h2 -> h4)
  - <title>, meta description and canonical are present and unique per page
  - SEO (every page except 404.html): <title> and og:title contain TAGLINE; meta description and
    og:description are 50-170 characters; og:image is present
  - every <script type="application/ld+json"> block is valid JSON
  - sitemap.xml lists every page except 404.html
  - no inline JavaScript (the production CSP allows only script files from the site): every
    <script> has a src, except <script type="application/ld+json"> data blocks
  - no external resources: scripts, stylesheets, icons, images and media load from the site itself
  - every canonical, og:url and sitemap <loc> starts with the production origin (SITE_URL), and
    og:url equals the canonical
  - no development URLs anywhere in dist/ (localhost, 127.0.0.1, rhizome-dev, :8801, __live,
    __staging) and no TODO/FIXME strings in the built pages
  - "On this page" lists (nav[aria-label*="On this page"]): every link's text equals the text of
    the heading it points to (the target itself, or the first heading inside the target)
  - the legacy-redirect table in public/site.js (old one-page /#ids) points at pages and anchors
    that exist
  - changelog.xml (the releases' Atom feed) parses as XML and is an Atom feed whose every entry has
    an id, title, updated date and a link to a /changelog#anchor that exists; sitemap.xml parses
Then runs any generator in scripts/ named site_*.py (except this file) with --check, so generated
regions (maturity table, version badge, sitemap) must be up to date.
Exit code 0 when clean, 1 with a list of problems.
"""
import json
import posixpath
import re
import xml.etree.ElementTree as ET
import shutil
import subprocess
import sys
from html.parser import HTMLParser
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROJECT = ROOT / "site"
SITE = PROJECT / "dist"
# Every indexable page's <title> and og:title must contain this (TAGLINE in site/src/data/site.ts).
TAGLINE = "root-first Android device administration"
DESC_MIN, DESC_MAX = 50, 170
# Production origin (SITE_URL in site/src/data/site.ts); canonicals and the sitemap always use it.
ORIGIN = "https://rhizome.idlesys.xyz/"
DEV_STRINGS = ("localhost", "127.0.0.1", "rhizome-dev", ":8801", "__live", "__staging")
VOID = {"area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
        "path", "circle", "use", "rect", "line", "polyline", "polygon", "ellipse", "stop"}


class Page(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.stack, self.errors, self.ids, self.links, self.imgs, self.heads = [], [], [], [], [], []
        self.img_files = []  # (url, line) of every <img>/<source> src and srcset candidate
        self.title, self.desc, self.canon = None, None, None
        self.og = {}
        self.inline_scripts, self.external = [], []
        self.ld = []  # (line, text) of each ld+json block
        self._in_title = False
        self._in_ld = None
        # id -> text of the element's own heading (it is one) or its first heading inside
        self.heading_of = {}
        self._open_ids = []  # (stack depth, id) of open elements that have an id
        self._heading = None  # (ids waiting for this heading's text, text so far)
        self.toc = []  # (href, link text, line) of links inside an "On this page" nav
        self._toc_depth = None
        self._toc_link = None

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if "id" in a:
            self.ids.append(a["id"])
        if re.fullmatch(r"h[1-6]", tag) and self._heading is None:
            waiting = [i for _, i in self._open_ids if i not in self.heading_of]
            self._heading = (waiting + ([a["id"]] if "id" in a else []), "")
        if tag == "nav" and "on this page" in (a.get("aria-label") or "").lower():
            self._toc_depth = len(self.stack)
        if tag == "a" and self._toc_depth is not None:
            self._toc_link = (a.get("href", ""), "", self.getpos()[0])
        if "id" in a and tag not in VOID:
            self._open_ids.append((len(self.stack), a["id"]))
        if tag == "a" and "href" in a:
            self.links.append((a["href"], self.getpos()[0]))
        if tag == "img":
            self.imgs.append(("alt" in a, a.get("src"), self.getpos()[0]))
        if tag in ("img", "source"):
            srcset = [c.split()[0] for c in (a.get("srcset") or "").split(",") if c.strip()]
            urls = ([a["src"]] if a.get("src") else []) + srcset
            self.img_files += [(u, self.getpos()[0]) for u in urls]
        if re.fullmatch(r"h[1-6]", tag):
            self.heads.append((int(tag[1]), self.getpos()[0]))
        if tag == "title":
            self._in_title = True
            self.title = ""
        if tag == "meta" and a.get("name") == "description":
            self.desc = a.get("content")
        if tag == "meta" and (a.get("property") or "").startswith("og:"):
            self.og[a["property"]] = a.get("content")
        if tag == "script" and a.get("type") == "application/ld+json":
            self._in_ld = (self.getpos()[0], "")
        if tag == "link" and a.get("rel") == "canonical":
            self.canon = a.get("href")
        if tag == "script" and not a.get("src") and a.get("type") != "application/ld+json":
            self.inline_scripts.append(self.getpos()[0])
        res = a.get("href") if tag == "link" and a.get("rel") != "canonical" else a.get("src")
        if tag in ("script", "link", "img", "source", "iframe", "video", "audio", "embed") and res \
                and re.match(r"^(https?:)?//", res):
            self.external.append((tag, res, self.getpos()[0]))
        if tag not in VOID:
            self.stack.append((tag, self.getpos()[0]))

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in VOID and self.stack and self.stack[-1][0] == tag:
            self.stack.pop()

    def handle_endtag(self, tag):
        if tag == "title":
            self._in_title = False
        if re.fullmatch(r"h[1-6]", tag) and self._heading is not None:
            text = " ".join(self._heading[1].split())
            for i in self._heading[0]:
                self.heading_of.setdefault(i, text)
            self._heading = None
        if tag == "a" and self._toc_link is not None:
            href, text, line = self._toc_link
            self.toc.append((href, " ".join(text.split()), line))
            self._toc_link = None
        if tag == "script" and self._in_ld:
            self.ld.append(self._in_ld)
            self._in_ld = None
        if tag in VOID:
            return
        if self.stack and self.stack[-1][0] == tag:
            self.stack.pop()
            while self._open_ids and self._open_ids[-1][0] >= len(self.stack):
                self._open_ids.pop()
            if tag == "nav" and self._toc_depth == len(self.stack):
                self._toc_depth = None
        else:
            self.errors.append(f"line {self.getpos()[0]}: </{tag}> does not close {self.stack[-1] if self.stack else 'anything'}")

    def handle_data(self, data):
        if self._in_title:
            self.title += data
        if self._in_ld:
            self._in_ld = (self._in_ld[0], self._in_ld[1] + data)
        if self._heading is not None:
            self._heading = (self._heading[0], self._heading[1] + data)
        if self._toc_link is not None:
            self._toc_link = (self._toc_link[0], self._toc_link[1] + data, self._toc_link[2])


def target(href, here):
    """Map an internal href on page `here` (a path in dist/, e.g. "docs/backup.html") to
    (file path in dist/, anchor), or None if external. Relative hrefs resolve against the page's
    folder; clean URLs ("features", "../install") map to .html files as the server does
    (features.html; docs/index.html for /docs, whose folder exists)."""
    if re.match(r"^[a-z]+:", href) or href.startswith("//"):
        return None
    path, _, anchor = href.partition("#")
    path = path.split("?")[0]
    if path == "":
        return here, anchor
    folder = path.endswith("/") or path.rsplit("/", 1)[-1] in (".", "..")
    # The page's URL: docs/index.html is served as /docs (no trailing slash), so its links
    # resolve against the site root like those of docs.html would.
    url = here[: -len("/index.html")] if here.endswith("/index.html") else here
    full = path[1:] if path.startswith("/") else posixpath.join(posixpath.dirname(url), path)
    full = posixpath.normpath(full) if full else "."
    if full == ".":
        return "index.html", anchor
    if full.startswith(".."):
        return full, anchor  # above the site root: reported as missing
    if folder:
        full += "/index.html"
    elif "." not in full.rsplit("/", 1)[-1]:
        # As the server does: x.html, or x/index.html when there is no x.html (/docs).
        full += "/index.html" if not (SITE / (full + ".html")).exists() and (SITE / full / "index.html").exists() else ".html"
    return full, anchor


def check_feed(pages):
    """changelog.xml: an Atom feed; every entry has id, title, updated, content and a link to an
    existing /changelog#anchor; ids are unique. Returns a list of problems."""
    out = []
    a = "{http://www.w3.org/2005/Atom}"
    try:
        feed = ET.parse(SITE / "changelog.xml").getroot()
    except (OSError, ET.ParseError):
        return out  # reported by the XML parse check
    if feed.tag != f"{a}feed":
        return [f"changelog.xml: root element is {feed.tag}, not an Atom <feed>"]
    for tag in ("id", "title", "updated"):
        if not (feed.findtext(f"{a}{tag}") or "").strip():
            out.append(f"changelog.xml: feed has no <{tag}>")
    self_link = [l.get("href") for l in feed.findall(f"{a}link") if l.get("rel") == "self"]
    if self_link != [ORIGIN + "changelog.xml"]:
        out.append(f"changelog.xml: self link {self_link} is not {ORIGIN}changelog.xml")
    entries = feed.findall(f"{a}entry")
    if not entries:
        out.append("changelog.xml: no entries")
    ids = set()
    for i, e in enumerate(entries, 1):
        eid = (e.findtext(f"{a}id") or "").strip()
        title = (e.findtext(f"{a}title") or "").strip()
        where = f"changelog.xml: entry {i} ({title or eid or 'no title'})"
        if not eid or eid in ids:
            out.append(f"{where}: missing or repeated <id>")
        ids.add(eid)
        if not re.fullmatch(r"Rhizome v\d+\.\d+\.\d+.*", title):
            out.append(f"{where}: title is not 'Rhizome vX.Y.Z'")
        if not re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(Z|[+-]\d{2}:\d{2})", (e.findtext(f"{a}updated") or "").strip()):
            out.append(f"{where}: <updated> is not an RFC 3339 date")
        if not (e.findtext(f"{a}content") or "").strip():
            out.append(f"{where}: no <content>")
        links = [l.get("href") or "" for l in e.findall(f"{a}link")]
        prefix = ORIGIN + "changelog#"
        if len(links) != 1 or not links[0].startswith(prefix):
            out.append(f"{where}: link {links} is not one {prefix}<anchor>")
        elif "changelog.html" in pages and links[0][len(prefix):] not in pages["changelog.html"].ids:
            out.append(f"{where}: link {links[0]}: no such id on changelog.html")
    return out


def build():
    """npm ci (when needed) and npm run build in site/; returns an error message or None."""
    npm = shutil.which("npm")
    if not npm:
        return "npm not found: install Node.js (see site/package.json)"
    steps = ([[npm, "ci"]] if not (PROJECT / "node_modules").is_dir() else []) + [[npm, "run", "build"]]
    for cmd in steps:
        r = subprocess.run(cmd, cwd=PROJECT, capture_output=True, text=True, encoding="utf-8", errors="replace")
        if r.returncode != 0:
            return f"{' '.join(cmd[1:])} failed in site/:\n{(r.stdout + r.stderr).strip()[-2000:]}"
    return None


def main():
    if "--no-build" not in sys.argv[1:]:
        err = build()
        if err:
            print(err)
            return 1
    if not (SITE / "index.html").exists():
        print("site/dist/index.html is missing: run without --no-build (or npm run build in site/)")
        return 1
    problems = []
    pages = {}
    for f in sorted(SITE.rglob("*.html")):
        p = Page()
        p.feed(f.read_text(encoding="utf-8"))
        pages[f.relative_to(SITE).as_posix()] = p
    for name, p in pages.items():
        e = problems.append
        for err in p.errors:
            e(f"{name}: {err}")
        if p.stack:
            e(f"{name}: unclosed {p.stack[-3:]}")
        for line in p.inline_scripts:
            e(f"{name}:{line}: inline <script> (no src); the CSP blocks it, use a file in site/public/")
        for tag, res, line in p.external:
            e(f"{name}:{line}: <{tag}> loads an external resource {res!r}")
        dup = {i for i in p.ids if p.ids.count(i) > 1}
        if dup:
            e(f"{name}: duplicate ids {sorted(dup)}")
        for ok, src, line in p.imgs:
            if not ok:
                e(f"{name}:{line}: <img src={src}> has no alt")
        for url, line in p.img_files:
            t = target(url, name)
            if t and not (SITE / t[0]).is_file():
                e(f"{name}:{line}: image {url!r}: no such file in dist/")
        h1 = [h for h in p.heads if h[0] == 1]
        if len(h1) != 1:
            e(f"{name}: {len(h1)} <h1> elements (want 1)")
        prev = 0
        for lvl, line in p.heads:
            if prev and lvl > prev + 1:
                e(f"{name}:{line}: heading jumps from h{prev} to h{lvl}")
            prev = lvl
        if name != "404.html":
            for what, val in (("<title>", p.title), ("meta description", p.desc), ("canonical", p.canon)):
                if not val:
                    e(f"{name}: no {what}")
            for what, val in (("<title>", p.title), ("og:title", p.og.get("og:title"))):
                if TAGLINE not in (val or ""):
                    e(f"{name}: {what} {val!r} does not contain {TAGLINE!r}")
            for what, val in (("meta description", p.desc), ("og:description", p.og.get("og:description"))):
                if not DESC_MIN <= len(val or "") <= DESC_MAX:
                    e(f"{name}: {what} is {len(val or '')} characters (want {DESC_MIN}-{DESC_MAX}): {val!r}")
            if not p.og.get("og:image"):
                e(f"{name}: no og:image")
            for what, val in (("canonical", p.canon), ("og:url", p.og.get("og:url")),
                              ("og:image", p.og.get("og:image"))):
                if val and not val.startswith(ORIGIN):
                    e(f"{name}: {what} {val!r} does not start with {ORIGIN}")
                if val and what != "og:image" and re.search(r"\.html$|/index$", val):
                    e(f"{name}: {what} {val!r} is not a clean URL (no .html)")
            if p.canon and p.og.get("og:url") != p.canon:
                e(f"{name}: og:url {p.og.get('og:url')!r} differs from the canonical {p.canon!r}")
        for href, text, line in p.toc:
            t = target(href, name)
            if not t or not t[1]:
                e(f"{name}:{line}: 'On this page' link {href!r} has no #anchor")
                continue
            want = (pages.get(t[0]) or p).heading_of.get(t[1])
            if want is None:
                e(f"{name}:{line}: 'On this page' link {href!r}: no heading for id {t[1]!r}")
            elif text != want:
                e(f"{name}:{line}: 'On this page' link text {text!r} differs from its heading {want!r}")
        for line, text in p.ld:
            try:
                json.loads(text)
            except ValueError as err:
                e(f"{name}:{line}: ld+json block is not valid JSON: {err}")
        for href, line in p.links:
            t = target(href, name)
            if not t:
                continue
            page, anchor = t
            if page.endswith(".html"):
                if page not in pages:
                    if not (SITE / page).exists():
                        e(f"{name}:{line}: link {href!r}: no such page")
                    continue
                if anchor and anchor not in pages[page].ids:
                    e(f"{name}:{line}: link {href!r}: no id {anchor!r} on {page}")
            elif not (SITE / page).exists():
                e(f"{name}:{line}: link {href!r}: no such file")
    for what in ("title", "desc", "canon"):
        seen = {}
        for name, p in pages.items():
            v = getattr(p, what)
            if v and name != "404.html":
                if v in seen:
                    problems.append(f"{name}: same {what} as {seen[v]}")
                seen[v] = name
    for f in sorted(SITE.rglob("*")):
        if f.suffix not in (".html", ".xml", ".js", ".css", ".txt", ".webmanifest"):
            continue
        text = f.read_text(encoding="utf-8", errors="replace")
        rel = f.relative_to(SITE).as_posix()
        for dev in DEV_STRINGS:
            if dev in text:
                problems.append(f"{rel}: contains the development string {dev!r}")
        if f.suffix == ".html":
            # The one allowed marker: the empty hero-demo slot (an HTML comment, not visible).
            for m in re.finditer(r"(?<!SLOT:hero-demo )TODO|FIXME", text):
                problems.append(f"{rel}:{text.count(chr(10), 0, m.start()) + 1}: contains {m.group()!r}")
    js = (SITE / "site.js").read_text(encoding="utf-8")
    table = re.search(r"legacy-redirects-start(.*?)legacy-redirects-end", js, re.S)
    legacy = re.findall(r'"([\w-]+)":\s*"([^"]+)"', table.group(1)) if table else []
    if not legacy:
        problems.append("site.js: legacy-redirect table (legacy-redirects-start/end) not found")
    for old, new in legacy:
        page, anchor = target(new, "index.html")
        if page not in pages:
            problems.append(f"site.js: legacy redirect #{old} -> {new}: no such page")
        elif anchor and anchor not in pages[page].ids:
            problems.append(f"site.js: legacy redirect #{old} -> {new}: no id {anchor!r} on {page}")
    for name in ("sitemap.xml", "changelog.xml"):
        try:
            ET.parse(SITE / name)
        except (OSError, ET.ParseError) as err:
            problems.append(f"{name}: does not parse as XML: {err}")
    problems += check_feed(pages)
    sm = (SITE / "sitemap.xml").read_text(encoding="utf-8")
    for loc in re.findall(r"<loc>([^<]*)</loc>", sm):
        if not loc.startswith(ORIGIN):
            problems.append(f"sitemap.xml: <loc> {loc!r} does not start with {ORIGIN}")
        if loc.endswith(".html"):
            problems.append(f"sitemap.xml: <loc> {loc!r} is not a clean URL (no .html)")
    locs = re.findall(r"<loc>https://rhizome\.idlesys\.xyz/([^<]*)</loc>", sm)
    listed = {target("/" + l, "index.html")[0] for l in locs}
    for name in pages:
        if name != "404.html" and name not in listed:
            problems.append(f"sitemap.xml: {name} is not listed")
    for gen in sorted((ROOT / "scripts").glob("site_*.py")):
        if gen.name == Path(__file__).name:
            continue
        r = subprocess.run([sys.executable, str(gen), "--check"], capture_output=True, text=True)
        if r.returncode != 0:
            problems.append(f"{gen.name} --check failed: {(r.stdout + r.stderr).strip()[-400:]}")
    if problems:
        print("\n".join(problems))
        print(f"\n{len(problems)} problem(s)")
        return 1
    print(f"site ok: {len(pages)} pages in site/dist")
    return 0


if __name__ == "__main__":
    sys.exit(main())
