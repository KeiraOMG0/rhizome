"""Build the website (Astro project in site/) and lint the built pages in site/dist/.

    python scripts/site_check.py              # npm run build in site/, then check site/dist/
    python scripts/site_check.py --no-build   # check the existing site/dist/ only

Installs the npm dependencies first (npm ci) when site/node_modules is missing.
Checks every site/dist/*.html page:
  - tags balance, no duplicate ids
  - every internal link resolves: page links (clean URLs like "features" or "/features" map to
    features.html, as the server does) and #anchors on the same or the target page
  - every <img> has an alt attribute; one <h1> per page; heading levels never skip (h2 -> h4)
  - <title>, meta description and canonical are present and unique per page
  - SEO (every page except 404.html): <title> and og:title contain TAGLINE; meta description and
    og:description are 50-170 characters; og:image is present
  - every <script type="application/ld+json"> block is valid JSON
  - sitemap.xml lists every page except 404.html
  - no inline JavaScript (the production CSP allows only script files from the site): every
    <script> has a src, except <script type="application/ld+json"> data blocks
  - no external resources: scripts, stylesheets, icons, images and media load from the site itself
Then runs any generator in scripts/ named site_*.py (except this file) with --check, so generated
regions (maturity table, version badge, sitemap) must be up to date.
Exit code 0 when clean, 1 with a list of problems.
"""
import json
import re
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
VOID = {"area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr",
        "path", "circle", "use", "rect", "line", "polyline", "polygon", "ellipse", "stop"}


class Page(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.stack, self.errors, self.ids, self.links, self.imgs, self.heads = [], [], [], [], [], []
        self.title, self.desc, self.canon = None, None, None
        self.og = {}
        self.inline_scripts, self.external = [], []
        self.ld = []  # (line, text) of each ld+json block
        self._in_title = False
        self._in_ld = None

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if "id" in a:
            self.ids.append(a["id"])
        if tag == "a" and "href" in a:
            self.links.append((a["href"], self.getpos()[0]))
        if tag == "img":
            self.imgs.append(("alt" in a, a.get("src"), self.getpos()[0]))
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
        if tag == "script" and self._in_ld:
            self.ld.append(self._in_ld)
            self._in_ld = None
        if tag in VOID:
            return
        if self.stack and self.stack[-1][0] == tag:
            self.stack.pop()
        else:
            self.errors.append(f"line {self.getpos()[0]}: </{tag}> does not close {self.stack[-1] if self.stack else 'anything'}")

    def handle_data(self, data):
        if self._in_title:
            self.title += data
        if self._in_ld:
            self._in_ld = (self._in_ld[0], self._in_ld[1] + data)


def target(href, here):
    """Map an internal href to (page file name or None for same page, anchor) or None if external."""
    if re.match(r"^[a-z]+:", href) or href.startswith("//"):
        return None
    path, _, anchor = href.partition("#")
    path = path.split("?")[0]
    if path in ("", "."):
        return here if path == "" else "index.html", anchor
    if path.startswith("/"):
        path = path[1:]
    if path in ("", "./"):
        return "index.html", anchor
    if path.endswith("/"):
        path += "index.html"
    if "." not in path.rsplit("/", 1)[-1]:
        path += ".html"
    return path, anchor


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
    for f in sorted(SITE.glob("*.html")):
        p = Page()
        p.feed(f.read_text(encoding="utf-8"))
        pages[f.name] = p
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
    sm = (SITE / "sitemap.xml").read_text(encoding="utf-8")
    locs = re.findall(r"<loc>https://rhizome\.idlesys\.xyz/([^<]*)</loc>", sm)
    listed = {("index.html" if not l else (l if l.endswith(".html") else l.rstrip("/") + ".html")) for l in locs}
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
