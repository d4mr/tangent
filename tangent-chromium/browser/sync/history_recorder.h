// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_HISTORY_RECORDER_H_
#define TANGENT_BROWSER_SYNC_HISTORY_RECORDER_H_

#include <map>
#include <set>
#include <string>
#include <vector>

#include "base/memory/raw_ref.h"
#include "components/sync/model/data_type_sync_bridge.h"
#include "components/sync/model/sync_metadata_store.h"
#include "url/gurl.h"

namespace sql {
class Database;
}

namespace sync_pb {
class HistorySpecifics;
}

namespace history {

class DeletionTimeRange;
class HistoryBackend;

// Lives on the history sequence, from database open to close, independently
// of the two connections. Visits use HistorySyncBridge's existing processor.
class HistoryRecorder final : public syncer::DataTypeSyncBridge,
                              public syncer::SyncMetadataStore {
 public:
  static constexpr uint32_t kDeletionStore = 150251;
  explicit HistoryRecorder(HistoryBackend& backend);
  ~HistoryRecorder() override;
  static HistoryRecorder* From(HistoryBackend& backend);
  // A departure ends this membership even if the profile was unloaded.
  bool Prepare(const std::string& membership);
  using Page = base::OnceCallback<void(int64_t, std::vector<std::string>)>;
  void List(int64_t before, Page reply);

 private:
  friend class HistoryBackend;
  friend class HistoryRecorderTestPeer;
  struct Scope {
    std::set<GURL> urls;
    base::Time begin;
    base::Time end;
  };
  static std::optional<Scope> Parse(const syncer::EntityData& entity);
  // Whether an arriving visit must be left alone: it was deleted here, or it
  // is a recovery of a visit that History still has.
  bool Skips(const sync_pb::HistorySpecifics& visit) const;
  bool WasDeleted(const sync_pb::HistorySpecifics& visit) const;
  bool IsStillHere(const sync_pb::HistorySpecifics& visit) const;
  using Changes = std::unique_ptr<syncer::MetadataChangeList>;
  using Error = std::optional<syncer::ModelError>;
  sql::Database& db() const;
  bool Load();
  void Record(const std::set<GURL>& urls, const DeletionTimeRange& range);
  bool Store(std::string value, base::Time cutoff);
  bool Apply(const Scope& scope);
  void Fail();

  Error MergeFullSyncData(Changes, syncer::EntityChangeList) override;
  Error ApplyIncrementalSyncChanges(Changes, syncer::EntityChangeList) override;
  std::unique_ptr<syncer::DataBatch> GetDataForCommit(StorageKeyList) override;
  std::unique_ptr<syncer::DataBatch> GetAllDataForDebugging() override;
  std::string GetClientTag(const syncer::EntityData&) const override;
  std::string GetStorageKey(const syncer::EntityData&) const override;
  sync_pb::EntitySpecifics TrimAllSupportedFieldsFromRemoteSpecifics(
      const sync_pb::EntitySpecifics&) const override;
  bool IsEntityDataValid(const syncer::EntityData&) const override;

  bool UpdateEntityMetadata(syncer::DataType,
                            const std::string&,
                            const sync_pb::EntityMetadata&) override;
  bool ClearEntityMetadata(syncer::DataType, const std::string&) override;
  bool UpdateDataTypeState(syncer::DataType,
                           const sync_pb::DataTypeState&) override;
  bool ClearDataTypeState(syncer::DataType) override;

  const raw_ref<HistoryBackend> backend_;
  std::map<std::string, Scope> pending_;
  bool joined_ = false;
};

}  // namespace history
#endif  // TANGENT_BROWSER_SYNC_HISTORY_RECORDER_H_
