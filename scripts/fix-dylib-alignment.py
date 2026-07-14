#!/usr/bin/env python3
"""Repair macOS 27 beta's rejected 4-byte-aligned Mach-O string pool.

This is a deliberately narrow workaround for thin 64-bit Mach-O dylibs. It
inserts padding immediately before LC_SYMTAB's string pool, updates the
affected load commands, removes the invalidated trailing code signature, and
atomically replaces the output with an ad-hoc re-signed copy.

Usage: fix-dylib-alignment.py <dylib> [output]
"""

from __future__ import annotations

import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

MH_MAGIC_64 = 0xFEEDFACF
LC_SEGMENT_64 = 0x19
LC_SYMTAB = 0x2
LC_CODE_SIGNATURE = 0x1D
MACH_HEADER_64_SIZE = 32
ALIGN = 8


class MachOError(ValueError):
    """The input is outside the intentionally supported Mach-O shape."""


def unpack_from(fmt: str, data: bytes | bytearray, offset: int):
    size = struct.calcsize(fmt)
    if offset < 0 or offset + size > len(data):
        raise MachOError(f"structure at {offset:#x} exceeds file bounds")
    return struct.unpack_from(fmt, data, offset)


def repair(data: bytearray) -> tuple[bytearray | None, str]:
    header = list(unpack_from("<IiiIIIII", data, 0))
    if header[0] != MH_MAGIC_64:
        raise MachOError(f"not a thin 64-bit little-endian Mach-O: {header[0]:#x}")

    ncmds = header[4]
    load_commands_end = MACH_HEADER_64_SIZE + header[5]
    if load_commands_end > len(data):
        raise MachOError("load commands exceed file bounds")

    offset = MACH_HEADER_64_SIZE
    symtab_cmd_offset = None
    stroff = strsize = 0
    linkedit_cmd_offset = None
    code_signature: tuple[int, int, int, int] | None = None

    for _ in range(ncmds):
        cmd, cmdsize = unpack_from("<II", data, offset)
        if cmdsize < 8 or offset + cmdsize > load_commands_end:
            raise MachOError(f"invalid load command at {offset:#x}")

        if cmd == LC_SYMTAB:
            if symtab_cmd_offset is not None:
                raise MachOError("multiple LC_SYMTAB commands")
            symtab_cmd_offset = offset
            _, _, _symoff, _nsyms, stroff, strsize = unpack_from(
                "<IIIIII", data, offset
            )
        elif cmd == LC_SEGMENT_64:
            segname = bytes(data[offset + 8 : offset + 24]).rstrip(b"\0")
            if segname == b"__LINKEDIT":
                if linkedit_cmd_offset is not None:
                    raise MachOError("multiple __LINKEDIT segments")
                linkedit_cmd_offset = offset
        elif cmd == LC_CODE_SIGNATURE:
            if code_signature is not None:
                raise MachOError("multiple LC_CODE_SIGNATURE commands")
            _, _, dataoff, datasize = unpack_from("<IIII", data, offset)
            code_signature = (offset, cmdsize, dataoff, datasize)

        offset += cmdsize

    if offset != load_commands_end:
        raise MachOError("load-command sizes do not match the Mach-O header")
    if symtab_cmd_offset is None or linkedit_cmd_offset is None:
        raise MachOError("missing LC_SYMTAB or __LINKEDIT")

    pool_end = stroff + strsize
    if stroff < load_commands_end or pool_end > len(data):
        raise MachOError("LC_SYMTAB string pool exceeds file bounds")

    pad = (-stroff) % ALIGN
    if pad == 0:
        return None, "already aligned"

    # The supported linker layout ends with string-pool padding followed by
    # the embedded signature. Refuse to discard any unrecognized payload.
    unsigned_end = len(data)
    if code_signature is not None:
        cs_offset, cs_cmdsize, cs_dataoff, cs_datasize = code_signature
        if cs_offset + cs_cmdsize != load_commands_end:
            raise MachOError("LC_CODE_SIGNATURE is not the last load command")
        if cs_dataoff < pool_end or cs_dataoff + cs_datasize != len(data):
            raise MachOError("code signature is not the trailing file payload")
        unsigned_end = cs_dataoff
    if any(data[pool_end:unsigned_end]):
        raise MachOError("non-zero data follows LC_SYMTAB string pool")

    pool = bytes(data[stroff:pool_end])
    new = bytearray(data[:stroff]) + b"\0" * pad + pool
    new_stroff = stroff + pad
    struct.pack_into("<I", new, symtab_cmd_offset + 16, new_stroff)

    le_fileoff, _le_filesize = unpack_from("<QQ", new, linkedit_cmd_offset + 40)
    if le_fileoff > len(new):
        raise MachOError("__LINKEDIT starts beyond the repaired file")
    new_filesize = len(new) - le_fileoff
    vm_size = (new_filesize + 0x3FFF) & ~0x3FFF  # 16 KiB arm64 page.
    struct.pack_into("<Q", new, linkedit_cmd_offset + 32, vm_size)
    struct.pack_into("<Q", new, linkedit_cmd_offset + 48, new_filesize)

    if code_signature is not None:
        cs_offset, cs_cmdsize, _cs_dataoff, _cs_datasize = code_signature
        new[cs_offset : cs_offset + cs_cmdsize] = b"\0" * cs_cmdsize
        header[4] -= 1
        header[5] -= cs_cmdsize
        struct.pack_into("<IiiIIIII", new, 0, *header)

    return new, f"string pool {stroff:#x} -> {new_stroff:#x} (+{pad})"


def write_signed_atomically(data: bytearray, destination: Path, mode: int) -> None:
    destination.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary_name = tempfile.mkstemp(
        prefix=f".{destination.name}.", dir=destination.parent
    )
    temporary = Path(temporary_name)
    try:
        with os.fdopen(fd, "wb") as output:
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
        os.chmod(temporary, mode)
        subprocess.run(
            [
                "codesign",
                "-f",
                "-s",
                "-",
                "--identifier",
                destination.name,
                str(temporary),
            ],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
        )
        os.replace(temporary, destination)
    finally:
        temporary.unlink(missing_ok=True)


def main(argv: list[str]) -> int:
    if len(argv) not in (2, 3):
        print(f"usage: {Path(argv[0]).name} <dylib> [output]", file=sys.stderr)
        return 2

    source = Path(argv[1])
    destination = Path(argv[2]) if len(argv) == 3 else source
    try:
        data = bytearray(source.read_bytes())
        repaired, description = repair(data)
        if repaired is None:
            if destination != source:
                shutil.copy2(source, destination)
            print(f"unchanged: {source} ({description})")
            return 0

        write_signed_atomically(repaired, destination, source.stat().st_mode & 0o7777)
        print(f"patched: {destination} ({description}); ad-hoc re-signed")
        return 0
    except (MachOError, OSError, struct.error, subprocess.CalledProcessError) as error:
        print(f"ERROR: {source}: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
