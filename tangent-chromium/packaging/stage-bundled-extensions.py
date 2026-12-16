#!/usr/bin/env python3
"""Verify and stage bundled uBlock Origin as a component extension directory.

Checks the pinned manifest against the actual CRX3 archive before unpacking:
- SHA-256 digest matches the pinned digest.
- CRX3 header magic (`Cr24`, version 3), embedded `crx_id`, and RSA/ECDSA
  public key all derive the exact pinned 32-character extension ID.
- Embedded `manifest.json` matches the pinned `version` and `manifest_version`
  (ensuring we never accidentally ship a wrong build or MV3 variant).

Then unpacks into `<output_dir>/ublock-origin/` and applies Tangent's minimal
Chromium integration hooks:
- Injects `"key"` (exact CRX3 public key), `"dns"` permission, and
  `'wasm-unsafe-eval'` CSP into `manifest.json` (removing `"update_url"`).
- Installs `js/vapi-background-dns.js` and wires it into
  `js/vapi-background-ext.js` for CNAME uncloaking, pre-request IP matching,
  and true startup network suspension.
- Wires Blink's native `window.__tangentObserveSelectorTokens` into
  `js/contentscript.js` (`vAPI.domSurveyor`) with automatic fallback to
  `MutationObserver`.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import sys
import zipfile


class BundledExtensionError(RuntimeError):
    pass


VAPI_EXT_IMPORT_ANCHOR = "/******************************************************************************/\n"
VAPI_EXT_DNS_HOOK = """
/******************************************************************************/

// Tangent: enable CNAME uncloaking, pre-request IP resolution, and startup
// request suspension when browser.dns.resolve and Promise-returning blocking
// webRequest listeners are exposed by the browser.
if (
    typeof browser.dns?.resolve === 'function' &&
    browser.webRequest?.onBeforeRequest?.supportsBlockingPromises === true
) {
    vAPI.Net = enableChromiumDNS(vAPI.Net);
}
"""

CONTENTSCRIPT_SURVEYOR_START_OLD = """        addPendingList(qsa(document, '[id],[class]'));
        if ( hasPendingNodes() ) {
            surveyTimer.start();
        }
        domObserver = new MutationObserver(onDomChanged);
        domObserver.observe(document, {
            attributeFilter: [ 'class', 'id' ],
            attributes: true,
            childList: true,
            subtree: true
        });"""

CONTENTSCRIPT_SURVEYOR_START_NEW = """        if ( typeof self.__tangentObserveSelectorTokens === 'function' ) {
            self.__tangentObserveSelectorTokens((ids, classes) => {
                if ( stopped ) { return false; }
                domChanged = true;
                let added = false;
                for ( let i = 0; i < ids.length; i++ ) {
                    const hash = hashFromStr(0x23 /* '#' */, ids[i]);
                    if ( queriedHashes.has(hash) ) { continue; }
                    queriedHashes.add(hash);
                    newHashes.add(hash);
                    added = true;
                }
                for ( let i = 0; i < classes.length; i++ ) {
                    const hash = hashFromStr(0x2E /* '.' */, classes[i]);
                    if ( queriedHashes.has(hash) ) { continue; }
                    queriedHashes.add(hash);
                    newHashes.add(hash);
                    added = true;
                }
                if ( added || hasPendingNodes() ) {
                    surveyTimer.start();
                }
                return true;
            });
            return;
        }
        addPendingList(qsa(document, '[id],[class]'));
        if ( hasPendingNodes() ) {
            surveyTimer.start();
        }
        domObserver = new MutationObserver(onDomChanged);
        domObserver.observe(document, {
            attributeFilter: [ 'class', 'id' ],
            attributes: true,
            childList: true,
            subtree: true
        });"""

CONTENTSCRIPT_SURVEYOR_STOP_OLD = """        if ( domObserver ) {
            domObserver.disconnect();
            domObserver = undefined;
        }"""

CONTENTSCRIPT_SURVEYOR_STOP_NEW = """        if ( typeof self.__tangentObserveSelectorTokens === 'function' ) {
            self.__tangentObserveSelectorTokens(null);
        }
        if ( domObserver ) {
            domObserver.disconnect();
            domObserver = undefined;
        }"""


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


def _id_from_bytes16(raw: bytes) -> str:
    return "".join(
        chr(ord("a") + (b >> 4)) + chr(ord("a") + (b & 0x0F))
        for b in raw
    )


def parse_crx3(data: bytes) -> tuple[str, bytes | None, int, dict]:
    """Return `(extension_id, public_key_der, zip_start, embedded_manifest_dict)`."""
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
    public_keys: list[bytes] = []
    header = data[12:zip_start]
    for field_num, field_val in _parse_protobuf_fields(header):
        # CrxFileHeader.signed_header_data = 10000; SignedData.crx_id = 1.
        if field_num == 10000 and isinstance(field_val, bytes):
            for sub_num, sub_val in _parse_protobuf_fields(field_val):
                if sub_num == 1 and isinstance(sub_val, bytes) and len(sub_val) == 16:
                    crx_id = _id_from_bytes16(sub_val)
                    break
        # AsymmetricKeyProof (2 = sha256_with_rsa, 3 = sha256_with_ecdsa), field 1 = public_key.
        elif field_num in (2, 3) and isinstance(field_val, bytes):
            for sub_num, sub_val in _parse_protobuf_fields(field_val):
                if sub_num == 1 and isinstance(sub_val, bytes) and sub_val:
                    public_keys.append(sub_val)
                    break

    if not crx_id:
        raise BundledExtensionError("CRX3 signed_header_data missing 16-byte crx_id")

    matched_key: bytes | None = None
    for pubkey in public_keys:
        if _id_from_bytes16(hashlib.sha256(pubkey).digest()[:16]) == crx_id:
            matched_key = pubkey
            break

    try:
        with zipfile.ZipFile(io.BytesIO(data[zip_start:])) as zf:
            manifest = json.loads(zf.read("manifest.json"))
    except (zipfile.BadZipFile, KeyError, json.JSONDecodeError) as exc:
        raise BundledExtensionError(f"invalid CRX3 zip payload: {exc}") from exc

    if not isinstance(manifest, dict):
        raise BundledExtensionError("embedded manifest.json is not a JSON object")
    return crx_id, matched_key, zip_start, manifest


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

    actual_id, matched_key, zip_start, embedded_manifest = parse_crx3(data)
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
        "public_key_b64": base64.b64encode(matched_key).decode("ascii") if matched_key else None,
        "zip_start": zip_start,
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


def _patch_manifest(raw: bytes, public_key_b64: str) -> bytes:
    manifest = json.loads(raw.decode("utf-8"))
    manifest["key"] = public_key_b64
    manifest.pop("update_url", None)

    permissions = manifest.get("permissions", [])
    if not isinstance(permissions, list):
        raise BundledExtensionError("embedded manifest.json permissions is not a list")
    if "dns" not in permissions:
        permissions.append("dns")
    manifest["permissions"] = permissions

    csp = manifest.get("content_security_policy", "")
    if isinstance(csp, str) and "'wasm-unsafe-eval'" not in csp:
        if "script-src 'self'" in csp:
            manifest["content_security_policy"] = csp.replace(
                "script-src 'self'",
                "script-src 'self' 'wasm-unsafe-eval'",
                1,
            )

    return (json.dumps(manifest, indent=2, ensure_ascii=False) + "\n").encode("utf-8")


def _patch_vapi_background_ext(raw: bytes) -> bytes:
    text = raw.decode("utf-8")
    if "enableChromiumDNS" in text:
        return raw
    if VAPI_EXT_IMPORT_ANCHOR not in text:
        raise BundledExtensionError("vapi-background-ext.js missing expected header anchor")
    text = text.replace(
        VAPI_EXT_IMPORT_ANCHOR,
        "import { enableChromiumDNS } from './vapi-background-dns.js';\n\n"
        + VAPI_EXT_IMPORT_ANCHOR,
        1,
    )
    text = text.rstrip() + "\n" + VAPI_EXT_DNS_HOOK
    return text.encode("utf-8")


def _patch_contentscript(raw: bytes) -> bytes:
    text = raw.decode("utf-8")
    if "__tangentObserveSelectorTokens" in text:
        return raw
    if text.count(CONTENTSCRIPT_SURVEYOR_START_OLD) != 1:
        raise BundledExtensionError(
            "contentscript.js missing unique domSurveyor start anchor"
        )
    if text.count(CONTENTSCRIPT_SURVEYOR_STOP_OLD) != 1:
        raise BundledExtensionError(
            "contentscript.js missing unique domSurveyor stop anchor"
        )
    text = text.replace(
        CONTENTSCRIPT_SURVEYOR_START_OLD, CONTENTSCRIPT_SURVEYOR_START_NEW, 1
    )
    text = text.replace(
        CONTENTSCRIPT_SURVEYOR_STOP_OLD, CONTENTSCRIPT_SURVEYOR_STOP_NEW, 1
    )
    return text.encode("utf-8")


def stage_bundled_extension(
    manifest_path: Path,
    crx_path: Path,
    output_dir: Path,
    overlay_dir: Path | None = None,
) -> dict:
    verified = verify_bundled_extension(manifest_path, crx_path)
    if not verified["public_key_b64"]:
        raise BundledExtensionError(
            f"{crx_path}: CRX3 header missing public key matching extension ID {verified['id']}"
        )

    if overlay_dir is None:
        overlay_dir = manifest_path.parent / "overlay"
    dns_overlay = overlay_dir / "vapi-background-dns.js"
    if not dns_overlay.is_file():
        raise BundledExtensionError(f"missing uBlock DNS overlay: {dns_overlay}")

    output_dir = output_dir.absolute()
    ext_dir = output_dir / "ublock-origin"
    ext_dir.mkdir(parents=True, exist_ok=True)

    data = crx_path.read_bytes()
    with zipfile.ZipFile(io.BytesIO(data[verified["zip_start"] :])) as zf:
        for info in zf.infolist():
            if info.is_dir():
                continue
            rel = info.filename
            if rel.startswith("/") or ".." in Path(rel).parts:
                raise BundledExtensionError(f"unsafe archive member path: {rel}")
            payload = zf.read(info)
            if rel == "manifest.json":
                payload = _patch_manifest(payload, verified["public_key_b64"])
            elif rel == "js/vapi-background-ext.js":
                payload = _patch_vapi_background_ext(payload)
            elif rel == "js/contentscript.js":
                payload = _patch_contentscript(payload)
            _atomic_write_bytes(ext_dir / rel, payload)

    _atomic_write_bytes(ext_dir / "js/vapi-background-dns.js", dns_overlay.read_bytes())

    runtime_manifest = {
        "extensions": [
            {
                "id": verified["id"],
                "name": verified["name"],
                "version": verified["version"],
                "dir": "ublock-origin",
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
    parser.add_argument("--overlay-dir", type=Path, default=None)
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args()
    try:
        stage_bundled_extension(
            args.manifest, args.crx, args.output_dir, args.overlay_dir
        )
    except BundledExtensionError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
