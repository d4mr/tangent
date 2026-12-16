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
    removed[@"word"] = removed_.array;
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
    @"enabled" : @(enabled)
  } mutableCopy];
  auto* model = ToolbarActionsModel::Get(profile);
  if (model && model->actions_initialized() && model->HasAction(key) &&
      !model->IsActionForcePinned(key))
    row[@"pinned"] = @(model->IsActionPinned(key));
  return row;
}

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
  if (![action[@"part"] isEqual:@"extension"]) {
    SyncSites::Get(profile)->Apply(profile, before, action);
    return;
  }
  // Never install an extension, grant permissions, clear another disable
  // reason or change a forced pin. Recheck policy immediately before applying.
  NSString* name = action[@"key"];
  NSDictionary* desired = action[@"value"];
  auto* registry = extensions::ExtensionRegistry::Get(profile);
  if (!registry || !Text(name) || !before[@"extension"][name] ||
      ![desired isKindOfClass:NSDictionary.class])
    return;
  const auto key = SysNSStringToUTF8(name);
  const auto* extension = registry->enabled_extensions().GetByID(key);
  bool enabled = extension != nullptr;
  if (!extension)
    extension = registry->disabled_extensions().GetByID(key);
  NSDictionary* current = ExtensionSettings(profile, extension, enabled);
  if (![current isEqual:before[@"extension"][name]])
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
