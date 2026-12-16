// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_BUNDLED_EXTENSIONS_H_
#define TANGENT_BROWSER_EXTENSIONS_BUNDLED_EXTENSIONS_H_

#include <optional>
#include <string>

#include "base/files/file_path.h"

class Profile;

namespace user_prefs {
class PrefRegistrySyncable;
}  // namespace user_prefs

namespace tangent {

// Official gorhill/uBlock Chromium MV2 extension ID (derived from gorhill's
// CRX3 RSA public key embedded in the component manifest's "key" field).
inline constexpr char kUBlockOriginExtensionId[] =
    "fkgkibajhfbepljeaefdnfnegdcjomkh";

// Per-profile one-time marker recording that initial bundled uBlock Origin
// defaults (allow in Incognito and pin to toolbar) have been applied once.
// After this pref is true, Chromium's ExtensionPrefs and ToolbarActionsModel
// remain the sole authorities and user changes are never overwritten.
inline constexpr char kUBlockOriginDefaultsAppliedPref[] =
    "tangent.adblock.ublock_defaults_applied";

struct BundledExtensionManifestEntry {
  std::string id;
  std::string name;
  std::string version;
  base::FilePath extension_dir;
};

// Registers per-profile preferences owned by Tangent's bundled extensions.
void RegisterBundledExtensionProfilePrefs(
    user_prefs::PrefRegistrySyncable* registry);

// Resolves the directory holding staged bundled extensions (`BundledExtensions`
// inside Tangent Framework.framework/Versions/<v>/Resources, with a fallback to
// `<exe_dir>/bundled_extensions` for test binaries). Returns empty if absent.
base::FilePath ResolveBundledExtensionsDir();

// Resolves the unpacked component extension directory for bundled uBlock
// Origin (containing `manifest.json`). Safe to call on a blocking thread.
base::FilePath ResolveBundledUBlockOriginDir();

// Looks up the bundled uBlock Origin entry in `dir`, if present and valid.
std::optional<BundledExtensionManifestEntry> FindBundledUBlockOriginInDir(
    const base::FilePath& dir);

// Applies one-time initial defaults (enable in Incognito, pin to toolbar) the
// first time bundled uBlock Origin is enabled in `profile`.
void ApplyInitialUBlockOriginDefaultsIfNeeded(Profile* profile);

// Ensures bundled uBlock Origin is loaded and enabled in `profile`.
bool ReinstallBundledUBlockOrigin(Profile* profile);

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_BUNDLED_EXTENSIONS_H_
