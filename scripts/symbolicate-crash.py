#!/usr/bin/env python3
"""Turn one crash report (a minidump) into readable stacks.

  scripts/symbolicate-crash.py REPORT.dmp --symbols FOLDER [--all-threads]

FOLDER holds what was kept of the release the report names: "Tangent
Framework.dSYM", the other .dSYM bundles and libtangent_ui.dylib, at any depth.
A file is used only if its build UUID is the one in the report, so symbols of
another build can't produce a wrong name: such a frame keeps its module and
offset. tangent-chromium/crash/README.md says what to keep for each release.

Only arm64, the one architecture that ships. It needs `atos` from Xcode's
command line tools and sends nothing anywhere. The report can contain parts of
pages: delete it when you are done.
"""

import argparse
import bisect
import os
import re
import struct
import subprocess
import sys
import uuid

THREAD_LIST, MODULE_LIST, MEMORY_LIST, EXCEPTION, SYSTEM_INFO, THREAD_NAMES = 3, 4, 5, 6, 7, 24
CRASHPAD_INFO = 0x43500001
ARM64 = (12, 0x8003)
# User space addresses end here. Above it a return address can carry a signature.
ADDRESS = (1 << 47) - 1
SIMULATED = 0x43507378  # 'CPsx': written without a crash
MOST_FRAMES = 200
EXCEPTIONS = {
    0: "killed by a signal",
    1: "EXC_BAD_ACCESS", 2: "EXC_BAD_INSTRUCTION", 3: "EXC_ARITHMETIC",
    5: "EXC_SOFTWARE", 6: "EXC_BREAKPOINT", 10: "EXC_CRASH",
    11: "EXC_RESOURCE", 12: "EXC_GUARD", SIMULATED: "no crash (DumpWithoutCrashing)",
}


class BadReport(Exception):
    pass


class Minidump:
    def __init__(self, data):
        self.data = data
        if data[:4] != b"MDMP":
            raise BadReport("this isn't a minidump")
        _, _, count, directory = self.at("<IIII", 0)
        self.streams = {}
        for i in range(count):
            kind, size, rva = self.at("<III", directory + 12 * i)
            self.streams.setdefault(kind, (rva, size))
        if SYSTEM_INFO not in self.streams or self.at("<H", self.streams[SYSTEM_INFO][0])[0] not in ARM64:
            raise BadReport("this isn't a report from an arm64 Mac")
        self.modules = self.read_modules()
        self.starts = [module["base"] for module in self.modules]
        self.memory = self.read_memory()
        self.names = self.read_names()

    def at(self, layout, offset):
        try:
            return struct.unpack_from(layout, self.data, offset)
        except struct.error as error:
            raise BadReport("the report is cut off") from error

    def utf16(self, rva):
        (size,) = self.at("<I", rva)
        return self.data[rva + 4:rva + 4 + size].decode("utf-16-le", "replace")

    def utf8(self, rva):
        (size,) = self.at("<I", rva)
        return self.data[rva + 4:rva + 4 + size].decode("utf-8", "replace")

    def items(self, stream, size):
        """The offsets of a stream's fixed-size entries after their count."""
        if stream not in self.streams:
            return []
        rva, _ = self.streams[stream]
        return [rva + 4 + size * i for i in range(self.at("<I", rva)[0])]

    def read_modules(self):
        modules = []
        for rva in self.items(MODULE_LIST, 108):
            base, size, _, _, name = self.at("<QIIII", rva)
            cv_size, cv = self.at("<II", rva + 76)
            identity = None
            if cv_size >= 20 and self.data[cv:cv + 4] == b"RSDS":
                identity = uuid.UUID(bytes_le=self.data[cv + 4:cv + 20])
            modules.append({"base": base, "size": size, "path": self.utf16(name), "uuid": identity})
        return sorted(modules, key=lambda module: module["base"])

    def read_memory(self):
        ranges = [self.at("<QII", rva) for rva in self.items(MEMORY_LIST, 16)]
        for thread in self.items(THREAD_LIST, 48):
            ranges.append(self.at("<QII", thread + 24))
        return sorted(ranges)

    def read_names(self):
        # Entries are packed: a thread's ID and the place of its name.
        return {identity: self.utf16(name) for identity, name in
                (self.at("<IQ", rva) for rva in self.items(THREAD_NAMES, 12)) if name}

    def word(self, address):
        i = bisect.bisect_right(self.memory, (address, 1 << 32, 1 << 32)) - 1
        while i >= 0:
            start, size, rva = self.memory[i]
            if start <= address and address + 8 <= start + size:
                return self.at("<Q", rva + address - start)[0]
            if start + (1 << 30) < address:
                return None
            i -= 1
        return None

    def module(self, address):
        i = bisect.bisect_right(self.starts, address) - 1
        if i >= 0 and address < self.starts[i] + self.modules[i]["size"]:
            return self.modules[i]
        return None

    def stack(self, context):
        """Program counters, innermost first. arm64 code on macOS always keeps
        frame pointers: each frame holds the caller's and its return address."""
        fp, link, _, pc = self.at("<QQQQ", context + 240)
        frames = [pc & ADDRESS]
        link &= ADDRESS
        above = self.word(fp + 8) if fp else None
        # A function without a frame of its own returns through the register.
        if self.module(link) and (above is None or above & ADDRESS != link):
            frames.append(link)
        while fp and len(frames) < MOST_FRAMES:
            caller, back = self.word(fp), self.word(fp + 8)
            if back is None or not back & ADDRESS:
                break
            frames.append(back & ADDRESS)
            if caller is None or caller <= fp:
                break
            fp = caller
        return frames

    def threads(self):
        for rva in self.items(THREAD_LIST, 48):
            yield self.at("<I", rva)[0], self.at("<I", rva + 44)[0]

    def exception(self):
        """The crashed thread, the exception, its address and its context."""
        if EXCEPTION not in self.streams:
            return None
        rva, _ = self.streams[EXCEPTION]
        thread, _, code, _, _, address = self.at("<IIIIQQ", rva)
        return thread, code, address, self.at("<I", rva + 164)[0]

    def annotations(self):
        """Crashpad's keys: those of the process, then those of its modules."""
        found = {}
        if CRASHPAD_INFO not in self.streams:
            return found
        rva, _ = self.streams[CRASHPAD_INFO]
        _, simple, _, modules = self.at("<IIII", rva + 36)
        found.update(self.dictionary(simple))
        if modules:
            for i in range(self.at("<I", modules)[0]):
                _, _, info = self.at("<III", modules + 4 + 12 * i)
                _, _, _, _, simple, _, objects = self.at("<IIIIIII", info)
                found.update(self.dictionary(simple))
                for k in range(self.at("<I", objects)[0] if objects else 0):
                    name, kind, _, value = self.at("<IHHI", objects + 4 + 12 * k)
                    if kind == 1:
                        found[self.utf8(name)] = self.utf8(value)
        return found

    def dictionary(self, rva):
        if not rva:
            return {}
        pairs = (self.at("<II", rva + 4 + 8 * i) for i in range(self.at("<I", rva)[0]))
        return {self.utf8(key): self.utf8(value) for key, value in pairs}


def macho_uuid(path):
    """The LC_UUID of a 64-bit Mach-O file, or None."""
    try:
        with open(path, "rb") as file:
            head = file.read(32)
            if len(head) < 32 or head[:4] != b"\xcf\xfa\xed\xfe":
                return None
            count, size = struct.unpack_from("<II", head, 16)
            commands = file.read(size)
    except OSError:
        return None
    offset = 0
    for _ in range(count):
        if offset + 8 > len(commands):
            return None
        command, length = struct.unpack_from("<II", commands, offset)
        if command == 0x1B:
            return uuid.UUID(bytes=commands[offset + 8:offset + 24])
        if length < 8:
            return None
        offset += length
    return None


def find_symbols(folder):
    """Build UUID to file. A dSYM wins over the library it was made from."""
    found = {}
    for parent, _, files in os.walk(folder):
        for name in files:
            path = os.path.join(parent, name)
            identity = macho_uuid(path)
            if identity and (identity not in found or ".dSYM/" in path):
                found[identity] = path
    return found


def symbolicate(report, symbols, stacks):
    """Address to readable text, one `atos` run for each module."""
    # A return address is the instruction after the call. It can already
    # belong to the next function or line, so look one instruction back.
    wanted = {}
    for frames in stacks:
        for i, address in enumerate(frames):
            module = report.module(address)
            if module:
                wanted.setdefault(module["base"], {})[address, i > 0] = None
    names = {}
    for base, addresses in wanted.items():
        path = symbols.get(report.module(base)["uuid"])
        if not path:
            continue
        look = [address - 4 * back for address, back in addresses]
        result = subprocess.run(
            ["atos", "-arch", "arm64", "-o", path, "-l", hex(base), *map(hex, look)],
            capture_output=True, text=True, check=False)
        lines = result.stdout.splitlines()
        if result.returncode or len(lines) != len(look):
            print(f"atos couldn't read {path}: {result.stderr.strip()}", file=sys.stderr)
            continue
        for key, line in zip(addresses, lines):
            if not re.match(r"0x[0-9a-f]+\b", line):
                # The module stands in its own column already.
                names[key] = re.sub(r" \(in [^)]*\)", "", line)
    # atos leaves Rust's names as the compiler wrote them.
    rust = [key for key, text in names.items() if text.startswith(("_R", "__R"))]
    if rust:
        plain = subprocess.run(["c++filt"], input="\n".join(names[key] for key in rust),
                               capture_output=True, text=True, check=False).stdout.splitlines()
        if len(plain) == len(rust):
            names.update(zip(rust, plain))
    return names


def show(report, names, frames):
    for i, address in enumerate(frames):
        module = report.module(address)
        where = os.path.basename(module["path"]) if module else "?"
        text = names.get((address, i > 0))
        if not text:
            text = f"+{address - module['base']:#x}" if module else f"{address:#x}"
        print(f"  {i:3}  {where:30.30}  {text}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("report")
    parser.add_argument("--symbols", required=True, help="folder with the symbols kept for that release")
    parser.add_argument("--all-threads", action="store_true", help="also show the threads that didn't crash")
    options = parser.parse_args()
    with open(options.report, "rb") as file:
        data = file.read()
    try:
        report = Minidump(data)
        crash = report.exception()
        threads = list(report.threads())
        stacks = []
        if crash:
            thread, code, address, context = crash
            stacks.append((f"Crashed: {report.names.get(thread) or f'thread {thread}'}", report.stack(context)))
        if options.all_threads or not crash:
            stacks += [(report.names.get(thread) or f"thread {thread}", report.stack(context))
                       for thread, context in threads if not crash or thread != crash[0]]
        keys = report.annotations()
    except BadReport as error:
        sys.exit(f"{options.report}: {error}")

    print("  ".join(f"{key} {keys[key]}" for key in ("prod", "ver", "channel", "plat", "ptype") if keys.get(key)))
    if crash:
        print(f"{EXCEPTIONS.get(code, hex(code))} at {address:#x}")
    symbols = find_symbols(options.symbols)
    names = symbolicate(report, symbols, [frames for _, frames in stacks])
    used = {}
    for title, frames in stacks:
        print(f"\n{title}")
        show(report, names, frames)
        for address in frames:
            if module := report.module(address):
                used[module["base"]] = module
    missing = [module for module in used.values()
               if module["uuid"] not in symbols and not module["path"].startswith(("/usr/lib/", "/System/"))]
    if missing:
        print("\nNo symbols of this build for:")
        for module in missing:
            print(f"  {os.path.basename(module['path'])}  {str(module['uuid']).upper()}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
