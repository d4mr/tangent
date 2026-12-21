#!/usr/bin/env python3
"""Tells a disk image's window layout which volume its picture is on.

The .DS_Store of a disk image names the picture behind the icons with an alias
record: the volume's name and creation date, and the path on it. Chromium's
generator writes a fixed date, because no volume exists yet when it runs.
Finder then finds no volume with that name and date and takes one with the
name alone. Every Nightly's volume has the same name, so with an older disk
image still open Finder looks for the picture there and shows none.

This writes the volume's real creation date into the record. The record keeps
its length, so nothing else in the file moves.

Usage: date-dmg-picture.py LAYOUT VOLUME
  LAYOUT is the .DS_Store to change in place, VOLUME the mounted volume.
"""

import os
import re
import struct
import sys

# Alias dates count seconds from 1904, Unix dates from 1970.
MAC_EPOCH_OFFSET = 2082844800

# Version 2 of an alias record: the kind (a file), the volume's name in 28
# bytes, its creation date, the "H+" signature and the kind of disk.
VOLUME_DATE = re.compile(rb"\x00\x02\x00\x00[\x01-\x1b].{27}(.{4})H\+\x00\x05", re.S)
# The same date again in 1/65536 seconds, before the picture's own date.
EXACT_VOLUME_DATE = re.compile(rb"\x00\x10\x00\x08(.{8})\x00\x11\x00\x08", re.S)


def dated(layout, born):
    """Returns the layout with the volume's creation date, in Unix seconds."""
    seconds = born + MAC_EPOCH_OFFSET
    for pattern, name, value in (
        (VOLUME_DATE, "volume date", struct.pack(">I", seconds)),
        (EXACT_VOLUME_DATE, "exact volume date", struct.pack(">Q", seconds << 16)),
    ):
        found = list(pattern.finditer(layout))
        if len(found) != 1:
            raise SystemExit(
                f"ERROR: the disk image's layout has {len(found)} places for "
                f"the {name} of its picture, expected one")
        start, end = found[0].span(1)
        layout = layout[:start] + value + layout[end:]
    return layout


def main(arguments):
    if len(arguments) != 2:
        raise SystemExit("usage: date-dmg-picture.py LAYOUT VOLUME")
    path, volume = arguments
    born = int(os.stat(volume).st_birthtime)
    with open(path, "r+b") as file:
        layout = dated(file.read(), born)
        file.seek(0)
        file.write(layout)
    print(f"The disk image's picture names the volume made at {born}")


if __name__ == "__main__":
    main(sys.argv[1:])
