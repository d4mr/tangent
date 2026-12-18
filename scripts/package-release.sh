#!/bin/bash
# The sole source-to-DMG release-candidate gateway.
#
# Fixed transition:
#
#   validate -> Rust + Chromium build -> prepare/stamp bundle -> sign ->
#   notarise + staple -> verify -> DMG -> manifest -> local candidate commit
#
# There are intentionally no skip/resume flags. Chromium's signing driver owns
# sign -> notarise -> staple -> DMG internally; this gateway owns everything
# around it and refuses to expose that driver's output until every local receipt
# has been checked. It does not upload artifact bytes or write the manifest KV,
# so its successful terminal state is explicitly NOT PUBLISHED.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PIPELINE_ROOT="$(dirname "$SCRIPT_DIR")"
TASK_TMP_ROOT="${TMPDIR:-/tmp}"
TASK_TMP_ROOT="${TASK_TMP_ROOT%/}"

usage() {
    cat <<'EOF'
Usage:
  scripts/package-release.sh \
    --arch arm64|x86_64 \
    --channel stable|beta|dev \
    --shipped-version MAJOR.MINOR.PATCH \
    --shipped-build N \
    --artifact-base-url https://updates.example/releases \
    [--source-root /path/to/tangent]

Required signing environment (checked at the signing transition, not before):
  TANGENT_SIGNING_IDENTITY          Developer ID Application identity
  TANGENT_NOTARY_KEYCHAIN_PROFILE  notarytool keychain profile

Optional Sparkle 2 updater (docs/releases.md). All four or none; checked
before the build:
  TANGENT_SPARKLE_FRAMEWORK         operator-built Sparkle.framework (2.11.0)
  TANGENT_SPARKLE_FRAMEWORK_SHA256  its verified tree digest (stage-sparkle.py digest)
  TANGENT_SPARKLE_FEED_URL          HTTPS appcast URL for this channel
  TANGENT_SPARKLE_PUBLIC_ED_KEY     base64 Ed25519 public key for this channel

The architecture and channel are required because D5 and D6 are open
decisions. The gateway never guesses them. Universal packaging and
channel-customized bundle IDs are not enabled by an invocation flag; they need
their decision and implementation first.

  scripts/package-release.sh --self-test
EOF
}

fail() {
    echo "ERROR: $*" >&2
    return 1
}

ARCH=""
CHANNEL=""
SHIPPED_VERSION=""
SHIPPED_BUILD=""
ARTIFACT_BASE_URL=""
SOURCE_ROOT="$PIPELINE_ROOT"
SELF_TEST=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --arch)
            [ "$#" -ge 2 ] || { usage >&2; exit 2; }
            ARCH="$2"
            shift 2
            ;;
        --channel)
            [ "$#" -ge 2 ] || { usage >&2; exit 2; }
            CHANNEL="$2"
            shift 2
            ;;
        --shipped-version)
            [ "$#" -ge 2 ] || { usage >&2; exit 2; }
            SHIPPED_VERSION="$2"
            shift 2
            ;;
        --shipped-build)
            [ "$#" -ge 2 ] || { usage >&2; exit 2; }
            SHIPPED_BUILD="$2"
            shift 2
            ;;
        --artifact-base-url)
            [ "$#" -ge 2 ] || { usage >&2; exit 2; }
            ARTIFACT_BASE_URL="$2"
            shift 2
            ;;
        --source-root)
            [ "$#" -ge 2 ] || { usage >&2; exit 2; }
            SOURCE_ROOT="$(cd "$2" && pwd)"
            shift 2
            ;;
        --self-test)
            SELF_TEST=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            usage >&2
            fail "unknown argument: $1"
            exit 2
            ;;
    esac
done

safe_remove_transaction() {
    local transaction="$1"
    local release_root="$2"
    case "$transaction" in
        "$release_root"/.incomplete.*)
            rm -rf -- "$transaction"
            ;;
        *)
            fail "refusing to remove non-transaction path: $transaction"
            return 1
            ;;
    esac
}

safe_remove_private_input() {
    local private_input="$1"
    case "$private_input" in
        "$TASK_TMP_ROOT"/tangent-release-input.*)
            rm -rf -- "$private_input"
            ;;
        *)
            fail "refusing to remove unexpected private input: $private_input"
            return 1
            ;;
    esac
}

cleanup_dmg_mount() {
    if [ -z "${DMG_MOUNT:-}" ]; then
        return 0
    fi
    if [ "${DMG_ATTACHED:-0}" -eq 1 ]; then
        if ! hdiutil detach "$DMG_MOUNT" >/dev/null 2>&1; then
            fail "could not detach verification mount $DMG_MOUNT"
            return 1
        fi
        DMG_ATTACHED=0
    fi
    case "$DMG_MOUNT" in
        "$TASK_TMP_ROOT"/tangent-dmg-verify.*)
            rmdir "$DMG_MOUNT"
            DMG_MOUNT=""
            ;;
        *)
            fail "refusing to remove unexpected DMG mount path: $DMG_MOUNT"
            return 1
            ;;
    esac
}

stamp_bundle_versions() {
    local app="$1"
    local version="$2"
    local bundle_version="$3"
    python3 - "$app" "$version" "$bundle_version" <<'PY'
import plistlib
import sys
from pathlib import Path

app = Path(sys.argv[1])
version = sys.argv[2]
bundle_version = sys.argv[3]
changed = 0
required = {
    app / "Contents" / "Info.plist": {"CFBundleShortVersionString", "CFBundleVersion"},
}

for path in sorted(app.rglob("Info.plist")):
    # Third-party bundles keep their own versions (docs/releases.md).
    if "Sparkle.framework" in path.parts:
        continue
    raw = path.read_bytes()
    data = plistlib.loads(raw)
    touched = False
    if "CFBundleShortVersionString" in data:
        data["CFBundleShortVersionString"] = version
        touched = True
    if "CFBundleVersion" in data:
        data["CFBundleVersion"] = bundle_version
        touched = True
    if "KSVersion" in data:
        data["KSVersion"] = version
        touched = True
    if touched:
        fmt = plistlib.FMT_BINARY if raw.startswith(b"bplist") else plistlib.FMT_XML
        path.write_bytes(plistlib.dumps(data, fmt=fmt, sort_keys=False))
        changed += 1

for path, keys in required.items():
    if not path.is_file():
        raise SystemExit(f"ERROR: required plist is missing: {path}")
    data = plistlib.loads(path.read_bytes())
    for key in keys:
        expected = bundle_version if key == "CFBundleVersion" else version
        if str(data.get(key)) != expected:
            raise SystemExit(
                f"ERROR: {path}: {key} is {data.get(key)!r}, expected {expected!r}"
            )

if changed == 0:
    raise SystemExit("ERROR: version stamping found no versioned Info.plists")
print(f"Stamped {changed} Info.plist file(s): version={version}, CFBundleVersion={bundle_version}")
PY
}

verify_bundle_versions() {
    local app="$1"
    local version="$2"
    local bundle_version="$3"
    python3 - "$app" "$version" "$bundle_version" <<'PY'
import plistlib
import sys
from pathlib import Path

app = Path(sys.argv[1])
version, bundle_version = sys.argv[2:]
checked = 0
for path in sorted(app.rglob("Info.plist")):
    if "Sparkle.framework" in path.parts:
        continue
    data = plistlib.loads(path.read_bytes())
    for key, expected in (
        ("CFBundleShortVersionString", version),
        ("CFBundleVersion", bundle_version),
        ("KSVersion", version),
    ):
        if key not in data:
            continue
        checked += 1
        if str(data[key]) != expected:
            raise SystemExit(
                f"ERROR: signed DMG changed {path}:{key} to {data[key]!r}; "
                f"expected authoritative value {expected!r}"
            )
if checked == 0:
    raise SystemExit("ERROR: signed DMG exposes no version receipt")
print(f"Verified {checked} signed-DMG version projection(s)")
PY
}

verify_stable_profile_identity() {
    # Check the actual mounted app after Chromium's signing customizations.
    # A missing directory would select stock Chromium's profile on macOS.
    python3 - "$1/Contents/Info.plist" "$2" "$3" <<'PY'
import plistlib
import sys
from pathlib import Path

info = plistlib.loads(Path(sys.argv[1]).read_bytes())
for key, expected in (("CrProductDirName", "Tangent"),
                      ("CFBundleIdentifier", "place.tangent.browser")):
    if info.get(key) != expected:
        raise SystemExit(f"ERROR: stable {key} is {info.get(key)!r}, expected {expected!r}")
branding = dict(line.split("=", 1) for line in Path(sys.argv[2]).read_text().splitlines()
                if "=" in line and not line.startswith("#"))
team = branding.get("MAC_TEAM_ID")
if not team or f"TeamIdentifier={team}" not in sys.argv[3].splitlines():
    raise SystemExit("ERROR: stable app signature does not match BRANDING.MAC_TEAM_ID")
PY
}

verify_bundle_architecture() {
    local app="$1"
    local arch="$2"
    python3 - "$app" "$arch" <<'PY'
import plistlib
import subprocess
import sys
from pathlib import Path

app = Path(sys.argv[1])
expected = sys.argv[2]
plist = plistlib.loads((app / "Contents" / "Info.plist").read_bytes())
executable = app / "Contents" / "MacOS" / plist["CFBundleExecutable"]
dylibs = list(app.rglob("libtangent_ui.dylib"))
if len(dylibs) != 1:
    raise SystemExit(
        f"ERROR: architecture receipt expected one Tangent dylib, found {len(dylibs)}"
    )
for binary in (executable, dylibs[0]):
    result = subprocess.run(
        ["lipo", "-archs", str(binary)],
        check=True,
        capture_output=True,
        text=True,
    )
    arches = result.stdout.split()
    if arches != [expected]:
        raise SystemExit(
            f"ERROR: {binary} has architectures {arches!r}, expected {[expected]!r}"
        )
print(f"Verified app and Tangent dylib architecture: {expected}")
PY
}

install_signing_config() {
    local packaging_dir="$1"
    local source_root="$2"
    local signing_dir="$packaging_dir/signing"
    [ -f "$signing_dir/config_factory.py" ] \
        || fail "generated signing/config_factory.py is missing from $packaging_dir"
    cp "$source_root/tangent-chromium/branding/tangent_config.py" \
        "$signing_dir/tangent_config.py"
    python3 - "$signing_dir/config_factory.py" <<'PY'
import sys
from pathlib import Path

path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
import re

anchor = re.compile(
    r"(?m)^([ ]*)from signing\.chromium_config import ChromiumCodeSignConfig[ \t]*\n"
    r"(?:[ \t]*\n)*\1config_class = ChromiumCodeSignConfig[ \t]*$"
)
updated, count = anchor.subn(
    r"\1from signing.tangent_config import TangentCodeSignConfig\n\1config_class = TangentCodeSignConfig", text)
if count != 1:
    raise SystemExit(f"ERROR: {path} expected one Chromium config anchor, found {count}")
compile(updated, str(path), "exec")
path.write_text(updated, encoding="utf-8")
print("Installed TangentCodeSignConfig into the transaction-local signer")
PY
}

verify_w6_layout() {
    local app="$1"
    local packaging_dir="$2"
    python3 - "$app" "$packaging_dir" <<'PY'
import subprocess
import sys
from pathlib import Path

app = Path(sys.argv[1])
packaging = Path(sys.argv[2])
copies = sorted(app.rglob("libtangent_ui.dylib"))
if len(copies) != 1:
    raise SystemExit(
        f"ERROR: the layout requires exactly one libtangent_ui.dylib; found "
        f"{len(copies)}: {[str(path) for path in copies]}"
    )

dylib = copies[0]
relative = dylib.relative_to(app).as_posix()
prefix = "Contents/Frameworks/Tangent Framework.framework/Versions/"
suffix = "/Libraries/libtangent_ui.dylib"
if not relative.startswith(prefix) or not relative.endswith(suffix):
    raise SystemExit(
        f"ERROR: the UI dylib is outside the versioned framework Libraries dir: {relative}"
    )
if "/Helpers/" in relative:
    raise SystemExit(f"ERROR: the UI dylib was copied into a helper app: {relative}")

parts = packaging / "signing" / "parts.py"
if not parts.is_file():
    raise SystemExit(f"ERROR: signer parts.py is missing: {parts}")
if parts.read_text(encoding="utf-8").count("'libtangent_ui.dylib'") != 1:
    raise SystemExit(
        "ERROR: the signer receipt is absent or duplicated: parts.py must "
        "enumerate libtangent_ui.dylib exactly once"
    )

result = subprocess.run(
    ["otool", "-D", str(dylib)], capture_output=True, text=True, check=True
)
install_names = [line.strip() for line in result.stdout.splitlines()[1:] if line.strip()]
expected = "@loader_path/Libraries/libtangent_ui.dylib"
if install_names != [expected]:
    raise SystemExit(
        f"ERROR: {dylib} install name is {install_names!r}; expected {[expected]!r}"
    )
print(f"Verified: one signer-enumerated dylib at {relative}")
PY
}

require_signing_authority() {
    local source_root="$1"
    # This check belongs here, after bundle preparation. A missing certificate must not
    # turn the preceding build into an apparently releasable unsigned app.
    if [ -z "${TANGENT_SIGNING_IDENTITY:-}" ]; then
        fail "no signing identity: signing reached the Developer ID transition, but TANGENT_SIGNING_IDENTITY is unset. No unsigned release will be produced."
        return 1
    fi
    if [ -z "${TANGENT_NOTARY_KEYCHAIN_PROFILE:-}" ]; then
        fail "no notary profile: signing identity was supplied, but TANGENT_NOTARY_KEYCHAIN_PROFILE is unset. Notarisation is mandatory and cannot be skipped."
        return 1
    fi
    python3 "$source_root/scripts/check-branding.py" --require-team-id || {
        fail "no team ID: BRANDING.MAC_TEAM_ID must come from the Apple Developer account before signing."
        return 1
    }
    if ! security find-identity -v -p codesigning 2>/dev/null \
        | grep -F -- "$TANGENT_SIGNING_IDENTITY" >/dev/null; then
        fail "signing identity '$TANGENT_SIGNING_IDENTITY' is not available in the current keychain."
        return 1
    fi
}

select_architecture() {
    case "$1" in
        arm64) GN_ARCH="arm64" ;;
        x86_64) GN_ARCH="x64" ;;
        universal)
            fail "universal is not supported: it needs two official builds plus universalizer.py."
            return 1
            ;;
        "")
            fail "--arch is required; the release pipeline does not guess it."
            return 1
            ;;
        *)
            fail "unsupported --arch '$1' (expected arm64, x86_64, or universal)"
            return 2
            ;;
    esac
}

select_channel() {
    case "$1" in
        stable) ;;
        beta|dev)
            fail "channel '$1' is not supported: it has no bundle ID, profile or signing distribution of its own."
            return 1
            ;;
        "")
            fail "--channel is required; the release pipeline does not guess it."
            return 1
            ;;
        *)
            fail "unsupported --channel '$1'"
            return 2
            ;;
    esac
}

require_clean_revision() {
    local root="$1"
    local label="$2"
    git -C "$root" rev-parse --verify HEAD >/dev/null 2>&1 \
        || {
            fail "$label is not a committed git worktree: $root"
            return 1
        }
    local changes
    changes="$(git -C "$root" status --porcelain --untracked-files=all)"
    if [ -n "$changes" ]; then
        fail "$label has uncommitted changes. A release receipt names a commit, so it cannot truthfully describe a dirty source tree."
        printf '%s\n' "$changes" >&2
        return 1
    fi
}

require_shipped_version() {
    local shipped="$1"
    if [ -z "$shipped" ]; then
        fail "--shipped-version is required. Copy the exact current version from the authoritative manifest served for this channel; a missing comparator cannot prove monotonicity."
        return 1
    fi
}

require_shipped_build() {
    case "$1" in
        ""|*[!0-9]*)
            fail "--shipped-build is required. Copy highest_issued_build from the authoritative record served for this channel; the updater compares builds, and a missing comparator cannot prove that this one is higher."
            return 1
            ;;
    esac
}

run_source_authority_gates() {
    local source_root="$1"
    local channel="$2"
    local shipped="$3"
    local shipped_build="$4"
    python3 "$source_root/scripts/check-branding.py" || return
    python3 "$source_root/scripts/tangent-version.py" \
        --check --channel "$channel" --shipped "$shipped" \
        --shipped-build "$shipped_build"
}

validate_candidate_manifest() {
    local source_root="$1"
    local manifest="$2"
    local shipped="$3"
    python3 "$source_root/scripts/check-release-manifest.py" \
        "$manifest" --shipped "$shipped"
}

write_publication_notice() {
    local candidate_dir="$1"
    cat >"$candidate_dir/PUBLICATION_REQUIRED.txt" <<'EOF'
NOT PUBLISHED.

The local candidate receipt is not a channel record. Before publication,
verify the mounted app identity and increasing build, sign the final DMG
and the XML with the channel key and prepare release.json per release/APPCAST.md.
Upload the DMG only through node release/publisher.mjs publish. It must
verify channel, version, URL, size, and hash, conditionally advance the
private R2 channel record, and check the publicly served signed XML.
Keep the previous channel unchanged if preflight fails.
EOF
}

verify_publication_notice() {
    local candidate_dir="$1"
    local notice="$candidate_dir/PUBLICATION_REQUIRED.txt"
    [ -f "$notice" ] \
        || { fail "candidate is missing PUBLICATION_REQUIRED.txt"; return 1; }
    grep -Fx "NOT PUBLISHED." "$notice" >/dev/null \
        || { fail "candidate notice does not say NOT PUBLISHED"; return 1; }
    grep -F "Upload the DMG" "$notice" >/dev/null \
        || { fail "candidate notice omits artifact upload"; return 1; }
    grep -F "release/publisher.mjs publish" "$notice" >/dev/null \
        || { fail "candidate notice omits the R2 publisher"; return 1; }
    grep -F "verify channel, version, URL, size, and hash" "$notice" >/dev/null \
        || { fail "candidate notice omits end-to-end publication verification"; return 1; }
}

run_release_test_gate() {
    local root="$1"
    "$root/scripts/test-all.sh" --self-test || return $?
    "$root/scripts/test-all.sh" || return $?
}

check_gateway_preconditions() {
    local root="$1"
    [ -d "$root/chromium/src" ] \
        || { fail "Chromium checkout missing at $root/chromium/src"; return 1; }
    [ -x "$root/scripts/build-chromium.sh" ] \
        || { fail "build gateway missing at $root/scripts/build-chromium.sh"; return 1; }
    [ -x "$root/scripts/test-all.sh" ] \
        || { fail "complete test gateway missing at $root/scripts/test-all.sh"; return 1; }
    [ -f "$root/scripts/check-wiring-complete.py" ] \
        || { fail "captured-wiring gate missing at $root/scripts/check-wiring-complete.py"; return 1; }
    [ -f "$root/scripts/check-branding.py" ] \
        || { fail "branding authority gate missing at $root/scripts/check-branding.py"; return 1; }
    [ -f "$root/scripts/tangent-version.py" ] \
        || { fail "version authority gate missing at $root/scripts/tangent-version.py"; return 1; }
    [ -f "$root/scripts/check-release-manifest.py" ] \
        || { fail "manifest candidate gate missing at $root/scripts/check-release-manifest.py"; return 1; }
    [ -f "$root/scripts/release-args.gn" ] \
        || { fail "release GN configuration missing at $root/scripts/release-args.gn"; return 1; }
    [ -f "$root/tangent-chromium/branding/tangent_config.py" ] \
        || { fail "signing configuration missing from source tree"; return 1; }
    grep -F 'TANGENT_BUILD_DIR' "$root/scripts/build-chromium.sh" >/dev/null \
        || {
            fail "build-chromium.sh cannot select an isolated release output."
            return 1
        }
    grep -F 'BUILD_TARGETS' "$root/scripts/build-chromium.sh" >/dev/null \
        || {
            fail "build-chromium.sh cannot build both Chrome and its macOS packaging tools in one invocation."
            return 1
        }
    [ -f "$root/tangent-chromium/crash/features.gni" ] \
        || {
            fail "source tree lacks the reviewed Crashpad GN configuration. Merge the release-pipeline crash wiring before packaging."
            return 1
        }
}

make_manifest() {
    local dmg="$1"
    local manifest="$2"
    local version="$3"
    local arch="$4"
    local channel="$5"
    local base_url="$6"
    python3 - "$dmg" "$manifest" "$version" "$arch" "$channel" "$base_url" <<'PY'
import hashlib
import json
import sys
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import quote

dmg = Path(sys.argv[1])
manifest = Path(sys.argv[2])
version, arch, channel, base_url = sys.argv[3:]
digest = hashlib.sha256()
with dmg.open("rb") as handle:
    for chunk in iter(lambda: handle.read(1024 * 1024), b""):
        digest.update(chunk)

document = {
    "channel": channel,
    "generated_at": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
    "current": version,
    "artifacts": [{
        "arch": arch,
        "url": f"{base_url.rstrip('/')}/{quote(dmg.name)}",
        "size": dmg.stat().st_size,
        "sha256": digest.hexdigest(),
    }],
}
manifest.write_text(json.dumps(document, indent=2) + "\n", encoding="utf-8")
print(f"Wrote candidate manifest {manifest}")
PY
}

SELF_TEST_ROOT=""
cleanup_self_test() {
    case "${SELF_TEST_ROOT:-}" in
        "$TASK_TMP_ROOT"/tangent-package-self-test.*)
            rm -rf -- "$SELF_TEST_ROOT"
            SELF_TEST_ROOT=""
            ;;
        "")
            ;;
        *)
            fail "self-test cleanup refused unexpected path: $SELF_TEST_ROOT"
            ;;
    esac
}

run_self_test() {
    SELF_TEST_ROOT="$(mktemp -d "$TASK_TMP_ROOT/tangent-package-self-test.XXXXXX")"
    local test_root="$SELF_TEST_ROOT"
    trap cleanup_self_test EXIT INT TERM

    local fake_source="$test_root/source"
    mkdir -p "$fake_source/chromium/src" "$fake_source/scripts" \
        "$fake_source/tangent-chromium/crash" \
        "$fake_source/tangent-chromium/branding"
    touch "$fake_source/scripts/build-chromium.sh"
    chmod +x "$fake_source/scripts/build-chromium.sh"
    printf '%s\n' 'TANGENT_BUILD_DIR=1' 'BUILD_TARGETS=1' \
        >"$fake_source/scripts/build-chromium.sh"
    cat >"$fake_source/scripts/test-all.sh" <<'SH'
#!/bin/bash
if [ "${1:-}" = "--self-test" ]; then
    if [ -f "$(dirname "$0")/reject-test-contract" ]; then
        echo "TEST CONTRACT REJECTED" >&2
        exit 40
    fi
    printf 'test-all self-test called\n' >>"$TANGENT_PACKAGE_SELF_TEST_LOG"
    exit 0
fi
if [ -f "$(dirname "$0")/reject-tests" ]; then
    echo "SOURCE TESTS REJECTED" >&2
    exit 41
fi
printf 'test-all called\n' >>"$TANGENT_PACKAGE_SELF_TEST_LOG"
SH
    chmod +x "$fake_source/scripts/test-all.sh"
    touch "$fake_source/tangent-chromium/crash/features.gni"
    touch "$fake_source/scripts/check-branding.py" \
        "$fake_source/scripts/tangent-version.py" \
        "$fake_source/scripts/check-release-manifest.py" \
        "$fake_source/scripts/release-args.gn" \
        "$fake_source/tangent-chromium/branding/tangent_config.py"
    if check_gateway_preconditions "$fake_source" \
        2>"$test_root/preconditions.err"; then
        fail "self-test: gateway accepted a missing captured-wiring gate"
        return 1
    fi
    grep -F "captured-wiring gate missing" "$test_root/preconditions.err" \
        >/dev/null \
        || fail "self-test: missing gateway precondition was not named"
    touch "$fake_source/scripts/check-wiring-complete.py"
    check_gateway_preconditions "$fake_source"

    rmdir "$fake_source/chromium/src"
    if check_gateway_preconditions "$fake_source" \
        2>"$test_root/missing-checkout.err"; then
        fail "self-test: gateway accepted a missing Chromium checkout"
        return 1
    fi
    grep -F "Chromium checkout missing" "$test_root/missing-checkout.err" \
        >/dev/null \
        || fail "self-test: missing Chromium checkout was not named"
    mkdir -p "$fake_source/chromium/src"

    chmod -x "$fake_source/scripts/build-chromium.sh"
    if check_gateway_preconditions "$fake_source" \
        2>"$test_root/missing-build-gateway.err"; then
        fail "self-test: gateway accepted a non-executable build gateway"
        return 1
    fi
    grep -F "build gateway missing" \
        "$test_root/missing-build-gateway.err" >/dev/null \
        || fail "self-test: missing build gateway was not named"
    chmod +x "$fake_source/scripts/build-chromium.sh"

    printf '%s\n' 'BUILD_TARGETS=1' \
        >"$fake_source/scripts/build-chromium.sh"
    if check_gateway_preconditions "$fake_source" \
        2>"$test_root/missing-build-dir.err"; then
        fail "self-test: gateway accepted missing isolated-output wiring"
        return 1
    fi
    grep -F "cannot select an isolated release output" \
        "$test_root/missing-build-dir.err" >/dev/null \
        || fail "self-test: missing isolated-output wiring was not named"

    printf '%s\n' 'TANGENT_BUILD_DIR=1' \
        >"$fake_source/scripts/build-chromium.sh"
    if check_gateway_preconditions "$fake_source" \
        2>"$test_root/missing-build-targets.err"; then
        fail "self-test: gateway accepted missing Packaging build wiring"
        return 1
    fi
    grep -F "cannot build both Chrome" \
        "$test_root/missing-build-targets.err" >/dev/null \
        || fail "self-test: missing Packaging build wiring was not named"
    printf '%s\n' 'TANGENT_BUILD_DIR=1' 'BUILD_TARGETS=1' \
        >"$fake_source/scripts/build-chromium.sh"

    rm "$fake_source/tangent-chromium/crash/features.gni"
    if check_gateway_preconditions "$fake_source" \
        2>"$test_root/missing-crash-wiring.err"; then
        fail "self-test: gateway accepted missing Crashpad configuration"
        return 1
    fi
    grep -F "reviewed Crashpad GN configuration" \
        "$test_root/missing-crash-wiring.err" >/dev/null \
        || fail "self-test: missing Crashpad configuration was not named"
    touch "$fake_source/tangent-chromium/crash/features.gni"
    check_gateway_preconditions "$fake_source"

    local test_gate_log="$test_root/test-gate.log"
    TANGENT_PACKAGE_SELF_TEST_LOG="$test_gate_log" \
        run_release_test_gate "$fake_source"
    printf '%s\n' "test-all self-test called" "test-all called" \
        >"$test_root/expected-test-gate.log"
    cmp "$test_root/expected-test-gate.log" "$test_gate_log" \
        || fail "self-test: passing complete-test fixture was not invoked"
    touch "$fake_source/scripts/reject-test-contract"
    if TANGENT_PACKAGE_SELF_TEST_LOG="$test_gate_log" \
        run_release_test_gate "$fake_source" \
        2>"$test_root/test-contract.err"; then
        fail "self-test: release gateway accepted a failing test-contract self-test"
        return 1
    fi
    grep -F "TEST CONTRACT REJECTED" "$test_root/test-contract.err" >/dev/null \
        || fail "self-test: test-contract failure did not reach the gateway"
    rm "$fake_source/scripts/reject-test-contract"
    touch "$fake_source/scripts/reject-tests"
    if TANGENT_PACKAGE_SELF_TEST_LOG="$test_gate_log" \
        run_release_test_gate "$fake_source" \
        2>"$test_root/test-gate.err"; then
        fail "self-test: release gateway accepted a failing complete test run"
        return 1
    fi
    grep -F "SOURCE TESTS REJECTED" "$test_root/test-gate.err" >/dev/null \
        || fail "self-test: complete-test failure did not reach the gateway"
    rm "$fake_source/scripts/reject-tests"

    local authority_paths=(
        "scripts/check-branding.py"
        "scripts/tangent-version.py"
        "scripts/check-release-manifest.py"
        "scripts/release-args.gn"
        "tangent-chromium/branding/tangent_config.py"
    )
    local authority_messages=(
        "branding authority gate missing"
        "version authority gate missing"
        "manifest candidate gate missing"
        "release GN configuration missing"
        "signing configuration missing from source tree"
    )
    local authority_index
    for authority_index in "${!authority_paths[@]}"; do
        local authority_path="${authority_paths[$authority_index]}"
        local authority_backup="$fake_source/$authority_path.self-test-missing"
        mv "$fake_source/$authority_path" "$authority_backup"
        if check_gateway_preconditions "$fake_source" \
            2>"$test_root/source-authority-$authority_index.err"; then
            fail "self-test: gateway accepted missing source authority $authority_path"
            return 1
        fi
        grep -F "${authority_messages[$authority_index]}" \
            "$test_root/source-authority-$authority_index.err" >/dev/null \
            || fail "self-test: missing source authority was not named: $authority_path"
        mv "$authority_backup" "$fake_source/$authority_path"
    done
    check_gateway_preconditions "$fake_source"

    local release_root="$test_root/releases"
    mkdir -p "$release_root"
    local transaction
    transaction="$(mktemp -d "$release_root/.incomplete.XXXXXX")"
    touch "$transaction/partial.dmg"
    safe_remove_transaction "$transaction" "$release_root"
    [ ! -e "$transaction" ] \
        || fail "self-test: transaction cleanup did not remove partial output"

    local outside="$test_root/not-a-transaction"
    mkdir -p "$outside"
    if safe_remove_transaction "$outside" "$release_root" 2>/dev/null; then
        fail "self-test: cleanup accepted a path outside its transaction namespace"
        return 1
    fi
    [ -d "$outside" ] \
        || fail "self-test: cleanup damaged a non-transaction path"

    local private_input
    private_input="$(mktemp -d "$TASK_TMP_ROOT/tangent-release-input.XXXXXX")"
    touch "$private_input/unsigned.app"
    safe_remove_private_input "$private_input"
    [ ! -e "$private_input" ] \
        || fail "self-test: private unsigned input was not removed"

    DMG_MOUNT="$(mktemp -d "$TASK_TMP_ROOT/tangent-dmg-verify.XXXXXX")"
    DMG_ATTACHED=0
    local empty_mount="$DMG_MOUNT"
    cleanup_dmg_mount
    [ ! -e "$empty_mount" ] \
        || fail "self-test: empty DMG verification mount was not removed"

    if (
        unset TANGENT_SIGNING_IDENTITY TANGENT_NOTARY_KEYCHAIN_PROFILE
        require_signing_authority "$fake_source"
    ) 2>"$test_root/signing.err"; then
        fail "self-test: missing signing identity did not stop at signing"
        return 1
    fi
    grep -F "no signing identity" "$test_root/signing.err" >/dev/null \
        || fail "self-test: signing failure did not name the missing identity"

    if select_architecture universal 2>"$test_root/arch.err"; then
        fail "self-test: unsupported universal architecture did not stop"
        return 1
    fi
    grep -F "universal is not supported" "$test_root/arch.err" >/dev/null \
        || fail "self-test: architecture stop did not name universal"
    if select_channel beta 2>"$test_root/channel.err"; then
        fail "self-test: unsupported beta channel did not stop"
        return 1
    fi
    grep -F "'beta' is not supported" "$test_root/channel.err" >/dev/null \
        || fail "self-test: channel stop did not name beta"

    local fake_repo="$test_root/revision"
    git init -q "$fake_repo"
    git -C "$fake_repo" config user.name "Tangent Self-Test"
    git -C "$fake_repo" config user.email "self-test@invalid"
    touch "$fake_repo/tracked"
    git -C "$fake_repo" add tracked
    git -C "$fake_repo" -c commit.gpgsign=false commit -qm "fixture"
    require_clean_revision "$fake_repo" "self-test repository"
    touch "$fake_repo/uncommitted"
    if require_clean_revision "$fake_repo" "self-test repository" \
        2>"$test_root/dirty.err"; then
        fail "self-test: dirty source was allowed to acquire a commit receipt"
        return 1
    fi
    grep -F "cannot truthfully describe a dirty source tree" \
        "$test_root/dirty.err" >/dev/null \
        || fail "self-test: dirty-source failure did not explain its receipt"

    if require_shipped_version "" 2>"$test_root/shipped-version.err"; then
        fail "self-test: missing shipped-version authority was accepted"
        return 1
    fi
    grep -F "missing comparator cannot prove monotonicity" \
        "$test_root/shipped-version.err" >/dev/null \
        || fail "self-test: missing shipped-version failure did not explain monotonicity"
    require_shipped_version "1.2.2"
    local bad_build
    for bad_build in "" "1.5" "-3" "many"; do
        if require_shipped_build "$bad_build" 2>"$test_root/shipped-build.err"; then
            fail "self-test: shipped build '$bad_build' was accepted"
            return 1
        fi
    done
    grep -F "the updater compares builds" \
        "$test_root/shipped-build.err" >/dev/null \
        || fail "self-test: missing shipped-build failure did not explain the comparison"
    require_shipped_build "41"

    cat >"$fake_source/scripts/check-branding.py" <<'PY'
import sys
from pathlib import Path
if (Path(__file__).parent / "reject-branding").exists():
    sys.exit("SOURCE BRANDING REJECTED")
PY
    cat >"$fake_source/scripts/tangent-version.py" <<'PY'
import sys
if sys.argv[1:] != ["--check", "--channel", "stable", "--shipped", "1.2.2",
                    "--shipped-build", "41"]:
    sys.exit(f"wrong source version-gate arguments: {sys.argv[1:]!r}")
PY
    touch "$fake_source/scripts/reject-branding"
    if run_source_authority_gates "$fake_source" "stable" "1.2.2" "41" \
        2>"$test_root/source-branding.err"; then
        fail "self-test: --source-root ignored its failing branding authority"
        return 1
    fi
    grep -F "SOURCE BRANDING REJECTED" \
        "$test_root/source-branding.err" >/dev/null \
        || fail "self-test: source branding failure did not reach the gateway"
    rm "$fake_source/scripts/reject-branding"
    run_source_authority_gates "$fake_source" "stable" "1.2.2" "41"
    cat >"$fake_source/scripts/check-release-manifest.py" <<'PY'
import sys
from pathlib import Path
if (Path(__file__).parent / "reject-manifest").exists():
    sys.exit("SOURCE MANIFEST REJECTED")
PY
    touch "$fake_source/scripts/reject-manifest"
    if validate_candidate_manifest \
        "$fake_source" "$test_root/not-used.json" "1.2.2" \
        2>"$test_root/source-manifest.err"; then
        fail "self-test: --source-root ignored its failing manifest policy"
        return 1
    fi
    grep -F "SOURCE MANIFEST REJECTED" \
        "$test_root/source-manifest.err" >/dev/null \
        || fail "self-test: source manifest failure did not reach the gateway"
    rm "$fake_source/scripts/reject-manifest"

    local fake_python="$test_root/python"
    mkdir -p "$fake_python/signing"
    touch "$fake_python/signing/__init__.py"
    echo 'from types import SimpleNamespace as Distribution' >"$fake_python/signing/model.py"
    printf '%s\n' \
        "class ChromiumCodeSignConfig:" \
        "    def __init__(self, *args, **kwargs):" \
        "        pass" \
        >"$fake_python/signing/chromium_config.py"
    cp "$PIPELINE_ROOT/tangent-chromium/branding/tangent_config.py" \
        "$fake_source/tangent-chromium/branding/tangent_config.py"
    printf '%s\n' '# SELF_TEST_SOURCE_ROOT_SIGNING_CONFIG' \
        >>"$fake_source/tangent-chromium/branding/tangent_config.py"
    cp "$fake_source/tangent-chromium/branding/tangent_config.py" \
        "$fake_python/signing/tangent_config.py"
    grep -F "SELF_TEST_SOURCE_ROOT_SIGNING_CONFIG" \
        "$fake_python/signing/tangent_config.py" >/dev/null \
        || fail "self-test: signing config did not come from --source-root"
    local fake_packaging="$test_root/packaging"
    mkdir -p "$fake_packaging/signing"
    cat >"$fake_packaging/signing/config_factory.py" <<'PY'
def get_class():
    from signing.chromium_config import ChromiumCodeSignConfig

    config_class = ChromiumCodeSignConfig
    return config_class
PY
    install_signing_config "$fake_packaging" "$fake_source"
    grep -F "SELF_TEST_SOURCE_ROOT_SIGNING_CONFIG" \
        "$fake_packaging/signing/tangent_config.py" >/dev/null \
        || fail "self-test: signer installation ignored --source-root"
    grep -F "TangentCodeSignConfig" \
        "$fake_packaging/signing/config_factory.py" >/dev/null \
        || fail "self-test: signer factory did not select Tangent config"
    if (
        unset TANGENT_RELEASE_VERSION TANGENT_RELEASE_BUNDLE_VERSION
        PYTHONPATH="$fake_python" python3 -c \
            'from signing.tangent_config import TangentCodeSignConfig; TangentCodeSignConfig()'
    ) 2>"$test_root/config.err"; then
        fail "self-test: signing config accepted a missing authoritative version"
        return 1
    fi
    grep -F "scripts/tangent-version.py" "$test_root/config.err" >/dev/null \
        || fail "self-test: signing config failure did not name version authority"
    local signed_name_version
    signed_name_version="$(
        TANGENT_RELEASE_VERSION=1.2.3 \
        TANGENT_RELEASE_BUNDLE_VERSION=2041 \
        PYTHONPATH="$fake_python" python3 -c \
            'from signing.tangent_config import TangentCodeSignConfig
config = TangentCodeSignConfig()
dist, = config.distributions
assert dist.product_dirname == "Tangent"
print(config.version)'
    )"
    [ "$signed_name_version" = "1.2.3" ] \
        || fail "self-test: signing config did not project supplied Tangent version"

    local app="$test_root/Tangent.app"
    mkdir -p "$app/Contents"
    python3 - "$app/Contents/Info.plist" <<'PY'
import plistlib
import sys
from pathlib import Path
Path(sys.argv[1]).write_bytes(plistlib.dumps({
    "CFBundleShortVersionString": "150.0.0.0",
    "CFBundleVersion": "150.0.0.0",
    "KSVersion": "150.0.0.0",
}))
PY
    stamp_bundle_versions "$app" "1.2.3" "2041"
    python3 - "$app/Contents/Info.plist" <<'PY'
import plistlib
import sys
data = plistlib.loads(open(sys.argv[1], "rb").read())
assert data["CFBundleShortVersionString"] == "1.2.3"
assert data["CFBundleVersion"] == "2041"
assert data["KSVersion"] == "1.2.3"
PY

    local branding="$test_root/BRANDING" signature="TeamIdentifier=ABCDE12345"
    echo "MAC_TEAM_ID=ABCDE12345" >"$branding"
    python3 - "$test_root" <<'PY'
import plistlib
import sys
from pathlib import Path

stable = {"CFBundleIdentifier": "place.tangent.browser", "CrProductDirName": "Tangent"}
for name, info in (
    ("stable", stable),
    ("implicit", {"CFBundleIdentifier": stable["CFBundleIdentifier"]}),
    ("renamed", dict(stable, CrProductDirName="Tangent 2")),
    ("foreign", dict(stable, CFBundleIdentifier="org.chromium.Chromium")),
):
    contents = Path(sys.argv[1]) / name / "Contents"
    contents.mkdir(parents=True)
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
PY
    verify_stable_profile_identity "$test_root/stable" "$branding" "$signature"
    local invalid_profile
    for invalid_profile in implicit renamed foreign; do
        if verify_stable_profile_identity "$test_root/$invalid_profile" "$branding" "$signature" 2>/dev/null; then
            fail "self-test: accepted $invalid_profile profile identity"
            return 1
        fi
    done
    if verify_stable_profile_identity "$test_root/stable" "$branding" "TeamIdentifier=WRONG" 2>/dev/null; then
        fail "self-test: accepted an unexpected signing team"
        return 1
    fi

    local fake_dmg="$test_root/Tangent-1.2.3-arm64.dmg"
    printf 'test dmg bytes' >"$fake_dmg"
    local manifest="$test_root/manifest.json"
    make_manifest "$fake_dmg" "$manifest" "1.2.3" "arm64" "stable" \
        "https://updates.tangent.place/releases"
    validate_candidate_manifest "$PIPELINE_ROOT" "$manifest" "1.2.2"
    if validate_candidate_manifest "$PIPELINE_ROOT" "$manifest" "1.2.3" \
        >"$test_root/nonmonotonic.out" \
        2>"$test_root/nonmonotonic.err"; then
        fail "self-test: unchanged candidate version passed the production manifest gateway"
        return 1
    fi
    grep -F "not ahead of the last shipped version" \
        "$test_root/nonmonotonic.err" >/dev/null \
        || fail "self-test: monotonicity failure did not name the shipped version"
    python3 - "$manifest" <<'PY'
import json
import sys
from pathlib import Path
path = Path(sys.argv[1])
data = json.loads(path.read_text())
data["current"] = "not-a-version"
path.write_text(json.dumps(data))
PY
    if validate_candidate_manifest "$PIPELINE_ROOT" "$manifest" "1.2.2" \
        >"$test_root/manifest.out" 2>"$test_root/manifest.err"; then
        fail "self-test: malformed candidate manifest passed the candidate gate"
        return 1
    fi

    local notice_dir="$test_root/candidate"
    mkdir -p "$notice_dir"
    write_publication_notice "$notice_dir"
    verify_publication_notice "$notice_dir"
    sed -i.bak '/NOT PUBLISHED/d' "$notice_dir/PUBLICATION_REQUIRED.txt"
    if verify_publication_notice "$notice_dir" \
        2>"$test_root/publication-notice.err"; then
        fail "self-test: candidate without NOT PUBLISHED marker was accepted"
        return 1
    fi
    grep -F "does not say NOT PUBLISHED" \
        "$test_root/publication-notice.err" >/dev/null \
        || fail "self-test: publication-notice mutation did not fire its gate"
    mv "$notice_dir/PUBLICATION_REQUIRED.txt.bak" \
        "$notice_dir/PUBLICATION_REQUIRED.txt"
    verify_publication_notice "$notice_dir"

    echo "PASS: package-release self-test"
    echo "  - transaction, private-input, and DMG-mount cleanup are path-bounded"
    echo "  - missing Developer ID reaches and stops at signing"
    echo "  - universal and beta requests stop"
    echo "  - dirty source cannot acquire a commit-only release receipt"
    echo "  - the production complete-test gateway runs and its failure blocks a candidate"
    echo "  - every source-tree authority is selected from --source-root and fails under mutation"
    echo "  - missing shipped history and an unchanged candidate version fail closed"
    echo "  - a missing or malformed shipped build fails closed, and the version gate receives it"
    echo "  - signer refuses a missing version and projects the supplied value"
    echo "  - both bundle version fields are stamped from supplied authority values"
    echo "  - stable profile directory, bundle identifier and signing team are checked"
    echo "  - candidate manifests pass only with an increasing shipped-version comparator"
    echo "  - every local candidate is marked NOT PUBLISHED with external steps"
    cleanup_self_test
    trap - EXIT INT TERM
}

if [ "$SELF_TEST" -eq 1 ]; then
    run_self_test
    exit $?
fi

select_architecture "$ARCH"
select_channel "$CHANNEL"
require_shipped_version "$SHIPPED_VERSION"
require_shipped_build "$SHIPPED_BUILD"

HOST_ARCH="$(uname -m)"
if [ "$ARCH" = "arm64" ] && [ "$HOST_ARCH" != "arm64" ]; then
    fail "An arm64 release requires an arm64 build host; the Rust gateway has no cross-architecture second path."
    exit 1
fi
if [ "$ARCH" = "x86_64" ] && [ "$HOST_ARCH" != "x86_64" ]; then
    fail "An x86_64 release requires an x86_64/Rosetta build process; the Rust gateway has no cross-architecture second path."
    exit 1
fi

case "$ARTIFACT_BASE_URL" in
    https://*) ;;
    "")
        fail "--artifact-base-url is required so the candidate manifest describes the intended immutable artifact location"
        exit 2
        ;;
    *)
        fail "--artifact-base-url must be HTTPS"
        exit 2
        ;;
esac

check_gateway_preconditions "$SOURCE_ROOT"

# Sparkle is opt-in and all-or-nothing; a half-configured updater never ships.
STAGE_SPARKLE="$SOURCE_ROOT/tangent-chromium/packaging/stage-sparkle.py"
SPARKLE_ENABLED=0
if [ -n "${TANGENT_SPARKLE_FRAMEWORK:-}${TANGENT_SPARKLE_FRAMEWORK_SHA256:-}${TANGENT_SPARKLE_FEED_URL:-}${TANGENT_SPARKLE_PUBLIC_ED_KEY:-}" ]; then
    for sparkle_var in TANGENT_SPARKLE_FRAMEWORK TANGENT_SPARKLE_FRAMEWORK_SHA256 \
        TANGENT_SPARKLE_FEED_URL TANGENT_SPARKLE_PUBLIC_ED_KEY; do
        if [ -z "${!sparkle_var:-}" ]; then
            fail "Sparkle is all-or-nothing: $sparkle_var is unset (docs/releases.md)"
            exit 2
        fi
    done
    echo "==> Gate: operator-supplied Sparkle framework (before the build)"
    python3 "$STAGE_SPARKLE" check-framework \
        --framework "$TANGENT_SPARKLE_FRAMEWORK" \
        --sha256 "$TANGENT_SPARKLE_FRAMEWORK_SHA256" --arch "$ARCH"
    SPARKLE_ENABLED=1
fi

echo "==> Gate: built-tree branding and version authorities"
run_source_authority_gates "$SOURCE_ROOT" "$CHANNEL" "$SHIPPED_VERSION" \
    "$SHIPPED_BUILD"
VERSION="$(python3 "$SOURCE_ROOT/scripts/tangent-version.py")"
BUNDLE_VERSION="$(
    python3 "$SOURCE_ROOT/scripts/tangent-version.py" --bundle-version
)"

echo "==> Gate: committed source authority"
require_clean_revision "$SOURCE_ROOT" "source tree"
if [ "$PIPELINE_ROOT" != "$SOURCE_ROOT" ]; then
    require_clean_revision "$PIPELINE_ROOT" "pipeline tree"
fi

echo "==> Gate: captured Chromium wiring"
python3 "$SOURCE_ROOT/scripts/check-wiring-complete.py"

if pgrep -f "$SOURCE_ROOT/chromium/src/out/.*/.*\\.app/Contents/MacOS/" \
    >/dev/null 2>&1; then
    fail "a Tangent/Chromium process from this source tree is running. Rebuilding or re-signing the UI dylib it has mapped would crash it (SIGBUS)."
    exit 1
fi

echo "==> Gate: complete repository test pyramid"
run_release_test_gate "$SOURCE_ROOT"

OUT_REL="out/TangentRelease-$GN_ARCH"
OUT_DIR="$SOURCE_ROOT/chromium/src/$OUT_REL"
ARGS_FILE="$OUT_DIR/args.gn"
APP_NAME="Tangent.app"
PACKAGING_NAME="Tangent Packaging"
UNSIGNED_MARKER="$OUT_DIR/$APP_NAME/Contents/Resources/THIS_IS_NOT_A_RELEASE.txt"
CANDIDATE_ROOT="${TANGENT_RELEASE_CANDIDATE_ROOT:-$PIPELINE_ROOT/release/out/candidates}"
# Nightly makes many builds of one version, so the build names the candidate.
CANDIDATE_DIR="$CANDIDATE_ROOT/$CHANNEL/$VERSION-$BUNDLE_VERSION/$ARCH"

[ ! -e "$CANDIDATE_DIR" ] \
    || { fail "immutable release candidate already exists: $CANDIDATE_DIR"; exit 1; }
mkdir -p "$OUT_DIR" "$CANDIDATE_ROOT"
cp "$SOURCE_ROOT/scripts/release-args.gn" "$ARGS_FILE"
printf '\ntarget_cpu = "%s"\ntangent_release_version = "%s"\n' \
    "$GN_ARCH" "$VERSION" >>"$ARGS_FILE"

TRANSACTION_DIR="$(mktemp -d "$CANDIDATE_ROOT/.incomplete.XXXXXX")"
PRIVATE_INPUT_ROOT="$(mktemp -d "$TASK_TMP_ROOT/tangent-release-input.XXXXXX")"
DMG_MOUNT=""
DMG_ATTACHED=0
cleanup_status=0
cleanup() {
    local status=$?
    local mount_cleanup_ok=1
    # Prevent the explicit exit below from recursively re-entering this trap.
    trap - EXIT
    # Detach before deleting the transaction that owns the mounted DMG bytes.
    cleanup_dmg_mount || {
        cleanup_status=$?
        mount_cleanup_ok=0
    }
    if [ "$mount_cleanup_ok" -eq 1 ] && \
        [ -n "${TRANSACTION_DIR:-}" ] && [ -d "$TRANSACTION_DIR" ]; then
        safe_remove_transaction "$TRANSACTION_DIR" "$CANDIDATE_ROOT" || cleanup_status=$?
        if [ "$status" -ne 0 ]; then
            echo "ERROR: candidate transaction failed; removed all partial signing, notarisation, DMG, and manifest output." >&2
        fi
    elif [ "$mount_cleanup_ok" -eq 0 ]; then
        echo "ERROR: preserving hidden transaction because its DMG is still mounted: $TRANSACTION_DIR" >&2
    fi
    if [ -n "${PRIVATE_INPUT_ROOT:-}" ] && [ -d "$PRIVATE_INPUT_ROOT" ]; then
        safe_remove_private_input "$PRIVATE_INPUT_ROOT" || cleanup_status=$?
    fi
    # A failed build may still have emitted a launchable app. It is a reusable
    # input, never a release; leave a human-readable receipt inside it.
    if [ -n "${UNSIGNED_MARKER:-}" ] && [ -d "$OUT_DIR/$APP_NAME" ]; then
        mkdir -p "$(dirname "$UNSIGNED_MARKER")"
        printf '%s\n' \
            "NOT A RELEASE. This build did not complete the Tangent candidate gateway." \
            >"$UNSIGNED_MARKER"
    fi
    if [ "$status" -ne 0 ]; then
        exit "$status"
    fi
    return "$cleanup_status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

echo "==> Build: Rust snapshot then Chromium official bundle (W6 gateway)"
# W6's build-chromium.sh owns the Rust -> install-name verification -> GN
# snapshot -> Chromium order. TANGENT_BUILD_DIR only selects the isolated
# release output directory; it does not create a second Rust build path.
# The browser itself knows its build only from this. Sync reads everything
# again after an update, and two Nightlies of one version differ only here.
TANGENT_BUILD_DIR="$OUT_REL" TANGENT_BUILD_NUMBER="$BUNDLE_VERSION" \
    "$SOURCE_ROOT/scripts/build-chromium.sh" \
    chrome chrome/installer/mac

BUILD_LOG="$OUT_DIR/tangent-build.log"
if [ ! -f "$BUILD_LOG" ] || grep -Eq \
    '(^FAILED:|ninja: build stopped|finished with an error|[Bb]uild failed)' \
    "$BUILD_LOG"; then
    fail "Chromium's build receipt is missing or reports failure: $BUILD_LOG"
    exit 1
fi
[ -d "$OUT_DIR/$APP_NAME" ] \
    || { fail "Chromium build produced no $OUT_DIR/$APP_NAME"; exit 1; }
[ -d "$OUT_DIR/$PACKAGING_NAME" ] \
    || { fail "Chromium build produced no $OUT_DIR/$PACKAGING_NAME"; exit 1; }

# The reusable build output is never a release artifact. Keep an unmistakable
# marker inside it; only the transaction-local copy has the marker removed.
mkdir -p "$(dirname "$UNSIGNED_MARKER")"
cat >"$UNSIGNED_MARKER" <<'EOF'
NOT A RELEASE.
This is an unsigned Chromium build input. Only scripts/package-release.sh may
produce the signed, notarised, stapled, Gatekeeper-assessed DMG.
EOF

echo "==> Bundle: private copy, authoritative version stamp, W6 receipts"
INPUT_DIR="$PRIVATE_INPUT_ROOT"
SIGNED_DIR="$TRANSACTION_DIR"
ditto "$OUT_DIR/$APP_NAME" "$INPUT_DIR/$APP_NAME"
ditto "$OUT_DIR/$PACKAGING_NAME" "$INPUT_DIR/$PACKAGING_NAME"
rm -f -- "$INPUT_DIR/$APP_NAME/Contents/Resources/THIS_IS_NOT_A_RELEASE.txt"
if [ "$SPARKLE_ENABLED" -eq 1 ]; then
    python3 "$STAGE_SPARKLE" stage \
        --framework "$TANGENT_SPARKLE_FRAMEWORK" \
        --sha256 "$TANGENT_SPARKLE_FRAMEWORK_SHA256" --arch "$ARCH" \
        --app "$INPUT_DIR/$APP_NAME" \
        --feed-url "$TANGENT_SPARKLE_FEED_URL" \
        --public-ed-key "$TANGENT_SPARKLE_PUBLIC_ED_KEY" \
        --channel "$CHANNEL"
fi
stamp_bundle_versions "$INPUT_DIR/$APP_NAME" "$VERSION" "$BUNDLE_VERSION"
if [ "$SPARKLE_ENABLED" -eq 1 ]; then
    # Receipt that the stamper left Sparkle's own version intact.
    python3 "$STAGE_SPARKLE" verify --app "$INPUT_DIR/$APP_NAME" --arch "$ARCH"
else
    python3 "$STAGE_SPARKLE" verify --app "$INPUT_DIR/$APP_NAME" --expect-absent
fi
install_signing_config "$INPUT_DIR/$PACKAGING_NAME" "$SOURCE_ROOT"
verify_w6_layout "$INPUT_DIR/$APP_NAME" "$INPUT_DIR/$PACKAGING_NAME"

echo "==> Sign: Developer ID (D1 gate)"
require_signing_authority "$SOURCE_ROOT"
export TANGENT_RELEASE_VERSION="$VERSION"
export TANGENT_RELEASE_BUNDLE_VERSION="$BUNDLE_VERSION"
if [ "$SPARKLE_ENABLED" -eq 1 ]; then
    # Inside out: Sparkle's nested code is sealed before Chromium's signer
    # signs the outer app, which seals the framework as-is.
    python3 "$STAGE_SPARKLE" sign --app "$INPUT_DIR/$APP_NAME" \
        --identity "$TANGENT_SIGNING_IDENTITY"
fi
"$INPUT_DIR/$PACKAGING_NAME/sign_chrome.py" \
    --input "$INPUT_DIR" \
    --output "$SIGNED_DIR" \
    --identity "$TANGENT_SIGNING_IDENTITY" \
    --notarize staple \
    --notary-arg=--keychain-profile \
    --notary-arg="$TANGENT_NOTARY_KEYCHAIN_PROFILE"

DMGS=()
while IFS= read -r -d '' dmg; do
    DMGS+=("$dmg")
done < <(find "$SIGNED_DIR" -type f -name '*.dmg' -print0)
[ "${#DMGS[@]}" -eq 1 ] \
    || { fail "expected exactly one DMG after mandatory packaging; found ${#DMGS[@]}"; exit 1; }
DMG="${DMGS[0]}"

echo "==> Verify: DMG, contained app, nested signatures, W6 dylib, Gatekeeper"
xcrun stapler validate "$DMG"
spctl --assess --type open --context context:primary-signature --verbose "$DMG"

DMG_MOUNT="$(mktemp -d "$TASK_TMP_ROOT/tangent-dmg-verify.XXXXXX")"
hdiutil attach "$DMG" -readonly -nobrowse -mountpoint "$DMG_MOUNT" >/dev/null
DMG_ATTACHED=1

OUTER_APPS=()
while IFS= read -r -d '' app; do
    OUTER_APPS+=("$app")
done < <(find "$DMG_MOUNT" -maxdepth 1 -type d -name '*.app' -print0)
[ "${#OUTER_APPS[@]}" -eq 1 ] \
    || { fail "expected one outer app in DMG; found ${#OUTER_APPS[@]}"; exit 1; }
OUTER_APP="${OUTER_APPS[0]}"
verify_bundle_versions "$OUTER_APP" "$VERSION" "$BUNDLE_VERSION"
verify_bundle_architecture "$OUTER_APP" "$ARCH"

SIGNED_APPS=()
while IFS= read -r -d '' app; do
    SIGNED_APPS+=("$app")
done < <(find "$OUTER_APP" -type d -name '*.app' -print0)
[ "${#SIGNED_APPS[@]}" -gt 0 ] \
    || { fail "DMG contains no signed app bundle"; exit 1; }
for app in "${SIGNED_APPS[@]}"; do
    codesign --verify --deep --strict --verbose=2 "$app"
done
SIGNATURE="$(codesign -dv --verbose=4 "$OUTER_APP" 2>&1)"
verify_stable_profile_identity "$OUTER_APP" \
    "$SOURCE_ROOT/tangent-chromium/branding/theme/tangent/BRANDING" "$SIGNATURE"
xcrun stapler validate "$OUTER_APP"
spctl --assess --type execute --verbose "$OUTER_APP"

SIGNED_DYLIBS=()
while IFS= read -r -d '' dylib; do
    SIGNED_DYLIBS+=("$dylib")
done < <(find "$OUTER_APP" -type f -name 'libtangent_ui.dylib' -print0)
[ "${#SIGNED_DYLIBS[@]}" -eq 1 ] \
    || { fail "signed app must contain exactly one libtangent_ui.dylib"; exit 1; }
codesign --verify --strict --verbose=2 "${SIGNED_DYLIBS[0]}"
if [ "$SPARKLE_ENABLED" -eq 1 ]; then
    python3 "$STAGE_SPARKLE" verify --app "$OUTER_APP" --signed --arch "$ARCH"
else
    python3 "$STAGE_SPARKLE" verify --app "$OUTER_APP" --expect-absent
fi

cleanup_dmg_mount

echo "==> Manifest: generate and validate the local candidate"
MANIFEST="$SIGNED_DIR/manifest.$CHANNEL.json"
make_manifest "$DMG" "$MANIFEST" "$VERSION" "$ARCH" "$CHANNEL" \
    "$ARTIFACT_BASE_URL"
validate_candidate_manifest \
    "$SOURCE_ROOT" "$MANIFEST" "$SHIPPED_VERSION"

python3 - "$SIGNED_DIR/RELEASE_RECEIPT.json" "$VERSION" "$BUNDLE_VERSION" \
    "$ARCH" "$CHANNEL" "$SHIPPED_VERSION" "$SHIPPED_BUILD" "$SOURCE_ROOT" \
    "$PIPELINE_ROOT" "$SPARKLE_ENABLED" <<'PY'
import json
import subprocess
import sys
from pathlib import Path

path = Path(sys.argv[1])
(
    version,
    bundle_version,
    arch,
    channel,
    shipped_version,
    shipped_build,
    source_root,
    pipeline_root,
    sparkle_enabled,
) = sys.argv[2:]
def commit(root):
    return subprocess.run(
        ["git", "-C", root, "rev-parse", "HEAD"],
        check=True, capture_output=True, text=True
    ).stdout.strip()
path.write_text(json.dumps({
    "version": version,
    "cf_bundle_version": bundle_version,
    "arch": arch,
    "channel": channel,
    "last_shipped_version": shipped_version,
    "last_shipped_build": int(shipped_build),
    "state": "locally_verified_candidate_not_published",
    "test_receipt": "scripts/test-all.sh passed",
    "source_commit": commit(source_root),
    "pipeline_commit": commit(pipeline_root),
    "sparkle_enabled": sparkle_enabled == "1",
}, indent=2) + "\n")
PY

write_publication_notice "$SIGNED_DIR"
verify_publication_notice "$SIGNED_DIR"

mkdir -p "$(dirname "$CANDIDATE_DIR")"
# Destroy the unsigned private input before making the complete transaction
# visible. The hidden transaction contains only locally verified candidate
# output. This rename is a local filesystem commit, not publication.
safe_remove_private_input "$PRIVATE_INPUT_ROOT"
PRIVATE_INPUT_ROOT=""
mv "$TRANSACTION_DIR" "$CANDIDATE_DIR"
TRANSACTION_DIR=""
trap - EXIT INT TERM

echo "CANDIDATE READY: Tangent $VERSION (CFBundleVersion $BUNDLE_VERSION)"
echo "NOT PUBLISHED: no artifact upload or R2 channel write was performed."
echo "Candidate directory: $CANDIDATE_DIR"
echo "Required external transition: $CANDIDATE_DIR/PUBLICATION_REQUIRED.txt"
