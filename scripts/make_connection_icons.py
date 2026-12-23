#!/usr/bin/env python3
"""Makes crates/phoecord-plugins/assets/connections/<slug>.png (task 2.4.17).

ShowConnections draws one icon per linked account. The icons are the marks of Simple Icons
(https://github.com/simple-icons/simple-icons, CC0-1.0), pinned to TAG below, drawn in white on a
transparent background at SIZE x SIZE pixels. The plugin bundles the PNGs with include_bytes!, so
no icon is ever fetched when PhoeCord runs; this script is the only thing that touches the
network, and only when the icons are made again.

    python -m pip install resvg-py
    python scripts/make_connection_icons.py

The slugs come from SERVICES in crates/phoecord-plugins/src/show_connections.rs. A slug Simple
Icons no longer has is reported and left out (the profile leaves such an account out).

A linked domain has no brand: its icon is a globe this script draws itself (`globe`).
"""
import math
import re
import struct
import sys
import urllib.request
import zlib
from pathlib import Path

TAG = "16.40.0"
SIZE = 128
ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "crates/phoecord-plugins/src/show_connections.rs"
OUT = ROOT / "crates/phoecord-plugins/assets/connections"
# The globe, our own drawing and no mark of anyone's: a circle, its middle meridian and two
# parallels, in a 24 x 24 box with STROKE wide lines. Drawn here with the standard library only.
RADIUS, MERIDIAN, PARALLELS, STROKE = 10.5, 4.8, (8.4, 15.6), 1.8
SAMPLES = 4


def on_globe(x, y):
    dx, dy, half = x - 12, y - 12, STROKE / 2
    from_centre = math.hypot(dx, dy)
    if abs(from_centre - RADIUS) <= half:
        return True
    if from_centre > RADIUS:
        return False
    # The distance to the meridian's ellipse, to first order.
    value = (dx / MERIDIAN) ** 2 + (dy / RADIUS) ** 2 - 1
    slope = math.hypot(2 * dx / MERIDIAN**2, 2 * dy / RADIUS**2)
    if slope and abs(value) / slope <= half:
        return True
    return any(abs(y - line) <= half for line in PARALLELS)


def chunk(kind, data):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))


def globe():
    """The globe as a SIZE x SIZE PNG, white on transparent, anti-aliased."""
    step = 24 / (SIZE * SAMPLES)
    rows = bytearray()
    for py in range(SIZE):
        rows.append(0)  # no filter
        for px in range(SIZE):
            hits = sum(
                on_globe((px * SAMPLES + i + 0.5) * step, (py * SAMPLES + j + 0.5) * step)
                for i in range(SAMPLES)
                for j in range(SAMPLES)
            )
            rows += bytes((255, 255, 255, round(255 * hits / SAMPLES**2)))
    header = struct.pack(">IIBBBBB", SIZE, SIZE, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(bytes(rows), 9))
        + chunk(b"IEND", b"")
    )

def slugs():
    text = SOURCE.read_text(encoding="utf8")
    return sorted(set(re.findall(r'Some\(\s*"([a-z0-9]+)"\s*\)', text)) - {"domain"})


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    missing = []
    (OUT / "domain.png").write_bytes(globe())
    import resvg_py

    for slug in slugs():
        url = f"https://raw.githubusercontent.com/simple-icons/simple-icons/{TAG}/icons/{slug}.svg"
        try:
            svg = urllib.request.urlopen(url, timeout=30).read().decode("utf8")
        except Exception as e:  # noqa: BLE001
            missing.append(f"{slug}: {e}")
            continue
        # Simple Icons draws one black path; make it white.
        svg = svg.replace("<svg ", '<svg fill="#ffffff" ', 1)
        png = bytes(resvg_py.svg_to_bytes(svg_string=svg, width=SIZE, height=SIZE))
        (OUT / f"{slug}.png").write_bytes(png)
        print("ok", slug, len(png))
    for m in missing:
        print("missing", m, file=sys.stderr)


if __name__ == "__main__":
    main()
