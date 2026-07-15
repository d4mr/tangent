#!/usr/bin/env python3
"""Generate Tangent's checked-in space icon and emoji catalogs.

Inputs are deliberately local: fetch the pinned upstream sources shown below,
then run this script. The browser never needs npm, a network connection, or a
runtime icon font.

Phosphor Core commit: 2b75f3ad12b420c9504ef05df8d2564a28f8500e
Unicode Emoji data:  17.0.0/emoji/emoji-test.txt
"""

from __future__ import annotations

import argparse
import re
from pathlib import Path


PHOSPHOR_COMMIT = "2b75f3ad12b420c9504ef05df8d2564a28f8500e"
EMOJI_VERSION = "17.0"

# The whole 1,500+ icon catalog remains searchable. This intentionally ordered
# first impression covers how people actually divide their browser lives.
FEATURED = list(dict.fromkeys("""
house briefcase user-circle users-three building-office laptop globe books
graduation-cap palette camera music-notes code terminal-window lightbulb brain
barbell heartbeat bicycle trophy airplane suitcase-rolling map-trifold compass
car-profile train sailboat mountains tent tree-palm waves sun moon-stars leaf
flower-lotus paw-print coffee fork-knife cooking-pot shopping-bag wallet
chart-line-up calendar-dots list-checks notebook folder tray bookmark-simple
star heart flag-pennant target rocket-launch fire gift confetti trash-simple
lock-key game-controller headphones film-reel sparkle rainbow
buildings office-chair desktop presentation-chart handshake envelope phone-call
video-conference storefront factory warehouse student book-open
chalkboard-teacher article newspaper flask test-tube microscope atom dna
binoculars paint-brush pen-nib pencil-line aperture image-square film-slate
microphone-stage guitar piano-keys mask-happy scissors magic-wand brackets-curly
cpu circuitry database hard-drives cloud robot bug git-branch cube flow-arrow
shield money bank piggy-bank chart-bar chart-pie-slice trend-up receipt
calculator scales gavel signature stethoscope hospital first-aid-kit pill
syringe person-simple-run person-simple-swim person-simple-hike medal basketball
soccer-ball tennis-ball football boxing-glove map-pin navigation-arrow bus
subway tram boat bed ticket lighthouse tree-evergreen flower plant campfire
island cloud-sun cloud-rain snowflake cactus tea-bag chef-hat pizza hamburger
bowl-food carrot avocado bread cake cookie ice-cream popcorn martini wine baby
hand-heart cat dog bird rabbit horse fish butterfly chat-circle chats-circle
address-book megaphone bell-ringing clock timer clipboard-text archive file-text
tag-simple push-pin-simple check-circle magnifying-glass crown diamond lightning
balloon smiley ghost skull alien peace church mosque synagogue cross
star-and-crescent star-of-david hands-praying
""".split()))

# Product-language synonyms supplement Phosphor's upstream names/tags. These
# are about how people name spaces, not icon-design terminology.
ALIASES = {
    "house": "home personal family household",
    "briefcase": "work job office business career professional client",
    "building-office": "work job office company corporate business",
    "student": "school university college class learning study education",
    "graduation-cap": "school university college learning study education",
    "book-open": "read reading research library study knowledge",
    "code": "coding programming developer engineering software dev",
    "terminal-window": "terminal shell command line coding developer",
    "browser": "web internet online tabs browsing",
    "barbell": "gym workout fitness lifting weights exercise health",
    "heartbeat": "health wellness medical doctor hospital care",
    "person-simple-run": "running cardio exercise fitness sport gym",
    "person-simple-hike": "hiking outdoors trail camping adventure",
    "airplane": "travel trip vacation holiday flight flying",
    "suitcase-rolling": "travel trip vacation holiday luggage",
    "map-trifold": "travel trip journey explore navigation vacation",
    "tree-palm": "beach tropical vacation holiday island summer",
    "waves": "beach ocean sea surf water vacation",
    "island": "beach tropical vacation getaway travel",
    "mountains": "outdoors hiking nature adventure travel",
    "tent": "camping outdoors hiking nature adventure",
    "coffee": "cafe break morning focus food drink",
    "fork-knife": "food restaurant dining recipes cooking meals",
    "cooking-pot": "food cooking kitchen recipes meals",
    "shopping-bag": "shopping buy purchases retail store",
    "bank": "finance money banking accounts investing",
    "wallet": "finance money budget personal spending",
    "chart-line-up": "finance investing stocks growth analytics business",
    "calendar-dots": "schedule planning events appointments productivity",
    "chats-circle": "social messages chat communication friends",
    "users-three": "friends social community family team people",
    "heart": "love favorites family relationship personal",
    "game-controller": "games gaming play entertainment fun",
    "music-notes": "music audio songs playlists entertainment",
    "palette": "art design creative creativity illustration",
    "camera": "photo photography pictures creative travel",
    "film-reel": "movies cinema video entertainment watch",
    "baby": "kids children parenting family",
    "paw-print": "pets animals dog cat veterinary",
    "plant": "garden gardening plants home nature",
    "rocket-launch": "startup launch project side project goals",
    "lightbulb": "ideas inspiration brainstorm learn knowledge",
    "brain": "ideas thinking research knowledge ai intelligence",
    "robot": "ai automation bot assistant technology",
    "target": "goals focus objective priorities productivity",
    "trophy": "wins achievements success goals sports",
    "folder": "files folder projects organization archive",
    "archive": "archive storage old later saved",
    "trash-simple": "trash bin delete deleted junk cleanup",
    "shield": "security privacy safe protected work",
    "lock-key": "security private secrets passwords vault",
    "first-aid-kit": "health medical emergency care hospital",
    "pill": "health medicine medication pharmacy medical",
    "church": "religion faith christian worship spiritual",
    "mosque": "religion faith islam worship spiritual",
    "synagogue": "religion faith judaism worship spiritual",
    "hands-praying": "religion faith prayer gratitude spiritual",
}

GROUPS = {
    "Smileys & Emotion": 0,
    "People & Body": 1,
    "Component": 1,
    "Animals & Nature": 2,
    "Food & Drink": 3,
    "Travel & Places": 4,
    "Activities": 5,
    "Objects": 6,
    "Symbols": 7,
    "Flags": 8,
}


def rust_string(value: str) -> str:
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'


def raw_string(value: str) -> str:
    hashes = "#"
    while f'"{hashes}' in value:
        hashes += "#"
    return f'r{hashes}"{value}"{hashes}'


def parse_icon_blocks(source: str) -> list[tuple[str, str]]:
    records = []
    pattern = r'\n  \{\n    name: "([^"]+)",(.*?)(?=\n  \},\n)'
    for match in re.finditer(pattern, source, re.S):
        name, body = match.group(1), match.group(2)
        tags_match = re.search(r"\n    tags: \[(.*?)\],", body, re.S)
        tags = re.findall(r'"([^"]+)"', tags_match.group(1)) if tags_match else []
        categories_match = re.search(r"\n    categories: \[(.*?)\],", body, re.S)
        categories = (
            [
                part.rsplit(".", 1)[-1].strip().lower()
                for part in categories_match.group(1).split(",")
                if part.strip()
            ]
            if categories_match
            else []
        )
        tokens = [name, name.replace("-", " "), *tags, *categories]
        if name in ALIASES:
            tokens.append(ALIASES[name])
        search = " ".join(
            dict.fromkeys(token.strip().lower() for token in tokens if token.strip())
        )
        records.append((name, search))
    return records


def generate_icons(core: Path, output: Path) -> None:
    records = parse_icon_blocks((core / "src/icons.ts").read_text())
    available = {name for name, _ in records}
    missing = [name for name in FEATURED if name not in available]
    if missing:
        raise SystemExit(f"featured Phosphor names missing upstream: {', '.join(missing)}")

    lines = [
        "//! Generated by scripts/generate-space-picker-data.py; do not hand-edit.",
        f"//! Source: phosphor-icons/core@{PHOSPHOR_COMMIT} (MIT).",
        "",
        "#[derive(Clone, Copy, Debug)]",
        "pub struct SpaceIcon {",
        "    pub name: &'static str,",
        "    pub search: &'static str,",
        "}",
        "",
        "pub static ALL: &[SpaceIcon] = &[",
    ]
    for name, search in records:
        lines.append(
            f"    SpaceIcon {{ name: {rust_string(name)}, search: {rust_string(search)} }},"
        )
    lines.extend(["];", "", "pub static FEATURED: &[SpaceIcon] = &["])
    by_name = dict(records)
    lines.extend(
        f"    SpaceIcon {{ name: {rust_string(name)}, search: {rust_string(by_name[name])} }},"
        for name in FEATURED
    )
    lines.extend(["];", "", "pub fn svg(name: &str) -> Option<&'static str> {", "    Some(match name {"])
    for name, _ in records:
        svg_path = core / f"raw/fill/{name}-fill.svg"
        if not svg_path.exists():
            raise SystemExit(f"missing fill SVG: {svg_path}")
        lines.append(
            f"        {rust_string(name)} => {raw_string(svg_path.read_text().strip())},"
        )
    lines.extend(["        _ => return None,", "    })", "}", ""])
    output.write_text("\n".join(lines))


def generate_emojis(source: Path, output: Path) -> None:
    group = 0
    records: list[tuple[str, str, int, bool]] = []
    for line in source.read_text().splitlines():
        if line.startswith("# group: "):
            group = GROUPS[line.removeprefix("# group: ")]
            continue
        if "; fully-qualified" not in line or "#" not in line:
            continue
        tail = line.split("#", 1)[1].strip()
        match = re.match(r"(\S+)\s+E[0-9.]+\s+(.+)", tail)
        if not match:
            continue
        value, name = match.groups()
        browse = "skin tone" not in name and ":" not in name
        records.append((value, name.lower(), group, browse))

    lines = [
        "//! Generated by scripts/generate-space-picker-data.py; do not hand-edit.",
        f"//! Source: Unicode Emoji {EMOJI_VERSION} emoji-test.txt (Unicode License v3).",
        "",
        "#[derive(Clone, Copy, Debug)]",
        "pub struct Emoji {",
        "    pub value: &'static str,",
        "    pub name: &'static str,",
        "    pub group: u8,",
        "    pub browse: bool,",
        "}",
        "",
        "pub static ALL: &[Emoji] = &[",
    ]
    for value, name, group, browse in records:
        lines.append(
            "    Emoji { value: %s, name: %s, group: %d, browse: %s },"
            % (rust_string(value), rust_string(name), group, str(browse).lower())
        )
    lines.extend(["];", ""])
    output.write_text("\n".join(lines))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--phosphor-core", type=Path, required=True)
    parser.add_argument("--emoji-test", type=Path, required=True)
    parser.add_argument(
        "--output-dir", type=Path, default=Path("tangent-ui/src/generated")
    )
    args = parser.parse_args()
    args.output_dir.mkdir(parents=True, exist_ok=True)
    generate_icons(args.phosphor_core, args.output_dir / "space_icons.rs")
    generate_emojis(args.emoji_test, args.output_dir / "emojis.rs")


if __name__ == "__main__":
    main()
