#!/usr/bin/env python3
"""symbolicate-crash.py on a report made here: a small library with its own
symbols, and a stack in it that nobody crashed for."""

import importlib.util
import os
import platform
import shutil
import struct
import subprocess
import tempfile
import unittest
import uuid

HERE = os.path.dirname(os.path.abspath(__file__))
SPEC = importlib.util.spec_from_file_location("symbolicate", os.path.join(HERE, "symbolicate-crash.py"))
symbolicate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(symbolicate)

BASE, STACK = 0x100000000, 0x16F000000
SIGNATURE = 0x2A << 56  # what a signed return address carries on top


def report(identity, pc, frames):
    """One thread that crashed at `pc`, with return addresses `frames`."""
    out = bytearray(32 + 4 * 12)

    def put(data):
        out.extend(b"\0" * (-len(out) % 8))
        at = len(out)
        out.extend(data)
        return at

    def text(value):
        data = value.encode("utf-16-le")
        return put(struct.pack("<I", len(data)) + data)

    stack = bytearray()
    for i, address in enumerate(frames):
        caller = STACK + 16 * (i + 1) if i + 1 < len(frames) else 0
        stack += struct.pack("<QQ", caller, address | SIGNATURE)
    memory = put(stack)
    link = frames[0] if frames else 0
    context = put(struct.pack("<II29QQQQQ", 0, 0, *[0] * 29, STACK, link, STACK, pc))
    size = len(out) - context
    cv = put(b"RSDS" + identity.bytes_le + struct.pack("<I", 0) + b"\0")
    name = text("/Applications/Made Up.app/libmade_up.dylib")
    streams = {
        symbolicate.SYSTEM_INFO: struct.pack("<H", 12) + bytes(54),
        symbolicate.THREAD_LIST: struct.pack("<IIIIIQQIIII", 1, 7, 0, 0, 0, 0, STACK, len(stack), memory, size, context),
        symbolicate.MODULE_LIST: struct.pack("<IQIIII", 1, BASE, 0x100000, 0, 0, name) + bytes(52)
        + struct.pack("<II", 25, cv) + bytes(24),
        symbolicate.EXCEPTION: struct.pack("<IIIIQQ", 7, 0, 1, 0, 0, 0x10) + bytes(128) + struct.pack("<II", size, context),
    }
    entries = b"".join(struct.pack("<III", kind, len(data), put(data)) for kind, data in streams.items())
    out[32:32 + len(entries)] = entries
    out[:16] = b"MDMP" + struct.pack("<III", 0xA793, len(streams), 32)
    return bytes(out)


@unittest.skipUnless(platform.machine() == "arm64" and shutil.which("atos") and shutil.which("clang"), "needs an arm64 Mac")
class SymbolicateTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.folder.cleanup)
        source = os.path.join(cls.folder.name, "made_up.c")
        cls.library = os.path.join(cls.folder.name, "libmade_up.dylib")
        with open(source, "w", encoding="utf-8") as file:
            file.write("int leaf(int x) { return x * 3; }\nint middle(int x) { return leaf(x) + 1; }\nint outer(int x) { return middle(x) + 2; }\n")
        subprocess.run(["clang", "-arch", "arm64", "-O0", "-dynamiclib", "-o", cls.library, source], check=True)
        listing = subprocess.run(["nm", cls.library], capture_output=True, text=True, check=True).stdout
        cls.at = {name: BASE + int(value, 16) for value, _, name in map(str.split, listing.splitlines())}
        cls.identity = symbolicate.macho_uuid(cls.library)

    def test_a_stack_gets_the_names_of_its_own_build(self):
        # Both return addresses are the first of the next function, as after a
        # call at the very end of one.
        dump = symbolicate.Minidump(report(self.identity, self.at["_leaf"] + 4, [self.at["_outer"], self.at["_outer"] + 8]))
        thread, code, address, context = dump.exception()
        self.assertEqual((thread, code, address), (7, 1, 0x10))
        frames = dump.stack(context)
        self.assertEqual(frames, [self.at["_leaf"] + 4, self.at["_outer"], self.at["_outer"] + 8])
        names = symbolicate.symbolicate(dump, symbolicate.find_symbols(self.folder.name), [frames])
        found = [names[address, i > 0].split()[0] for i, address in enumerate(frames)]
        self.assertEqual(found, ["leaf", "middle", "outer"])

    def test_another_build_gives_no_names(self):
        dump = symbolicate.Minidump(report(uuid.uuid4(), self.at["_leaf"] + 4, []))
        frames = dump.stack(dump.exception()[3])
        self.assertEqual(symbolicate.symbolicate(dump, symbolicate.find_symbols(self.folder.name), [frames]), {})

    def test_a_damaged_report_is_refused(self):
        whole = report(self.identity, self.at["_leaf"], [])
        for data in (b"", b"not a report", whole[:60], whole[:200]):
            with self.assertRaises(symbolicate.BadReport):
                dump = symbolicate.Minidump(data)
                dump.stack(dump.exception()[3])


if __name__ == "__main__":
    unittest.main()
