#!/usr/bin/env python3
"""Verify and atomically stage bundled CRX3 extensions into the build output.

Checks the pinned manifest against the actual CRX3 archive before staging:
- SHA-256 digest matches the pinned digest.
- CRX3 header magic (`Cr24`, version 3) and embedded `crx_id` match the pinned
  32-character extension ID.
- Embedded `manifest.json` matches the pinned `version` and `manifest_version`
  (ensuring we never accidentally ship a wrong build or MV3 variant).
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import sys
import zipfile


class BundledExtensionError(RuntimeError):
    pass


def _read_varint(buf: bytes, offset: int) -> tuple[int, int]:
    shift = 0
    value = 0
    while offset < len(buf):
        byte = buf[offset]
        offset += 1
        value |= (byte & 0x7F) << shift
        if not (byte & 0x80):
            return value, offset
        shift += 7
        if shift > 63:
            break
    raise BundledExtensionError("malformed protobuf varint in CRX3 header")


def _parse_protobuf_fields(buf: bytes) -> list[tuple[int, int | bytes]]:
    offset = 0
    fields: list[tuple[int, int | bytes]] = []
    while offset < len(buf):
        tag, offset = _read_varint(buf, offset)
        field_number = tag >> 3
        wire_type = tag & 0x07
        if wire_type == 0:
            val, offset = _read_varint(buf, offset)
            fields.append((field_number, val))
        elif wire_type == 2:
            length, offset = _read_varint(buf, offset)
            end = offset + length
            if end > len(buf):
                raise BundledExtensionError("truncated protobuf field in CRX3 header")
            fields.append((field_number, buf[offset:end]))
            offset = end
        else:
            raise BundledExtensionError(
                f"unsupported protobuf wire type {wire_type} in CRX3 header"
            )
    return fields


def parse_crx3(data: bytes) -> tuple[str, dict]:
    """Return `(extension_id, embedded_manifest_dict)` for a CRX3 payload."""
    if len(data) < 12:
        raise BundledExtensionError("CRX file is smaller than 12-byte header")
    magic, version, header_len = struct.unpack("<4sII", data[:12])
    if magic != b"Cr24":
        raise BundledExtensionError(f"unexpected CRX magic: {magic!r}")
    if version != 3:
        raise BundledExtensionError(f"expected CRX version 3, got {version}")
    zip_start = 12 + header_len
    if zip_start > len(data):
        raise BundledExtensionError("CRX3 header extends past end of file")

    crx_id: str | None = None
    header = data[12:zip_start]
    for field_num, field_val in _parse_protobuf_fields(header):
        # CrxFileHeader.signed_header_data = 10000; SignedData.crx_id = 1.
        if field_num == 10000 and isinstance(field_val, bytes):
            for sub_num, sub_val in _parse_protobuf_fields(field_val):
                if sub_num == 1 and isinstance(sub_val, bytes) and len(sub_val) == 16:
                    crx_id = "".join(
                        chr(ord("a") + (b >> 4)) + chr(ord("a") + (b & 0x0F))
                        for b in sub_val
                    )
                    break
    if not crx_id:
        raise BundledExtensionError("CRX3 signed_header_data missing 16-byte crx_id")

    try:
        with zipfile.ZipFile(io.BytesIO(data[zip_start:])) as zf:
            manifest = json.loads(zf.read("manifest.json"))
    except (zipfile.BadZipFile, KeyError, json.JSONDecodeError) as exc:
        raise BundledExtensionError(f"invalid CRX3 zip payload: {exc}") from exc

    if not isinstance(manifest, dict):
        raise BundledExtensionError("embedded manifest.json is not a JSON object")
    return crx_id, manifest


def verify_bundled_extension(manifest_path: Path, crx_path: Path) -> dict:
    """Validate `crx_path` against `manifest_path` and return normalized metadata."""
    if not manifest_path.is_file():
        raise BundledExtensionError(f"missing bundled extension manifest: {manifest_path}")
    if not crx_path.is_file():
        raise BundledExtensionError(f"missing bundled extension CRX: {crx_path}")

    meta = json.loads(manifest_path.read_text(encoding="utf-8"))
    for key in ("id", "version", "manifest_version", "sha256"):
        if key not in meta:
            raise BundledExtensionError(f"{manifest_path}: missing required key {key!r}")

    data = crx_path.read_bytes()
    actual_sha256 = hashlib.sha256(data).hexdigest()
    expected_sha256 = str(meta["sha256"]).lower()
    if actual_sha256 != expected_sha256:
        raise BundledExtensionError(
            f"{crx_path}: SHA-256 mismatch (got {actual_sha256}, expected {expected_sha256})"
        )

    actual_id, embedded_manifest = parse_crx3(data)
    if actual_id != meta["id"]:
        raise BundledExtensionError(
            f"{crx_path}: CRX3 extension ID mismatch (got {actual_id!r}, expected {meta['id']!r})"
        )

    actual_version = str(embedded_manifest.get("version", ""))
    if actual_version != str(meta["version"]):
        raise BundledExtensionError(
            f"{crx_path}: manifest version mismatch (got {actual_version!r}, expected {meta['version']!r})"
        )

    actual_mv = embedded_manifest.get("manifest_version")
    if actual_mv != meta["manifest_version"]:
        raise BundledExtensionError(
            f"{crx_path}: manifest_version mismatch (got {actual_mv!r}, expected {meta['manifest_version']!r})"
        )

    return {
        "id": actual_id,
        "name": str(meta.get("name") or embedded_manifest.get("name") or actual_id),
        "version": actual_version,
        "manifest_version": actual_mv,
        "crx_filename": f"{actual_id}.crx",
        "sha256": actual_sha256,
    }


def _atomic_write_bytes(target: Path, payload: bytes) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp = target.with_name(f"{target.name}.tmp.{os.getpid()}")
    try:
        tmp.write_bytes(payload)
        tmp.chmod(0o644)
        tmp.replace(target)
    finally:
        tmp.unlink(missing_ok=True)


def stage_bundled_extension(manifest_path: Path, crx_path: Path, output_dir: Path) -> dict:
    verified = verify_bundled_extension(manifest_path, crx_path)
    output_dir = output_dir.absolute()
    output_dir.mkdir(parents=True, exist_ok=True)

    staged_crx = output_dir / verified["crx_filename"]
    tmp_crx = staged_crx.with_name(f"{staged_crx.name}.tmp.{os.getpid()}")
    try:
        shutil.copy2(crx_path, tmp_crx)
        tmp_crx.chmod(0o644)
        tmp_crx.replace(staged_crx)
    finally:
        tmp_crx.unlink(missing_ok=True)

    if hashlib.sha256(staged_crx.read_bytes()).hexdigest() != verified["sha256"]:
        raise BundledExtensionError(f"staged CRX verification failed: {staged_crx}")

    runtime_manifest = {
        "extensions": [
            {
                "id": verified["id"],
                "name": verified["name"],
                "version": verified["version"],
                "crx": verified["crx_filename"],
                "sha256": verified["sha256"],
            }
        ]
    }
    _atomic_write_bytes(
        output_dir / "manifest.json",
        (json.dumps(runtime_manifest, indent=2) + "\n").encode("utf-8"),
    )
    return verified


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--crx", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args()
    try:
        stage_bundled_extension(args.manifest, args.crx, args.output_dir)
    except BundledExtensionError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
