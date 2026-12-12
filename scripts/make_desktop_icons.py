#!/usr/bin/env python3
"""Draws Rhizome Desktop's icons into crates/desktop/icons/ (standard library only).

The mark: a rhizome, a root stem with three shoots and nodes, in the manager's green (#2e9d4f) on
a black rounded square, like the manager app (dark, plain). Writes:
  32x32.png 128x128.png 128x128@2x.png icon.png (512)   PNGs (Linux .desktop icon, window icon)
  icon.ico                                               16/24/32/48/64/256, PNG-compressed (Windows)
  icon.icns                                              128/256/512/1024 PNG entries (macOS .app)

Run again after changing the drawing; the files are committed so builds need no image tools.
"""
import math
import pathlib
import struct
import sys
import zlib

OUT = pathlib.Path(__file__).resolve().parent.parent / "crates" / "desktop" / "icons"
GREEN = (0x2E, 0x9D, 0x4F)
BG = (0x10, 0x12, 0x14)

# Shapes in a 0..1 square: (kind, params)
SEGMENTS = [  # thick lines: x0, y0, x1, y1, width
    (0.18, 0.66, 0.82, 0.66, 0.065),   # the stem
    (0.32, 0.66, 0.32, 0.36, 0.05),    # shoots
    (0.52, 0.66, 0.60, 0.26, 0.05),
    (0.70, 0.66, 0.74, 0.44, 0.05),
    (0.40, 0.66, 0.34, 0.84, 0.035),   # roots
    (0.62, 0.66, 0.68, 0.84, 0.035),
]
NODES = [  # circles: x, y, r
    (0.32, 0.33, 0.075), (0.60, 0.23, 0.085), (0.74, 0.41, 0.06),
    (0.18, 0.66, 0.05), (0.82, 0.66, 0.05),
]


def inside_rounded(x, y, r=0.2, m=0.03):
    lo, hi = m, 1 - m
    if not (lo <= x <= hi and lo <= y <= hi):
        return False
    cx = min(max(x, lo + r), hi - r)
    cy = min(max(y, lo + r), hi - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def seg_dist(px, py, x0, y0, x1, y1):
    dx, dy = x1 - x0, y1 - y0
    t = max(0.0, min(1.0, ((px - x0) * dx + (py - y0) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - (x0 + t * dx), py - (y0 + t * dy))


def sample(x, y):
    """RGBA of one point."""
    if not inside_rounded(x, y):
        return (0, 0, 0, 0)
    for nx, ny, r in NODES:
        if (x - nx) ** 2 + (y - ny) ** 2 <= r * r:
            return GREEN + (255,)
    for x0, y0, x1, y1, w in SEGMENTS:
        if seg_dist(x, y, x0, y0, x1, y1) <= w / 2:
            return GREEN + (255,)
    return BG + (255,)


def render(size):
    ss = 4 if size <= 256 else 2
    rows = []
    for j in range(size):
        row = bytearray()
        for i in range(size):
            acc = [0, 0, 0, 0]
            for sj in range(ss):
                for si in range(ss):
                    c = sample((i + (si + 0.5) / ss) / size, (j + (sj + 0.5) / ss) / size)
                    a = c[3]
                    acc[0] += c[0] * a
                    acc[1] += c[1] * a
                    acc[2] += c[2] * a
                    acc[3] += a
            n = ss * ss
            a = acc[3] / n
            if acc[3]:
                row += bytes((round(acc[0] / acc[3]), round(acc[1] / acc[3]), round(acc[2] / acc[3]), round(a)))
            else:
                row += b"\0\0\0\0"
        rows.append(bytes(row))
    return rows


def png(rows):
    size = len(rows)
    raw = b"".join(b"\0" + r for r in rows)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def ico(pngs):
    """An .ico whose images are PNGs (Windows Vista and later)."""
    head = struct.pack("<HHH", 0, 1, len(pngs))
    offset = 6 + 16 * len(pngs)
    entries, blobs = b"", b""
    for size, data in pngs:
        s = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", s, s, 0, 0, 1, 32, len(data), offset + len(blobs))
        blobs += data
    return head + entries + blobs


def icns(pngs):
    types = {128: b"ic07", 256: b"ic08", 512: b"ic09", 1024: b"ic10"}
    body = b"".join(types[s] + struct.pack(">I", len(d) + 8) + d for s, d in pngs)
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    cache = {}

    def get(size):
        if size not in cache:
            cache[size] = png(render(size))
        return cache[size]

    files = {
        "32x32.png": get(32),
        "128x128.png": get(128),
        "128x128@2x.png": get(256),
        "icon.png": get(512),
        "icon.ico": ico([(s, get(s)) for s in (16, 24, 32, 48, 64, 256)]),
        "icon.icns": icns([(s, get(s)) for s in (128, 256, 512, 1024)]),
    }
    for name, data in files.items():
        (OUT / name).write_bytes(data)
        print(f"wrote {OUT / name} ({len(data)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
