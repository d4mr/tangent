// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/catalog_recorder.h"

#include "base/base64.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/memory/raw_ref.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/uuid.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "components/sync/base/client_tag_hash.h"
#include "components/sync/base/deletion_origin.h"
#include "components/sync/model/client_tag_based_data_type_processor.h"
#include "components/sync/model/metadata_batch.h"
#include "components/sync/model/mutable_data_batch.h"
#include "components/sync/model/sync_metadata_store.h"
#include "components/sync/model/sync_metadata_store_change_list.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "tangent/browser/sync/sync_connection.h"
#include "ui/base/models/tree_node_iterator.h"

namespace tangent {
namespace {
constexpr char kState[] = "state";
constexpr char kEntities[] = "entities";
constexpr char kPending[] = "pending";
constexpr char kRemoved[] = "removed_links";

std::string Hash(const std::string& key) {
  return syncer::ClientTagHash::FromUnhashed(syncer::PREFERENCES, key).value();
}
void ForgetLinks(base::DictValue& dict, const std::string& key) {
  if (auto* links = dict.FindDict(kRemoved)) {
    links->Remove(Hash(key));
    if (links->empty())
      dict.Remove(kRemoved);
  }
}
std::unique_ptr<syncer::EntityData> Entity(const std::string& name,
                                           const std::string& json) {
  auto data = std::make_unique<syncer::EntityData>();
  data->name = name;
  auto* pref = data->specifics.mutable_preference();
  pref->set_name(name);
  pref->set_value(json);
  return data;
}

template <typename Message>
bool Decode(const base::Value* value, Message& message) {
  std::string bytes;
  return value && value->is_string() &&
         base::Base64Decode(value->GetString(), &bytes) && !bytes.empty() &&
         message.ParseFromString(bytes);
}

// All transfers in one processor call target one mutable catalog.
class CatalogMetadata final : public syncer::SyncMetadataStore {
 public:
  explicit CatalogMetadata(base::DictValue& dict) : dict_(dict) {}
  bool UpdateEntityMetadata(syncer::DataType,
                            const std::string& key,
                            const sync_pb::EntityMetadata& data) override {
    if (!data.is_deleted())
      ForgetLinks(*dict_, key);
    dict_->EnsureDict(kEntities)->Set(
        key, base::Base64Encode(data.SerializeAsString()));
    return true;
  }
  bool ClearEntityMetadata(syncer::DataType, const std::string& key) override {
    ForgetLinks(*dict_, key);
    dict_->EnsureDict(kEntities)->Remove(key);
    return true;
  }
  bool UpdateDataTypeState(syncer::DataType,
                           const sync_pb::DataTypeState& state) override {
    dict_->Set(kState, base::Base64Encode(state.SerializeAsString()));
    return true;
  }
  bool ClearDataTypeState(syncer::DataType) override {
    dict_->Remove(kState);
    dict_->Remove(kRemoved);
    return true;
  }

 private:
  const raw_ref<base::DictValue> dict_;
};

}  // namespace

CatalogRecorder::CatalogRecorder(std::string prefix)
    : DataTypeSyncBridge(
          std::make_unique<syncer::ClientTagBasedDataTypeProcessor>(
              syncer::PREFERENCES,
              base::DoNothing())),
      prefix_(std::move(prefix)) {}
CatalogRecorder::~CatalogRecorder() = default;

bool CatalogRecorder::ValidOrder(std::string_view order) {
  return !order.empty() && order.back() != '0' &&
         order.find_first_not_of("0123456789abcdef") == std::string_view::npos;
}

std::set<std::string> CatalogRecorder::Arrange(
    Fields& dict,
    const std::vector<std::string>& ids,
    const std::string& moved) {
  auto* orders = dict.EnsureDict("orders");
  std::vector<std::pair<std::string, std::string>> input;
  for (const auto& id : ids) {
    auto* old = orders->FindString(id);
    input.emplace_back(old && id != moved ? *old : "", id);
  }
  const auto result = ArrangeCatalog(input);
  CHECK_EQ(result.size(), ids.size());
  std::set<std::string> changed;
  for (size_t i = 0; i < ids.size(); ++i) {
    auto* old = orders->FindString(ids[i]);
    if (!old || *old != result[i]) {
      orders->Set(ids[i], result[i]);
      changed.insert(ids[i]);
    }
  }
  if (orders->empty())
    dict.Remove("orders");
  return changed;
}

bool CatalogRecorder::ValidKey(const std::string& key) const {
  return key.starts_with(prefix_) &&
         base::Uuid::ParseLowercase(key.substr(prefix_.size())).is_valid();
}

void CatalogRecorder::Fail() {
  if (!change_processor()->GetError())
    change_processor()->ReportError(
        {FROM_HERE, syncer::ModelError::Type::kPrefFailedToDeserializeValue});
}

const CatalogRecorder::Fields* CatalogRecorder::Pending() const {
  return Metadata().FindDict(kPending);
}

bool CatalogRecorder::PendingDeletion(const std::string& id) const {
  return Pending() && Pending()->FindBool(id) == false;
}

void CatalogRecorder::Load() {
  auto batch = std::make_unique<syncer::MetadataBatch>();
  const auto& dict = Metadata();
  sync_pb::DataTypeState state;
  // A parseable protobuf is insufficient authority to replay a deletion.
  // Reject the same malformed progress markers as the connection before
  // making the pending list visible to the host.
  int64_t marker = -1;
  bool valid =
      Decode(dict.Find(kState), state) &&
      state.initial_sync_state() == sync_pb::DataTypeState::INITIAL_SYNC_DONE &&
      state.progress_marker().data_type_id() ==
          sync_pb::EntitySpecifics::kPreferenceFieldNumber &&
      base::StringToInt64(state.progress_marker().token(), &marker) &&
      marker >= 0;
  auto rows = Read(nullptr);
  const auto* pending = Pending();
  if (dict.contains(kPending) && !pending)
    valid = false;
  if (pending) {
    for (auto [id, value] : *pending) {
      if (!ValidKey(prefix_ + id) ||
          (!value.is_dict() && value.GetIfBool() != false))
        valid = false;
      rows.erase(id);
    }
  }
  if (const auto* entities = dict.FindDict(kEntities)) {
    for (auto [key, value] : *entities) {
      auto data = std::make_unique<sync_pb::EntityMetadata>();
      if (!ValidKey(key) || !Decode(&value, *data) ||
          data->client_tag_hash() !=
              syncer::ClientTagHash::FromUnhashed(syncer::PREFERENCES, key)
                  .value() ||
          data->sequence_number() < data->acked_sequence_number()) {
        valid = false;
        break;
      }
      const auto id = key.substr(prefix_.size());
      const bool present = rows.erase(id) || (pending && pending->FindDict(id));
      if (data->is_deleted() ? (present || data->sequence_number() ==
                                               data->acked_sequence_number())
                             : !present)
        valid = false;
      batch->AddMetadata(key, std::move(data));
    }
  }
  if (pending) {
    for (auto [id, value] : *pending) {
      if (batch->GetAllMetadata().contains(prefix_ + id) != value.is_dict())
        valid = false;
    }
  }
  if (!valid || !rows.empty()) {
    // Never turn loss of a row or damaged metadata into permission to delete.
    if (dict.contains(kState) || dict.contains(kEntities) || pending ||
        dict.contains(kRemoved)) {
      auto reset = dict.Clone();
      reset.Remove(kState);
      reset.Remove(kEntities);
      reset.Remove(kPending);
      reset.Remove(kRemoved);
      if (!Save(std::move(reset)))
        return Fail();
    }
    batch = std::make_unique<syncer::MetadataBatch>();
  } else {
    batch->SetDataTypeState(state);
  }
  change_processor()->ModelReadyToSync(std::move(batch));
}

void CatalogRecorder::Transfer(Fields& dict, Changes changes) {
  CatalogMetadata metadata(dict);
  syncer::SyncMetadataStoreChangeList store(
      &metadata, syncer::PREFERENCES,
      base::BindRepeating(&syncer::DataTypeLocalChangeProcessor::ReportError,
                          change_processor()->GetWeakPtr()));
  changes->TransferChangesTo(&store);
}

bool CatalogRecorder::Record(Fields& dict,
                             const std::string& id,
                             const Fields* fields) {
  if (change_processor()->GetError())
    return false;
  auto* pending = dict.FindDict(kPending);
  const bool already_removed = pending && pending->FindBool(id) == false;
  // A rename while dismissal is deferred is local to the closing entry.
  if (fields && already_removed)
    return true;
  if (pending && pending->Remove(id))
    Cancel(id);
  if (!change_processor()->IsTrackingMetadata() || (!fields && already_removed))
    return true;
  auto changes = CreateMetadataChangeList();
  const auto key = prefix_ + id;
  if (fields) {
    auto json = base::WriteJson(*fields);
    if (!json) {
      Fail();
      return false;
    }
    change_processor()->Put(key, Entity(key, *json), changes.get());
  } else {
    change_processor()->Delete(key, syncer::DeletionOrigin::Unspecified(),
                               changes.get());
  }
  Transfer(dict, std::move(changes));
  return !change_processor()->GetError();
}

std::vector<std::string> CatalogRecorder::DeletedLinks(
    const std::string& hash) const {
  std::vector<std::string> result;
  const auto* links = Metadata().FindDict(kRemoved);
  const auto* ids = links ? links->FindList(hash) : nullptr;
  if (ids) {
    for (const auto& id : *ids) {
      if (!id.is_string() ||
          !base::Uuid::ParseLowercase(id.GetString()).is_valid())
        return {};
      result.push_back(id.GetString());
    }
  }
  return result;
}

// A recorder can be paused during startup or while disconnected.
bool CatalogRecorder::TracksRemovals() const {
  return signed_in_ && signed_in_.Run() &&
         change_processor()->IsTrackingMetadata();
}

bool CatalogRecorder::RecordRemoval(Fields& dict,
                                    const std::string& id,
                                    const bookmarks::BookmarkModel* model,
                                    const std::string& profile,
                                    const std::string& folder) {
  if (!Record(dict, id, nullptr))
    return false;
  const auto key = prefix_ + id;
  if (!model || !model->loaded() || !change_processor()->IsEntityUnsynced(key))
    return true;
  // The owner calls us in the catalog write, while the folder still exists.
  // A lone profile key means a known empty list. No list means unknown.
  base::ListValue removed;
  removed.Append(profile);
  auto collect = [&](const bookmarks::BookmarkNode* parent) {
    ui::TreeNodeIterator<const bookmarks::BookmarkNode> nodes(parent);
    while (nodes.has_next())
      removed.Append(nodes.Next()->uuid().AsLowercaseString());
  };
  if (prefix_ == "profile\n") {
    collect(model->bookmark_bar_node());
    collect(model->mobile_node());
    for (const auto& node : model->other_node()->children()) {
      std::string tag;
      if (node->GetMetaInfo("tangent.root", &tag)) {
        for (const auto& child : node->children()) {
          if (child->GetMetaInfo("tangent.favorites", &tag))
            collect(child.get());
        }
      } else {
        removed.Append(node->uuid().AsLowercaseString());
        collect(node.get());
      }
    }
  } else if (!folder.empty()) {
    auto* node = model->GetNodeByUuid(
        base::Uuid::ParseLowercase(folder),
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
    if (!node)
      return true;  // The list is unknown.
    collect(node);
  }
  dict.EnsureDict(kRemoved)->Set(Hash(key), std::move(removed));
  return true;
}

void CatalogRecorder::Finish(const std::string& id) {
  auto dict = Metadata().Clone();
  if (auto* pending = dict.FindDict(kPending); pending && pending->Remove(id)) {
    Cancel(id);
    if (!Save(std::move(dict)))
      Fail();
  }
}

void CatalogRecorder::Schedule() {
  if (!active_ || scheduled_)
    return;
  scheduled_ = true;
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(&CatalogRecorder::RunScheduled, weak_.GetWeakPtr()));
}

void CatalogRecorder::RunScheduled() {
  scheduled_ = false;
  if (active_)
    Resume();
}

void CatalogRecorder::Resume() {
  active_ = true;
  if (!Pending() || change_processor()->GetError())
    return;
  auto requests = Pending()->Clone();
  for (auto [id, value] : requests) {
    if (!active_ || change_processor()->GetError())
      return;
    auto* current = Pending() ? Pending()->Find(id) : nullptr;
    if (current && *current == value)
      Apply(id, value.GetIfDict());
  }
}

void CatalogRecorder::SignOut() {
  active_ = false;
  if (Pending()) {
    for (auto [id, value] : *Pending())
      Cancel(id);
  }
  if (!Pending() && !Metadata().contains(kRemoved))
    return;
  auto dict = Metadata().Clone();
  dict.Remove(kRemoved);
  dict.Remove(kPending);
  if (!Save(std::move(dict)))
    Fail();
}

CatalogRecorder::Error CatalogRecorder::MergeFullSyncData(
    Changes changes,
    syncer::EntityChangeList incoming) {
  auto batch = GetAllDataForDebugging();
  if (!batch) {
    changes->DropAllChanges();
    return change_processor()->GetError();
  }
  while (batch->HasNext()) {
    auto [key, data] = batch->Next();
    change_processor()->Put(key, std::move(data), changes.get());
  }
  return ApplyIncrementalSyncChanges(std::move(changes), std::move(incoming));
}

CatalogRecorder::Error CatalogRecorder::ApplyIncrementalSyncChanges(
    Changes changes,
    syncer::EntityChangeList incoming) {
  auto dict = Metadata().Clone();
  Transfer(dict, std::move(changes));
  if (!dict.contains(kState)) {
    if (Pending()) {
      for (auto [id, value] : *Pending())
        Cancel(id);
    }
    dict.Remove(kPending);
    dict.Remove(kRemoved);
  }
  for (const auto& change : incoming) {
    const auto& key = change->storage_key();
    if (!ValidKey(key))
      return syncer::ModelError(
          FROM_HERE, syncer::ModelError::Type::kPrefFailedToDeserializeValue);
    if (change_processor()->IsEntityUnsynced(key))
      continue;
    const auto id = key.substr(prefix_.size());
    auto* pending = dict.EnsureDict(kPending);
    if (change->type() == syncer::EntityChange::ACTION_DELETE) {
      if (pending->FindBool(id) == false)
        continue;
      pending->Set(id, false);
    } else {
      auto fields = base::JSONReader::ReadDict(
          change->data().specifics.preference().value(), base::JSON_PARSE_RFC);
      if (!fields)
        return syncer::ModelError(
            FROM_HERE, syncer::ModelError::Type::kPrefFailedToDeserializeValue);
      pending->Set(id, std::move(*fields));
    }
    Cancel(id);
  }
  if (!Save(std::move(dict)))
    return syncer::ModelError(
        FROM_HERE, syncer::ModelError::Type::kPrefFailedToDeserializeValue);
  if (!incoming.empty())
    Schedule();
  return change_processor()->GetError();
}

std::unique_ptr<syncer::DataBatch> CatalogRecorder::GetDataForCommit(
    StorageKeyList keys) {
  std::set<std::string> selected;
  for (const auto& key : keys) {
    if (!ValidKey(key)) {
      Fail();
      return nullptr;
    }
    selected.insert(key.substr(prefix_.size()));
  }
  auto rows = Read(&selected);
  if (rows.size() != selected.size()) {
    Fail();
    return nullptr;
  }
  return Batch(rows);
}

std::unique_ptr<syncer::DataBatch> CatalogRecorder::Batch(const Rows& rows) {
  auto batch = std::make_unique<syncer::MutableDataBatch>();
  for (const auto& [id, fields] : rows) {
    auto json = base::WriteJson(fields);
    if (!json) {
      Fail();
      return nullptr;
    }
    const auto key = prefix_ + id;
    batch->Put(key, Entity(key, *json));
  }
  return batch;
}

std::unique_ptr<syncer::DataBatch> CatalogRecorder::GetAllDataForDebugging() {
  return Batch(Read(nullptr));
}

std::string CatalogRecorder::GetStorageKey(
    const syncer::EntityData& data) const {
  return data.specifics.preference().name();
}
std::string CatalogRecorder::GetClientTag(
    const syncer::EntityData& data) const {
  return GetStorageKey(data);
}
bool CatalogRecorder::IsEntityDataValid(const syncer::EntityData& data) const {
  return ValidKey(GetStorageKey(data)) &&
         data.specifics.preference().has_value();
}
sync_pb::EntitySpecifics
CatalogRecorder::TrimAllSupportedFieldsFromRemoteSpecifics(
    const sync_pb::EntitySpecifics&) const {
  return {};
}

}  // namespace tangent
