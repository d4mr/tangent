#!/usr/bin/env python3
"""Generate Tangent's macOS branding asset set from one source image.

    ./scripts/make-icons.py tangent-chromium/branding/src/app.svg
    ./scripts/make-icons.py --placeholder          # synthesize obvious stand-ins

Chromium keys every branded asset off `branding_path_component` and expects the
files to already exist on disk -- nothing in the build generates them, and a
missing file is a grit build failure rather than a fallback. This script is the
single gateway that produces the set, so it can never be partially regenerated
by hand.

The manifest below is exactly the set that
`chrome/app/theme/theme_resources.grd`, `chrome_unscaled_resources.grd`, and
`chrome/BUILD.gn` resolve to for a branding that is neither `_google_chrome`
nor `_is_chrome_for_testing_branded` on macOS. Assets those files hardcode to
`chromium/` (webstore icons, the *_SHORTCUTS logos) are deliberately absent --
they never consult our branding component. See `--verify`.

Source may be:
  * an SVG, rendered natively at every size (best quality). Needs `rsvg-convert`
    (`brew install librsvg`) or `resvg`.
  * a PNG at least 1024x1024, downscaled with `sips` (no extra tools needed).

iconutil, actool and sips ship with macOS/Xcode.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
BRANDING = REPO_ROOT / "tangent-chromium" / "branding"
THEME = BRANDING / "theme"

# --------------------------------------------------------------------------
# Manifest
# --------------------------------------------------------------------------

# app.icns layers. iconutil derives meaning from the filename; @2x entries are
# rendered at twice the nominal point size.
ICNS_LAYERS = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
]

# Unscaled PNGs in the branding root (chrome_unscaled_resources.grd, and
# chrome/BUILD.gn:1837 for the 48px).
ROOT_LOGOS = [48, 64, 128, 256]

# Scaled images. grit resolves `chrome_scaled_image` under default_100_percent/
# and default_200_percent/, and the 200_percent file is literally 2x the
# nominal size despite carrying the same filename.
#   (basename, nominal) -> 100_percent gets `nominal`, 200_percent gets 2x.
SCALED_SQUARE = [
    ("product_logo_16", 16),
    ("product_logo_32", 32),
    ("favicon_password_manager", 16),
]

# The wordmark is a logotype, not the icon -- it cannot be derived from a square
# source. Chromium's is 97x22 at 1x. Supplied separately via --wordmark.
WORDMARK = [
    ("product_logo_name_22", 97, 22),
    ("product_logo_name_22_white", 97, 22),
]

# Asset catalog -> Assets.car (chrome/BUILD.gn:646).
APPICONSET_MAP = [
    ("16x16", "1x", 16),
    ("16x16", "2x", 32),
    ("32x32", "1x", 32),
    ("32x32", "2x", 64),
    ("128x128", "1x", 128),
    ("128x128", "2x", 256),
    ("256x256", "1x", 256),
    ("256x256", "2x", 512),
]


def expected_files() -> list[Path]:
    """Every file the Chromium build will look for in our branding component."""
    out = [
        THEME / "tangent" / "BRANDING",
        THEME / "tangent" / "mac" / "app.icns",
        THEME / "tangent" / "mac" / "Assets.car",
        THEME / "tangent" / "product_logo.svg",
        THEME / "tangent" / "product_logo_animation.svg",
        THEME / "tangent" / "product_logo_22_mono.png",
        REPO_ROOT / "tangent-chromium" / "branding" / "vector_icons" / "tangent" / "product.icon",
        REPO_ROOT / "tangent-chromium" / "branding" / "vector_icons" / "tangent" / "product_refresh.icon",
    ]
    out += [THEME / "tangent" / f"product_logo_{s}.png" for s in ROOT_LOGOS]
    for scale in ("default_100_percent", "default_200_percent"):
        for base, _ in SCALED_SQUARE:
            out.append(THEME / scale / "tangent" / f"{base}.png")
        for base, _, _ in WORDMARK:
            out.append(THEME / scale / "tangent" / f"{base}.png")
    return out


def fail(msg: str) -> None:
    print(f"ERROR: {msg}", file=sys.stderr)
    sys.exit(1)


def run(cmd: list[str]) -> None:
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        fail(f"{cmd[0]} failed: {proc.stderr.strip() or proc.stdout.strip()}")


# --------------------------------------------------------------------------
# Placeholder synthesis
#
# A minimal stdlib PNG encoder rather than a dependency, so the pipeline is
# exercisable on a clean machine before any artwork exists. The output is
# magenta hazard stripes, so nobody takes it for finished art.
# --------------------------------------------------------------------------


def write_png(path: Path, width: int, height: int, pixels: bytes) -> None:
    """Encode RGBA8 `pixels` (width*height*4 bytes) as a PNG."""

    def chunk(tag: bytes, data: bytes) -> bytes:
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    raw = bytearray()
    stride = width * 4
    for y in range(height):
        raw.append(0)  # filter type 0 (None)
        raw += pixels[y * stride : (y + 1) * stride]

    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def hazard_pixels(width: int, height: int, light: bool = False) -> bytes:
    buf = bytearray(width * height * 4)
    band = max(2, min(width, height) // 8)
    fg = (0xFF, 0x00, 0xAA)
    bg = (0xF0, 0xF0, 0xF0) if light else (0x10, 0x10, 0x10)
    inset = min(width, height) // 16
    for y in range(height):
        for x in range(width):
            # Transparent top corners so the shape reads as an intentional
            # placeholder rather than a rendering failure.
            if y < inset and (x < inset or x >= width - inset):
                continue
            r, g, b = fg if ((x + y) // band) % 2 == 0 else bg
            i = (y * width + x) * 4
            buf[i : i + 4] = bytes((r, g, b, 0xFF))
    return bytes(buf)


# --------------------------------------------------------------------------
# Rasterization
# --------------------------------------------------------------------------


class Rasterizer:
    """Renders a source image to PNGs at arbitrary sizes."""

    def __init__(self, source: Path):
        self.source = source
        self.is_svg = source.suffix.lower() == ".svg"
        self.svg_tool = None

        if self.is_svg:
            for tool in ("rsvg-convert", "resvg"):
                if shutil.which(tool):
                    self.svg_tool = tool
                    break
            if not self.svg_tool and self._sips_reads_svg():
                # Current macOS rasterizes SVG through ImageIO, so sips renders
                # natively at each requested size exactly as rsvg-convert would.
                # Preferred last because sips reports success on a malformed
                # SVG while writing no file at all -- hence the probe, which
                # checks for the OUTPUT rather than the exit status.
                self.svg_tool = "sips"
            if not self.svg_tool:
                fail(
                    "SVG source needs a rasterizer. This macOS cannot render "
                    "the source through sips, so install one:\n"
                    "    brew install librsvg      # provides rsvg-convert\n"
                    "  or supply a PNG source of at least 1024x1024 instead.\n"
                    "  A malformed SVG also lands here: sips fails silently on "
                    "one, so check that the file parses as XML (a double "
                    "hyphen inside a comment is invalid and is the usual "
                    "cause)."
                )
        else:
            probe = subprocess.run(
                ["sips", "-g", "pixelWidth", str(source)],
                capture_output=True, text=True,
            ).stdout
            try:
                width = int(probe.strip().split()[-1])
            except (ValueError, IndexError):
                fail(f"could not read image dimensions from {source}")
            if width < 1024:
                fail(
                    f"PNG source is {width}px wide; need at least 1024x1024 so the "
                    "largest icon layer is never upscaled."
                )

    def _sips_reads_svg(self) -> bool:
        """Whether sips can actually rasterize this source.

        sips exits 0 and prints the paths even when it understood nothing, so
        the only trustworthy signal is whether a file appeared.
        """
        with tempfile.TemporaryDirectory() as tmp:
            probe = Path(tmp) / "probe.png"
            subprocess.run(
                ["sips", "-s", "format", "png",
                 "--resampleHeightWidth", "32", "32",
                 str(self.source), "--out", str(probe)],
                capture_output=True, text=True,
            )
            return probe.is_file() and probe.stat().st_size > 0

    def render(self, dest: Path, size: int) -> None:
        dest.parent.mkdir(parents=True, exist_ok=True)
        if self.is_svg:
            if self.svg_tool == "rsvg-convert":
                run(["rsvg-convert", "-w", str(size), "-h", str(size),
                     "-o", str(dest), str(self.source)])
            elif self.svg_tool == "resvg":
                run(["resvg", "-w", str(size), "-h", str(size),
                     str(self.source), str(dest)])
            else:
                dest.unlink(missing_ok=True)
                run(["sips", "-s", "format", "png",
                     "--resampleHeightWidth", str(size), str(size),
                     str(self.source), "--out", str(dest)])
                # sips cannot be trusted to have failed loudly.
                if not dest.is_file():
                    fail(f"sips rendered no output for {self.source} at {size}px")
        else:
            shutil.copyfile(self.source, dest)
            run(["sips", "-z", str(size), str(size), str(dest)])


# --------------------------------------------------------------------------
# Emission
# --------------------------------------------------------------------------


def build_icns(r: Rasterizer, mac_dir: Path, work: Path) -> None:
    iconset = work / "app.iconset"
    if iconset.exists():
        shutil.rmtree(iconset)
    iconset.mkdir(parents=True)
    for filename, size in ICNS_LAYERS:
        r.render(iconset / filename, size)
    mac_dir.mkdir(parents=True, exist_ok=True)
    run(["iconutil", "-c", "icns", str(iconset), "-o", str(mac_dir / "app.icns")])
    print(f"  mac/app.icns ({len(ICNS_LAYERS)} layers)")


def build_asset_catalog(r: Rasterizer, mac_dir: Path, work: Path) -> None:
    """Emit Assets.xcassets and compile it to Assets.car.

    Chromium checks Assets.car in as a prebuilt binary; nothing regenerates it.
    Keeping the .xcassets source next to it makes the .car reproducible rather
    than an opaque artifact nobody can rebuild.
    """
    xcassets = mac_dir / "Assets.xcassets"
    if xcassets.exists():
        shutil.rmtree(xcassets)

    appiconset = xcassets / "AppIcon.appiconset"
    appiconset.mkdir(parents=True)
    for px in sorted({px for _, _, px in APPICONSET_MAP}):
        r.render(appiconset / f"appicon_{px}.png", px)
    (appiconset / "Contents.json").write_text(
        json.dumps(
            {
                "images": [
                    {"filename": f"appicon_{px}.png", "idiom": "mac",
                     "scale": scale, "size": nominal}
                    for nominal, scale, px in APPICONSET_MAP
                ],
                "info": {"author": "tangent", "version": 1},
            },
            indent=2,
        ) + "\n"
    )
    (xcassets / "Contents.json").write_text(
        json.dumps({"info": {"author": "tangent", "version": 1}}, indent=2) + "\n"
    )

    compiled = work / "carout"
    compiled.mkdir(parents=True, exist_ok=True)
    actool = shutil.which("actool") or subprocess.run(
        ["xcrun", "-f", "actool"], capture_output=True, text=True
    ).stdout.strip()
    if not actool:
        fail("actool not found (needs Xcode command line tools)")
    proc = subprocess.run(
        [actool, "--compile", str(compiled), "--platform", "macosx",
         "--minimum-deployment-target", "11.0", "--app-icon", "AppIcon",
         "--output-partial-info-plist", str(work / "actool.plist"),
         str(xcassets)],
        capture_output=True, text=True,
    )
    car = compiled / "Assets.car"
    if proc.returncode != 0 or not car.exists():
        fail(f"actool failed:\n{proc.stdout}\n{proc.stderr}")
    shutil.copyfile(car, mac_dir / "Assets.car")
    print("  mac/Assets.xcassets + mac/Assets.car")


def build_logos(r: Rasterizer, root: Path) -> None:
    for size in ROOT_LOGOS:
        r.render(root / f"product_logo_{size}.png", size)
    # macOS status-tray glyph. Chromium's is genuinely monochrome; deriving it
    # from the colour source is a stand-in until real mono art exists.
    r.render(root / "product_logo_22_mono.png", 22)
    print(f"  product_logo_*.png ({len(ROOT_LOGOS) + 1} unscaled)")

    count = 0
    for scale, factor in (("default_100_percent", 1), ("default_200_percent", 2)):
        for base, nominal in SCALED_SQUARE:
            r.render(THEME / scale / "tangent" / f"{base}.png", nominal * factor)
            count += 1
    print(f"  default_{{100,200}}_percent squares ({count} files)")


def build_wordmark(source: Path | None, placeholder: bool) -> None:
    count = 0
    for scale, factor in (("default_100_percent", 1), ("default_200_percent", 2)):
        for base, w, h in WORDMARK:
            dest = THEME / scale / "tangent" / f"{base}.png"
            width, height = w * factor, h * factor
            if source is not None:
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source, dest)
                # -z is height-then-width, and resamples to fit rather than
                # distort; the wordmark art must already carry the right aspect.
                run(["sips", "-z", str(height), str(width), str(dest)])
            else:
                write_png(dest, width, height,
                          hazard_pixels(width, height, light="white" in base))
            count += 1
    kind = "from source" if source else "PLACEHOLDER"
    print(f"  wordmark product_logo_name_22* ({count} files, {kind})")


def verify() -> int:
    missing = [p for p in expected_files() if not p.exists()]
    for p in expected_files():
        mark = " " if p.exists() else "M"
        print(f" {mark} {p.relative_to(REPO_ROOT)}")
    if missing:
        print(f"\n{len(missing)} missing.", file=sys.stderr)
        return 1
    print(f"\nAll {len(expected_files())} branding files present.")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("source", nargs="?", type=Path,
                    help="source .svg or >=1024px .png for the app icon")
    ap.add_argument("--wordmark", type=Path,
                    help="separate logotype art for product_logo_name_22 (97x22 aspect)")
    ap.add_argument("--placeholder", action="store_true",
                    help="synthesize obviously-fake sources and build from them")
    ap.add_argument("--verify", action="store_true",
                    help="list the required asset set and report what is missing")
    args = ap.parse_args()

    if args.verify:
        return verify()
    if sys.platform != "darwin":
        fail("macOS only (needs iconutil, actool, sips)")
    if bool(args.source) == bool(args.placeholder):
        fail("give exactly one of: a source image, or --placeholder")

    work = BRANDING / ".build"
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)

    if args.placeholder:
        source = BRANDING / "src" / "placeholder-1024.png"
        write_png(source, 1024, 1024, hazard_pixels(1024, 1024))
        print(f"Synthesized placeholder source: {source.relative_to(REPO_ROOT)}")
    else:
        source = args.source.resolve()
        if not source.is_file():
            fail(f"no such file: {source}")

    root = THEME / "tangent"
    print(f"Source: {source}")
    print(f"Output: {THEME.relative_to(REPO_ROOT)}/\n")

    r = Rasterizer(source)
    build_icns(r, root / "mac", work)
    build_asset_catalog(r, root / "mac", work)
    build_logos(r, root)
    build_wordmark(args.wordmark.resolve() if args.wordmark else None,
                   args.placeholder)

    # IDR_PRODUCT_LOGO_SVG / _ANIMATION_SVG are BINDATA includes: the files must
    # exist even though nothing on macOS renders them prominently.
    if r.is_svg:
        shutil.copyfile(source, root / "product_logo.svg")
    else:
        # Wrap the largest raster in an SVG shell so the include resolves.
        b64 = __import__("base64").b64encode(
            (root / "product_logo_256.png").read_bytes()).decode()
        (root / "product_logo.svg").write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" '
            'viewBox="0 0 256 256"><image width="256" height="256" '
            f'xlink:href="data:image/png;base64,{b64}" '
            'xmlns:xlink="http://www.w3.org/1999/xlink"/></svg>\n')
    # Chromium's animation SVG is genuinely animated; a static copy is a valid
    # stand-in until motion design exists.
    shutil.copyfile(root / "product_logo.svg", root / "product_logo_animation.svg")
    print("  product_logo.svg + product_logo_animation.svg")

    (THEME / "GENERATED").write_text(
        "Generated by scripts/make-icons.py -- do not hand-edit.\n"
        f"source: {'<placeholder>' if args.placeholder else source.name}\n"
        f"placeholder: {'yes' if args.placeholder else 'no'}\n"
    )

    shutil.rmtree(work, ignore_errors=True)
    print()
    if args.placeholder:
        print("These are PLACEHOLDERS. They must not ship.")
        print("Rerun with real artwork before any signed build.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
