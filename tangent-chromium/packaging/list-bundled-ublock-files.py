#!/usr/bin/env python3
"""Lists unpacked uBlock Origin files grouped by parent directory for GN.

Reads the ZIP central directory inside the pinned CRX3 archive plus Tangent's
overlay module (`js/vapi-background-dns.js`) and emits a JSON scope for GN's
`exec_script(..., "json")` so `action` outputs and `bundle_data` groups are
100% explicit and Siso-hermetic.
"""

from __future__ import annotations

import io
import json
import struct
import sys
import zipfile
from collections import defaultdict
from pathlib import Path

EXTRA_FILES = ("TANGENT-MODIFICATIONS.txt", "js/vapi-background-dns.js")


def list_crx_files(crx_path: Path) -> list[str]:
    data = crx_path.read_bytes()
    if len(data) < 12 or data[:4] != b"Cr24":
        raise ValueError(f"Not a CRX3 file: {crx_path}")
    version, header_len = struct.unpack("<II", data[4:12])
    if version != 3:
        raise ValueError(f"Expected CRX3, got version {version}: {crx_path}")
    zf = zipfile.ZipFile(io.BytesIO(data[12 + header_len :]))
    files = {name for name in zf.namelist() if not name.endswith("/")}
    files.update(EXTRA_FILES)
    for name in files:
        if name.startswith("/") or ".." in Path(name).parts:
            raise ValueError(f"Unsafe archive member path: {name}")
    return sorted(files)


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("Usage: list-bundled-ublock-files.py <crx_path>", file=sys.stderr)
        return 2
    files = list_crx_files(Path(argv[1]))
    by_dir: dict[str, list[str]] = defaultdict(list)
    for rel in files:
        parent = rel.rsplit("/", 1)[0] if "/" in rel else ""
        by_dir[parent].append(rel)

    groups = []
    for idx, (subdir, rel_files) in enumerate(sorted(by_dir.items())):
        groups.append({
            "id": f"dir_{idx}",
            "subdir": subdir,
            "files": sorted(rel_files),
        })

    json.dump({"files": files, "groups": groups}, sys.stdout)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
