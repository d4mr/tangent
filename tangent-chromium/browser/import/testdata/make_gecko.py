#!/usr/bin/env python3
"""Writes the Firefox password fixtures with Mozilla's own NSS library.

    make_gecko.py FOLDER_WITH_LIBNSS3

NSS works in a new temporary folder, never in a profile. All names and
passwords are made up. NSS no longer writes the form it used until 2020, so
that one fixture follows its published derivation, with OpenSSL's triple DES.
"""
import base64
import ctypes as c
import hashlib
import hmac
import json
import os
import pathlib
import sqlite3
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).parent
PRIMARY = b"made-up primary password"
AES_CBC, DES3_CBC, AES_GCM = 0x1082, 0x133, 0x1087


# The newer store keeps synced logins and local changes in two tables.
COLUMNS = """id INTEGER PRIMARY KEY AUTOINCREMENT, origin TEXT NOT NULL, httpRealm TEXT,
  formActionOrigin TEXT, usernameField TEXT, passwordField TEXT,
  timesUsed INTEGER NOT NULL DEFAULT 0, timeCreated INTEGER NOT NULL, timeLastUsed INTEGER,
  timePasswordChanged INTEGER NOT NULL, timeLastBreachAlertDismissed INTEGER, secFields TEXT,
  guid TEXT NOT NULL UNIQUE,"""
STORE = f"""PRAGMA user_version=5;
CREATE TABLE loginsL({COLUMNS} local_modified INTEGER,
  is_deleted TINYINT NOT NULL DEFAULT 0, sync_status TINYINT NOT NULL DEFAULT 0);
CREATE TABLE loginsM({COLUMNS} server_modified INTEGER NOT NULL,
  is_overridden TINYINT NOT NULL DEFAULT 0, enc_unknown_fields TEXT);"""


class Gcm(c.Structure):
    _fields_ = [("iv", c.c_char_p), ("iv_len", c.c_ulong), ("iv_bits", c.c_ulong),
                ("aad", c.c_char_p), ("aad_len", c.c_ulong), ("tag_bits", c.c_ulong)]


class Item(c.Structure):
    _fields_ = [("type", c.c_uint), ("data", c.POINTER(c.c_ubyte)), ("len", c.c_uint)]

    @classmethod
    def of(cls, data):
        return cls(0, (c.c_ubyte * max(1, len(data)))(*data), len(data))

    def bytes(self):
        return c.string_at(self.data, self.len)


def child(library, profile, primary):
    """One process per database: NSS keeps one for its lifetime."""
    # Loaded first, so that NSS finds them by name.
    for name in ("libmozglue", "liblgpllibs"):
        if pathlib.Path(library, name + ".dylib").exists():
            c.CDLL(f"{library}/{name}.dylib", c.RTLD_GLOBAL)
    nss = c.CDLL(library + "/libnss3.dylib")
    for name in ("PK11_GetInternalKeySlot", "PK11_ImportSymKeyWithFlags"):
        getattr(nss, name).restype = c.c_void_p

    def check(result):
        assert result == 0, nss.PORT_GetError()

    check(nss.NSS_InitReadWrite(b"sql:" + profile.encode()))
    slot = c.c_void_p(nss.PK11_GetInternalKeySlot())
    password = PRIMARY if primary else b""
    check(nss.PK11_InitPin(slot, None, password))
    check(nss.PK11_CheckUserPassword(slot, password))

    def seal(text, kind):
        out = Item()
        check(nss.PK11SDR_EncryptWithMechanism(
            slot, c.byref(Item.of(b"")), c.c_ulong(kind), c.byref(Item.of(text.encode())),
            c.byref(out), None))
        return base64.b64encode(out.bytes()).decode()

    logins = []
    for i, (site, user, word, kind, changed) in enumerate([
        ("https://first.test", "ann", "aes-Kennwort-ü", AES_CBC, 2000),
        ("https://second.test", "ben", "des-word", DES3_CBC, 1000),
        ("https://first.test", "ann", "older-word", AES_CBC, 1000),
        ("https://no-name.test", "", "only-a-word", AES_CBC, 1000),
        ("chrome://FirefoxAccounts", "me", "internal", AES_CBC, 1000),
    ]):
        logins.append({
            "id": i + 1, "hostname": site, "httpRealm": None, "formSubmitURL": "",
            "usernameField": "", "passwordField": "", "guid": f"{{guid-{i}}}", "encType": 1,
            "encryptedUsername": seal(user, kind), "encryptedPassword": seal(word, kind),
            "timeCreated": 1000, "timeLastUsed": 1000, "timePasswordChanged": changed,
            "timesUsed": 1})
    key = os.urandom(32)
    symmetric = c.c_void_p(nss.PK11_ImportSymKeyWithFlags(
        slot, c.c_ulong(AES_GCM), 2, c.c_ulong(0x104), c.byref(Item.of(key)), 0, 1, None))
    assert symmetric, nss.PORT_GetError()
    check(nss.PK11_SetSymKeyNickname(symmetric, b"as-logins-key"))

    def jwe(user, word):
        encode = lambda b: base64.urlsafe_b64encode(b).rstrip(b"=")
        header, iv = encode(b'{"alg":"dir","enc":"A256GCM"}'), os.urandom(12)
        text = json.dumps({"u": user, "p": word}).encode()
        params = Gcm(iv, 12, 96, header, len(header), 128)
        item = Item(0, c.cast(c.pointer(params), c.POINTER(c.c_ubyte)), c.sizeof(params))
        out, size = c.create_string_buffer(len(text) + 16), c.c_uint()
        check(nss.PK11_Encrypt(symmetric, c.c_ulong(AES_GCM), c.byref(item), out, c.byref(size),
                               len(out), text, len(text)))
        body = out.raw[:size.value]
        return b".".join([header, b"", encode(iv), encode(body[:-16]), encode(body[-16:])]).decode()

    newer = [
        # table, identifier, site, name, password, changed, deleted or overridden
        ("loginsL", "{guid-1}", "https://second.test", "ben", "changed-word", 3000, 0),
        ("loginsL", "{guid-3}", "https://no-name.test", "", "gone", 3000, 1),
        ("loginsM", "{guid-1}", "https://second.test", "ben", "overridden", 2000, 1),
        ("loginsM", "{guid-9}", "https://synced.test", "cleo", "synced-word", 2000, 0),
    ]
    newer = [(*row[:3], jwe(row[3], row[4]), *row[5:]) for row in newer]
    json.dump({"logins": logins, "newer": newer}, sys.stdout)
    sys.stdout.flush()
    os._exit(0)


def der(tag, *parts):
    body = b"".join(parts)
    assert len(body) < 128
    return bytes([tag, len(body)]) + body


def des3(key, iv, text):
    return subprocess.run(["openssl", "enc", "-des-ede3-cbc", "-K", key.hex(), "-iv", iv.hex()],
                          input=text, capture_output=True, check=True).stdout


def old_profile():
    sha1 = lambda *p: hashlib.sha1(b"".join(p)).digest()
    mac = lambda key, *p: hmac.digest(key, b"".join(p), "sha1")
    key_id = bytes([0xF8, *bytes(14), 1])
    global_salt, login_key = os.urandom(20), os.urandom(24)
    password = sha1(global_salt)  # and no primary password after it

    def wrap(text):
        salt = os.urandom(20)
        chained = sha1(password, salt)
        stream = mac(chained, salt, salt) + mac(chained, mac(chained, salt), salt)
        oid = bytes.fromhex("060b2a864886f70d010c050103")
        return der(0x30, der(0x30, oid, der(0x30, der(4, salt), der(2, bytes([1])))),
                   der(4, des3(stream[:24], stream[-8:], text)))

    def seal(text):
        iv = os.urandom(8)
        oid = bytes.fromhex("06082a864886f70d0307")
        return base64.b64encode(der(0x30, der(4, key_id), der(0x30, oid, der(4, iv)),
                                    der(4, des3(login_key, iv, text)))).decode()

    path = HERE / "gecko_old_key4.db"
    path.unlink(missing_ok=True)
    with sqlite3.connect(path) as db:
        db.executescript("CREATE TABLE metaData(id PRIMARY KEY, item1, item2);"
                         "CREATE TABLE nssPrivate(id PRIMARY KEY, a3, a11, a102);")
        db.execute("INSERT INTO metaData VALUES('password',?,?)",
                   (global_salt, wrap(b"password-check")))
        db.execute("INSERT INTO nssPrivate VALUES(1,?,?,?)", (b"", wrap(login_key), key_id))
    db.close()
    (HERE / "gecko_old_logins.json").write_text(json.dumps({"logins": [{
        "hostname": "https://old.test", "encryptedUsername": seal(b"dora"),
        "encryptedPassword": seal(b"old-word"), "guid": "{old}", "timePasswordChanged": 1000}]}))


if __name__ == "__main__":
    if sys.argv[1] == "--child":
        child(sys.argv[2], sys.argv[3], sys.argv[4] == "1")
    old_profile()
    for name, primary in (("gecko", 0), ("gecko_primary", 1)):
        with tempfile.TemporaryDirectory() as profile:
            made = json.loads(subprocess.run(
                [sys.executable, __file__, "--child", sys.argv[1], profile, str(primary)],
                check=True, capture_output=True, text=True).stdout)
            # Only the layout of the file changes, 4 KB pages instead of 32.
            with sqlite3.connect(pathlib.Path(profile, "key4.db")) as db:
                db.executescript("PRAGMA page_size=4096; VACUUM;")
            db.close()
            (HERE / f"{name}_key4.db").write_bytes(pathlib.Path(profile, "key4.db").read_bytes())
            (HERE / f"{name}_logins.json").write_text(
                json.dumps({"nextId": 9, "logins": made["logins"], "version": 3}, indent=1))
            if not primary:
                path = HERE / "gecko_newer_logins.db"
                path.unlink(missing_ok=True)
                with sqlite3.connect(path) as db:
                    db.executescript(STORE)
                    for table, guid, site, fields, changed, flag in made["newer"]:
                        local = table == "loginsL"
                        db.execute(
                            f"INSERT INTO {table}(guid,origin,secFields,timeCreated,"
                            f"timePasswordChanged,{'is_deleted' if local else 'is_overridden'}"
                            f"{'' if local else ',server_modified'}) "
                            f"VALUES(?,?,?,1000,?,?{'' if local else ',1'})",
                            (guid, site, fields, changed, flag))
                db.close()
