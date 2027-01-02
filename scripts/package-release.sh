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
    --channel stable|nightly \
    --shipped-version MAJOR.MINOR.PATCH \
    --shipped-build N \
    --sync-origin https://sync.tangent.place|none \
    --artifact-base-url https://updates.example/releases \
    [--source-root /path/to/tangent]

Required signing environment (checked at the signing transition, not before):
  TANGENT_SIGNING_IDENTITY          Developer ID Application identity
  TANGENT_NOTARY_KEYCHAIN_PROFILE  notarytool keychain profile
  TANGENT_NOTARY_KEYCHAIN          optional: the keychain file that holds the
                                   profile, if not the default keychain

Optional Sparkle 2 updater (docs/releases.md). All four or none; checked
before the build:
  TANGENT_SPARKLE_FRAMEWORK         operator-built Sparkle.framework (2.11.0)
  TANGENT_SPARKLE_FRAMEWORK_SHA256  its verified tree digest (stage-sparkle.py digest)
  TANGENT_SPARKLE_FEED_URL          HTTPS appcast URL for this channel
  TANGENT_SPARKLE_PUBLIC_ED_KEY     base64 Ed25519 public key for this channel

The architecture and channel are required; the gateway never guesses them.
Universal packaging is not supported.

Nightly is the same build as Stable under its own identity
(tangent-chromium/branding/tangent_config.py), so both install side by side.

The sync server is compiled into the app, so it is named here and never taken
from whatever the shell happens to export. "none" makes an app without sync.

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
SYNC_ORIGIN=""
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
        --sync-origin)
            [ "$#" -ge 2 ] || { usage >&2; exit 2; }
            SYNC_ORIGIN="$2"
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

channel_identity() {
    # Prints what a channel's app is, one value a line: bundle identifier, app
    # name, profile directory, and 1 if Chromium's signer renames the build.
    # tangent_config.py states it for that signer, and BRANDING states what
    # was built. Nothing here carries a second copy.
    python3 - "$1" "$2" <<'PY'
import sys
import types
from pathlib import Path

root, channel = Path(sys.argv[1]), sys.argv[2]
# The file is written for Chromium's signer. Only its table is read here.
signing = types.ModuleType("signing")
chromium_config = types.ModuleType("signing.chromium_config")
chromium_config.ChromiumCodeSignConfig = object
model = types.ModuleType("signing.model")
model.Distribution = dict
sys.modules.update({"signing": signing, "signing.chromium_config": chromium_config,
                    "signing.model": model})
path = root / "tangent-chromium" / "branding" / "tangent_config.py"
scope = {}
exec(compile(path.read_text(encoding="utf-8"), str(path), "exec"), scope)
if channel not in scope["CHANNELS"]:
    raise SystemExit(f"ERROR: {path} has no channel {channel!r}")
distribution = scope["CHANNELS"][channel]
branding_path = path.parent / "theme" / "tangent" / "BRANDING"
branding = dict(line.split("=", 1) for line in branding_path.read_text().splitlines()
                if "=" in line and not line.startswith("#"))
renamed = bool(distribution.get("channel_customize"))
print(branding["MAC_BUNDLE_ID"] + ("." + distribution["channel"] if renamed else ""))
print(branding["PRODUCT_FULLNAME"]
      + (" " + distribution["app_name_fragment"] if renamed else ""))
print(distribution["product_dirname"])
print(int(renamed))
PY
}

prepare_channel_identity() {
    # Chromium's signer gives a renamed channel its identity when it signs.
    # The updater is staged before that, and it refuses an app whose bundle
    # identifier, feed and channel disagree. So the identifier is written
    # here, and the signer then writes the same value again.
    python3 - "$1/Contents/Info.plist" "$2" <<'PY'
import plistlib
import sys
from pathlib import Path

path = Path(sys.argv[1])
raw = path.read_bytes()
fmt = plistlib.FMT_BINARY if raw.startswith(b"bplist") else plistlib.FMT_XML
info = plistlib.loads(raw)
info["CFBundleIdentifier"] = sys.argv[2]
path.write_bytes(plistlib.dumps(info, fmt=fmt, sort_keys=False))
PY
}

verify_channel_identity() {
    # Check the actual mounted app after Chromium's signing customizations.
    # A missing directory would select stock Chromium's profile on macOS, and
    # a wrong one would open another channel's data.
    python3 - "$1/Contents/Info.plist" "$2" "$3" "$4" "$5" "$6" <<'PY'
import plistlib
import sys
from pathlib import Path

info = plistlib.loads(Path(sys.argv[1]).read_bytes())
bundle_id, app_name, product_dirname = sys.argv[4:7]
for key, expected in (("CrProductDirName", product_dirname),
                      ("CFBundleIdentifier", bundle_id),
                      ("CFBundleName", app_name),
                      ("CFBundleExecutable", app_name)):
    if info.get(key) != expected:
        raise SystemExit(f"ERROR: {key} is {info.get(key)!r}, expected {expected!r}")
branding = dict(line.split("=", 1) for line in Path(sys.argv[2]).read_text().splitlines()
                if "=" in line and not line.startswith("#"))
team = branding.get("MAC_TEAM_ID")
if not team or f"TeamIdentifier={team}" not in sys.argv[3].splitlines():
    raise SystemExit("ERROR: app signature does not match BRANDING.MAC_TEAM_ID")
PY
}

select_sync_origin() {
    # A release build accepts one server, the constant below, and treats any
    # other value as no server at all. A typing mistake would therefore ship
    # an app that says "Sync isn't configured".
    local source_root="$1"
    local origin="$2"
    case "$origin" in
        none) return 0 ;;
        "")
            fail "--sync-origin is required: the sync server is compiled into the app. Name it, or pass 'none' for an app without sync."
            return 1
            ;;
    esac
    local service
    service="$(sed -n 's/^pub const SERVICE: &str = "\(.*\)";$/\1/p' \
        "$source_root/sync/browser/src/lib.rs")"
    [ -n "$service" ] \
        || { fail "cannot read the sync server from sync/browser/src/lib.rs"; return 1; }
    [ "$origin" = "$service" ] \
        || { fail "--sync-origin '$origin' is not the server a release build accepts ($service). The app would have no sync."; return 1; }
}

verify_compiled_settings() {
    # The compiler writes down every environment variable the UI library and
    # sync read while they were compiled. That record, and not what this
    # script exported, says what is inside the library.
    python3 - "$1" "$2" "$3" <<'PY'
import sys
from pathlib import Path

deps, build, origin = Path(sys.argv[1]), sys.argv[2], sys.argv[3]

def recorded(path):
    found = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("# env-dep:"):
            name, separator, value = line[len("# env-dep:"):].partition("=")
            found[name] = value if separator else None
    return found

ui = deps / "tangent_ui.d"
sync = max(deps.glob("tangent_sync_chromium-*.d"), key=lambda p: p.stat().st_mtime,
           default=None)
if not ui.is_file() or sync is None:
    raise SystemExit(f"ERROR: no compiler record of the UI library or sync in {deps}")
expected = {
    "TANGENT_BUILD_NUMBER": build,
    "TANGENT_SYNC_ORIGIN": None if origin == "none" else origin,
    "TANGENT_LOCAL_LAB": None,
}
for path, names in ((ui, expected), (sync, ("TANGENT_BUILD_NUMBER",))):
    seen = recorded(path)
    for name in names:
        if name not in seen:
            raise SystemExit(f"ERROR: {path.name} does not record {name}; "
                             "the library no longer reads it, or this check is stale")
        if seen[name] != expected[name]:
            raise SystemExit(f"ERROR: {path.name} was compiled with {name}="
                             f"{seen[name]!r}, expected {expected[name]!r}")
print(f"Verified what was compiled in: build {build}, sync server {origin}")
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

# Chromium builds the base icon. The signer customizes both the outer app
# and the Alerts helper later, after the DMG window has been prepared.
channel_icon_dir() {
    local source_root="$1" channel="$2" renamed="$3"
    local mac="$source_root/tangent-chromium/branding/theme/tangent/mac"
    if [ "$renamed" -eq 1 ]; then
        mac="$mac/$channel"
    fi
    printf '%s\n' "$mac"
}

verify_app_icons() {
    local app="$1" icons="$2"
    local alerts="$app/Contents/Frameworks/Tangent Framework.framework/Helpers/Tangent Helper (Alerts).app"
    local bundle name
    for bundle in "$app" "$alerts"; do
        for name in app.icns Assets.car; do
            cmp "$icons/$name" "$bundle/Contents/Resources/$name" \
                || { fail "wrong channel artwork in $bundle ($name)"; return 1; }
        done
    done
}

install_signing_config() {
    local packaging_dir="$1"
    local source_root="$2"
    local channel="$3"
    local renamed="$4"
    local icons="$5"
    local signing_dir="$packaging_dir/signing"
    [ -f "$signing_dir/config_factory.py" ] \
        || fail "generated signing/config_factory.py is missing from $packaging_dir"
    cp "$source_root/tangent-chromium/branding/tangent_config.py" \
        "$signing_dir/tangent_config.py"
    python3 - "$signing_dir/config_factory.py" <<'PY' || return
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

# Chromium renames a channel the way it renames Chrome Canary, and one line of
# that assumes Keystone's product key, which only Google Chrome's app has.
modification = path.parent / "modification.py"
text = modification.read_text(encoding="utf-8")
line = "            app_plist[_KS_PRODUCT_ID] += '.' + dist.channel\n"
if text.count(line) != 1:
    raise SystemExit(
        f"ERROR: {modification} expected one Keystone product line, found {text.count(line)}")
updated = text.replace(line, "            if _KS_PRODUCT_ID in app_plist:\n    " + line)
compile(updated, str(modification), "exec")
modification.write_text(updated, encoding="utf-8")
print("Made the signer's channel renaming independent of Keystone")
PY
    if [ "$renamed" -eq 1 ]; then
        cp "$icons/Assets.car" "$packaging_dir/Assets_$channel.car" || return 1
        cp "$icons/app.icns" "$packaging_dir/app_$channel.icns" || return 1
    fi
}

# The window a mounted disk image opens with: the picture behind the icons,
# where the two icons sit, and the volume's own icon. Chromium's signer dresses
# a disk image only for Google Chrome, so two places of its transaction-local
# pipeline.py are changed, each counted. Finder reads the layout from a
# .DS_Store that names the volume and the app, which differ per channel, so
# Chromium's generator writes it here and nothing binary is kept for it.
#
# The numbers are the layout in
# tangent-chromium/branding/src/dmg/make-background.swift. The window is the
# 400 points of picture it shows plus Finder's 28-point title bar.
install_dmg_window() {
    local packaging_dir="$1"
    local source_root="$2"
    local chromium_src="$3"
    local icons="$4"
    local app_name="$5"
    local window="$packaging_dir/tangent_dmg"
    local picture="$source_root/tangent-chromium/branding/dmg/background.jpg"
    local generator="$chromium_src/chrome/installer/mac/generate_dsstore.py"
    [ -f "$picture" ] || { fail "disk image picture missing at $picture"; return 1; }
    [ -f "$generator" ] || { fail "Chromium's disk image layout generator missing at $generator"; return 1; }
    mkdir -p "$window" || return 1
    cp "$picture" "$window/background.jpg" || return 1
    cp "$icons/app.icns" "$window/volume.icns" || return 1
    python3 "$generator" \
        --volume-name "$app_name" --app-name "$app_name.app" \
        --background-image /.background/background.jpg \
        --window-width 640 --window-height 428 --icon-size 128 --text-size 12 \
        --app-x 176 --app-y 172 --link-x 464 --link-y 172 \
        "$window/dsstore" || { fail "the disk image layout was not written"; return 1; }
    python3 - "$packaging_dir/signing/pipeline.py" "$window/dsstore" \
        "$chromium_src" <<'PY' || return
import os
import sys
from pathlib import Path

pipeline = Path(sys.argv[1])
dsstore = sys.argv[2]
chromium_src = sys.argv[3]

# Chromium names the link to /Applications with one space, and its generator
# places that name. Tangent names the link, so its place is recorded too.
for part in ("ds_store", "ds_store/src/src", "mac_alias", "mac_alias/src/src"):
    sys.path.append(os.path.join(chromium_src, "third_party", part))
from ds_store import DSStore

with DSStore.open(dsstore, "r+") as store:
    store["Applications"]["Iloc"] = store[" "]["Iloc"]

text = pipeline.read_text(encoding="utf-8")
link = "    pkg_dmg += ['--symlink', '/Applications:/ ']\n"
run = "    commands.run_command(pkg_dmg)\n"
for line, name in ((link, "Applications link"), (run, "pkg-dmg run")):
    if text.count(line) != 1:
        raise SystemExit(
            f"ERROR: {pipeline} expected one {name} line, found {text.count(line)}")
text = text.replace(link, "    pkg_dmg += ['--symlink', '/Applications:/Applications']\n")
text = text.replace(run, """    tangent_dmg = os.path.join(packaging_dir, 'tangent_dmg')
    pkg_dmg += [
        '--icon', os.path.join(tangent_dmg, 'volume.icns'),
        '--mkdir', '.background',
        '--copy',
            '{}/background.jpg:/.background/background.jpg'.format(tangent_dmg),
        '--copy', '{}/dsstore:/.DS_Store'.format(tangent_dmg),
    ]
""" + run)
compile(text, str(pipeline), "exec")
pipeline.write_text(text, encoding="utf-8")
print("Gave the signer's disk image Tangent's window")
PY
}

# Chromium's pkg-dmg makes a read-only image with `hdiutil makehybrid`. On
# macOS 27 that leaves Finder information on every entry, and a strict
# signature check then refuses the app in the image and every copy dragged out
# of it (tangent-chromium/packaging/clean-dmg-image.sh has the details). The
# transaction-local pkg-dmg gets one counted step that clears the uncompressed
# image, before it is compressed and long before it is signed and notarized.
# The same step gives the picture's record the volume's creation date.
install_dmg_cleaner() {
    local packaging_dir="$1"
    local source_root="$2"
    local cleaner="$source_root/tangent-chromium/packaging/clean-dmg-image.sh"
    local dater="$source_root/tangent-chromium/packaging/date-dmg-picture.py"
    [ -f "$cleaner" ] || { fail "disk image cleaner missing at $cleaner"; return 1; }
    [ -f "$dater" ] || { fail "disk image picture dating missing at $dater"; return 1; }
    [ -f "$packaging_dir/pkg-dmg" ] \
        || { fail "Chromium's pkg-dmg missing at $packaging_dir/pkg-dmg"; return 1; }
    mkdir -p "$packaging_dir/tangent_dmg" || return 1
    cp "$cleaner" "$packaging_dir/tangent_dmg/clean-image.sh" || return 1
    cp "$dater" "$packaging_dir/tangent_dmg/date-dmg-picture.py" || return 1
    python3 - "$packaging_dir/pkg-dmg" <<'PY' || return
import sys
from pathlib import Path

tool = Path(sys.argv[1])
text = tool.read_text(encoding="utf-8")
made = "    $uncompressedImage = $hybridImage;\n"
if text.count(made) != 1:
    raise SystemExit(
        f"ERROR: {tool} expected one uncompressed image line, found {text.count(made)}")
text = text.replace(made, """    # Tangent: makehybrid leaves Finder information on every entry.
    my($tangentCleaner);
    ($tangentCleaner = $0) =~ s{[^/]*$}{tangent_dmg/clean-image.sh};
    if(command('/bin/bash', $tangentCleaner, $hybridImage) != 0) {
      cleanupDie('clearing Finder information from the disk image failed');
    }

""" + made)
tool.write_text(text, encoding="utf-8")
print("Gave the signer's disk image tool Tangent's cleaning step")
PY
}

# The mounted disk image must hold what install_dmg_window asked for, byte for
# byte, with this volume's creation date in the picture's record: without it
# Finder shows no picture while another image of the same name is open. How Finder then draws
# the window is not something a script can see.
verify_dmg_window() {
    local mount="$1"
    local packaging_dir="$2"
    local window="$packaging_dir/tangent_dmg"
    cmp "$window/background.jpg" "$mount/.background/background.jpg" \
        || { fail "the disk image's picture is not the committed one"; return 1; }
    cp "$window/dsstore" "$window/dsstore.dated" \
        && python3 "$window/date-dmg-picture.py" "$window/dsstore.dated" "$mount" >/dev/null \
        || { fail "the disk image's window layout could not be dated"; return 1; }
    cmp "$window/dsstore.dated" "$mount/.DS_Store" \
        || { fail "the disk image's window layout is not the generated one"; return 1; }
    cmp "$window/volume.icns" "$mount/.VolumeIcon.icns" \
        || { fail "the disk image has no volume icon"; return 1; }
    [ "$(readlink "$mount/Applications")" = "/Applications" ] \
        || { fail "the disk image has no link named Applications"; return 1; }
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
    if [ -n "${TANGENT_NOTARY_KEYCHAIN:-}" ] && [ ! -f "$TANGENT_NOTARY_KEYCHAIN" ]; then
        fail "no notary keychain: TANGENT_NOTARY_KEYCHAIN names $TANGENT_NOTARY_KEYCHAIN, which is not a file."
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
        stable|nightly) ;;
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
    local channel="${2:-}"
    if [ "$channel" = "nightly" ]; then
        "$root/scripts/test-nightly.sh" || return $?
        return 0
    fi
    "$root/scripts/test-all.sh" --self-test || return $?
    "$root/scripts/test-all.sh" || return $?
}

# A Nightly's tests need nothing from the release build and run beside it. Both
# builds share one Chromium tree, so this returns once the test build is done.
# finish_release_test_gate says whether the tests passed, and nothing becomes a
# candidate before that. Stable still tests first and builds afterwards.
GATE_PID=""
GATE_DIR=""
start_release_test_gate() {
    local root="$1"
    local channel="${2:-}"
    if [ "$channel" != "nightly" ]; then
        run_release_test_gate "$root" "$channel"
        return
    fi
    GATE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/tangent-release-gate.XXXXXX")" || return 1
    echo "The tests run beside the release build. Their output: $GATE_DIR/log"
    # Its own process group, so stopping it also stops the browsers it started.
    set -m
    TANGENT_GATE_BUILT="$GATE_DIR/built" \
        run_release_test_gate "$root" "$channel" >"$GATE_DIR/log" 2>&1 &
    GATE_PID=$!
    set +m
    while [ ! -e "$GATE_DIR/built" ] && release_test_gate_runs; do
        sleep 1
    done
    [ -e "$GATE_DIR/built" ] || finish_release_test_gate
}

release_test_gate_runs() {
    [ -n "$GATE_PID" ] && jobs -pr | grep -qx "$GATE_PID"
}

finish_release_test_gate() {
    local code=0
    [ -n "$GATE_PID" ] || return 0
    wait "$GATE_PID" || code=$?
    GATE_PID=""
    cat "$GATE_DIR/log"
    rm -rf -- "$GATE_DIR"
    [ "$code" -eq 0 ] || fail "the release tests failed ($code)"
    return "$code"
}

# Ends early when the tests have already failed.
check_release_test_gate() {
    [ -z "$GATE_PID" ] || release_test_gate_runs || finish_release_test_gate
}

stop_release_test_gate() {
    [ -n "$GATE_PID" ] || return 0
    kill -TERM -- "-$GATE_PID" 2>/dev/null || true
    wait "$GATE_PID" 2>/dev/null || true
    GATE_PID=""
    echo "Stopped the release tests. Their output is in $GATE_DIR/log" >&2
}

release_test_receipt() {
    if [ "$1" = "nightly" ]; then
        echo "scripts/test-nightly.sh passed"
    else
        echo "scripts/test-all.sh passed"
    fi
}

# Writes the build settings of one release build. scripts/release-args.gn is
# the shared part. A Nightly adds one line: its compiler warnings are printed
# and do not stop the build. With mac_deployment_target at 14.0, Chromium and
# WebRTC call functions that Apple deprecated in macOS 14 (Chromium itself
# compiles for 13), and those warnings are in code Tangent does not own. The
# compiled code is the same either way. Stable keeps warnings as errors, and
# the candidate's receipt names which of the two applied.
write_release_args() {
    local source_root="$1" args_file="$2" gn_arch="$3" channel="$4"
    cp "$source_root/scripts/release-args.gn" "$args_file" || return 1
    printf '\ntarget_cpu = "%s"\n' "$gn_arch" >>"$args_file" || return 1
    if [ "$(release_warning_receipt "$channel")" = "printed" ]; then
        printf 'treat_warnings_as_errors = false\n' >>"$args_file" || return 1
    fi
}

release_warning_receipt() {
    if [ "$1" = "nightly" ]; then
        echo "printed"
    else
        echo "stop the build"
    fi
}

check_gateway_preconditions() {
    local root="$1"
    # Every checkout builds in one shared tree (scripts/lib/chromium_tree.py),
    # which need not be inside this one.
    local chromium_src="${2:-$root/chromium/src}"
    [ -d "$chromium_src" ] \
        || { fail "Chromium checkout missing at $chromium_src"; return 1; }
    [ -x "$root/scripts/test-nightly.sh" ] \
        || { fail "Nightly test gateway missing at $root/scripts/test-nightly.sh"; return 1; }
    [ -f "$root/tangent-chromium/branding/dmg/background.jpg" ] \
        || { fail "disk image picture missing at $root/tangent-chromium/branding/dmg/background.jpg"; return 1; }
    [ -f "$root/tangent-chromium/packaging/clean-dmg-image.sh" ] \
        || { fail "disk image cleaner missing at $root/tangent-chromium/packaging/clean-dmg-image.sh"; return 1; }
    [ -f "$root/tangent-chromium/packaging/date-dmg-picture.py" ] \
        || { fail "disk image picture dating missing at $root/tangent-chromium/packaging/date-dmg-picture.py"; return 1; }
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
    cat >"$fake_source/scripts/test-nightly.sh" <<'SH'
#!/bin/bash
if [ -f "$(dirname "$0")/reject-nightly" ]; then
    echo "NIGHTLY TESTS REJECTED" >&2
    exit 42
fi
printf 'test-nightly called\n' >>"$TANGENT_PACKAGE_SELF_TEST_LOG"
SH
    chmod +x "$fake_source/scripts/test-nightly.sh"
    mkdir -p "$fake_source/tangent-chromium/branding/dmg"
    printf 'picture' >"$fake_source/tangent-chromium/branding/dmg/background.jpg"
    mkdir -p "$fake_source/tangent-chromium/packaging"
    cp "$SCRIPT_DIR/../tangent-chromium/packaging/clean-dmg-image.sh" \
        "$SCRIPT_DIR/../tangent-chromium/packaging/date-dmg-picture.py" \
        "$fake_source/tangent-chromium/packaging/"
    mkdir -p "$fake_source/sync/browser/src"
    printf '%s\n' 'pub const SERVICE: &str = "https://sync.example";' \
        >"$fake_source/sync/browser/src/lib.rs"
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

    : >"$test_gate_log"
    TANGENT_PACKAGE_SELF_TEST_LOG="$test_gate_log" \
        run_release_test_gate "$fake_source" nightly
    printf '%s\n' "test-nightly called" >"$test_root/expected-nightly-gate.log"
    cmp "$test_root/expected-nightly-gate.log" "$test_gate_log" \
        || fail "self-test: a Nightly did not run exactly the Nightly test gate"
    touch "$fake_source/scripts/reject-nightly"
    if TANGENT_PACKAGE_SELF_TEST_LOG="$test_gate_log" \
        run_release_test_gate "$fake_source" nightly \
        2>"$test_root/nightly-gate.err"; then
        fail "self-test: release gateway accepted a failing Nightly test run"
        return 1
    fi
    grep -F "NIGHTLY TESTS REJECTED" "$test_root/nightly-gate.err" >/dev/null \
        || fail "self-test: Nightly test failure did not reach the gateway"
    rm "$fake_source/scripts/reject-nightly"

    # Beside the release build: the gate goes on after its own build, a failure
    # still arrives, and stopping it leaves nothing running.
    cat >"$fake_source/scripts/test-nightly.sh" <<'SH'
#!/bin/bash
[ ! -f "$(dirname "$0")/reject-build" ] || { echo "TEST BUILD REJECTED" >&2; exit 43; }
touch "$TANGENT_GATE_BUILT"
if [ -f "$(dirname "$0")/hang" ]; then
    sleep 300 &
    echo $! >"$(dirname "$0")/hanging"
    wait
fi
# Still at work until the self-test has looked. Gives up after 30 seconds.
for _ in $(seq 300); do
    [ -f "$(dirname "$0")/hold" ] || break
    sleep 0.1
done
[ ! -f "$(dirname "$0")/reject-nightly" ] || { echo "NIGHTLY TESTS REJECTED" >&2; exit 42; }
echo "NIGHTLY TESTS PASSED"
SH
    touch "$fake_source/scripts/hold"
    start_release_test_gate "$fake_source" nightly >/dev/null
    release_test_gate_runs \
        || fail "self-test: the release build waited for the Nightly tests"
    rm "$fake_source/scripts/hold"
    finish_release_test_gate >"$test_root/beside.log" \
        && grep -Fx "NIGHTLY TESTS PASSED" "$test_root/beside.log" >/dev/null \
        || { fail "self-test: passing tests beside the build did not count"; return 1; }
    touch "$fake_source/scripts/reject-nightly"
    start_release_test_gate "$fake_source" nightly >/dev/null
    if finish_release_test_gate >"$test_root/beside.err" 2>&1; then
        fail "self-test: a candidate survived failing tests beside its build"
        return 1
    fi
    grep -F "NIGHTLY TESTS REJECTED" "$test_root/beside.err" >/dev/null \
        || fail "self-test: a failure beside the build was not shown"
    rm "$fake_source/scripts/reject-nightly"
    touch "$fake_source/scripts/reject-build"
    if start_release_test_gate "$fake_source" nightly >"$test_root/beside.err" 2>&1; then
        fail "self-test: the release build started after a failed test build"
        return 1
    fi
    rm "$fake_source/scripts/reject-build"
    touch "$fake_source/scripts/hang"
    start_release_test_gate "$fake_source" nightly >/dev/null
    while [ ! -s "$fake_source/scripts/hanging" ]; do sleep 0.1; done
    stop_release_test_gate 2>/dev/null
    if kill -0 "$(cat "$fake_source/scripts/hanging")" 2>/dev/null; then
        fail "self-test: stopping the tests left one running"
        return 1
    fi
    rm "$fake_source/scripts/hang"
    [ "$(release_test_receipt nightly)" = "scripts/test-nightly.sh passed" ] \
        && [ "$(release_test_receipt stable)" = "scripts/test-all.sh passed" ] \
        || fail "self-test: the receipt does not name the test gate that ran"

    local args_channel
    for args_channel in stable nightly; do
        write_release_args "$fake_source" "$test_root/args-$args_channel.gn" \
            arm64 "$args_channel" \
            || fail "self-test: build settings for $args_channel were not written"
        grep -Fx 'target_cpu = "arm64"' "$test_root/args-$args_channel.gn" >/dev/null \
            || fail "self-test: build settings for $args_channel lack the architecture"
        # Every release raises the version, and a changed setting recompiles
        # all of Chromium.
        if grep '^tangent_release_version' "$test_root/args-$args_channel.gn" >/dev/null; then
            fail "self-test: build settings for $args_channel hold a version"
            return 1
        fi
    done
    if grep -F "treat_warnings_as_errors" "$test_root/args-stable.gn" >/dev/null; then
        fail "self-test: a Stable build would ignore compiler warnings"
        return 1
    fi
    grep -Fx "treat_warnings_as_errors = false" "$test_root/args-nightly.gn" >/dev/null \
        || fail "self-test: a Nightly build would still stop at a compiler warning"
    [ "$(release_warning_receipt stable)" = "stop the build" ] \
        && [ "$(release_warning_receipt nightly)" = "printed" ] \
        || fail "self-test: the receipt does not say how warnings were treated"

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
    if (
        TANGENT_SIGNING_IDENTITY=x TANGENT_NOTARY_KEYCHAIN_PROFILE=x
        TANGENT_NOTARY_KEYCHAIN="$test_root/no.keychain-db"
        require_signing_authority "$fake_source"
    ) 2>"$test_root/signing.err"; then
        fail "self-test: a missing notary keychain did not stop at signing"
        return 1
    fi
    grep -F "no notary keychain" "$test_root/signing.err" >/dev/null \
        || fail "self-test: signing failure did not name the notary keychain"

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
    select_channel stable
    select_channel nightly

    select_sync_origin "$fake_source" "https://sync.example"
    select_sync_origin "$fake_source" "none"
    local bad_origin
    for bad_origin in "" "https://sync.exmple" "http://127.0.0.1:53613"; do
        if select_sync_origin "$fake_source" "$bad_origin" \
            2>"$test_root/sync-origin.err"; then
            fail "self-test: sync server '$bad_origin' was accepted"
            return 1
        fi
    done
    grep -F "would have no sync" "$test_root/sync-origin.err" >/dev/null \
        || fail "self-test: a wrong sync server did not say what it would ship"

    local deps="$test_root/deps"
    mkdir -p "$deps"
    printf '%s\n' "lib: src/lib.rs" "# env-dep:TANGENT_BUILD_NUMBER=2041" \
        "# env-dep:TANGENT_LOCAL_LAB" \
        "# env-dep:TANGENT_SYNC_ORIGIN=https://sync.example" >"$deps/tangent_ui.d"
    printf '%s\n' "lib: src/lib.rs" "# env-dep:TANGENT_BUILD_NUMBER=2041" \
        >"$deps/tangent_sync_chromium-0123.d"
    verify_compiled_settings "$deps" 2041 "https://sync.example" >/dev/null
    local settings_case
    for settings_case in "2042 https://sync.example" "2041 none" \
        "2041 https://sync.other"; do
        # shellcheck disable=SC2086
        if verify_compiled_settings "$deps" $settings_case \
            >/dev/null 2>"$test_root/settings.err"; then
            fail "self-test: compiled settings passed as '$settings_case'"
            return 1
        fi
    done
    printf '%s\n' "# env-dep:TANGENT_LOCAL_LAB=1" >>"$deps/tangent_ui.d"
    if verify_compiled_settings "$deps" 2041 "https://sync.example" \
        >/dev/null 2>"$test_root/settings.err"; then
        fail "self-test: a library compiled for the lab passed"
        return 1
    fi
    grep -F "TANGENT_LOCAL_LAB" "$test_root/settings.err" >/dev/null \
        || fail "self-test: the lab setting was not named"
    printf '%s\n' "lib: src/lib.rs" "# env-dep:TANGENT_BUILD_NUMBER=7" \
        >"$deps/tangent_sync_chromium-4567.d"
    touch -t 203001010000 "$deps/tangent_sync_chromium-4567.d"
    sed -i.bak '/TANGENT_LOCAL_LAB=1/d' "$deps/tangent_ui.d"
    if verify_compiled_settings "$deps" 2041 "https://sync.example" \
        >/dev/null 2>"$test_root/settings.err"; then
        fail "self-test: sync compiled as another build passed"
        return 1
    fi

    local identity
    identity="$(channel_identity "$PIPELINE_ROOT" stable | tr '\n' '|')"
    [ "$identity" = "place.tangent.browser|Tangent|Tangent|0|" ] \
        || fail "self-test: Stable's identity is $identity"
    identity="$(channel_identity "$PIPELINE_ROOT" nightly | tr '\n' '|')"
    [ "$identity" = "place.tangent.browser.nightly|Tangent Nightly|Tangent Nightly|1|" ] \
        || fail "self-test: Nightly's identity is $identity"
    if channel_identity "$PIPELINE_ROOT" beta >/dev/null 2>&1; then
        fail "self-test: a channel without an identity got one"
        return 1
    fi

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
        "    run_spctl_assess = True" \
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
    printf '%s\n' "def customize(app_plist, dist):" "    if dist:" \
        "        if dist.channel_customize:" \
        "            app_plist[_KS_PRODUCT_ID] += '.' + dist.channel" \
        >"$fake_packaging/signing/modification.py"
    local stable_icons nightly_icons
    stable_icons="$(channel_icon_dir "$fake_source" stable 0)"
    nightly_icons="$(channel_icon_dir "$fake_source" nightly 1)"
    local fake_mac="$fake_source/tangent-chromium/branding/theme/tangent/mac"
    mkdir -p "$fake_mac/nightly"
    printf 'art' >"$fake_mac/Assets.car"
    printf 'icon' >"$fake_mac/app.icns"
    printf 'night sky' >"$fake_mac/nightly/Assets.car"
    printf 'crescent' >"$fake_mac/nightly/app.icns"
    cp -R "$fake_packaging" "$test_root/packaging-nightly"
    cp -R "$fake_packaging" "$test_root/packaging-upgraded"
    install_signing_config "$fake_packaging" "$fake_source" stable 0 \
        "$stable_icons"
    grep -F "if _KS_PRODUCT_ID in app_plist:" \
        "$fake_packaging/signing/modification.py" >/dev/null \
        || fail "self-test: the signer still needs Keystone to rename a channel"
    [ ! -e "$fake_packaging/Assets_stable.car" ] \
        || fail "self-test: Stable was given a renamed channel's icon"
    install_signing_config "$test_root/packaging-nightly" "$fake_source" \
        nightly 1 "$nightly_icons" >/dev/null
    cmp "$fake_mac/nightly/app.icns" \
        "$test_root/packaging-nightly/app_nightly.icns" \
        && cmp "$fake_mac/nightly/Assets.car" \
            "$test_root/packaging-nightly/Assets_nightly.car" \
        || fail "self-test: Nightly did not get the icon its signer asks for"
    local fake_app="$test_root/Tangent Nightly.app"
    local fake_alerts="$fake_app/Contents/Frameworks/Tangent Framework.framework/Helpers/Tangent Helper (Alerts).app"
    local bundle name
    for bundle in "$fake_app" "$fake_alerts"; do
        mkdir -p "$bundle/Contents/Resources"
        cp "$fake_mac/nightly/"* "$bundle/Contents/Resources/"
    done
    verify_app_icons "$fake_app" "$nightly_icons" || return 1
    for bundle in "$fake_app" "$fake_alerts"; do
        for name in app.icns Assets.car; do
            cp "$stable_icons/$name" "$bundle/Contents/Resources/$name"
            if verify_app_icons "$fake_app" "$nightly_icons" >/dev/null 2>&1; then
                fail "self-test: Stable's $name in $bundle was accepted for Nightly"
                return 1
            fi
            cp "$nightly_icons/$name" "$bundle/Contents/Resources/$name"
        done
    done
    echo "def customize(app_plist, dist): pass" \
        >"$test_root/packaging-upgraded/signing/modification.py"
    if install_signing_config "$test_root/packaging-upgraded" "$fake_source" \
        nightly 1 "$nightly_icons" >/dev/null 2>"$test_root/keystone.err"; then
        fail "self-test: a signer without the known Keystone line was accepted"
        return 1
    fi
    grep -F "expected one Keystone product line" "$test_root/keystone.err" \
        >/dev/null || fail "self-test: a changed signer was not named"
    grep -F "SELF_TEST_SOURCE_ROOT_SIGNING_CONFIG" \
        "$fake_packaging/signing/tangent_config.py" >/dev/null \
        || fail "self-test: signer installation ignored --source-root"

    local fake_chromium="$test_root/window-chromium"
    mkdir -p "$fake_chromium/chrome/installer/mac" \
        "$fake_chromium/third_party/ds_store" \
        "$fake_source/tangent-chromium/branding/dmg"
    printf 'picture' >"$fake_source/tangent-chromium/branding/dmg/background.jpg"
    cat >"$fake_chromium/chrome/installer/mac/generate_dsstore.py" <<'PY'
import json, sys
json.dump({"args": sys.argv[1:-1], " ": {"Iloc": [464, 172]}},
          open(sys.argv[-1], "w"))
PY
    cat >"$fake_chromium/third_party/ds_store/ds_store.py" <<'PY'
import json
class DSStore(dict):
    @classmethod
    def open(cls, path, mode):
        store = cls(json.load(open(path)))
        store.path = path
        return store
    def __missing__(self, key):
        self[key] = {}
        return self[key]
    def __enter__(self):
        return self
    def __exit__(self, *error):
        json.dump(self, open(self.path, "w"))
PY
    printf '%s\n' "import os" "def _package_dmg(packaging_dir, pkg_dmg, commands):" \
        "    pkg_dmg += ['--symlink', '/Applications:/ ']" \
        "    commands.run_command(pkg_dmg)" \
        >"$fake_packaging/signing/pipeline.py"
    cp "$fake_packaging/signing/pipeline.py" "$test_root/pipeline.stock"
    install_dmg_window "$fake_packaging" "$fake_source" "$fake_chromium" \
        "$nightly_icons" "Tangent Nightly" >/dev/null \
        || fail "self-test: the disk image window was not installed"
    python3 - "$fake_packaging" <<'PY' || fail "self-test: the disk image window is not what the layout asks for"
import json, sys
from pathlib import Path
packaging = Path(sys.argv[1])
store = json.loads((packaging / "tangent_dmg/dsstore").read_text())
args = store["args"]
def value(name):
    return args[args.index(name) + 1]
assert value("--volume-name") == "Tangent Nightly", args
assert value("--app-name") == "Tangent Nightly.app", args
assert value("--background-image") == "/.background/background.jpg", args
assert store["Applications"]["Iloc"] == [464, 172], store
assert (packaging / "tangent_dmg/background.jpg").read_text() == "picture"
assert (packaging / "tangent_dmg/volume.icns").read_text() == "crescent"
calls = []
class Commands:
    def run_command(self, command):
        calls.append(list(command))
scope = {}
exec((packaging / "signing/pipeline.py").read_text(), scope)
scope["_package_dmg"](str(packaging), [], Commands())
(command,) = calls
window = str(packaging / "tangent_dmg")
assert command[:2] == ["--symlink", "/Applications:/Applications"], command
assert command[2:] == [
    "--icon", window + "/volume.icns",
    "--mkdir", ".background",
    "--copy", window + "/background.jpg:/.background/background.jpg",
    "--copy", window + "/dsstore:/.DS_Store",
], command
PY
    local fake_mount="$test_root/window-mount"
    mkdir -p "$fake_mount/.background"
    cp "$fake_packaging/tangent_dmg/background.jpg" "$fake_mount/.background/background.jpg"
    cp "$fake_packaging/tangent_dmg/volume.icns" "$fake_mount/.VolumeIcon.icns"
    ln -s /Applications "$fake_mount/Applications"
    # From here on the layout holds a picture record as Chromium's generator
    # writes it, between bytes that must not move: the volume "Clean", with the
    # generator's fixed date.
    python3 - "$fake_packaging/tangent_dmg/dsstore" <<'PY'
import struct
import sys
fixed = 3040578600
record = (
    struct.pack(">4shhh28pI2shI64pII4s4shhI2s10s", b"", 0, 2, 0, b"Clean", fixed,
                b"H+", 5, 0, b"background.jpg", 0, fixed, b"", b"", -1, -1, 0, b"", b"")
    + struct.pack(">hhQhhQ", 16, 8, fixed << 16, 17, 8, fixed << 16))
open(sys.argv[1], "wb").write(b"before" + record + b"after")
PY
    cp "$fake_packaging/tangent_dmg/dsstore" "$test_root/layout"
    cp "$test_root/layout" "$fake_mount/.DS_Store"
    install -m 644 "$SCRIPT_DIR/../tangent-chromium/packaging/date-dmg-picture.py" \
        "$fake_packaging/tangent_dmg/date-dmg-picture.py"
    if verify_dmg_window "$fake_mount" "$fake_packaging" >/dev/null 2>&1; then
        fail "self-test: a disk image whose picture names no volume was accepted"
        return 1
    fi
    python3 "$fake_packaging/tangent_dmg/date-dmg-picture.py" \
        "$fake_mount/.DS_Store" "$fake_mount" >/dev/null \
        || { fail "self-test: the picture's record was not dated"; return 1; }
    verify_dmg_window "$fake_mount" "$fake_packaging" \
        || fail "self-test: a complete disk image window was refused"
    local window_part
    for window_part in .background/background.jpg .DS_Store .VolumeIcon.icns Applications; do
        mv "$fake_mount/$window_part" "$test_root/window-part"
        if verify_dmg_window "$fake_mount" "$fake_packaging" >/dev/null 2>&1; then
            fail "self-test: a disk image without $window_part was accepted"
            return 1
        fi
        mv "$test_root/window-part" "$fake_mount/$window_part"
    done
    printf 'other' >"$fake_mount/.background/background.jpg"
    if verify_dmg_window "$fake_mount" "$fake_packaging" >/dev/null 2>&1; then
        fail "self-test: a disk image with another picture was accepted"
        return 1
    fi
    cp "$test_root/pipeline.stock" "$fake_packaging/signing/pipeline.py"
    printf '%s\n' "    commands.run_command(pkg_dmg)" >>"$fake_packaging/signing/pipeline.py"
    if install_dmg_window "$fake_packaging" "$fake_source" "$fake_chromium" \
        "$stable_icons" "Tangent" >/dev/null 2>"$test_root/window.err"; then
        fail "self-test: a signer with a changed disk image step was accepted"
        return 1
    fi
    grep -F "expected one pkg-dmg run line" "$test_root/window.err" >/dev/null \
        || fail "self-test: a changed disk image step was not named"
    rm "$fake_source/tangent-chromium/branding/dmg/background.jpg"
    if install_dmg_window "$fake_packaging" "$fake_source" "$fake_chromium" \
        "$stable_icons" "Tangent" >/dev/null 2>&1; then
        fail "self-test: a disk image without its picture was accepted"
        return 1
    fi
    if check_gateway_preconditions "$fake_source" >/dev/null 2>&1; then
        fail "self-test: the gateway would build before noticing the missing picture"
        return 1
    fi
    printf 'picture' >"$fake_source/tangent-chromium/branding/dmg/background.jpg"
    check_gateway_preconditions "$fake_source" \
        || fail "self-test: the gateway refuses a source tree that has the picture"

    # The cleaning step. The stand-in for pkg-dmg runs the patched lines the
    # way Chromium's tool would: makehybrid, then whatever stands before the
    # "uncompressed image" line.
    local fake_tool="$fake_packaging/pkg-dmg"
    cat >"$fake_tool" <<'PERL'
#!/usr/bin/perl
use strict;
use warnings;
sub command(@) { return system(@_); }
sub cleanupDie($) { print STDERR "pkg-dmg: $_[0]\n"; exit(1); }
my($source, $hybridImage, $uncompressedImage) = @ARGV;
if(command('hdiutil', 'makehybrid', '-quiet', '-hfs', '-hfs-volume-name',
 'Clean', '-ov', $source, '-o', $hybridImage) != 0) {
  cleanupDie('hdiutil makehybrid failed');
}
    $uncompressedImage = $hybridImage;
PERL
    chmod +x "$fake_tool"
    cp "$fake_tool" "$test_root/pkg-dmg.stock"
    install_dmg_cleaner "$fake_packaging" "$fake_source" >/dev/null \
        || { fail "self-test: the disk image cleaning step was not installed"; return 1; }
    cmp "$fake_packaging/tangent_dmg/clean-image.sh" \
        "$SCRIPT_DIR/../tangent-chromium/packaging/clean-dmg-image.sh" \
        || { fail "self-test: the installed cleaner is not the committed one"; return 1; }
    # An entry marked on purpose, so the test does not depend on which macOS
    # wrote the image: an unset icon position on a file, a folder and a link,
    # and the "has its own icon" flag on the volume's own folder.
    local clean_root="$test_root/clean-root"
    local clean_image="$test_root/clean.dmg"
    local clean_mount="$test_root/clean-mount"
    local position="00000000000000000000FFFFFFFF000000000000000000000000000000000000"
    local own_icon="0000000000000000040000000000000000000000000000000000000000000000"
    mkdir -p "$clean_root/Folder" "$clean_mount"
    printf 'content' >"$clean_root/Folder/file"
    cp "$test_root/layout" "$clean_root/.DS_Store"
    ln -s Folder "$clean_root/link"
    xattr -wx com.apple.FinderInfo "$position" "$clean_root/Folder/file"
    xattr -wx com.apple.FinderInfo "$position" "$clean_root/Folder"
    xattr -wx com.apple.FinderInfo "$own_icon" "$clean_root"
    "$fake_tool" "$clean_root" "$clean_image" >"$test_root/clean.out" 2>"$test_root/clean.err" \
        || { fail "self-test: the cleaning step failed: $(cat "$test_root/clean.err")"; return 1; }
    grep -E '^Removed Finder information from [1-9][0-9]* entries' \
        "$test_root/clean.out" >/dev/null \
        || { fail "self-test: the cleaning step found nothing to clear in a marked image"; return 1; }
    hdiutil attach -readonly -nobrowse -noverify -mountpoint "$clean_mount" \
        "$clean_image" >/dev/null 2>&1 \
        || { fail "self-test: the cleaned disk image does not mount"; return 1; }
    local clean_marks clean_volume clean_content clean_link clean_date
    clean_date="$(python3 - "$test_root/layout" "$clean_mount" <<'PY' 2>&1 || true
import os
import struct
import sys
made = open(sys.argv[1], "rb").read()
found = open(sys.argv[2] + "/.DS_Store", "rb").read()
born = int(os.stat(sys.argv[2]).st_birthtime) + 2082844800
exact = made.index(struct.pack(">hh", 16, 8)) + 4
want = bytearray(made)
want[6 + 38:6 + 42] = struct.pack(">I", born)
want[exact:exact + 8] = struct.pack(">Q", born << 16)
print("dated" if found == want and found != made else "wrong")
PY
)"
    clean_marks="$(find "$clean_mount" -mindepth 1 -exec xattr -s {} + 2>/dev/null \
        | grep -c 'com.apple.FinderInfo' || true)"
    clean_volume="$(xattr -px com.apple.FinderInfo "$clean_mount" 2>/dev/null \
        | head -1 | cut -c25-29 || true)"
    clean_content="$(cat "$clean_mount/Folder/file" 2>/dev/null || true)"
    clean_link="$(readlink "$clean_mount/link" 2>/dev/null || true)"
    hdiutil detach "$clean_mount" >/dev/null 2>&1 \
        || hdiutil detach "$clean_mount" -force >/dev/null 2>&1 || true
    [ "$clean_date" = "dated" ] \
        || { fail "self-test: the picture's record does not name the disk image's volume: $clean_date"; return 1; }
    [ "$clean_marks" = "0" ] \
        || { fail "self-test: $clean_marks entries of a cleaned disk image keep Finder information"; return 1; }
    [ "$clean_volume" = "04 00" ] \
        || { fail "self-test: cleaning took the volume's own icon flag away"; return 1; }
    [ "$clean_content" = "content" ] && [ "$clean_link" = "Folder" ] \
        || { fail "self-test: cleaning changed what the disk image holds"; return 1; }
    printf 'no picture' >"$clean_root/.DS_Store"
    if "$fake_tool" "$clean_root" "$clean_image" >/dev/null 2>"$test_root/clean.err"; then
        fail "self-test: a disk image whose layout has no picture record was accepted"
        return 1
    fi
    grep -F "volume date of its picture" "$test_root/clean.err" >/dev/null \
        || fail "self-test: a layout without a picture record was not named"
    cp "$test_root/pkg-dmg.stock" "$fake_tool"
    printf '%s\n' '    $uncompressedImage = $hybridImage;' >>"$fake_tool"
    if install_dmg_cleaner "$fake_packaging" "$fake_source" >/dev/null 2>"$test_root/cleaner.err"; then
        fail "self-test: a changed disk image tool was accepted"
        return 1
    fi
    grep -F "expected one uncompressed image line" "$test_root/cleaner.err" >/dev/null \
        || fail "self-test: a changed disk image tool was not named"
    rm "$fake_source/tangent-chromium/packaging/clean-dmg-image.sh"
    if check_gateway_preconditions "$fake_source" >/dev/null 2>&1; then
        fail "self-test: the gateway would build before noticing the missing cleaner"
        return 1
    fi
    cp "$SCRIPT_DIR/../tangent-chromium/packaging/clean-dmg-image.sh" \
        "$SCRIPT_DIR/../tangent-chromium/packaging/date-dmg-picture.py" \
        "$fake_source/tangent-chromium/packaging/"
    grep -F "TangentCodeSignConfig" \
        "$fake_packaging/signing/config_factory.py" >/dev/null \
        || fail "self-test: signer factory did not select Tangent config"
    if (
        unset TANGENT_RELEASE_VERSION TANGENT_RELEASE_BUNDLE_VERSION
        export TANGENT_RELEASE_CHANNEL=stable
        PYTHONPATH="$fake_python" python3 -c \
            'from signing.tangent_config import TangentCodeSignConfig; TangentCodeSignConfig()'
    ) 2>"$test_root/config.err"; then
        fail "self-test: signing config accepted a missing authoritative version"
        return 1
    fi
    grep -F "scripts/tangent-version.py" "$test_root/config.err" >/dev/null \
        || fail "self-test: signing config failure did not name version authority"
    if (
        unset TANGENT_RELEASE_CHANNEL
        TANGENT_RELEASE_VERSION=1.2.3 TANGENT_RELEASE_BUNDLE_VERSION=2041 \
        PYTHONPATH="$fake_python" python3 -c \
            'from signing.tangent_config import TangentCodeSignConfig; TangentCodeSignConfig()'
    ) 2>"$test_root/config-channel.err"; then
        fail "self-test: signing config guessed a channel"
        return 1
    fi
    grep -F "TANGENT_RELEASE_CHANNEL" "$test_root/config-channel.err" >/dev/null \
        || fail "self-test: signing config failure did not name the channel"
    local signed_name_version
    signed_name_version="$(
        TANGENT_RELEASE_VERSION=1.2.3 \
        TANGENT_RELEASE_BUNDLE_VERSION=2041 \
        TANGENT_RELEASE_CHANNEL=stable \
        PYTHONPATH="$fake_python" python3 -c \
            'from signing.tangent_config import TangentCodeSignConfig
config = TangentCodeSignConfig()
dist, = config.distributions
assert dist.product_dirname == "Tangent"
assert config.run_spctl_assess is False, "the signer would ask Gatekeeper before notarizing"
assert not getattr(dist, "channel_customize", False)
print(config.version)'
    )"
    TANGENT_RELEASE_VERSION=1.2.3 TANGENT_RELEASE_BUNDLE_VERSION=2041 \
        TANGENT_RELEASE_CHANNEL=nightly PYTHONPATH="$fake_python" python3 -c \
        'from signing.tangent_config import TangentCodeSignConfig
dist, = TangentCodeSignConfig().distributions
assert (dist.channel, dist.app_name_fragment, dist.product_dirname,
        dist.channel_customize) == ("nightly", "Nightly", "Tangent Nightly", True)' \
        || fail "self-test: signing config does not rename Nightly"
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

stable = {"CFBundleIdentifier": "place.tangent.browser", "CrProductDirName": "Tangent",
          "CFBundleName": "Tangent", "CFBundleExecutable": "Tangent"}
nightly = {"CFBundleIdentifier": "place.tangent.browser.nightly",
           "CrProductDirName": "Tangent Nightly", "CFBundleName": "Tangent Nightly",
           "CFBundleExecutable": "Tangent Nightly"}
for name, info in (
    ("stable", stable),
    ("nightly", nightly),
    ("implicit", {key: value for key, value in stable.items() if key != "CrProductDirName"}),
    ("renamed", dict(stable, CrProductDirName="Tangent 2")),
    ("foreign", dict(stable, CFBundleIdentifier="org.chromium.Chromium")),
    ("halfway", dict(nightly, CFBundleExecutable="Tangent")),
    ("shared", dict(nightly, CrProductDirName="Tangent")),
):
    contents = Path(sys.argv[1]) / name / "Contents"
    contents.mkdir(parents=True)
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
PY
    verify_channel_identity "$test_root/stable" "$branding" "$signature" \
        place.tangent.browser Tangent Tangent
    verify_channel_identity "$test_root/nightly" "$branding" "$signature" \
        place.tangent.browser.nightly "Tangent Nightly" "Tangent Nightly"
    local invalid_profile
    for invalid_profile in implicit renamed foreign nightly; do
        if verify_channel_identity "$test_root/$invalid_profile" "$branding" \
            "$signature" place.tangent.browser Tangent Tangent 2>/dev/null; then
            fail "self-test: accepted $invalid_profile as Stable"
            return 1
        fi
    done
    for invalid_profile in halfway shared stable; do
        if verify_channel_identity "$test_root/$invalid_profile" "$branding" \
            "$signature" place.tangent.browser.nightly "Tangent Nightly" \
            "Tangent Nightly" 2>/dev/null; then
            fail "self-test: accepted $invalid_profile as Nightly"
            return 1
        fi
    done
    if verify_channel_identity "$test_root/stable" "$branding" \
        "TeamIdentifier=WRONG" place.tangent.browser Tangent Tangent 2>/dev/null; then
        fail "self-test: accepted an unexpected signing team"
        return 1
    fi
    prepare_channel_identity "$test_root/stable" place.tangent.browser.nightly
    python3 - "$test_root/stable/Contents/Info.plist" <<'PY'
import plistlib
import sys
info = plistlib.loads(open(sys.argv[1], "rb").read())
assert info["CFBundleIdentifier"] == "place.tangent.browser.nightly", info
assert info["CrProductDirName"] == "Tangent", info
PY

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
    echo "  - each channel's profile directory, bundle identifier, name and signing team are checked"
    echo "  - a Nightly runs the Nightly test gate, and its failure blocks a candidate"
    echo "  - Nightly is renamed by a signer that no longer needs Keystone, and gets its icon"
    echo "  - only the release sync server or 'none' is accepted, and the compiler's record must agree"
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
select_sync_origin "$SOURCE_ROOT" "$SYNC_ORIGIN"
# Both are compiled into the UI library. Only the choice made on the
# command line may reach it, never what the shell happened to export. A lab
# server is not part of a release.
unset TANGENT_LOCAL_LAB TANGENT_SYNC_ORIGIN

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

# shellcheck source=scripts/lib/chromium-tree.sh
source "$SOURCE_ROOT/scripts/lib/chromium-tree.sh"
tangent_chromium_tree "$SOURCE_ROOT"
check_gateway_preconditions "$SOURCE_ROOT" "$CHROMIUM_SRC"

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
    echo "==> $(date +%H:%M:%S) Gate: operator-supplied Sparkle framework (before the build)"
    python3 "$STAGE_SPARKLE" check-framework \
        --framework "$TANGENT_SPARKLE_FRAMEWORK" \
        --sha256 "$TANGENT_SPARKLE_FRAMEWORK_SHA256" --arch "$ARCH"
    SPARKLE_ENABLED=1
fi

echo "==> $(date +%H:%M:%S) Gate: built-tree branding and version authorities"
run_source_authority_gates "$SOURCE_ROOT" "$CHANNEL" "$SHIPPED_VERSION" \
    "$SHIPPED_BUILD"
VERSION="$(python3 "$SOURCE_ROOT/scripts/tangent-version.py")"
BUNDLE_VERSION="$(
    python3 "$SOURCE_ROOT/scripts/tangent-version.py" --bundle-version
)"
{
    IFS= read -r CHANNEL_BUNDLE_ID || true
    IFS= read -r CHANNEL_APP_NAME || true
    IFS= read -r CHANNEL_PRODUCT_DIRNAME || true
    IFS= read -r CHANNEL_RENAMED || true
} < <(channel_identity "$SOURCE_ROOT" "$CHANNEL")
[ -n "${CHANNEL_RENAMED:-}" ] \
    || { fail "tangent_config.py does not say what the $CHANNEL app is"; exit 1; }
echo "Channel $CHANNEL: $CHANNEL_APP_NAME.app, $CHANNEL_BUNDLE_ID, profile directory '$CHANNEL_PRODUCT_DIRNAME'"

echo "==> $(date +%H:%M:%S) Gate: committed source authority"
require_clean_revision "$SOURCE_ROOT" "source tree"
if [ "$PIPELINE_ROOT" != "$SOURCE_ROOT" ]; then
    require_clean_revision "$PIPELINE_ROOT" "pipeline tree"
fi

echo "==> $(date +%H:%M:%S) Gate: captured Chromium wiring"
python3 "$SOURCE_ROOT/scripts/check-wiring-complete.py"

if pgrep -f "$CHROMIUM_SRC/out/.*/.*\\.app/Contents/MacOS/" \
    >/dev/null 2>&1; then
    fail "a Tangent/Chromium process from this source tree is running. Rebuilding or re-signing the UI dylib it has mapped would crash it (SIGBUS)."
    exit 1
fi

echo "==> $(date +%H:%M:%S) Gate: complete repository test pyramid"
trap stop_release_test_gate EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
start_release_test_gate "$SOURCE_ROOT" "$CHANNEL"

OUT_REL="out/TangentRelease-$GN_ARCH"
OUT_DIR="$CHROMIUM_SRC/$OUT_REL"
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
write_release_args "$SOURCE_ROOT" "$ARGS_FILE" "$GN_ARCH" "$CHANNEL"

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
    stop_release_test_gate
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

echo "==> $(date +%H:%M:%S) Build: Rust snapshot then Chromium official bundle"
# build-chromium.sh owns the Rust -> install-name verification -> GN
# snapshot -> Chromium order. TANGENT_BUILD_DIR only selects the isolated
# release output directory; it does not create a second Rust build path.
# The browser itself knows its build only from this. Sync reads everything
# again after an update, and two Nightlies of one version differ only here.
# The tests above ran without a sync server compiled in. The release gets the
# one named on the command line.
if [ "$SYNC_ORIGIN" != "none" ]; then
    export TANGENT_SYNC_ORIGIN="$SYNC_ORIGIN"
fi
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
verify_compiled_settings "$SOURCE_ROOT/tangent-ui/target/release/deps" \
    "$BUNDLE_VERSION" "$SYNC_ORIGIN"

# The reusable build output is never a release artifact. Keep an unmistakable
# marker inside it; only the transaction-local copy has the marker removed.
mkdir -p "$(dirname "$UNSIGNED_MARKER")"
cat >"$UNSIGNED_MARKER" <<'EOF'
NOT A RELEASE.
This is an unsigned Chromium build input. Only scripts/package-release.sh may
produce the signed, notarised, stapled, Gatekeeper-assessed DMG.
EOF

echo "==> $(date +%H:%M:%S) Bundle: private copy, authoritative version stamp, layout checks"
INPUT_DIR="$PRIVATE_INPUT_ROOT"
SIGNED_DIR="$TRANSACTION_DIR"
ditto "$OUT_DIR/$APP_NAME" "$INPUT_DIR/$APP_NAME"
ditto "$OUT_DIR/$PACKAGING_NAME" "$INPUT_DIR/$PACKAGING_NAME"
rm -f -- "$INPUT_DIR/$APP_NAME/Contents/Resources/THIS_IS_NOT_A_RELEASE.txt"
if [ "$CHANNEL_RENAMED" -eq 1 ]; then
    prepare_channel_identity "$INPUT_DIR/$APP_NAME" "$CHANNEL_BUNDLE_ID"
fi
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
CHANNEL_ICONS="$(channel_icon_dir "$SOURCE_ROOT" "$CHANNEL" "$CHANNEL_RENAMED")"
install_signing_config "$INPUT_DIR/$PACKAGING_NAME" "$SOURCE_ROOT" \
    "$CHANNEL" "$CHANNEL_RENAMED" "$CHANNEL_ICONS"
verify_w6_layout "$INPUT_DIR/$APP_NAME" "$INPUT_DIR/$PACKAGING_NAME"
install_dmg_window "$INPUT_DIR/$PACKAGING_NAME" "$SOURCE_ROOT" "$CHROMIUM_SRC" \
    "$CHANNEL_ICONS" "$CHANNEL_APP_NAME"
install_dmg_cleaner "$INPUT_DIR/$PACKAGING_NAME" "$SOURCE_ROOT"

check_release_test_gate
echo "==> $(date +%H:%M:%S) Sign: Developer ID"
require_signing_authority "$SOURCE_ROOT"
export TANGENT_RELEASE_VERSION="$VERSION"
export TANGENT_RELEASE_BUNDLE_VERSION="$BUNDLE_VERSION"
export TANGENT_RELEASE_CHANNEL="$CHANNEL"
if [ "$SPARKLE_ENABLED" -eq 1 ]; then
    # Inside out: Sparkle's nested code is sealed before Chromium's signer
    # signs the outer app, which seals the framework as-is.
    python3 "$STAGE_SPARKLE" sign --app "$INPUT_DIR/$APP_NAME" \
        --identity "$TANGENT_SIGNING_IDENTITY"
fi
# Over SSH the default keychain is locked, whatever else is unlocked.
NOTARY_ARGS=(--notary-arg=--keychain-profile --notary-arg="$TANGENT_NOTARY_KEYCHAIN_PROFILE")
if [ -n "${TANGENT_NOTARY_KEYCHAIN:-}" ]; then
    NOTARY_ARGS+=(--notary-arg=--keychain --notary-arg="$TANGENT_NOTARY_KEYCHAIN")
fi
"$INPUT_DIR/$PACKAGING_NAME/sign_chrome.py" \
    --input "$INPUT_DIR" \
    --output "$SIGNED_DIR" \
    --identity "$TANGENT_SIGNING_IDENTITY" \
    --notarize staple \
    "${NOTARY_ARGS[@]}"

DMGS=()
while IFS= read -r -d '' dmg; do
    DMGS+=("$dmg")
done < <(find "$SIGNED_DIR" -type f -name '*.dmg' -print0)
[ "${#DMGS[@]}" -eq 1 ] \
    || { fail "expected exactly one DMG after mandatory packaging; found ${#DMGS[@]}"; exit 1; }
DMG="${DMGS[0]}"

echo "==> $(date +%H:%M:%S) Verify: DMG, contained app, nested signatures, UI dylib, Gatekeeper"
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
[ "$(basename "$OUTER_APP")" = "$CHANNEL_APP_NAME.app" ] \
    || { fail "the DMG holds $(basename "$OUTER_APP"), expected $CHANNEL_APP_NAME.app"; exit 1; }
verify_bundle_versions "$OUTER_APP" "$VERSION" "$BUNDLE_VERSION"
verify_bundle_architecture "$OUTER_APP" "$ARCH"
verify_app_icons "$OUTER_APP" "$CHANNEL_ICONS"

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
verify_channel_identity "$OUTER_APP" \
    "$SOURCE_ROOT/tangent-chromium/branding/theme/tangent/BRANDING" "$SIGNATURE" \
    "$CHANNEL_BUNDLE_ID" "$CHANNEL_APP_NAME" "$CHANNEL_PRODUCT_DIRNAME"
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
verify_dmg_window "$DMG_MOUNT" "$INPUT_DIR/$PACKAGING_NAME"

cleanup_dmg_mount

echo "==> $(date +%H:%M:%S) Gate: the tests that ran beside the build"
finish_release_test_gate

echo "==> $(date +%H:%M:%S) Manifest: generate and validate the local candidate"
MANIFEST="$SIGNED_DIR/manifest.$CHANNEL.json"
make_manifest "$DMG" "$MANIFEST" "$VERSION" "$ARCH" "$CHANNEL" \
    "$ARTIFACT_BASE_URL"
validate_candidate_manifest \
    "$SOURCE_ROOT" "$MANIFEST" "$SHIPPED_VERSION"

python3 - "$SIGNED_DIR/RELEASE_RECEIPT.json" "$VERSION" "$BUNDLE_VERSION" \
    "$ARCH" "$CHANNEL" "$SHIPPED_VERSION" "$SHIPPED_BUILD" "$SOURCE_ROOT" \
    "$PIPELINE_ROOT" "$SPARKLE_ENABLED" "$CHANNEL_BUNDLE_ID" "$SYNC_ORIGIN" \
    "$(release_test_receipt "$CHANNEL")" \
    "$(release_warning_receipt "$CHANNEL")" <<'PY'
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
    bundle_id,
    sync_origin,
    test_receipt,
    compiler_warnings,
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
    "bundle_id": bundle_id,
    "sync_origin": None if sync_origin == "none" else sync_origin,
    "last_shipped_version": shipped_version,
    "last_shipped_build": int(shipped_build),
    "state": "locally_verified_candidate_not_published",
    "test_receipt": test_receipt,
    "compiler_warnings": compiler_warnings,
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

echo "CANDIDATE READY: $CHANNEL_APP_NAME $VERSION (CFBundleVersion $BUNDLE_VERSION)"
echo "NOT PUBLISHED: no artifact upload or R2 channel write was performed."
echo "Candidate directory: $CANDIDATE_DIR"
echo "Required external transition: $CANDIDATE_DIR/PUBLICATION_REQUIRED.txt"
