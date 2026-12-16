// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/bundled_extensions.h"

#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/apple/bundle_locations.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "base/task/single_thread_task_runner.h"
#include "base/values.h"
#include "base/version.h"
#include "chrome/browser/extensions/component_loader.h"
#include "chrome/browser/extensions/extension_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "components/crx_file/id_util.h"
#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_service.h"
#include "extensions/browser/extension_prefs.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_util.h"

namespace tangent {

namespace {

constexpr char kManifestFilename[] = "manifest.json";

bool IsSafeRelativeSubdir(std::string_view name) {
  if (name.empty()) {
    return false;
  }
  return name.find('/') == std::string_view::npos &&
         name.find('\\') == std::string_view::npos &&
         name.find("..") == std::string_view::npos && name != ".";
}

std::vector<BundledExtensionManifestEntry> ParseBundledManifest(
    const base::FilePath& dir) {
  std::vector<BundledExtensionManifestEntry> entries;
  if (dir.empty()) {
    return entries;
  }
  const base::FilePath manifest_path = dir.AppendASCII(kManifestFilename);
  std::string raw;
  if (!base::ReadFileToString(manifest_path, &raw)) {
    return entries;
  }
  std::optional<base::DictValue> root =
      base::JSONReader::ReadDict(raw, base::JSON_PARSE_RFC);
  if (!root) {
    LOG(WARNING) << "Tangent: invalid bundled extensions manifest at "
                 << manifest_path;
    return entries;
  }
  const base::ListValue* list = root->FindList("extensions");
  if (!list) {
    return entries;
  }
  for (const base::Value& item : *list) {
    const base::DictValue* dict = item.GetIfDict();
    if (!dict) {
      continue;
    }
    const std::string* id = dict->FindString("id");
    const std::string* version = dict->FindString("version");
    const std::string* subdir = dict->FindString("dir");
    const std::string* name = dict->FindString("name");
    if (!id || !version || !subdir) {
      continue;
    }
    if (!crx_file::id_util::IdIsValid(*id) ||
        !base::Version(*version).IsValid() ||
        !IsSafeRelativeSubdir(*subdir)) {
      LOG(WARNING) << "Tangent: ignoring invalid bundled extension entry: "
                   << *id;
      continue;
    }
    const base::FilePath ext_dir = dir.AppendASCII(*subdir);
    if (!base::PathExists(ext_dir.AppendASCII(kManifestFilename))) {
      LOG(WARNING) << "Tangent: bundled extension directory missing manifest: "
                   << ext_dir;
      continue;
    }
    BundledExtensionManifestEntry entry;
    entry.id = *id;
    entry.name = name ? *name : *id;
    entry.version = *version;
    entry.extension_dir = ext_dir;
    entries.push_back(std::move(entry));
  }
  return entries;
}

}  // namespace

void RegisterBundledExtensionProfilePrefs(
    user_prefs::PrefRegistrySyncable* registry) {
  registry->RegisterBooleanPref(kUBlockOriginDefaultsAppliedPref, false);
}

base::FilePath ResolveBundledExtensionsDir() {
  const base::FilePath framework_bundle = base::apple::FrameworkBundlePath();
  if (!framework_bundle.empty()) {
    const base::FilePath candidate = framework_bundle.AppendASCII("Resources")
                                         .AppendASCII("BundledExtensions");
    if (base::PathExists(candidate.AppendASCII(kManifestFilename))) {
      return candidate;
    }
  }
  base::FilePath exe_dir;
  if (base::PathService::Get(base::DIR_EXE, &exe_dir)) {
    const base::FilePath candidate = exe_dir.AppendASCII("bundled_extensions");
    if (base::PathExists(candidate.AppendASCII(kManifestFilename))) {
      return candidate;
    }
  }
  return base::FilePath();
}

base::FilePath ResolveBundledUBlockOriginDir() {
  auto entry = FindBundledUBlockOriginInDir(ResolveBundledExtensionsDir());
  if (!entry.has_value()) {
    return base::FilePath();
  }
  return entry->extension_dir;
}

std::optional<BundledExtensionManifestEntry> FindBundledUBlockOriginInDir(
    const base::FilePath& dir) {
  for (BundledExtensionManifestEntry& entry : ParseBundledManifest(dir)) {
    if (entry.id == kUBlockOriginExtensionId) {
      return entry;
    }
  }
  return std::nullopt;
}

void ApplyInitialUBlockOriginDefaultsIfNeeded(Profile* profile) {
  if (!profile || profile->IsOffTheRecord()) {
    return;
  }
  PrefService* prefs = profile->GetPrefs();
  if (!prefs || !prefs->FindPreference(kUBlockOriginDefaultsAppliedPref) ||
      prefs->GetBoolean(kUBlockOriginDefaultsAppliedPref)) {
    return;
  }
  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile);
  if (!registry ||
      !registry->enabled_extensions().GetByID(kUBlockOriginExtensionId)) {
    return;
  }
  ToolbarActionsModel* model = ToolbarActionsModel::Get(profile);
  if (!model || !model->actions_initialized() ||
      !model->HasAction(kUBlockOriginExtensionId)) {
    // Wait until ToolbarActionsModel has registered the extension's action so
    // initial pinning succeeds cleanly without skipping.
    return;
  }

  // Mark applied BEFORE mutating Chromium state: SetIsIncognitoEnabled reloads
  // the extension and SetActionVisibility notifies ToolbarActionsModel
  // observers, both of which must never re-enter this path or mutate
  // ToolbarActionsModel synchronously inside its own ObserverList iteration.
  prefs->SetBoolean(kUBlockOriginDefaultsAppliedPref, true);
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](base::WeakPtr<Profile> weak_profile) {
            Profile* p = weak_profile.get();
            if (!p || p->IsOffTheRecord()) {
              return;
            }
            if (ToolbarActionsModel* toolbar = ToolbarActionsModel::Get(p);
                toolbar && toolbar->actions_initialized() &&
                toolbar->HasAction(kUBlockOriginExtensionId) &&
                !toolbar->IsActionPinned(kUBlockOriginExtensionId) &&
                !toolbar->IsActionForcePinned(kUBlockOriginExtensionId)) {
              toolbar->SetActionVisibility(kUBlockOriginExtensionId, true);
            }
            if (!extensions::util::IsIncognitoEnabled(kUBlockOriginExtensionId,
                                                       p)) {
              extensions::util::SetIsIncognitoEnabled(kUBlockOriginExtensionId,
                                                      p, true);
            }
          },
          profile->GetWeakPtr()));
}

bool ReinstallBundledUBlockOrigin(Profile* profile) {
  if (!profile || profile->IsOffTheRecord()) {
    return false;
  }
  if (extensions::ExtensionPrefs* ext_prefs =
          extensions::ExtensionPrefs::Get(profile)) {
    ext_prefs->ClearExternalExtensionUninstalled(kUBlockOriginExtensionId);
  }
  extensions::ComponentLoader* loader = extensions::ComponentLoader::Get(profile);
  if (loader && !loader->Exists(kUBlockOriginExtensionId)) {
    loader->AddUBlock();
  }
  if (extensions::ExtensionRegistrar* registrar =
          extensions::ExtensionRegistrar::Get(profile)) {
    registrar->EnableExtension(kUBlockOriginExtensionId);
    return true;
  }
  return false;
}

}  // namespace tangent
