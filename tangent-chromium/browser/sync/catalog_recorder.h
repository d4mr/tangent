// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_CATALOG_RECORDER_H_
#define TANGENT_BROWSER_SYNC_CATALOG_RECORDER_H_

#include <map>
#include <set>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/weak_ptr.h"
#include "base/values.h"
#include "components/sync/model/data_type_sync_bridge.h"

namespace bookmarks {
class BookmarkModel;
}

namespace tangent {

// The two app-wide catalogs use the same persisted processor format. A request
// stays alongside the marker until its owner commits the corresponding effect.
class CatalogRecorder : public syncer::DataTypeSyncBridge {
 public:
  ~CatalogRecorder() override;
  // Call after the account and policy are known, and on dependency changes.
  void Resume();
  void Pause() { active_ = false; }
  // Stop the connection first. A mere disconnect must *not* discard work.
  void SignOut();
  void SetSignedIn(base::RepeatingCallback<bool()> signed_in) {
    signed_in_ = std::move(signed_in);
  }
  bool PendingDeletion(const std::string& id) const;
  std::vector<std::string> DeletedLinks(const std::string& hash) const;
  static bool ValidOrder(std::string_view order);

 protected:
  explicit CatalogRecorder(std::string prefix);
  using Fields = base::DictValue;
  using Rows = std::map<std::string, Fields>;
  virtual const Fields& Metadata() const = 0;
  virtual bool Save(Fields metadata) = 0;
  // Only startup validation and a new join need all entries.
  virtual Rows Read(const std::set<std::string>* selected) const = 0;
  virtual void Apply(const std::string& id, const Fields* fields) = 0;
  virtual void Cancel(const std::string& id) = 0;
  static std::set<std::string> Arrange(Fields& dict,
                                       const std::vector<std::string>& ids,
                                       const std::string& moved = {});
  void Load();
  void Fail();
  bool Record(Fields& metadata, const std::string& id, const Fields* fields);
  bool TracksRemovals() const;
  bool RecordRemoval(Fields& metadata,
                     const std::string& id,
                     const bookmarks::BookmarkModel* model,
                     const std::string& profile,
                     const std::string& folder = {});
  void Finish(const std::string& id);
  const Fields* Pending() const;
  bool active() const { return active_; }
  void Schedule();

 private:
  using Changes = std::unique_ptr<syncer::MetadataChangeList>;
  using Error = std::optional<syncer::ModelError>;
  std::unique_ptr<syncer::DataBatch> Batch(const Rows& rows);
  void RunScheduled();
  bool ValidKey(const std::string& key) const;
  void Transfer(Fields& dict, Changes changes);
  Error MergeFullSyncData(Changes, syncer::EntityChangeList) override;
  Error ApplyIncrementalSyncChanges(Changes, syncer::EntityChangeList) override;
  std::unique_ptr<syncer::DataBatch> GetDataForCommit(StorageKeyList) override;
  std::unique_ptr<syncer::DataBatch> GetAllDataForDebugging() override;
  std::string GetClientTag(const syncer::EntityData&) const override;
  std::string GetStorageKey(const syncer::EntityData&) const override;
  sync_pb::EntitySpecifics TrimAllSupportedFieldsFromRemoteSpecifics(
      const sync_pb::EntitySpecifics&) const override;
  bool IsEntityDataValid(const syncer::EntityData&) const override;

  const std::string prefix_;
  base::RepeatingCallback<bool()> signed_in_;
  bool active_ = false;
  bool scheduled_ = false;
  base::WeakPtrFactory<CatalogRecorder> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_CATALOG_RECORDER_H_
