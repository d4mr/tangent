// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_BUNDLED_EXTENSIONS_H_
#define TANGENT_BROWSER_EXTENSIONS_BUNDLED_EXTENSIONS_H_

#include <optional>
#include <string>

#include "base/files/file_path.h"
#include "base/values.h"
#include "extensions/browser/external_provider_interface.h"

class Profile;

namespace user_prefs {
class PrefRegistrySyncable;
}  // namespace user_prefs

namespace tangent {

// Official gorhill/uBlock Chromium MV2 signed CRX3 extension ID.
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
  base::FilePath crx_path;
};

// Registers per-profile preferences owned by Tangent's bundled extensions.
void RegisterBundledExtensionProfilePrefs(
    user_prefs::PrefRegistrySyncable* registry);

// Resolves the directory holding staged bundled CRX files (`BundledExtensions`
// inside Tangent Framework.framework/Versions/<v>/Resources, with a fallback to
// `<exe_dir>/bundled_extensions` for test binaries). Returns empty if absent.
base::FilePath ResolveBundledExtensionsDir();

// Parses `<dir>/manifest.json`, validates each entry (32-char extension ID,
// non-empty version, safe filename with no traversal, existing CRX file), and
// returns an ExternalProviderImpl prefs dictionary (`external_crx` +
// `external_version`). Pure file-system helper safe to run on a blocking thread.
base::DictValue LoadBundledExtensionsPrefsFromDir(const base::FilePath& dir);

// Looks up the bundled uBlock Origin entry in `dir`, if present and valid.
std::optional<BundledExtensionManifestEntry> FindBundledUBlockOriginInDir(
    const base::FilePath& dir);

// Appends Tangent's bundled-extension ExternalProviderImpl (uBlock Origin MV2)
// to `provider_list` for `profile`.
void AddBundledExtensionProviders(
    extensions::ExternalProviderInterface::VisitorInterface* service,
    Profile* profile,
    extensions::ProviderCollection* provider_list);

// Applies one-time initial defaults (enable in Incognito, pin to toolbar) the
// first time bundled uBlock Origin is enabled in `profile`.
void ApplyInitialUBlockOriginDefaultsIfNeeded(Profile* profile);

// Clears any external-uninstall tombstone for uBlock Origin in `profile` and
// asks Chromium's ExternalProviderManager to reinstall bundled extensions.
// Returns false if the bundled CRX is unavailable or the profile is invalid.
bool ReinstallBundledUBlockOrigin(Profile* profile);

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_BUNDLED_EXTENSIONS_H_
