// Copyright 2026 The Tangent Authors
namespace {
using Storage = extensions::StorageFrontend;
constexpr auto kSyncArea = extensions::StorageAreaNamespace::kSync;

// StorageFrontend is the owner of storage.sync. Its callbacks arrive on the
// UI sequence, including writes made by an extension without a JS listener.
// Don't read local, managed or session storage, or infer removals on unload.
class SyncExtensionStorage final : public base::SupportsUserData::Data {
 public:
  static SyncExtensionStorage* Get(Profile* profile) {
    auto* storage = Storage::Get(profile);
    if (!storage ||
        !storage->IsStorageEnabled(extensions::settings_namespace::SYNC))
      return nullptr;
    static const char key = 0;
    auto* self = static_cast<SyncExtensionStorage*>(profile->GetUserData(&key));
    if (!self) {
      auto observer = std::make_unique<SyncExtensionStorage>(storage);
      self = observer.get();
      profile->SetUserData(&key, std::move(observer));
    }
    return self;
  }
  explicit SyncExtensionStorage(Storage* storage) {
    subscription_ = storage->ObserveSyncChanges(base::BindRepeating(
        &SyncExtensionStorage::Changed, weak_.GetWeakPtr()));
  }
  NSDictionary* Read(Profile* profile, NSDictionary* extensions) {
    NSMutableDictionary* result = [NSMutableDictionary dictionary];
    NSMutableSet* eligible = [NSMutableSet set];
    for (NSString* name in extensions) {
      const auto* installed = Eligible(profile, name);
      if (!installed)
        continue;
      [eligible addObject:name];
      if (data_[name]) {
        result[name] = @{
          @"values" : data_[name],
          @"removed" : Copy(removed_[name])
        };
      } else if (!pending_[name]) {
        NSNumber* token = @(++serial_);
        pending_[name] = token;
        Storage::Get(profile)->GetValues(
            base::WrapRefCounted(installed), kSyncArea, std::nullopt,
            base::BindOnce(&SyncExtensionStorage::Loaded, weak_.GetWeakPtr(),
                           name, token));
      }
    }
    for (NSMutableDictionary* entries in @[ data_, removed_, pending_ ]) {
      for (NSString* name in entries.allKeys) {
        if (![eligible containsObject:name])
          [entries removeObjectForKey:name];
      }
    }
    return result;
  }

  void Apply(Profile* profile, NSDictionary* before, NSDictionary* action) {
    NSString* name = action[@"key"];
    if (!Text(name) || !before[name])
      return;
    // Even if the rest comes too late. A removal from before something arrived
    // must not count against that.
    [removed_[name] removeObjectsInArray:before[name][@"removed"]];
    if (![data_[name] isEqual:before[name][@"values"]])
      return;
    const auto* installed = Eligible(profile, name);
    if (!installed)
      return;
    auto extension = base::WrapRefCounted(installed);
    auto* storage = Storage::Get(profile);
    NSDictionary* writes = action[@"set"];
    if (![writes isKindOfClass:NSDictionary.class])
      return;
    if (writes.count) {
      NSData* json =
          [NSJSONSerialization dataWithJSONObject:writes options:0 error:nil];
      if (!json || json.length > 102400)
        return;
      auto values = base::JSONReader::ReadDict(
          std::string_view(static_cast<const char*>(json.bytes), json.length),
          base::JSON_PARSE_RFC);
      if (!values)
        return;
      [data_ removeObjectForKey:name];
      storage->Set(extension, kSyncArea, std::move(*values), base::DoNothing());
    }
    std::vector<std::string> keys;
    for (NSString* key in action[@"remove"]) {
      if ([key isKindOfClass:NSString.class] && before[name][@"values"][key])
        keys.push_back(SysNSStringToUTF8(key));
    }
    if (!keys.empty()) {
      [data_ removeObjectForKey:name];
      storage->Remove(extension, kSyncArea, keys, base::DoNothing());
    }
    // Reads on the same storage sequence follow the writes. A failed write
    // simply produces the old value next time, keeping the change pending.
  }

 private:
  static const extensions::Extension* Eligible(Profile* profile,
                                               NSString* name) {
    auto* registry = extensions::ExtensionRegistry::Get(profile);
    auto* extension =
        registry
            ? registry->enabled_extensions().GetByID(SysNSStringToUTF8(name))
            : nullptr;
    if (!extension ||
        !extension->permissions_data()->HasAPIPermission("storage") ||
        !ExtensionSettings(profile, extension, true))
      return nullptr;
    return extension;
  }

  void Changed(const std::string& id, const base::DictValue& changes) {
    NSString* name = SysUTF8ToNSString(id);
    if (!data_[name] && !pending_[name] && !removed_[name])
      return;
    [data_ removeObjectForKey:name];
    [pending_ removeObjectForKey:name];
    if (!removed_[name])
      removed_[name] = [NSMutableOrderedSet orderedSet];
    for (const auto [key, value] : changes) {
      if (!value.is_dict())
        continue;
      if (value.GetDict().contains("newValue"))
        [removed_[name] removeObject:SysUTF8ToNSString(key)];
      else if (value.GetDict().contains("oldValue"))
        [removed_[name] addObject:SysUTF8ToNSString(key)];
    }
  }
  void Loaded(NSString* name, NSNumber* token, Storage::GetResult result) {
    if (![pending_[name] isEqual:token])
      return;
    [pending_ removeObjectForKey:name];
    if (!result.status.success || !result.data)
      return;
    auto json = base::WriteJson(*result.data);
    if (!json)
      return;
    NSData* bytes = [NSData dataWithBytes:json->data() length:json->size()];
    NSDictionary* values =
        [NSJSONSerialization JSONObjectWithData:bytes options:0 error:nil];
    if ([values isKindOfClass:NSDictionary.class])
      data_[name] = values;
  }

  uint64_t serial_ = 0;
  NSMutableDictionary* __strong pending_ = [NSMutableDictionary dictionary];
  NSMutableDictionary* __strong data_ = [NSMutableDictionary dictionary];
  NSMutableDictionary<NSString*, NSMutableOrderedSet*>* __strong removed_ =
      [NSMutableDictionary dictionary];
  base::CallbackListSubscription subscription_;
  base::WeakPtrFactory<SyncExtensionStorage> weak_{this};
};
}  // namespace
