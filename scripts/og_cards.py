"""Draws the website's link-preview cards (Open Graph / Twitter, 1200x630 PNG), one per page, with
the same look as the landing page's card (apply_icon.og_card: palette, R-root icon, faint roots):

    python scripts/og_cards.py

Writes site/public/img/og-card.png (landing page) and og-<page>.png for every other page in
PAGES. Each page passes its card to the layout as ogImage (src/pages/<page>.astro); keep the alt
text there in step with the headline and subtitle here. The docs card is shared by /docs and every
/docs/<slug> page (DOCS_CARD_ALT in src/data/site.ts). The PNGs are reduced to a 128-colour
palette, which keeps the text sharp at a fraction of the size.
"""
import sys
from pathlib import Path

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import apply_icon as ai  # noqa: E402
import design_icons as di  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "site" / "public" / "img"

# page -> (headline, subtitle lines, command or None). None as headline = the landing card.
PAGES = {
    "card": (None, None, "rhizome device info --json"),
    "features": ("Features", ["What Rhizome does today, and how far", "each part is tested."], "rhizome --help"),
    "screenshots": ("Screenshots", ["Rhizome Desktop and the manager app", "on a Pixel 8 Pro."], None),
    "compare": ("How Rhizome compares", ["With adb shell scripts, Shizuku and root", "managers, and when to use which."], None),
    "install": ("Install Rhizome", ["One-line installers and packages for Windows,", "macOS and Linux, and the phone module."], "rhizome install-module"),
    "safety": ("Safety", ["A capability check on every operation,", "no network listener, and rescue."], "rhizome rescue status"),
    "faq": ("FAQ", ["Root providers, Shizuku, no-root mode,", "unsigned installers, supported phones."], None),
    "docs": ("Docs", ["Install, troubleshooting, backups, security,", "modules and the protocol."], "rhizome --help"),
    "changelog": ("Changelog", ["Every release and what changed in it."], "rhizome update check"),
    "privacy": ("Privacy policy", ["No cookies. Visit statistics only if you opt in,", "kept as daily totals."], None),
    "terms": ("Terms of use", ["Free software under GPL-3.0,", "provided without warranty."], None),
}


def main():
    fn = {k: f for k, _, f, _ in di.CONCEPTS}["r-root"]
    for page, (title, sub, cmd) in PAGES.items():
        path = OUT / f"og-{page}.png"
        headline = [[(title, ai.GREEN)]] if title else None
        ai.og_card(fn, path, headline=headline, subtitle=sub, cmd=cmd)
        Image.open(path).convert("RGB").quantize(colors=128, method=Image.Quantize.MEDIANCUT).save(path, optimize=True)
        print(f"{path.relative_to(ROOT)}  {path.stat().st_size // 1024} KiB")


if __name__ == "__main__":
    main()
