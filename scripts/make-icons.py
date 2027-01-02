#!/usr/bin/env python3
"""Generate Tangent's macOS branding asset set from one source image.

    ./scripts/make-icons.py tangent-chromium/branding/src/app.png
    ./scripts/make-icons.py --nightly              # only the Nightly macOS icon
    ./scripts/make-icons.py --dev                  # only the Dev macOS icon
    ./scripts/make-icons.py --placeholder          # synthesize obvious stand-ins

Chromium keys every branded asset off `branding_path_component` and expects the
files to already exist on disk -- nothing in the build generates them, and a
missing file is a grit build failure rather than a fallback. This script is the
gateway for app icons. The separate brand_type.py owns the wordmark and its
light and dark variants. Regenerating icons leaves that typography intact.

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
import hashlib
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
# A dev build sets branding_path_component = "tangent-dev" so it resolves its
# own macOS icon; every other branded file in that component is a symlink to
# the shared art under tangent/.
DEV_COMPONENT = "tangent-dev"

# --------------------------------------------------------------------------
# Manifest
# --------------------------------------------------------------------------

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

# These 97x22 logotypes have an independent source and a release receipt.
def wordmarks():
    for scale in ("default_100_percent", "default_200_percent"):
        for suffix in ("", "_white"):
            yield THEME / scale / "tangent" / f"product_logo_name_22{suffix}.png"


def dev_shared_files() -> list[Path]:
    """Dev component assets shared with the release component by symlink."""
    out = [THEME / DEV_COMPONENT / "product_logo.svg",
           THEME / DEV_COMPONENT / "product_logo_animation.svg",
           THEME / DEV_COMPONENT / "product_logo_22_mono.png"]
    out += [THEME / DEV_COMPONENT / f"product_logo_{s}.png" for s in ROOT_LOGOS]
    for icon in ("product.icon", "product_refresh.icon"):
        out.append(REPO_ROOT / "tangent-chromium" / "branding" / "vector_icons"
                   / DEV_COMPONENT / icon)
    for scale in ("default_100_percent", "default_200_percent"):
        for base, _ in SCALED_SQUARE:
            out.append(THEME / scale / DEV_COMPONENT / f"{base}.png")
        for suffix in ("", "_white"):
            out.append(THEME / scale / DEV_COMPONENT
                       / f"product_logo_name_22{suffix}.png")
    return out


def expected_files() -> list[Path]:
    """Files consumed by the Chromium build and channel packaging."""
    out = [
        THEME / "tangent" / "BRANDING",
        THEME / "tangent" / "mac" / "app.icns",
        THEME / "tangent" / "mac" / "Assets.car",
        THEME / "tangent" / "mac" / "nightly" / "app.icns",
        THEME / "tangent" / "mac" / "nightly" / "Assets.car",
        THEME / DEV_COMPONENT / "mac" / "app.icns",
        THEME / DEV_COMPONENT / "mac" / "Assets.car",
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
    out.extend(wordmarks())
    out.extend(dev_shared_files())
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


ICON_COMPOSER = BRANDING / "src" / "icon-composer" / "tangent.icon"
DEV_ICON_COMPOSER = BRANDING / "src" / "icon-composer" / "tangent-dev.icon"


def add_nightly_layers(document: Path) -> None:
    """Swap the reference face for Nightly's red sky and crescent."""
    path = document / "icon.json"
    icon = json.loads(path.read_text())
    (background,) = [group for group in icon["groups"] if group["layers"]]
    (face,) = background["layers"]
    if face["image-name"] != "0-face.png":
        fail("the Tangent layers changed, review the Nightly composition")
    shutil.copyfile(ICON_COMPOSER.parent / "nightly" / "0-face.png",
                    document / "Assets" / "0-face.png")
    face.update({"name": "0-face", "image-name": "0-face.png"})
    path.write_text(json.dumps(icon, indent=2))


def build_mac_icon(mac_dir: Path, work: Path, *, nightly: bool = False,
                   composer: Path = ICON_COMPOSER) -> None:
    """Compile the Icon Composer document into app.icns and Assets.car.

    Icon Composer owns the squircle, the specular lighting and the Dark/Tinted
    appearances, and `actool` applies the Liquid Glass rendering. The document
    is the source for macOS, and nothing here redraws what it decides.

    app.png, a flat render of the same document, is the source for the
    non-macOS PNG slots below, which want a finished flat image rather than a
    layered material.
    """
    if not composer.is_dir():
        fail(f"missing Icon Composer document: {composer}")

    actool = shutil.which("actool") or subprocess.run(
        ["xcrun", "-f", "actool"], capture_output=True, text=True
    ).stdout.strip()
    if not actool:
        fail("actool not found (needs Xcode command line tools)")

    # Both Chromium bundle plists look up CFBundleIconName = AppIcon.
    # actool derives the catalog key from the document basename, even if
    # the emitted fallback .icns is subsequently renamed.
    document = work / "AppIcon.icon"
    shutil.copytree(composer, document, dirs_exist_ok=True)
    if nightly:
        add_nightly_layers(document)
    compiled = work / "iconout"
    if compiled.exists():
        shutil.rmtree(compiled)
    compiled.mkdir(parents=True)
    proc = subprocess.run(
        [actool, "--compile", str(compiled), "--platform", "macosx",
         # Icon Composer documents are a macOS 26 feature; below that target
         # actool silently declines to emit the .icns.
         "--minimum-deployment-target", "26.0",
         "--app-icon", document.stem,
         "--output-partial-info-plist", str(work / "actool.plist"),
         str(document)],
        capture_output=True, text=True,
    )
    car = compiled / "Assets.car"
    icns = compiled / f"{document.stem}.icns"
    # actool has been known to exit 0 having emitted nothing; check artifacts.
    if proc.returncode != 0 or not car.exists() or not icns.exists():
        fail(f"actool failed to compile {composer.name}:\n"
             f"{proc.stdout}\n{proc.stderr}")

    mac_dir.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(icns, mac_dir / "app.icns")
    shutil.copyfile(car, mac_dir / "Assets.car")
    print(f"  {mac_dir.relative_to(THEME)}: app.icns + Assets.car (Icon Composer, "
          f"{icns.stat().st_size // 1024} KB / {car.stat().st_size // 1024} KB)")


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


def verify() -> int:
    missing = [p for p in expected_files() if not p.exists()]
    for p in expected_files():
        mark = " " if p.exists() else "M"
        print(f" {mark} {p.relative_to(REPO_ROOT)}")
    if missing:
        print(f"\n{len(missing)} missing.", file=sys.stderr)
        return 1
    mac = THEME / "tangent" / "mac"
    dev_mac = THEME / DEV_COMPONENT / "mac"
    for name in ("app.icns", "Assets.car"):
        if (mac / "nightly" / name).read_bytes() == (mac / name).read_bytes():
            fail(f"Nightly has Stable's {name}")
        if (dev_mac / name).read_bytes() == (mac / name).read_bytes():
            fail(f"Dev has Stable's {name}")
    # The app icon's placeholder flag says nothing about the other artwork.
    stamp = BRANDING / "wordmarks.sha256"
    actual = hashlib.sha256(b"".join(p.read_bytes() for p in wordmarks())).hexdigest()
    if not stamp.is_file() or actual != stamp.read_text().strip():
        fail("wordmark mismatch. Regenerate with uv run scripts/brand_type.py")
    print(f"\nAll {len(expected_files())} branding files present.")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("source", nargs="?", type=Path,
                    help="source .svg or >=1024px .png for the app icon")
    ap.add_argument("--placeholder", action="store_true",
                    help="synthesize obviously-fake sources and build from them")
    ap.add_argument("--nightly", action="store_true",
                    help="regenerate only the Nightly macOS icon")
    ap.add_argument("--dev", action="store_true",
                    help="regenerate only the Dev macOS icon")
    ap.add_argument("--verify", action="store_true",
                    help="list the required asset set and report what is missing")
    args = ap.parse_args()

    if args.verify:
        return verify()
    if sys.platform != "darwin":
        fail("macOS only (needs iconutil, actool, sips)")
    if args.nightly and args.dev:
        ap.error("--nightly and --dev are separate icon sets")
    if args.nightly:
        if args.source or args.placeholder:
            ap.error("--nightly takes its layers from the Icon Composer sources")
        with tempfile.TemporaryDirectory() as work:
            build_mac_icon(THEME / "tangent" / "mac" / "nightly", Path(work), nightly=True)
        return 0
    if args.dev:
        if args.source or args.placeholder:
            ap.error("--dev takes its layers from the Icon Composer sources")
        with tempfile.TemporaryDirectory() as work:
            build_mac_icon(THEME / DEV_COMPONENT / "mac", Path(work),
                           composer=DEV_ICON_COMPOSER)
        return 0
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
    build_mac_icon(root / "mac", work)
    build_logos(r, root)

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
