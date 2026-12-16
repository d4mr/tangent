// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/bundled_extensions.h"

#include <memory>
#include <string>
#include <string_view>
#include <utility>

#include "base/apple/bundle_locations.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/logging.h"
#include "base/memory/scoped_refptr.h"
#include "base/path_service.h"
#include "base/task/single_thread_task_runner.h"
#include "base/task/thread_pool.h"
#include "base/values.h"
#include "base/version.h"
#include "chrome/browser/extensions/extension_util.h"
#include "chrome/browser/extensions/external_loader.h"
#include "chrome/browser/extensions/external_provider_impl.h"
#include "chrome/browser/extensions/external_provider_manager.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "components/crx_file/id_util.h"
#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_service.h"
#include "content/public/browser/browser_thread.h"
#include "extensions/browser/extension_prefs.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_util.h"
#include "extensions/common/extension.h"
#include "extensions/common/mojom/manifest.mojom-shared.h"

namespace tangent {

namespace {

constexpr char kManifestFilename[] = "manifest.json";

bool IsSafeCrxFilename(std::string_view name) {
  if (name.empty() || !name.ends_with(".crx")) {
    return false;
  }
  return name.find('/') == std::string_view::npos &&
         name.find('\\') == std::string_view::npos &&
         name.find("..") == std::string_view::npos;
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
    const std::string* crx = dict->FindString("crx");
    const std::string* name = dict->FindString("name");
    if (!id || !version || !crx) {
      continue;
    }
    if (!crx_file::id_util::IdIsValid(*id) || !base::Version(*version).IsValid() ||
        !IsSafeCrxFilename(*crx)) {
      LOG(WARNING) << "Tangent: ignoring invalid bundled extension entry: "
                   << *id;
      continue;
    }
    const base::FilePath crx_path = dir.AppendASCII(*crx);
    if (!base::PathExists(crx_path)) {
      LOG(WARNING) << "Tangent: bundled CRX missing at " << crx_path;
      continue;
    }
    BundledExtensionManifestEntry entry;
    entry.id = *id;
    entry.name = name ? *name : *id;
    entry.version = *version;
    entry.crx_path = crx_path;
    entries.push_back(std::move(entry));
  }
  return entries;
}

class TangentBundledExtensionsLoader : public extensions::ExternalLoader {
 public:
  TangentBundledExtensionsLoader() = default;
  TangentBundledExtensionsLoader(const TangentBundledExtensionsLoader&) = delete;
  TangentBundledExtensionsLoader& operator=(
      const TangentBundledExtensionsLoader&) = delete;

 protected:
  ~TangentBundledExtensionsLoader() override = default;

  void StartLoading() override {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    base::ThreadPool::PostTaskAndReplyWithResult(
        FROM_HERE,
        {base::MayBlock(), base::TaskPriority::USER_VISIBLE,
         base::TaskShutdownBehavior::SKIP_ON_SHUTDOWN},
        base::BindOnce([]() {
          return LoadBundledExtensionsPrefsFromDir(ResolveBundledExtensionsDir());
        }),
        base::BindOnce(&TangentBundledExtensionsLoader::OnPrefsLoaded, this));
  }

 private:
  void OnPrefsLoaded(base::DictValue prefs) {
    DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
    LoadFinished(std::move(prefs));
  }
};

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

base::DictValue LoadBundledExtensionsPrefsFromDir(const base::FilePath& dir) {
  base::DictValue prefs;
  for (const BundledExtensionManifestEntry& entry : ParseBundledManifest(dir)) {
    base::DictValue ext_dict;
    ext_dict.Set(extensions::ExternalProviderImpl::kExternalCrx,
                 entry.crx_path.AsUTF8Unsafe());
    ext_dict.Set(extensions::ExternalProviderImpl::kExternalVersion,
                 entry.version);
    prefs.Set(entry.id, std::move(ext_dict));
  }
  return prefs;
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

void AddBundledExtensionProviders(
    extensions::ExternalProviderInterface::VisitorInterface* service,
    Profile* profile,
    extensions::ProviderCollection* provider_list) {
  if (!service || !profile || !provider_list || profile->IsOffTheRecord()) {
    return;
  }
  auto provider = std::make_unique<extensions::ExternalProviderImpl>(
      service, base::MakeRefCounted<TangentBundledExtensionsLoader>(), profile,
      extensions::mojom::ManifestLocation::kExternalPref,
      extensions::mojom::ManifestLocation::kInvalidLocation,
      extensions::Extension::WAS_INSTALLED_BY_DEFAULT);
  provider->set_auto_acknowledge(true);
  provider->set_install_immediately(true);
  provider_list->push_back(std::move(provider));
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
  if (!FindBundledUBlockOriginInDir(ResolveBundledExtensionsDir()).has_value()) {
    return false;
  }
  if (extensions::ExtensionPrefs* ext_prefs =
          extensions::ExtensionPrefs::Get(profile)) {
    ext_prefs->ClearExternalExtensionUninstalled(kUBlockOriginExtensionId);
  }
  if (extensions::ExternalProviderManager* manager =
          extensions::ExternalProviderManager::Get(profile)) {
    manager->ReinstallProviderExtensions();
    return true;
  }
  return false;
}

}  // namespace tangent
