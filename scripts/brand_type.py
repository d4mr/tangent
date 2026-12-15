# /// script
# requires-python = ">=3.11"
# dependencies = ["fonttools==4.69.1", "brotli==1.2.1", "uharfbuzz==0.57.0", "resvg-py==0.5.0", "pillow==13.0.0"]
# ///
"""Reproduce Tangent's native type assets. Run: uv run scripts/brand_type.py --check"""
import argparse
import hashlib
from io import BytesIO
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont
import uharfbuzz as hb
from PIL import Image, ImageDraw, ImageFilter
from resvg_py import svg_to_bytes

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "tangent-ui/assets/brand"
THEME = ROOT / "tangent-chromium/branding/theme"


def unpack(path, axes):
    font = TTFont(path, recalcTimestamp=False)
    font.flavor = None
    if axes:
        instantiateVariableFont(font, axes, inplace=True)
    output = BytesIO()
    font.save(output)
    return output.getvalue()


def outlines(data, sticker):
    # Match BrandWord.astro's 100 unit em, variable weight and round fillets.
    face = hb.Face(data)
    font = hb.Font(face)
    font.set_variations({"wght": 640})
    buf = hb.Buffer()
    buf.add_str("tangent")
    buf.guess_segment_properties()
    hb.shape(font, buf)
    tt = TTFont(BytesIO(data))
    glyphs = tt.getGlyphSet(location={"wght": 640})
    scale = 100 / face.upem
    pen = SVGPathPen(glyphs, ntos=lambda v: f"{v:.3f}".rstrip("0").rstrip("."))
    x = 0
    for info, pos in zip(buf.glyph_infos, buf.glyph_positions):
        glyph = glyphs[tt.getGlyphName(info.codepoint)]
        glyph.draw(TransformPen(pen, (scale, 0, 0, -scale, x + pos.x_offset * scale, -pos.y_offset * scale)))
        x += pos.x_advance * scale - (0.4 if sticker else 2.2)
    stroke = 4 if sticker else 5
    return f'<path stroke="currentColor" stroke-width="{stroke}" stroke-linejoin="round" d="{pen.getCommands()}"/>'


def svg(path, box, width, height, ink):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
            f'viewBox="{box}" color="{ink}" fill="{ink}">{path}</svg>\n')


def sticker_png(path):
    # Filter a single alpha mask, so adjacent outlines merge into one decal.
    # Match the site's stickerBacking.js. Cover the counters and stop the
    # n bridges one unit above the baseline for a shallow curve on each.
    backing = '<path fill="#fbfaf6" d="M20 -34H81V-11H20Z M112 -36H142V-1H112Z M172 -42H201V-10H172Z M234 -42H262V-26H234Z M292 -36H322V-1H292Z"/>'
    art = svg(backing + path, "-12 -90 404 130", 808, 260, "#4750be")
    face = Image.open(BytesIO(svg_to_bytes(svg_string=art))).convert("RGBA")
    mask = face.getchannel("A").filter(ImageFilter.MaxFilter(21)).filter(ImageFilter.GaussianBlur(6.8))
    paper = Image.new("RGBA", face.size, "#fbfaf6")
    paper.putalpha(mask.point(lambda a: 60 * a - 18 * 255))
    # A decal has one continuous backing. Filling the outside leaves any
    # enclosed pinholes visible, even when they are only partly transparent.
    solid = paper.getchannel("A").point(lambda a: 255 if a == 255 else 0)
    ImageDraw.floodfill(solid, (0, 0), 255)
    if solid.getextrema()[0] != 255:
        raise ValueError("The sticker has a hole in its backing")
    paper.alpha_composite(face)
    output = BytesIO()
    paper.save(output, "PNG")
    return output.getvalue()


def generate(site):
    sans = ASSETS / "instrument-sans.ttf"
    if site:
        yield sans, unpack(site / "instrument-sans-latin.woff2", {})
        yield ASSETS / "fraunces.ttf", unpack(site / "fraunces-latin.woff2", {"SOFT": 88, "WONK": 0, "wght": 620})
    data = sans.read_bytes()
    word = outlines(data, False)
    yield ASSETS / "wordmark.svg", svg(word, "-4 -80 374 110", 374, 110, "currentColor").encode()
    yield ASSETS / "sticker.png", sticker_png(outlines(data, True))
    digest = hashlib.sha256()
    for scale in (1, 2):
        folder = THEME / f"default_{scale}00_percent/tangent"
        for suffix, color in [("", "#232840"), ("_white", "#ffffff")]:
            art = svg(word, "-4 -80 374 110", 97 * scale, 22 * scale, color)
            png = svg_to_bytes(svg_string=art)
            digest.update(png)
            yield folder / f"product_logo_name_22{suffix}.png", png
    yield THEME.parent / "wordmarks.sha256", (digest.hexdigest() + "\n").encode()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site-fonts", type=Path, help="Import the website's public/fonts directory")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for path, contents in generate(args.site_fonts):
        if args.check:
            if not path.exists() or path.read_bytes() != contents:
                raise SystemExit(f"Stale brand asset: {path}")
        else:
            path.write_bytes(contents)
