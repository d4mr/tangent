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

// Retain the existing marker so upgrades preserve private-window choices.
// Toolbar visibility is always the user's choice.
inline constexpr char kUBlockOriginDefaultsAppliedPref[] =
    "tangent.adblock.ublock_defaults_applied";

struct BundledExtensionManifestEntry {
  std::string id;
  std::string name;
  std::string version;
  base::FilePath extension_dir;
};

// Called from Chromium's pre-profile factory list. Bridges remain lazy.
void EnsureUBlockBridgeFactoryBuilt();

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

// Allow Incognito once, when the profile first enables bundled uBlock Origin.
void ApplyInitialUBlockOriginDefaultsIfNeeded(Profile* profile);

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_BUNDLED_EXTENSIONS_H_
