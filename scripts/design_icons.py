"""Rhizome app icon concepts, drawn with Pillow (no other dependencies).

    python scripts/design_icons.py [OUT_DIR]      (default: design/icon-concepts)

For every concept it writes:
  <name>/icon-1024.png                rounded-square master (desktop app, website, README)
  <name>/icon-{16,32,48,64,128,256,512}.png
  <name>/android/ic_launcher_{foreground,background,monochrome}.png  adaptive-icon layers, 432 px
                                       (108 dp at xxxhdpi; artwork inside the 66 dp safe circle)
and one comparison sheet, concepts.png: each concept as a rounded square, an Android circle and
squircle mask, a themed (monochrome) icon, and at 48/32/16 px on dark and light backgrounds.

Brand: background #0a0d0c, accent #3ccf72 (the website's tokens). Every concept is a variation on
the rhizome: a stem with nodes, shoots above and roots below.
"""
import math
import os
import sys

from PIL import Image, ImageDraw, ImageFilter, ImageFont

SS = 4  # supersampling
SAFE = 0.76  # mark scale on the 108 dp adaptive layer: the 0.18..0.82 mark spans 53 dp, inside the 66 dp safe circle
BG_TOP, BG_BOTTOM = (18, 27, 23), (7, 10, 9)
GREEN = (60, 207, 114)
GREEN_DARK = (31, 140, 76)
GREEN_LIGHT = (150, 240, 184)
ROOT = (44, 120, 78)


# ---------------------------------------------------------------- drawing helpers
class Pen:
    """Draws in normalized coordinates (0..1) onto an image of size n, supersampled."""

    def __init__(self, n, color_mode=None):
        self.n = n * SS
        self.img = Image.new("RGBA", (self.n, self.n), (0, 0, 0, 0))
        self.d = ImageDraw.Draw(self.img)
        self.mono = color_mode == "mono"

    def c(self, col):
        return (255, 255, 255, 255) if self.mono else col + (255,) if len(col) == 3 else col

    def p(self, x, y):
        return (x * self.n, y * self.n)

    def dot(self, x, y, r, col):
        cx, cy = self.p(x, y)
        r *= self.n
        self.d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=self.c(col))

    def ring(self, x, y, r, w, col):
        cx, cy = self.p(x, y)
        r *= self.n
        self.d.ellipse((cx - r, cy - r, cx + r, cy + r), outline=self.c(col), width=max(1, int(w * self.n)))

    def line(self, pts, w, col):
        pts = [self.p(*q) for q in pts]
        W = w * self.n
        # Segment by segment with a round cap at every point: smooth curves without the spiky
        # joins a single thick polyline gets.
        for a, b in zip(pts, pts[1:]):
            self.d.line([a, b], fill=self.c(col), width=int(W))
        for q in pts:
            self.d.ellipse((q[0] - W / 2, q[1] - W / 2, q[0] + W / 2, q[1] + W / 2), fill=self.c(col))

    def curve(self, p0, p1, p2, p3, w, col, steps=80):
        pts = []
        for i in range(steps + 1):
            t = i / steps
            a = (1 - t) ** 3
            b = 3 * (1 - t) ** 2 * t
            cc = 3 * (1 - t) * t * t
            d = t ** 3
            pts.append((a * p0[0] + b * p1[0] + cc * p2[0] + d * p3[0], a * p0[1] + b * p1[1] + cc * p2[1] + d * p3[1]))
        self.line(pts, w, col)

    def poly(self, pts, col, outline=None, w=0):
        self.d.polygon([self.p(*q) for q in pts], fill=self.c(col) if col else None)
        if outline:
            self.line(pts + [pts[0]], w, outline)

    def done(self, n):
        return self.img.resize((n, n), Image.LANCZOS)


def background(n, rounded=True):
    """Vertical gradient, optionally as a rounded square (radius 22.5 %, like the current icon)."""
    g = Image.new("RGBA", (n, n))
    px = g.load()
    for y in range(n):
        t = y / (n - 1)
        col = tuple(int(BG_TOP[i] * (1 - t) + BG_BOTTOM[i] * t) for i in range(3)) + (255,)
        for x in range(n):
            px[x, y] = col
    # a faint green glow behind the mark
    glow = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse((n * 0.2, n * 0.15, n * 0.8, n * 0.75), fill=GREEN + (38,))
    glow = glow.filter(ImageFilter.GaussianBlur(n * 0.12))
    g = Image.alpha_composite(g, glow)
    if not rounded:
        return g
    mask = Image.new("L", (n * SS, n * SS), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, n * SS - 1, n * SS - 1), radius=int(n * SS * 0.225), fill=255)
    out = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    out.paste(g, (0, 0), mask.resize((n, n), Image.LANCZOS))
    # hairline edge so the icon reads on dark docks
    edge = Image.new("RGBA", (n * SS, n * SS), (0, 0, 0, 0))
    ImageDraw.Draw(edge).rounded_rectangle((SS, SS, n * SS - SS - 1, n * SS - SS - 1), radius=int(n * SS * 0.225),
                                           outline=(255, 255, 255, 22), width=max(1, int(n * SS * 0.004)))
    return Image.alpha_composite(out, edge.resize((n, n), Image.LANCZOS))


# ---------------------------------------------------------------- the concepts
# Each takes a Pen and draws the mark into the unit square; marks stay inside 0.18..0.82 so the
# same drawing fits the rounded square and the Android safe zone (scaled by `fit` below).

def sprout(p):
    """1. Sprout: the current icon, rebalanced. A horizontal rhizome with three shoots and two roots."""
    y = 0.56
    p.curve((0.38, y), (0.36, 0.66), (0.30, 0.72), (0.27, 0.80), 0.035, ROOT)
    p.curve((0.62, y), (0.64, 0.66), (0.70, 0.71), (0.74, 0.79), 0.035, ROOT)
    p.curve((0.50, y), (0.50, 0.66), (0.47, 0.72), (0.48, 0.80), 0.028, ROOT)
    p.line([(0.20, y), (0.80, y)], 0.06, GREEN)
    p.line([(0.32, y), (0.32, 0.36)], 0.05, GREEN)
    p.line([(0.52, y), (0.56, 0.27)], 0.05, GREEN)
    p.line([(0.68, y), (0.71, 0.41)], 0.05, GREEN)
    p.dot(0.20, y, 0.045, GREEN)
    p.dot(0.80, y, 0.045, GREEN)
    p.dot(0.32, 0.33, 0.072, GREEN)
    p.dot(0.565, 0.235, 0.09, GREEN_LIGHT)
    p.dot(0.71, 0.39, 0.058, GREEN)


def monogram(p):
    """2. R-root: the letter R whose leg turns into a root."""
    w = 0.075
    p.line([(0.33, 0.22), (0.33, 0.80)], w, GREEN)
    p.curve((0.33, 0.22), (0.72, 0.18), (0.74, 0.52), (0.33, 0.50), w, GREEN)
    p.curve((0.47, 0.51), (0.60, 0.58), (0.62, 0.70), (0.72, 0.80), 0.06, GREEN)
    p.curve((0.58, 0.64), (0.66, 0.64), (0.74, 0.62), (0.80, 0.66), 0.035, ROOT)
    p.dot(0.72, 0.80, 0.05, GREEN_LIGHT)
    p.dot(0.80, 0.66, 0.035, GREEN)
    p.dot(0.33, 0.80, 0.05, GREEN)
    p.dot(0.33, 0.22, 0.06, GREEN_LIGHT)


def shield(p):
    """3. Shield: a shield (capability checks, guard rails) with a node graph inside."""
    pts = [(0.50, 0.17), (0.79, 0.28), (0.77, 0.55), (0.50, 0.84), (0.23, 0.55), (0.21, 0.28)]
    sm = []
    for i in range(len(pts)):  # soften the corners a little
        a, b = pts[i], pts[(i + 1) % len(pts)]
        sm += [a, ((a[0] * 3 + b[0]) / 4, (a[1] * 3 + b[1]) / 4), ((a[0] + b[0] * 3) / 4, (a[1] + b[1] * 3) / 4)]
    p.line(sm + [sm[0]], 0.05, GREEN)
    hub = (0.50, 0.50)
    for q in [(0.36, 0.36), (0.64, 0.36), (0.50, 0.70)]:
        p.line([hub, q], 0.035, GREEN_DARK)
    for q, r in [((0.36, 0.36), 0.05), ((0.64, 0.36), 0.05), ((0.50, 0.70), 0.045)]:
        p.dot(q[0], q[1], r, GREEN)
    p.dot(*hub, 0.075, GREEN_LIGHT)


def prompt(p):
    """4. Prompt: the CLI prompt '>_' whose underscore grows roots."""
    w = 0.075
    p.line([(0.24, 0.30), (0.42, 0.44), (0.24, 0.58)], w, GREEN)
    p.line([(0.50, 0.58), (0.78, 0.58)], w, GREEN)
    p.curve((0.56, 0.58), (0.56, 0.68), (0.50, 0.73), (0.47, 0.80), 0.035, ROOT)
    p.curve((0.68, 0.58), (0.69, 0.67), (0.74, 0.72), (0.77, 0.79), 0.035, ROOT)
    p.curve((0.62, 0.58), (0.62, 0.66), (0.62, 0.72), (0.62, 0.78), 0.026, ROOT)
    p.dot(0.47, 0.80, 0.03, GREEN_DARK)
    p.dot(0.77, 0.79, 0.03, GREEN_DARK)
    p.dot(0.78, 0.58, 0.05, GREEN_LIGHT)


def hub(p):
    """5. Hub: the daemon as a central node; shoots above the ground line, roots below."""
    c = (0.50, 0.52)
    for ang, ln, r in [(-90, 0.27, 0.055), (-150, 0.27, 0.05), (-30, 0.27, 0.05)]:
        q = (c[0] + ln * math.cos(math.radians(ang)), c[1] + ln * math.sin(math.radians(ang)))
        p.line([c, q], 0.045, GREEN)
        p.dot(q[0], q[1], r, GREEN)
    for ang, ln, r in [(90, 0.25, 0.035), (135, 0.26, 0.03), (45, 0.26, 0.03)]:
        q = (c[0] + ln * math.cos(math.radians(ang)), c[1] + ln * math.sin(math.radians(ang)))
        mid = (c[0] + 0.55 * (q[0] - c[0]) + 0.04 * math.cos(math.radians(ang + 90)), c[1] + 0.55 * (q[1] - c[1]))
        p.curve(c, mid, mid, q, 0.032, ROOT)
        p.dot(q[0], q[1], r, ROOT)
    p.line([(0.20, c[1]), (0.80, c[1])], 0.02, GREEN_DARK)
    p.dot(*c, 0.10, GREEN_LIGHT)
    p.ring(*c, 0.14, 0.018, GREEN)


CONCEPTS = [
    ("sprout", "Sprout", sprout, "The current mark, rebalanced: three shoots, two roots."),
    ("r-root", "R-root", monogram, "An R whose leg turns into a root."),
    ("shield", "Shield", shield, "Guard rails: a shield around the daemon's node graph."),
    ("prompt", "Prompt", prompt, "The CLI prompt >_ with roots under the underscore."),
    ("hub", "Hub", hub, "The daemon at the centre: shoots above, roots below."),
]


def mark(fn, n, scale=1.0, mono=False):
    """The mark alone (transparent), scaled around the centre (scale < 1 for the Android safe zone)."""
    p = Pen(n, "mono" if mono else None)
    fn(p)
    m = p.done(n)
    if scale != 1.0:
        k = int(n * scale)
        small = m.resize((k, k), Image.LANCZOS)
        m = Image.new("RGBA", (n, n), (0, 0, 0, 0))
        m.paste(small, ((n - k) // 2, (n - k) // 2), small)
    return m


def icon(fn, n):
    return Image.alpha_composite(background(n), mark(fn, n))


def masked(img, shape):
    n = img.size[0]
    m = Image.new("L", (n * SS, n * SS), 0)
    d = ImageDraw.Draw(m)
    if shape == "circle":
        d.ellipse((0, 0, n * SS - 1, n * SS - 1), fill=255)
    else:  # squircle
        d.rounded_rectangle((0, 0, n * SS - 1, n * SS - 1), radius=int(n * SS * 0.32), fill=255)
    out = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    out.paste(img, (0, 0), m.resize((n, n), Image.LANCZOS))
    return out


def android_preview(fn, n, shape):
    """What a launcher shows: 108 dp layers, the outer 18 dp cropped, then the mask."""
    full = int(n * 108 / 72)
    layer = Image.alpha_composite(background(full, rounded=False), mark(fn, full, scale=SAFE))
    off = (full - n) // 2
    return masked(layer.crop((off, off, off + n, off + n)), shape)


def themed(n, fn):
    """Android 13+ themed icon: the monochrome layer tinted by the system (here a light green)."""
    full = int(n * 108 / 72)
    bgc = Image.new("RGBA", (full, full), (206, 234, 214, 255))
    m = mark(fn, full, scale=SAFE, mono=True)
    tint = Image.new("RGBA", (full, full), (24, 72, 44, 255))
    bgc.paste(tint, (0, 0), m.split()[3])
    off = (full - n) // 2
    return masked(bgc.crop((off, off, off + n, off + n)), "circle")


def font(sz, bold=False):
    for f in (["segoeuib.ttf", "arialbd.ttf", "DejaVuSans-Bold.ttf"] if bold else ["segoeui.ttf", "arial.ttf", "DejaVuSans.ttf"]):
        try:
            return ImageFont.truetype(f, sz)
        except OSError:
            pass
    return ImageFont.load_default()


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join("design", "icon-concepts")
    os.makedirs(out, exist_ok=True)
    for key, title, fn, _ in CONCEPTS:
        d = os.path.join(out, key)
        os.makedirs(os.path.join(d, "android"), exist_ok=True)
        master = icon(fn, 1024)
        master.save(os.path.join(d, "icon-1024.png"))
        for s in (16, 32, 48, 64, 128, 256, 512):
            (icon(fn, s) if s >= 64 else master.resize((s, s), Image.LANCZOS)).save(os.path.join(d, f"icon-{s}.png"))
        background(432, rounded=False).save(os.path.join(d, "android", "ic_launcher_background.png"))
        mark(fn, 432, scale=SAFE).save(os.path.join(d, "android", "ic_launcher_foreground.png"))
        mark(fn, 432, scale=SAFE, mono=True).save(os.path.join(d, "android", "ic_launcher_monochrome.png"))
        print("wrote", d)

    # comparison sheet
    cols = [("Rounded (desktop, web)", 220), ("Android circle", 160), ("Android squircle", 160), ("Themed (Android 13+)", 160), ("48 / 32 / 16 on dark", 150), ("on light", 150)]
    rowh, left, top = 270, 230, 90
    W = left + sum(w for _, w in cols) + 40 * len(cols)
    H = top + rowh * len(CONCEPTS) + 20
    sheet = Image.new("RGB", (W, H), (16, 20, 18))
    sd = ImageDraw.Draw(sheet)
    sd.text((30, 24), "Rhizome icon concepts", font=font(34, True), fill=(232, 238, 234))
    x = left
    for name, w in cols:
        sd.text((x, 66), name, font=font(16), fill=(163, 177, 169))
        x += w + 40
    for i, (key, title, fn, blurb) in enumerate(CONCEPTS):
        y = top + i * rowh + 20
        sd.text((30, y + 10), f"{i + 1}. {title}", font=font(26, True), fill=(232, 238, 234))
        words, line, ly = blurb.split(), "", y + 52
        for wd in words:  # wrap the description
            if sd.textlength(line + " " + wd, font=font(16)) > left - 50:
                sd.text((30, ly), line.strip(), font=font(16), fill=(163, 177, 169)); ly += 22; line = ""
            line += " " + wd
        sd.text((30, ly), line.strip(), font=font(16), fill=(163, 177, 169))
        x = left
        sheet.paste(icon(fn, 220), (x, y), icon(fn, 220)); x += 260
        for shape in ("circle", "squircle"):
            im = android_preview(fn, 160, shape)
            sheet.paste(im, (x, y + 30), im); x += 200
        im = themed(160, fn)
        sheet.paste(im, (x, y + 30), im); x += 200
        for bg in ((10, 13, 12), (246, 248, 247)):
            sd.rectangle((x - 10, y + 40, x + 160, y + 150), fill=bg)
            xx = x
            master = icon(fn, 1024)
            for s in (48, 32, 16):
                im = master.resize((s, s), Image.LANCZOS)
                sheet.paste(im, (xx, y + 95 - s // 2), im); xx += s + 14
            x += 190
    sheet.save(os.path.join(out, "concepts.png"))
    print("wrote", os.path.join(out, "concepts.png"))


if __name__ == "__main__":
    main()
