#!/bin/bash
# The sole source-to-DMG release gateway.
#
# Fixed transition:
#
#   validate -> Rust + Chromium build -> prepare/stamp bundle -> sign ->
#   notarise + staple -> verify -> DMG -> manifest -> atomic publish
#
# There are intentionally no skip/resume flags. Chromium's signing driver owns
# sign -> notarise -> staple -> DMG internally; this gateway owns everything
# around it and refuses to expose that driver's output until every receipt has
# been checked.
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
    --artifact-base-url https://updates.example/releases \
    [--source-root /path/to/tangent]

Required signing environment (checked at the signing transition, not before):
  TANGENT_SIGNING_IDENTITY          Developer ID Application identity
  TANGENT_NOTARY_KEYCHAIN_PROFILE  notarytool keychain profile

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
    local signing_dir="$packaging_dir/signing"
    [ -f "$signing_dir/config_factory.py" ] \
        || fail "generated signing/config_factory.py is missing from $packaging_dir"
    cp "$PIPELINE_ROOT/tangent-chromium/branding/tangent_config.py" \
        "$signing_dir/tangent_config.py"
    python3 - "$signing_dir/config_factory.py" <<'PY'
import sys
from pathlib import Path

path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
old = (
    "from signing.chromium_config import ChromiumCodeSignConfig\n"
    "    config_class = ChromiumCodeSignConfig"
)
new = (
    "from signing.tangent_config import TangentCodeSignConfig\n"
    "    config_class = TangentCodeSignConfig"
)
if old not in text:
    raise SystemExit(
        f"ERROR: {path} no longer has Chromium's expected config-factory anchor"
    )
path.write_text(text.replace(old, new, 1), encoding="utf-8")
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
    python3 "$SCRIPT_DIR/check-branding.py" --require-team-id || {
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

check_gateway_preconditions() {
    local root="$1"
    [ -d "$root/chromium/src" ] \
        || { fail "Chromium checkout missing at $root/chromium/src"; return 1; }
    [ -x "$root/scripts/build-chromium.sh" ] \
        || { fail "build gateway missing at $root/scripts/build-chromium.sh"; return 1; }
    [ -f "$root/scripts/check-wiring-complete.py" ] \
        || { fail "captured-wiring gate missing at $root/scripts/check-wiring-complete.py"; return 1; }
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
    "schema_version": 1,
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
        "$fake_source/tangent-chromium/crash"
    touch "$fake_source/scripts/build-chromium.sh"
    chmod +x "$fake_source/scripts/build-chromium.sh"
    printf '%s\n' 'TANGENT_BUILD_DIR=1' 'BUILD_TARGETS=1' \
        >"$fake_source/scripts/build-chromium.sh"
    touch "$fake_source/tangent-chromium/crash/features.gni"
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
        require_signing_authority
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

    local fake_python="$test_root/python"
    mkdir -p "$fake_python/signing"
    touch "$fake_python/signing/__init__.py"
    printf '%s\n' \
        "class ChromiumCodeSignConfig:" \
        "    def __init__(self, *args, **kwargs):" \
        "        pass" \
        >"$fake_python/signing/chromium_config.py"
    cp "$PIPELINE_ROOT/tangent-chromium/branding/tangent_config.py" \
        "$fake_python/signing/tangent_config.py"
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
        TANGENT_RELEASE_BUNDLE_VERSION=1002003 \
        PYTHONPATH="$fake_python" python3 -c \
            'from signing.tangent_config import TangentCodeSignConfig; print(TangentCodeSignConfig().version)'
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
    stamp_bundle_versions "$app" "1.2.3" "1002003"
    python3 - "$app/Contents/Info.plist" <<'PY'
import plistlib
import sys
data = plistlib.loads(open(sys.argv[1], "rb").read())
assert data["CFBundleShortVersionString"] == "1.2.3"
assert data["CFBundleVersion"] == "1002003"
assert data["KSVersion"] == "1.2.3"
PY

    local fake_dmg="$test_root/Tangent-1.2.3-arm64.dmg"
    printf 'test dmg bytes' >"$fake_dmg"
    local manifest="$test_root/manifest.json"
    make_manifest "$fake_dmg" "$manifest" "1.2.3" "arm64" "stable" \
        "https://updates.tangent.place/releases"
    python3 "$SCRIPT_DIR/check-release-manifest.py" "$manifest"
    python3 - "$manifest" <<'PY'
import json
import sys
from pathlib import Path
path = Path(sys.argv[1])
data = json.loads(path.read_text())
data["current"] = "not-a-version"
path.write_text(json.dumps(data))
PY
    if python3 "$SCRIPT_DIR/check-release-manifest.py" "$manifest" \
        >"$test_root/manifest.out" 2>"$test_root/manifest.err"; then
        fail "self-test: malformed candidate manifest passed the publish gate"
        return 1
    fi

    echo "PASS: package-release self-test"
    echo "  - transaction, private-input, and DMG-mount cleanup are path-bounded"
    echo "  - missing Developer ID reaches and stops at signing"
    echo "  - universal and beta requests stop"
    echo "  - dirty source cannot acquire a commit-only release receipt"
    echo "  - every source-tree precondition fails closed under mutation"
    echo "  - signer refuses a missing version and projects the supplied value"
    echo "  - both bundle version fields are stamped from supplied authority values"
    echo "  - candidate manifests pass when valid and fail when malformed"
    cleanup_self_test
    trap - EXIT INT TERM
}

if [ "$SELF_TEST" -eq 1 ]; then
    run_self_test
    exit $?
fi

echo "==> Gate: branding authority"
python3 "$SCRIPT_DIR/check-branding.py"

echo "==> Gate: version authority"
python3 "$SCRIPT_DIR/tangent-version.py" --check
VERSION="$(python3 "$SCRIPT_DIR/tangent-version.py")"
BUNDLE_VERSION="$(python3 "$SCRIPT_DIR/tangent-version.py" --bundle-version)"

select_architecture "$ARCH"
select_channel "$CHANNEL"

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
        fail "--artifact-base-url is required so the validated manifest describes the artifact this gateway would publish"
        exit 2
        ;;
    *)
        fail "--artifact-base-url must be HTTPS"
        exit 2
        ;;
esac

check_gateway_preconditions "$SOURCE_ROOT"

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

OUT_REL="out/TangentRelease-$GN_ARCH"
OUT_DIR="$SOURCE_ROOT/chromium/src/$OUT_REL"
ARGS_FILE="$OUT_DIR/args.gn"
APP_NAME="Tangent.app"
PACKAGING_NAME="Tangent Packaging"
UNSIGNED_MARKER="$OUT_DIR/$APP_NAME/Contents/Resources/THIS_IS_NOT_A_RELEASE.txt"
RELEASE_ROOT="${TANGENT_RELEASE_OUTPUT_ROOT:-$PIPELINE_ROOT/release/out}"
FINAL_DIR="$RELEASE_ROOT/$CHANNEL/$VERSION/$ARCH"

[ ! -e "$FINAL_DIR" ] \
    || { fail "immutable release output already exists: $FINAL_DIR"; exit 1; }
mkdir -p "$OUT_DIR" "$RELEASE_ROOT"
cp "$SCRIPT_DIR/release-args.gn" "$ARGS_FILE"
printf '\ntarget_cpu = "%s"\ntangent_release_version = "%s"\n' \
    "$GN_ARCH" "$VERSION" >>"$ARGS_FILE"

TRANSACTION_DIR="$(mktemp -d "$RELEASE_ROOT/.incomplete.XXXXXX")"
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
        safe_remove_transaction "$TRANSACTION_DIR" "$RELEASE_ROOT" || cleanup_status=$?
        if [ "$status" -ne 0 ]; then
            echo "ERROR: release transaction failed; removed all partial signing, notarisation, DMG, and manifest output." >&2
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
            "NOT A RELEASE. This build did not complete the Tangent release gateway." \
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
TANGENT_BUILD_DIR="$OUT_REL" "$SOURCE_ROOT/scripts/build-chromium.sh" \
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
stamp_bundle_versions "$INPUT_DIR/$APP_NAME" "$VERSION" "$BUNDLE_VERSION"
install_signing_config "$INPUT_DIR/$PACKAGING_NAME"
verify_w6_layout "$INPUT_DIR/$APP_NAME" "$INPUT_DIR/$PACKAGING_NAME"

echo "==> Sign: Developer ID (D1 gate)"
require_signing_authority
export TANGENT_RELEASE_VERSION="$VERSION"
export TANGENT_RELEASE_BUNDLE_VERSION="$BUNDLE_VERSION"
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
xcrun stapler validate "$OUTER_APP"
spctl --assess --type execute --verbose "$OUTER_APP"

SIGNED_DYLIBS=()
while IFS= read -r -d '' dylib; do
    SIGNED_DYLIBS+=("$dylib")
done < <(find "$OUTER_APP" -type f -name 'libtangent_ui.dylib' -print0)
[ "${#SIGNED_DYLIBS[@]}" -eq 1 ] \
    || { fail "signed app must contain exactly one libtangent_ui.dylib"; exit 1; }
codesign --verify --strict --verbose=2 "${SIGNED_DYLIBS[0]}"

cleanup_dmg_mount

echo "==> Manifest: generate and validate the exact candidate publication"
MANIFEST="$SIGNED_DIR/manifest.$CHANNEL.json"
make_manifest "$DMG" "$MANIFEST" "$VERSION" "$ARCH" "$CHANNEL" \
    "$ARTIFACT_BASE_URL"
python3 "$SCRIPT_DIR/check-release-manifest.py" "$MANIFEST"

python3 - "$SIGNED_DIR/RELEASE_RECEIPT.json" "$VERSION" "$BUNDLE_VERSION" \
    "$ARCH" "$CHANNEL" "$SOURCE_ROOT" "$PIPELINE_ROOT" <<'PY'
import json
import subprocess
import sys
from pathlib import Path

path = Path(sys.argv[1])
version, bundle_version, arch, channel, source_root, pipeline_root = sys.argv[2:]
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
    "source_commit": commit(source_root),
    "pipeline_commit": commit(pipeline_root),
}, indent=2) + "\n")
PY

mkdir -p "$(dirname "$FINAL_DIR")"
# Destroy the unsigned private input before making the complete transaction
# visible. The hidden transaction contains only verified release output, so its
# rename is the single publication transition.
safe_remove_private_input "$PRIVATE_INPUT_ROOT"
PRIVATE_INPUT_ROOT=""
mv "$TRANSACTION_DIR" "$FINAL_DIR"
TRANSACTION_DIR=""
trap - EXIT INT TERM

echo "PASS: Tangent $VERSION (CFBundleVersion $BUNDLE_VERSION)"
echo "Release artifact: $FINAL_DIR"
