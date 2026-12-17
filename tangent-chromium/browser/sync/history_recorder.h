// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_HISTORY_RECORDER_H_
#define TANGENT_BROWSER_SYNC_HISTORY_RECORDER_H_

#include <set>

#include "base/memory/raw_ref.h"
#include "components/sync/model/data_type_sync_bridge.h"
#include "components/sync/model/sync_metadata_store.h"
#include "tangent/browser/sync/sync_connection.h"

class GURL;

namespace sql {
class Database;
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
  void List(int64_t before, tangent::SyncConnection::Page reply);

 private:
  using Changes = std::unique_ptr<syncer::MetadataChangeList>;
  using Error = std::optional<syncer::ModelError>;
  sql::Database& db() const;
  bool Load();
  void Record(const std::set<GURL>& urls, const DeletionTimeRange& range);
  bool Store(std::string value, base::Time cutoff);
  bool Apply(const syncer::EntityData& data);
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
  bool joined_ = false;
};

}  // namespace history
#endif  // TANGENT_BROWSER_SYNC_HISTORY_RECORDER_H_
