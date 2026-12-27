#!/usr/bin/env python3
"""Render the PNG icons in branding/png/ (and web/public/) from the SVGs in branding/svg/.

The SVGs are the source of truth; the PNGs are committed so the apps can use
them without any tooling. Run this after changing an SVG:

    cargo install resvg        # once; MPL-2.0, used as a tool only
    python3 branding/export.py
    python3 branding/export.py windows   # only the files under png/windows/

Needs Python 3.8+ (standard library only) and the `resvg` command on PATH
(or set RESVG=/path/to/resvg). Images marked opaque are written as 24-bit RGB
without an alpha channel, which App Store Connect and Samsung require.
"""

import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
SVG = os.path.join(HERE, "svg")
PNG = os.path.join(HERE, "png")
WEB_PUBLIC = os.path.join(HERE, "..", "web", "public")
WINDOWS_ASSETS = os.path.join(HERE, "..", "apps", "windows", "src", "Watchip", "Assets")

INK = (0x0E, 0x10, 0x14)

# (output path under png/, source svg, width, height, opaque)
TARGETS = [
    # Web client (also copied into web/public/)
    ("web/favicon-32.png", "icon-rounded.svg", 32, 32, False),
    ("web/apple-touch-icon.png", "icon.svg", 180, 180, True),
    # LG webOS: appinfo.json icon / largeIcon, LG Seller Lounge icon, splash. LG's
    # review rejects transparent icons, so the icons are opaque on iconColor #0e1014.
    ("webos/icon-80.png", "webos-icon.svg", 80, 80, True),
    ("webos/icon-130.png", "webos-icon.svg", 130, 130, True),
    ("webos/store-400.png", "icon.svg", 400, 400, True),
    ("webos/splash-1920x1080.png", "splash.svg", 1920, 1080, True),
    # Samsung Tizen TV
    ("tizen/icon-512x423.png", "samsung-icon-512x423.svg", 512, 423, True),
    ("tizen/logo-1920x1080.png", "logo-1920x1080.svg", 1920, 1080, False),
    # Apple: flat 1024 icon (when not using Icon Composer), tvOS layers, Top Shelf, launch image
    ("apple/app-icon-1024.png", "icon.svg", 1024, 1024, True),
    ("apple/launch-1920x1080.png", "splash.svg", 1920, 1080, True),
    ("apple/top-shelf-1920x720.png", "tvos-top-shelf.svg", 1920, 720, True),
    ("apple/top-shelf-3840x1440.png", "tvos-top-shelf.svg", 3840, 1440, True),
    ("apple/top-shelf-wide-2320x720.png", "tvos-top-shelf-wide.svg", 2320, 720, True),
    ("apple/top-shelf-wide-4640x1440.png", "tvos-top-shelf-wide.svg", 4640, 1440, True),
    # macOS app icon (transparent around the rounded square, as macOS draws it as it is)
    *[(f"apple/macos-icon-{size}.png", "macos-icon.svg", size, size, False) for size in (16, 32, 64, 128, 256, 512, 1024)],
    # Android: Play Store icon
    ("android/play-store-512.png", "icon.svg", 512, 512, False),
]

for w, h in ((400, 240), (800, 480), (1280, 768)):
    TARGETS += [
        (f"apple/tvos-icon-{w}x{h}-back.png", "tvos-icon-layer-back.svg", w, h, True),
        (f"apple/tvos-icon-{w}x{h}-middle.png", "tvos-icon-layer-middle.svg", w, h, False),
        (f"apple/tvos-icon-{w}x{h}-front.png", "tvos-icon-layer-front.svg", w, h, False),
    ]

# Windows: the sizes File Explorer, the taskbar and Alt+Tab ask an .ico for.
WINDOWS_ICON_SIZES = (16, 20, 24, 32, 40, 48, 64, 256)
for size in WINDOWS_ICON_SIZES:
    TARGETS.append((f"windows/icon-{size}.png", "icon-rounded.svg", size, size, False))

# Android densities: adaptive icon layers are 108 dp, legacy launcher icons 48 dp, TV banners 160 x 90 dp.
for name, scale in (("mdpi", 1), ("hdpi", 1.5), ("xhdpi", 2), ("xxhdpi", 3), ("xxxhdpi", 4)):
    TARGETS += [
        (f"android/mipmap-{name}/ic_launcher_foreground.png", "android-foreground.svg", int(108 * scale), int(108 * scale), False),
        (f"android/mipmap-{name}/ic_launcher_monochrome.png", "android-monochrome.svg", int(108 * scale), int(108 * scale), False),
        (f"android/mipmap-{name}/ic_launcher.png", "icon-rounded.svg", int(48 * scale), int(48 * scale), False),
        (f"android/mipmap-{name}/banner.png", "tv-banner.svg", int(160 * scale), int(90 * scale), True),
    ]

# Solid backgrounds, written directly.
SOLIDS = [
    ("tizen/background-1920x1080.png", 1920, 1080),
]


def png_chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def write_rgb_png(path, width, height, rows):
    raw = b"".join(b"\x00" + row for row in rows)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(png_chunk(b"IHDR", ihdr))
        f.write(png_chunk(b"IDAT", zlib.compress(raw, 9)))
        f.write(png_chunk(b"IEND", b""))


def read_rgba_png(path):
    """Decode an 8-bit RGBA, non-interlaced PNG (what resvg writes) into rows of bytes."""
    with open(path, "rb") as f:
        data = f.read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", path
    pos, idat, width = 8, b"", 0
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos:pos + 4])
        kind = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        if kind == b"IHDR":
            width, height, depth, color, _, _, interlace = struct.unpack(">IIBBBBB", body)
            assert depth == 8 and color == 6 and interlace == 0, f"{path}: expected 8-bit RGBA"
        elif kind == b"IDAT":
            idat += body
        pos += 12 + length
    raw = zlib.decompress(idat)
    stride, bpp = width * 4, 4
    rows, prev = [], bytearray(stride)
    for y in range(height):
        ftype = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - bpp] if i >= bpp else 0
            b = prev[i]
            c = prev[i - bpp] if i >= bpp else 0
            if ftype == 1:
                line[i] = (line[i] + a) & 0xFF
            elif ftype == 2:
                line[i] = (line[i] + b) & 0xFF
            elif ftype == 3:
                line[i] = (line[i] + ((a + b) >> 1)) & 0xFF
            elif ftype == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                line[i] = (line[i] + pred) & 0xFF
        rows.append(bytes(line))
        prev = line
    return width, height, rows


def flatten(path):
    """Rewrite an RGBA PNG as RGB, compositing over the ink background."""
    width, height, rows = read_rgba_png(path)
    out = []
    for row in rows:
        rgb = bytearray(width * 3)
        for x in range(width):
            r, g, b, a = row[x * 4:x * 4 + 4]
            if a == 255:
                rgb[x * 3:x * 3 + 3] = bytes((r, g, b))
            else:  # resvg writes premultiplied-free RGBA; blend over the background
                rgb[x * 3:x * 3 + 3] = bytes(
                    (c * a + bg * (255 - a)) // 255 for c, bg in zip((r, g, b), INK)
                )
        out.append(bytes(rgb))
    write_rgb_png(path, width, height, out)


def write_ico(path, pngs):
    """An .ico holding PNG images (Windows Vista and later read these), smallest first."""
    images = [open(p, "rb").read() for _, p in pngs]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, body = b"", b""
    for (size, _), data in zip(pngs, images):
        # Width and height 0 mean 256.
        entries += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset + len(body))
        body += data
    with open(path, "wb") as f:
        f.write(header + entries + body)


def windows_icon():
    pngs = [(size, os.path.join(PNG, f"windows/icon-{size}.png")) for size in WINDOWS_ICON_SIZES]
    write_ico(os.path.join(PNG, "windows", "watchip.ico"), pngs)
    print("windows/watchip.ico")
    # The app takes its icon and logo from its own folder.
    os.makedirs(WINDOWS_ASSETS, exist_ok=True)
    shutil.copy(os.path.join(PNG, "windows", "watchip.ico"), os.path.join(WINDOWS_ASSETS, "Watchip.ico"))
    shutil.copy(os.path.join(PNG, "windows", "icon-256.png"), os.path.join(WINDOWS_ASSETS, "Logo.png"))
    print("apps/windows/src/Watchip/Assets: Watchip.ico, Logo.png")


def main():
    resvg = os.environ.get("RESVG") or shutil.which("resvg")
    if not resvg:
        sys.exit("resvg not found: install it with `cargo install resvg` or set RESVG")
    only = sys.argv[1:]
    if only:
        for rel, src, w, h, opaque in TARGETS:
            if any(rel.startswith(prefix + "/") for prefix in only):
                out = os.path.join(PNG, rel)
                os.makedirs(os.path.dirname(out), exist_ok=True)
                subprocess.run([resvg, "-w", str(w), "-h", str(h), os.path.join(SVG, src), out], check=True)
                print(rel)
        if "windows" in only:
            windows_icon()
        return
    for rel, src, w, h, opaque in TARGETS:
        out = os.path.join(PNG, rel)
        os.makedirs(os.path.dirname(out), exist_ok=True)
        subprocess.run([resvg, "-w", str(w), "-h", str(h), os.path.join(SVG, src), out], check=True)
        if opaque:
            flatten(out)
        print(rel)
    for rel, w, h in SOLIDS:
        out = os.path.join(PNG, rel)
        os.makedirs(os.path.dirname(out), exist_ok=True)
        write_rgb_png(out, w, h, [bytes(INK) * w] * h)
        print(rel)
    # The web client serves these from web/public/.
    shutil.copy(os.path.join(SVG, "icon-rounded.svg"), os.path.join(WEB_PUBLIC, "favicon.svg"))
    for name in ("favicon-32.png", "apple-touch-icon.png"):
        shutil.copy(os.path.join(PNG, "web", name), os.path.join(WEB_PUBLIC, name))
    print("web/public: favicon.svg, favicon-32.png, apple-touch-icon.png")
    windows_icon()


if __name__ == "__main__":
    main()
