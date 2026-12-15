# /// script
# requires-python = ">=3.11"
# dependencies = ["fonttools==4.69.1", "brotli==1.2.1", "uharfbuzz==0.57.0", "resvg-py==0.5.0"]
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


def sticker_paper():
    # A single perimeter, drawn in the same 100-unit em as the lettering.
    # The two shallow scallops below the n's stay outside the letter strokes.
    return (
        "M 2.5 -63 C 3 -68 5 -71 11 -73 L 20 -76 "
        "C 29 -79 33.5 -75 33.5 -68 C 33.5 -62 35 -60 40 -60 "
        "C 44 -60 45 -58 48 -58 C 52 -58 55 -61 67 -61 "
        "C 83 -61 86 -56.5 91 -56.5 C 95 -56.5 96 -60 104 -60 "
        "H 118 C 124 -60 127 -61 133 -61 C 149 -61 152 -54 157 -54 "
        "C 162 -54 166 -61 183 -61 C 192 -61 193 -60 201 -60 H 211 "
        "C 218 -60 219 -55.5 223 -55.5 C 227 -55.5 232 -61 248 -61 "
        "C 263 -61 266 -56 271 -56 C 275 -56 276 -60 284 -60 "
        "H 298 C 304 -60 307 -61 313 -61 C 321 -61 326 -59 330 -59 "
        "C 335 -59 336 -60 337 -65 C 338 -70 341 -72 346 -73.5 L 355 -76 "
        "C 364 -79 368 -75 368 -68 C 368 -62 369 -60 374 -60 "
        "C 380 -59 382 -56 382 -50 V -41 C 382 -34 379 -32 373 -31 "
        "C 369 -30.5 368 -29 368 -25 V -22 C 368 -18 369 -17 374 -17 "
        "C 380 -17 382 -14 382 -8 V 0 C 382 7 378 9.5 366 9.5 "
        "C 351 9.5 348 4 343 4 C 339 4 337 8.5 330 8.5 H 321 "
        "C 314 8.5 313 6 307 6 C 301 6 300 8.5 293 8.5 H 284 "
        "C 276 8.5 276 5 272 5 C 267 5 263 9.5 248 9.5 "
        "C 234 9.5 231 4.5 226 4.5 C 222 4.5 222 10 218 16 "
        "C 213 25 202 30.5 186 30.5 C 167 30.5 160 24 155 15 "
        "C 152 9.5 151 8.5 146 8.5 H 141 "
        "C 134 8.5 133 6 127 6 C 121 6 120 8.5 113 8.5 H 81 "
        "C 73 8.5 70 9.5 61 9.5 C 53 9.5 50 8.5 45 8.5 "
        "C 40 8.5 38 9.5 30 9.5 C 10 9.5 2 -1 2 -18 V -26 "
        "C 2 -30 1 -31 -2 -32 C -6 -33 -7.5 -36 -7.5 -41 V -50 "
        "C -7.5 -55 -6 -58 -2 -59 C 1 -60 2 -60 2.5 -63 Z"
    )


def sticker_shadow(paper):
    # The site's 2px offset and 3px / 11px deviations at the 61px welcome
    # size, in 100-unit ems. Pad the shadow by 64 units on all sides.
    layers = []
    # Neutral black preserves the night sky's hue even in its darkest areas.
    for name, sigma, opacity in [("ambient", 18, 0.30), ("contact", 5, 0.22)]:
        layers.append(
            f'<filter id="{name}" x="-50%" y="-100%" width="200%" height="300%">'
            f'<feGaussianBlur stdDeviation="{sigma}"/></filter>'
            f'<path d="{paper}" transform="translate(0 3.3)" '
            f'fill-opacity="{opacity}" filter="url(#{name})"/>'
        )
    return svg_to_bytes(svg_string=svg("".join(layers), "-76 -154 532 258", 532, 258, "#000"))


def generate(site, check):
    sans = ASSETS / "instrument-sans.ttf"
    if site:
        yield sans, unpack(site / "instrument-sans-latin.woff2", {})
        yield ASSETS / "fraunces.ttf", unpack(site / "fraunces-latin.woff2", {"SOFT": 88, "WONK": 0, "wght": 620})
    data = sans.read_bytes()
    word = outlines(data, False)
    yield ASSETS / "wordmark.svg", svg(word, "-4 -80 374 110", 374, 110, "currentColor").encode()
    paper = sticker_paper()
    art = f'<path fill="#fbfaf6" d="{paper}"/>{outlines(data, True)}'
    sticker = svg(art, "-12 -90 404 130", 404, 130, "#4750be").encode()
    yield ASSETS / "sticker-shadow.png", sticker_shadow(paper)
    yield ASSETS / "sticker.svg", sticker
    if site and check:
        yield site.parent / "tangent-sticker.svg", sticker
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
    for path, contents in generate(args.site_fonts, args.check):
        if args.check:
            if not path.exists() or path.read_bytes() != contents:
                raise SystemExit(f"Stale brand asset: {path}")
        else:
            path.write_bytes(contents)
