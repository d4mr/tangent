// Copyright 2026 The Tangent Authors
namespace {
// A dictionary can be unavailable during loading. Only the observer's explicit
// removal events travel upstream, never the absence of a word in a snapshot.
class SyncWords final : public base::SupportsUserData::Data,
                        public SpellcheckCustomDictionary::Observer {
 public:
  static SyncWords* Get(Profile* profile) {
    auto* service = SpellcheckServiceFactory::GetForContext(profile);
    auto* words = service ? service->GetCustomDictionary() : nullptr;
    if (!words || !words->IsLoaded())
      return nullptr;
    static const char key = 0;
    auto* self = static_cast<SyncWords*>(profile->GetUserData(&key));
    if (!self || self->words_.get() != words) {
      auto observer = std::make_unique<SyncWords>(words);
      self = observer.get();
      profile->SetUserData(&key, std::move(observer));
    }
    return self;
  }

  explicit SyncWords(SpellcheckCustomDictionary* words)
      : words_(words->GetWeakPtr()), known_(words->GetWords()) {
    words_->AddObserver(this);
  }
  ~SyncWords() override {
    if (words_)
      words_->RemoveObserver(this);
  }
  void OnCustomDictionaryLoaded() override { known_ = words_->GetWords(); }
  void OnCustomDictionaryChanged(
      const SpellcheckCustomDictionary::Change& change) override {
    if (!applying_) {
      for (const auto& word : change.clear() ? known_ : change.to_remove())
        [removed_ addObject:SysUTF8ToNSString(word)];
    }
    known_ = words_->GetWords();
    for (const auto& word : change.to_add())
      [removed_ removeObject:SysUTF8ToNSString(word)];
  }
  void Read(NSMutableDictionary* output, NSMutableDictionary* removed) {
    NSMutableDictionary* words = [NSMutableDictionary dictionary];
    for (const auto& word : known_)
      words[SysUTF8ToNSString(word)] = @YES;
    output[@"word"] = words;
    removed[@"word"] = Copy(removed_);
  }
  void Apply(NSDictionary* before, NSDictionary* action) {
    if ([action[@"part"] isEqual:@"observedExtra"]) {
      [removed_ removeObjectsInArray:before[@"removed"][@"word"]];
      return;
    }
    if (!Text(action[@"key"]))
      return;
    const auto word = SysNSStringToUTF8(action[@"key"]);
    applying_ = true;
    if (action[@"value"] == NSNull.null && before[@"word"][action[@"key"]])
      words_->RemoveWord(word);
    else if ([action[@"value"] isEqual:@YES])
      words_->AddWord(word);
    applying_ = false;
  }

 private:
  base::WeakPtr<SpellcheckCustomDictionary> words_;
  std::set<std::string> known_;
  NSMutableOrderedSet* __strong removed_ = [NSMutableOrderedSet orderedSet];
  bool applying_ = false;
};

NSDictionary* ExtensionSettings(Profile* profile,
                                const extensions::Extension* extension,
                                bool enabled) {
  if (!extension || !extension->is_extension() || !extension->from_webstore() ||
      extension->location() != extensions::mojom::ManifestLocation::kInternal)
    return nil;
  auto* system = extensions::ExtensionSystem::Get(profile);
  auto* policy = system ? system->management_policy() : nullptr;
  if (!policy || !policy->UserMayModifySettings(extension, nullptr) ||
      policy->MustRemainEnabled(extension, nullptr) ||
      policy->MustRemainDisabled(extension, nullptr))
    return nil;
  const auto& key = extension->id();
  auto* prefs = extensions::ExtensionPrefs::Get(profile);
  if (!prefs)
    return nil;
  const auto reasons = prefs->GetDisableReasons(key);
  if (enabled ? !reasons.empty()
              : reasons != extensions::DisableReasonSet{
                               extensions::disable_reason::DISABLE_USER_ACTION})
    return nil;
  NSMutableDictionary* row = [@{
    @"store" : @"chrome",
    @"version" : SysUTF8ToNSString(extension->VersionString()),
    @"enabled" : @(enabled)
  } mutableCopy];
  auto* model = ToolbarActionsModel::Get(profile);
  if (model && model->actions_initialized() && model->HasAction(key) &&
      !model->IsActionForcePinned(key))
    row[@"pinned"] = @(model->IsActionPinned(key));
  return row;
}

// Installs what another device has, by its ID and only from the Chrome Web
// Store. What's missing here could also have been lost, so only an uninstall
// that this person chose is a removal.
class SyncExtensions final : public base::SupportsUserData::Data,
                             public extensions::ExtensionRegistryObserver {
 public:
  static SyncExtensions* Get(Profile* profile) {
    static const char key = 0;
    auto* self = static_cast<SyncExtensions*>(profile->GetUserData(&key));
    if (!self) {
      auto observer = std::make_unique<SyncExtensions>(profile);
      self = observer.get();
      profile->SetUserData(&key, std::move(observer));
    }
    return self;
  }
  explicit SyncExtensions(Profile* profile) {
    watch_.Observe(extensions::ExtensionRegistry::Get(profile));
  }
  NSArray* Removed() { return Copy(removed_); }
  void Observed(NSArray* ids) { [removed_ removeObjectsInArray:ids ?: @[]]; }

  // Installing the version that the person accepted on another device asks
  // nothing. If the store has another one by now, Chromium asks about its
  // permissions, as after any other update.
  void Install(Profile* profile, const std::string& id, NSString* version) {
    auto* pending = extensions::PendingExtensionManager::Get(profile);
    auto* updater = extensions::ExtensionUpdater::Get(profile);
    // The store may not have it any more, or may be out of reach.
    auto& tried = tried_[id];
    if (!updater || pending->IsIdPending(id) ||
        (!tried.is_null() && base::TimeTicks::Now() - tried < base::Hours(1)) ||
        !pending->AddFromSync(
            id, extension_urls::GetWebstoreUpdateUrl(),
            base::Version(Text(version) ? SysNSStringToUTF8(version) : ""),
            [](const extensions::Extension* extension,
               content::BrowserContext*) { return extension->is_extension(); },
            /*remote_install=*/false))
      return;
    tried = base::TimeTicks::Now();
    extensions::ExtensionUpdater::CheckParams params;
    params.ids = {id};
    params.install_immediately = true;
    updater->CheckNow(std::move(params));
  }

  void OnExtensionInstalled(content::BrowserContext*,
                            const extensions::Extension* extension,
                            bool) override {
    [removed_ removeObject:SysUTF8ToNSString(extension->id())];
  }
  void OnExtensionUninstalled(content::BrowserContext*,
                              const extensions::Extension* extension,
                              extensions::UninstallReason reason) override {
    if (reason == extensions::UNINSTALL_REASON_USER_INITIATED ||
        reason == extensions::UNINSTALL_REASON_MANAGEMENT_API ||
        reason == extensions::UNINSTALL_REASON_CHROME_WEBSTORE)
      [removed_ addObject:SysUTF8ToNSString(extension->id())];
  }
  void OnShutdown(extensions::ExtensionRegistry*) override { watch_.Reset(); }

 private:
  NSMutableOrderedSet* __strong removed_ = [NSMutableOrderedSet orderedSet];
  std::map<std::string, base::TimeTicks> tried_;
  base::ScopedObservation<extensions::ExtensionRegistry,
                          extensions::ExtensionRegistryObserver>
      watch_{this};
};

}  // namespace

#include "tangent/browser/sync/extension_storage_mac.inc"

namespace {
NSDictionary* ReadExtras(Profile* profile) {
  NSMutableDictionary* output = [NSMutableDictionary dictionary];
  NSMutableDictionary* removed = [NSMutableDictionary dictionary];
  output[@"removed"] = removed;
  SyncSites::Get(profile)->Read(profile, output, removed);
  if (auto* words = SyncWords::Get(profile))
    words->Read(output, removed);
  auto* registry = extensions::ExtensionRegistry::Get(profile);
  if (registry) {
    NSMutableDictionary* rows = [NSMutableDictionary dictionary];
    for (bool enabled : {true, false}) {
      const auto& set = enabled ? registry->enabled_extensions()
                                : registry->disabled_extensions();
      for (const auto& extension : set) {
        if (auto* row = ExtensionSettings(profile, extension.get(), enabled))
          rows[SysUTF8ToNSString(extension->id())] = row;
      }
    }
    output[@"extension"] = rows;
    removed[@"extension"] = SyncExtensions::Get(profile)->Removed();
    if (auto* storage = SyncExtensionStorage::Get(profile))
      output[@"storage"] = storage->Read(profile, rows);
  }
  return output;
}

void ApplyExtra(Profile* profile, NSDictionary* before, NSDictionary* action) {
  if ([action[@"part"] isEqual:@"word"] ||
      ([action[@"part"] isEqual:@"observedExtra"] &&
       [action[@"key"] isEqual:@"word"])) {
    if (before[@"word"]) {
      if (auto* words = SyncWords::Get(profile))
        words->Apply(before, action);
    }
    return;
  }
  if ([action[@"part"] isEqual:@"extension-data"]) {
    if (auto* storage = SyncExtensionStorage::Get(profile))
      storage->Apply(profile, before[@"storage"], action);
    return;
  }
  if ([action[@"part"] isEqual:@"observedExtra"] &&
      [action[@"key"] isEqual:@"extension"]) {
    SyncExtensions::Get(profile)->Observed(before[@"removed"][@"extension"]);
    return;
  }
  if (![action[@"part"] isEqual:@"extension"]) {
    SyncSites::Get(profile)->Apply(profile, before, action);
    return;
  }
  // Never clear another disable reason or change a forced pin. Recheck policy
  // immediately before applying.
  NSString* name = action[@"key"];
  NSDictionary* desired = action[@"value"];
  auto* registry = extensions::ExtensionRegistry::Get(profile);
  if (!registry || !Text(name) || !before[@"extension"])
    return;
  const auto key = SysNSStringToUTF8(name);
  const auto* extension = registry->GetInstalledExtension(key);
  if (!extension) {
    if ([desired isKindOfClass:NSDictionary.class])
      SyncExtensions::Get(profile)->Install(profile, key, desired[@"version"]);
    return;
  }
  const bool enabled = registry->enabled_extensions().Contains(key);
  NSDictionary* current = ExtensionSettings(profile, extension, enabled);
  if (!current)
    return;
  if ((id)desired == NSNull.null) {
    if (auto* registrar = extensions::ExtensionRegistrar::Get(profile))
      registrar->UninstallExtension(key, extensions::UNINSTALL_REASON_SYNC,
                                    nullptr);
    return;
  }
  if (![desired isKindOfClass:NSDictionary.class])
    return;
  if ([desired[@"enabled"] isKindOfClass:NSNumber.class] &&
      enabled != [desired[@"enabled"] boolValue]) {
    if (auto* registrar = extensions::ExtensionRegistrar::Get(profile)) {
      if (enabled)
        registrar->DisableExtension(
            key, {extensions::disable_reason::DISABLE_USER_ACTION});
      else
        registrar->EnableExtension(key);
    }
    return;
  }
  if (current[@"pinned"] && [desired[@"pinned"] isKindOfClass:NSNumber.class] &&
      ![current[@"pinned"] isEqual:desired[@"pinned"]])
    ToolbarActionsModel::Get(profile)->SetActionVisibility(
        key, [desired[@"pinned"] boolValue]);
}
}  // namespace
