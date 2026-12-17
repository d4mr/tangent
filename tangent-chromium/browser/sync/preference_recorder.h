// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_PREFERENCE_RECORDER_H_
#define TANGENT_BROWSER_SYNC_PREFERENCE_RECORDER_H_

#include <map>
#include <set>
#include <string>

#include "base/callback_list.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/raw_ref.h"
#include "base/values.h"
#include "components/content_settings/core/common/content_settings_types.h"
#include "components/prefs/pref_change_registrar.h"
#include "components/sync/model/data_type_sync_bridge.h"

class ChromeZoomLevelPrefs;
class ExtensionSyncService;
class HostContentSettingsMap;
class PrefRegistrySimple;
class PrefService;
namespace content {
class HostZoomMap;
}
namespace translate {
class TranslatePrefs;
}

namespace syncer {
class MetadataBatch;
}
namespace tangent {

// One per file, on the UI sequence. Owned by the regular profile independently
// of its connections. Supply only the default partition's zoom delegates.
class PreferenceRecorder final : public syncer::DataTypeSyncBridge {
 public:
  enum Store : uint32_t { kPreferences = 1, kSecure = 2 };
  static void RegisterPrefs(PrefRegistrySimple& registry);
  static const char* MetadataPath(Store store);
  static bool IsSetting(std::string_view path);

  PreferenceRecorder(Store store,
                     PrefService& prefs,
                     HostContentSettingsMap& permissions,
                     ChromeZoomLevelPrefs& defaults,
                     content::HostZoomMap& zoom,
                     translate::TranslatePrefs& translate,
                     ExtensionSyncService* extensions = nullptr);
  ~PreferenceRecorder() override;

 private:
  using Changes = std::unique_ptr<syncer::MetadataChangeList>;
  using Error = std::optional<syncer::ModelError>;
  using Entries = std::map<std::string, base::Value>;
  void Watch(const std::string& path);
  Entries Read(const std::string& path) const;
  void SitesReady(const std::string& id);
  void Changed(const std::string& path);
  std::string Path(const std::string& name) const;
  const base::Value* Find(const std::string& name) const;
  void Set(const std::string& name, const base::Value* value);
  void Apply(const std::string& name,
             const std::string* json,
             base::DictValue& metadata);
  std::unique_ptr<syncer::MetadataBatch> Load() const;

  Error MergeFullSyncData(Changes, syncer::EntityChangeList) override;
  Error ApplyIncrementalSyncChanges(Changes, syncer::EntityChangeList) override;
  std::unique_ptr<syncer::DataBatch> GetDataForCommit(StorageKeyList) override;
  std::unique_ptr<syncer::DataBatch> GetAllDataForDebugging() override;
  std::string GetClientTag(const syncer::EntityData&) const override;
  std::string GetStorageKey(const syncer::EntityData&) const override;
  sync_pb::EntitySpecifics TrimAllSupportedFieldsFromRemoteSpecifics(
      const sync_pb::EntitySpecifics&) const override;
  bool IsEntityDataValid(const syncer::EntityData&) const override;

  const Store store_;
  const raw_ref<PrefService> prefs_;
  const raw_ref<HostContentSettingsMap> permissions_;
  const raw_ref<ChromeZoomLevelPrefs> defaults_;
  const raw_ref<content::HostZoomMap> zoom_;
  const raw_ref<translate::TranslatePrefs> translate_;
  // Last user-layer projection by preference. A notification names just the
  // path, even for changes to one exception or another provider's value.
  std::map<std::string, Entries> rows_;
  std::map<std::string, ContentSettingsType> permissions_by_path_;
  std::string applying_;
  std::optional<base::Value> expected_;
  const raw_ptr<ExtensionSyncService> extensions_;
  base::CallbackListSubscription sites_ready_;
  PrefChangeRegistrar registrar_;
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_PREFERENCE_RECORDER_H_
