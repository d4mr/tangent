#!/usr/bin/env python3
"""Fix 'mis-aligned LINKEDIT string pool' dyld rejections on macOS 27 beta.

The beta dyld requires the LC_SYMTAB string pool file offset to be 8-byte
aligned; Xcode 27 beta's linker emits 4-byte alignment on large dylibs.
This inserts pad bytes before the string pool, updates LC_SYMTAB.stroff and
the __LINKEDIT segment size, drops the (invalidated) code signature data,
and expects the caller to re-sign with `codesign -f -s -`.

Usage: fix-dylib-alignment.py <dylib> [output]
"""

import struct
import subprocess
import sys

MH_MAGIC_64 = 0xFEEDFACF
LC_SEGMENT_64 = 0x19
LC_SYMTAB = 0x2
LC_CODE_SIGNATURE = 0x1D
ALIGN = 8


def main() -> int:
    src = sys.argv[1]
    dst = sys.argv[2] if len(sys.argv) > 2 else src

    data = bytearray(open(src, "rb").read())
    magic, _cputype, _cpusub, _filetype, ncmds, _sizeofcmds, _flags, _rsvd = (
        struct.unpack_from("<IiiIIIII", data, 0)
    )
    if magic != MH_MAGIC_64:
        print(f"not a 64-bit thin Mach-O: {hex(magic)}")
        return 1

    offset = 32
    symtab_cmd_offset = None
    stroff = strsize = 0
    linkedit_cmd_offset = None
    codesig_cmd_offset = None

    for _ in range(ncmds):
        cmd, cmdsize = struct.unpack_from("<II", data, offset)
        if cmd == LC_SYMTAB:
            symtab_cmd_offset = offset
            _, _, _symoff, _nsyms, stroff, strsize = struct.unpack_from(
                "<IIIIII", data, offset
            )
        elif cmd == LC_SEGMENT_64:
            segname = data[offset + 8 : offset + 24].rstrip(b"\0").decode()
            if segname == "__LINKEDIT":
                linkedit_cmd_offset = offset
        elif cmd == LC_CODE_SIGNATURE:
            codesig_cmd_offset = offset
        offset += cmdsize

    if symtab_cmd_offset is None or linkedit_cmd_offset is None:
        print("missing LC_SYMTAB or __LINKEDIT")
        return 1

    pad = (ALIGN - (stroff % ALIGN)) % ALIGN
    if pad == 0:
        print("already aligned; nothing to do")
        if dst != src:
            open(dst, "wb").write(data)
        return 0

    # Everything after the string pool is the code signature; drop it (the
    # caller re-signs) and shift the pool.
    pool = bytes(data[stroff : stroff + strsize])
    new = bytearray(data[:stroff]) + b"\0" * pad + pool

    new_stroff = stroff + pad
    struct.pack_into("<I", new, symtab_cmd_offset + 16, new_stroff)

    # __LINKEDIT must span to the new end of file.
    le_fileoff, _le_filesize = struct.unpack_from(
        "<QQ", new, linkedit_cmd_offset + 40
    )
    new_filesize = len(new) - le_fileoff
    vm_size = (new_filesize + 0x3FFF) & ~0x3FFF  # 16k page align
    struct.pack_into("<Q", new, linkedit_cmd_offset + 32, vm_size)  # vmsize
    struct.pack_into("<Q", new, linkedit_cmd_offset + 48, new_filesize)

    # Remove the stale signature load command (it is the last one); codesign
    # then adds a fresh one.
    if codesig_cmd_offset is not None:
        cs_cmdsize = struct.unpack_from("<I", new, codesig_cmd_offset + 4)[0]
        header = list(struct.unpack_from("<IiiIIIII", new, 0))
        lc_end = 32 + header[5]
        if codesig_cmd_offset + cs_cmdsize != lc_end:
            print("LC_CODE_SIGNATURE is not the last load command; aborting")
            return 1
        new[codesig_cmd_offset:codesig_cmd_offset + cs_cmdsize] = (
            b"\0" * cs_cmdsize
        )
        header[4] -= 1              # ncmds
        header[5] -= cs_cmdsize     # sizeofcmds
        struct.pack_into("<IiiIIIII", new, 0, *header)

    open(dst, "wb").write(new)
    subprocess.run(["codesign", "-f", "-s", "-", dst], check=True,
                   capture_output=True)
    print(f"aligned string pool {hex(stroff)} -> {hex(new_stroff)} (+{pad}); re-signed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
