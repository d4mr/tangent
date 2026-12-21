#!/usr/bin/env python3
"""Writes the Dia fixtures with SQLCipher itself, not with our reader's code.

    make_dia.py SQLCIPHER_SHELL

SQLCIPHER_SHELL takes a database, a raw key in hex and SQL on stdin. A third
argument makes it end without closing, which leaves the write-ahead log as a
running browser does. All names, links and the password are made up.
"""
import hashlib
import hmac
import pathlib
import subprocess
import sys
import tempfile

PASSWORD = b"made-up safe storage password"
# The salt of the format's key derivation.
SALT_KEY = bytes.fromhex(
    "88e7b551efd7b689db89e13fe66d670207b0bd642578f1d170a9e8535d04c8e3")
HERE = pathlib.Path(__file__).parent


def key(folder):
    ikm = hashlib.pbkdf2_hmac("sha1", PASSWORD, b"saltysalt", 1003, 16)
    info = f"profile/{folder}/tabs".encode()
    prk = hmac.digest(hmac.digest(SALT_KEY, info, "sha256"), ikm, "sha256")
    return hmac.digest(prk, info + b"\1", "sha256").hex()


SCHEMA = """
PRAGMA journal_mode=WAL;
CREATE TABLE nodes(id INTEGER PRIMARY KEY, kind TEXT NOT NULL, entity_id TEXT,
  parent_id INTEGER, space_id TEXT, deleted_at INTEGER, "order" TEXT);
CREATE TABLE content_panes(id TEXT PRIMARY KEY, node_id INTEGER, custom_title TEXT);
CREATE TABLE web_contents(id INTEGER PRIMARY KEY, content_pane_id TEXT, url TEXT, title TEXT);
CREATE TABLE tab_groups(id TEXT PRIMARY KEY, node_id INTEGER, title TEXT, icon TEXT, theme TEXT);
"""
SPACES = "CREATE TABLE spaces(id TEXT PRIMARY KEY, title TEXT, theme TEXT, creation_date INTEGER);"


def node(id, kind, parent=None, space=None, order="a", deleted=None):
    q = lambda v: "NULL" if v is None else f"'{v}'" if isinstance(v, str) else str(v)
    return (f"INSERT INTO nodes VALUES({id},'{kind}','e{id}',{q(parent)},{q(space)},"
            f"{q(deleted)},'{order}');")


def pane(id, parent, url, title, order="a", custom=None, **more):
    name = f"'{custom}'" if custom else "NULL"
    return (node(id, "content_pane", parent, order=order, **more) +
            f"INSERT INTO content_panes VALUES('e{id}',{id},{name});"
            f"INSERT INTO web_contents VALUES({id},'e{id}','{url}','{title}');")


def group(id, parent, title, order="a", **more):
    return (node(id, "group", parent, order=order, **more) +
            f"INSERT INTO tab_groups VALUES('e{id}',{id},'{title}','folder','blue');")


def tab(id, parent, url, title, order="a", space=None, **more):
    return node(id, "tab", parent, space, order) + pane(id + 1, id, url, title, **more)


FIRST = [
    SCHEMA, SPACES,
    "INSERT INTO spaces VALUES('s2','Reading','green',200),('s1','Studio','blue',100);",
    node(1, "pinned_container", space="s1"),
    pane(10, 1, "https://spec.test/", "Spec", "a"),
    group(11, 1, "Clients", "b"),
    pane(12, 11, "https://client.test/", "Client", "a"),
    group(13, 11, "Archive", "b"),
    pane(14, 13, "https://old.test/", "Old client"),
    pane(15, 1, "https://deleted.test/", "Deleted", "c", deleted=1),
    node(2, "window", space="s1", order="b"),
    tab(20, 2, "https://first.test/", "First", "a"),
    node(22, "tab", 2, order="b"),
    pane(23, 22, "https://left.test/", "Left", "a"),
    pane(24, 22, "https://right.test/", "Right", "b"),
    group(25, 2, "Research", "c"),
    tab(26, 25, "https://paper.test/", "Paper"),
    tab(28, 2, "https://article.test/", "Article", "d", space="s2"),
    tab(30, 2, "chrome://settings/", "Settings", "e"),
    tab(32, 2, "file:///etc/hosts", "Local file", "f"),
    node(3, "pinned_container", space="s2", order="c"),
    pane(40, 3, "https://magazine.test/", "Magazine"),
    node(4, "favorites", space="s1", order="d"),
    tab(50, 4, "https://mail.test/", "Mail", "a"),
    tab(52, 4, "https://calendar.test/", "Calendar", "b"),
]
# Only in the log: a rename, a new tab, a deleted one.
SECOND = [
    "PRAGMA wal_autocheckpoint=0;",
    "UPDATE content_panes SET custom_title='Our spec' WHERE id='e10';",
    tab(34, 2, "https://latest.test/", "Latest", "g"),
    "UPDATE nodes SET deleted_at=2 WHERE id=20;",
]
# No spaces and no groups, as before Dia had them.
WORK = [
    SCHEMA.split("CREATE TABLE tab_groups")[0],
    node(1, "pinned_container"),
    pane(2, 1, "https://tickets.test/", "Tickets"),
    node(3, "window", order="b"),
    tab(4, 3, "https://review.test/", "Review"),
]
NEWER = ["PRAGMA journal_mode=WAL; CREATE TABLE tree(id INTEGER PRIMARY KEY, body BLOB);"]


def main():
    shell = pathlib.Path(sys.argv[1]).resolve()

    def write(folder, statements, target, keep_log=False):
        subprocess.run([shell, target, key(folder), *(["keep"] if keep_log else [])],
                       input="\n".join(statements), text=True, check=True,
                       stdout=subprocess.DEVNULL)

    with tempfile.TemporaryDirectory() as tmp:
        for name, folder, steps in [("dia_default", "Default", [FIRST, SECOND]),
                                    ("dia_profile_1", "Profile 1", [WORK]),
                                    ("dia_newer", "Default", [NEWER])]:
            db = pathlib.Path(tmp, name)
            for i, step in enumerate(steps):
                write(folder, step, db, keep_log=i > 0)
            (HERE / f"{name}.db").write_bytes(db.read_bytes())
            wal = db.with_name(name + "-wal")
            if wal.exists() and wal.stat().st_size:
                (HERE / f"{name}.db-wal").write_bytes(wal.read_bytes())


main()
