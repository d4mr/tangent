#!/usr/bin/env python3
"""Tests for stage-bundled-extensions.py and the pinned uBlock Origin CRX."""

from __future__ import annotations

import base64
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import struct
import tempfile
import unittest
import zipfile


PACKAGING_DIR = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location(
    "stage_bundled_extensions", PACKAGING_DIR / "stage-bundled-extensions.py"
)
MOD = importlib.util.module_from_spec(SPEC)
assert SPEC and SPEC.loader
SPEC.loader.exec_module(MOD)


def _encode_varint(value: int) -> bytes:
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def _encode_bytes_field(field_num: int, payload: bytes) -> bytes:
    tag = (field_num << 3) | 2
    return _encode_varint(tag) + _encode_varint(len(payload)) + payload


def _make_fake_crx3(ext_id: str, manifest: dict) -> bytes:
    assert len(ext_id) == 32
    raw_id = bytes(
        ((ord(ext_id[i]) - ord("a")) << 4) | (ord(ext_id[i + 1]) - ord("a"))
        for i in range(0, 32, 2)
    )
    signed_data = _encode_bytes_field(1, raw_id)
    header = _encode_bytes_field(10000, signed_data)
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as zf:
        zf.writestr("manifest.json", json.dumps(manifest))
    return struct.pack("<4sII", b"Cr24", 3, len(header)) + header + buf.getvalue()


class StageBundledExtensionsTest(unittest.TestCase):
    def test_checked_in_ublock_origin_crx_verifies_and_stages_component(self):
        ubo_dir = PACKAGING_DIR / "extensions" / "ublock-origin"
        manifest_path = ubo_dir / "manifest.json"
        meta = json.loads(manifest_path.read_text(encoding="utf-8"))
        crx_path = ubo_dir / meta["crx_file"]

        with tempfile.TemporaryDirectory() as tmp:
            out_dir = Path(tmp) / "bundled_extensions"
            verified = MOD.stage_bundled_extension(manifest_path, crx_path, out_dir)
            self.assertEqual(verified["id"], "fkgkibajhfbepljeaefdnfnegdcjomkh")
            self.assertEqual(verified["manifest_version"], 2)
            self.assertIsNotNone(verified["public_key_b64"])

            ext_dir = out_dir / "ublock-origin"
            staged_manifest = json.loads((ext_dir / "manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(staged_manifest["manifest_version"], 2)
            self.assertEqual(staged_manifest["key"], verified["public_key_b64"])
            # Confirm the embedded public key derives the exact pinned extension ID.
            pubkey = base64.b64decode(staged_manifest["key"])
            derived = MOD._id_from_bytes16(hashlib.sha256(pubkey).digest()[:16])
            self.assertEqual(derived, verified["id"])
            self.assertIn("dns", staged_manifest["permissions"])
            self.assertIn("'wasm-unsafe-eval'", staged_manifest["content_security_policy"])
            self.assertNotIn("update_url", staged_manifest)

            self.assertTrue((ext_dir / "js/vapi-background-dns.js").is_file())
            self.assertTrue((ext_dir / "TANGENT-MODIFICATIONS.txt").is_file())
            self.assertTrue((ext_dir / "LICENSE.txt").is_file())
            vapi_ext = (ext_dir / "js/vapi-background-ext.js").read_text(encoding="utf-8")
            self.assertIn("enableChromiumDNS", vapi_ext)
            self.assertIn("supportsBlockingPromises", vapi_ext)
            self.assertIn("TANGENT-MODIFICATIONS.txt", vapi_ext)

            cs = (ext_dir / "js/contentscript.js").read_text(encoding="utf-8")
            self.assertIn("__tangentObserveSelectorTokens", cs)
            self.assertIn("TANGENT-MODIFICATIONS.txt", cs)
            bg = (ext_dir / "js/background.js").read_text(encoding="utf-8")
            self.assertIn("prefetchingDisabled: false", bg)
            self.assertIn("TANGENT-MODIFICATIONS.txt", bg)

            runtime = json.loads((out_dir / "manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(len(runtime["extensions"]), 1)
            self.assertEqual(runtime["extensions"][0]["id"], verified["id"])
            self.assertEqual(runtime["extensions"][0]["dir"], "ublock-origin")

            # Verify ublock_files.gni matches every staged file under ublock-origin/.
            staged_rels = sorted(
                p.relative_to(ext_dir).as_posix()
                for p in ext_dir.rglob("*")
                if p.is_file()
            )
            gni_text = (ubo_dir / "ublock_files.gni").read_text(encoding="utf-8")
            for rel in staged_rels:
                self.assertIn(f'"{rel}"', gni_text)

    def test_rejects_digest_id_version_and_manifest_version_mismatches(self):
        ext_id = "a" * 32
        crx = _make_fake_crx3(ext_id, {"manifest_version": 2, "version": "1.2.3", "name": "Test"})
        sha = hashlib.sha256(crx).hexdigest()

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            crx_path = root / "test.crx"
            crx_path.write_bytes(crx)
            manifest_path = root / "manifest.json"

            # SHA-256 mismatch
            manifest_path.write_text(json.dumps({
                "id": ext_id, "version": "1.2.3", "manifest_version": 2, "sha256": "0" * 64,
            }))
            with self.assertRaisesRegex(MOD.BundledExtensionError, "SHA-256 mismatch"):
                MOD.verify_bundled_extension(manifest_path, crx_path)

            # Extension ID mismatch
            manifest_path.write_text(json.dumps({
                "id": "b" * 32, "version": "1.2.3", "manifest_version": 2, "sha256": sha,
            }))
            with self.assertRaisesRegex(MOD.BundledExtensionError, "ID mismatch"):
                MOD.verify_bundled_extension(manifest_path, crx_path)

            # Version mismatch
            manifest_path.write_text(json.dumps({
                "id": ext_id, "version": "9.9.9", "manifest_version": 2, "sha256": sha,
            }))
            with self.assertRaisesRegex(MOD.BundledExtensionError, "version mismatch"):
                MOD.verify_bundled_extension(manifest_path, crx_path)

            # MV3 rejected when MV2 is pinned
            mv3_crx = _make_fake_crx3(ext_id, {"manifest_version": 3, "version": "1.2.3"})
            crx_path.write_bytes(mv3_crx)
            manifest_path.write_text(json.dumps({
                "id": ext_id, "version": "1.2.3", "manifest_version": 2,
                "sha256": hashlib.sha256(mv3_crx).hexdigest(),
            }))
            with self.assertRaisesRegex(MOD.BundledExtensionError, "manifest_version mismatch"):
                MOD.verify_bundled_extension(manifest_path, crx_path)


if __name__ == "__main__":
    unittest.main()
