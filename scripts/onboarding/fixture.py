"""Create a disposable macOS home for first-run import tests.

Pass this directory as HOME and CFFIXED_USER_HOME to run-tangent.sh, with
TANGENT_PROFILE_DIR pointing to a fresh subdirectory. No real profile is read.
"""
import json
from pathlib import Path
import sqlite3
import struct
import tempfile
import zlib


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data))


def seed_favorites(directory, names):
    """Exercise profile-local icon lookup without visiting any test site."""
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    with sqlite3.connect(directory / "Favicons") as db:
        db.executescript("""
        CREATE TABLE icon_mapping(page_url TEXT, icon_id INTEGER);
        CREATE INDEX by_url ON icon_mapping(page_url);
        CREATE TABLE favicons(id INTEGER PRIMARY KEY, url TEXT);
        CREATE TABLE favicon_bitmaps(icon_id, width, height, last_updated, image_data);
        """)
        for i, name in enumerate(names, 1):
            size = 16 if name == "calendar" else 64
            color = {"mail": b"\x30\xca\x70", "calendar": b"\xfe\x68\x30", "office": b"\x48\x75\xfe"}[name]
            header = struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)
            pixels = zlib.compress((b"\0" + color * size) * size)
            png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", pixels) + chunk(b"IEND", b"")
            origin = f"https://{name}.example/"
            # A different page on the same origin populated the cache.
            db.execute("INSERT INTO icon_mapping VALUES(?, ?)", (origin + "other", i))
            db.execute("INSERT INTO favicons VALUES(?, ?)", (i, origin + "icon.png"))
            db.execute("INSERT INTO favicon_bitmaps VALUES(?, ?, ?, 1, ?)", (i, size, size, png))


def main():
    home = Path(tempfile.mkdtemp(prefix="tangent-import-qa-"))
    support = home / "Library/Application Support"
    names = {"Default": {"name": "Personal"}, "Profile 1": {"name": "Work"}}
    for browser in ("Arc/User Data", "Google/Chrome", "Dia/User Data"):
        root = support / browser
        profiles = names if browser != "Dia/User Data" else {"Default": names["Default"]}
        write(root / "Local State", {"profile": {"info_cache": profiles}})
        for key in profiles:
            directory = root / key
            directory.mkdir(exist_ok=True)
            if browser == "Arc/User Data":
                seed_favorites(directory, ["mail", "calendar"] if key == "Default" else ["office"])
                continue
            leaf = {"type": "url", "name": "Library", "url": "https://library.example/"}
            write(directory / "Bookmarks", {"roots": {"bookmark_bar": {"children": [leaf]}}})

    work = {"custom": {"_0": {"directoryBasename": "Profile 1"}}}
    personal = {"default": True}
    sidebar = {"spaces": [], "items": [], "topAppsContainerIDs": [personal, "top", work, "work-top"]}
    # Reverse the storage order to exercise Arc's explicit tile ordering.
    for item in [
        {"id": "top", "childrenIds": ["mail", "calendar"]},
        {"id": "calendar", "parentID": "top", "data": {"tab": {"savedURL": "https://calendar.example/"}}},
        {"id": "mail", "parentID": "top", "data": {"tab": {"savedURL": "https://mail.example/"}}},
        {"id": "office", "parentID": "work-top", "data": {"tab": {"savedURL": "https://office.example/"}}},
        {"id": "chrome", "parentID": "saved0", "title": "chrome"},
        {"id": "bar", "parentID": "chrome", "title": "Bookmarks Bar"},
    ]:
        sidebar["items"].extend([item["id"], item])
    for i, (name, profile, icon) in enumerate([
        ("Studio", personal, "planet"),
        ("Reading list", personal, "book"),
        ("Projects", work, "medical"),
    ]):
        color = {"red": 0.25, "green": 0.5, "blue": 0.75, "alpha": 1}
        paint = {"modifiers": {"noiseFactor": 0.3}}
        if i == 2:
            paint["color"] = color
            kind = "blendedSingleColor"
        else:
            paint["baseColors"] = [color, dict(color, red=1.05)]
            kind = "blendedGradient"
        style = {"color": {"_0": {kind: {"_0": paint}}}}
        bg = {"style": style, "contentOverBackgroundAppearance": "light" if i == 2 else "dark"}
        custom = {"iconType": {"icon": icon}, "windowTheme": {"background": {"single": {"_0": bg}}}}
        if i == 1:
            del custom["windowTheme"]  # Arc omits the default theme.
        sidebar["spaces"].extend([str(i), {
            "id": str(i), "profile": profile, "title": name, "customInfo": custom,
            "containerIDs": ["pinned", f"saved{i}", "unpinned", f"open{i}"],
        }])
        for parent in [f"saved{i}", f"open{i}"]:
            item = {"id": parent + "-tab", "parentID": "bar" if parent == "saved0" else parent, "title": parent,
                    "data": {"tab": {"savedURL": f"https://{parent}.example/"}}}
            sidebar["items"].extend([item["id"], item])
    write(support / "Arc/StorableSidebar.json", {"sidebar": {"containers": [{"global": {}}, sidebar]}})

    firefox = support / "Firefox/Profiles/fixture.default-release"
    firefox.mkdir(parents=True)
    with sqlite3.connect(firefox / "places.sqlite") as db:
        db.executescript("""
        CREATE TABLE moz_bookmarks(id, parent, type, title, guid, fk, position);
        CREATE TABLE moz_places(id, url, title, visit_count, typed, last_visit_date, hidden);
        INSERT INTO moz_places VALUES(1,'https://places.example/','Places',2,1,(strftime('%s','now')-3600)*1000000,0);
        INSERT INTO moz_places VALUES(2,'https://expired.example/','Old',1,0,1000000,0);
        INSERT INTO moz_bookmarks VALUES(1,0,2,'','root________',NULL,0);
        INSERT INTO moz_bookmarks VALUES(2,1,2,'Research','research',NULL,0);
        INSERT INTO moz_bookmarks VALUES(3,2,1,'Places','site',1,0);
        """)
    print(home)


if __name__ == "__main__":
    main()
