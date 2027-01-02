// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/history_recorder.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <set>
#include <string_view>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/uuid.h"
#include "components/history/core/browser/expire_history_backend.h"
#include "components/history/core/browser/history_backend.h"
#include "components/history/core/browser/history_database.h"
#include "components/history/core/browser/sync/history_sync_bridge.h"
#include "components/sync/model/client_tag_based_data_type_processor.h"
#include "components/sync/model/data_type_controller_delegate.h"
#include "components/sync/model/metadata_batch.h"
#include "components/sync/model/mutable_data_batch.h"
#include "components/sync/model/sync_metadata_store_change_list.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "sql/database.h"
#include "sql/statement.h"
#include "sql/transaction.h"

namespace history {
namespace {

constexpr std::string_view kPrefix = "visits-deleted\n";
// How sync/chromium's bridge.rs names this device on a visit it gives back.
constexpr std::string_view kRestore = "tangent-restore:";
constexpr char kMembership[] = "tangent_history_membership";
constexpr char kState[] = "tangent_history_deletions_state";

syncer::ModelError DatabaseError() {
  return {FROM_HERE, syncer::ModelError::Type::kHistoryDatabaseError};
}

bool ValidName(std::string_view name) {
  return name.starts_with(kPrefix) &&
         base::Uuid::ParseLowercase(name.substr(kPrefix.size())).is_valid();
}

std::unique_ptr<syncer::EntityData> Directive(const std::string& name,
                                              const std::string& value,
                                              base::Time cutoff) {
  auto data = std::make_unique<syncer::EntityData>();
  data->name = name;
  data->creation_time = data->modification_time = cutoff;
  auto* pref = data->specifics.mutable_preference();
  pref->set_name(name);
  pref->set_value(value);
  return data;
}

}  // namespace

std::optional<HistoryRecorder::Scope> HistoryRecorder::Parse(
    const syncer::EntityData& entity) {
  auto value = base::JSONReader::ReadDict(entity.specifics.preference().value(),
                                          base::JSON_PARSE_RFC);
  if (!value) {
    return std::nullopt;
  }
  Scope scope;
  if (value->contains("url")) {
    auto* url = value->FindString("url");
    if (!url || !GURL(*url).is_valid()) {
      return std::nullopt;
    }
    scope.urls.emplace(*url);
  }
  if (value->contains("from") || value->contains("to")) {
    auto from = value->FindDouble("from");
    auto to = value->FindDouble("to");
    if (!from || !to || *from < 0 || *from > *to || *to > 253402300799999.0 ||
        *from != std::floor(*from) || *to != std::floor(*to)) {
      return std::nullopt;
    }
    scope.begin =
        base::Time::FromMillisecondsSinceUnixEpoch(static_cast<int64_t>(*from));
    scope.end = base::Time::FromMillisecondsSinceUnixEpoch(
        static_cast<int64_t>(*to) + 1);
  } else {
    if (scope.urls.empty() || entity.modification_time.is_null()) {
      return std::nullopt;
    }
    scope.end = base::Time::FromMillisecondsSinceUnixEpoch(
        entity.modification_time.InMillisecondsSinceUnixEpoch() + 1);
  }
  return scope;
}

bool HistoryRecorder::Skips(const sync_pb::HistorySpecifics& visit) const {
  return WasDeleted(visit) || IsStillHere(visit);
}

bool HistoryRecorder::IsStillHere(
    const sync_pb::HistorySpecifics& visit) const {
  if (!visit.originator_cache_guid().starts_with(kRestore)) {
    return false;
  }
  // List() leaves out a visit that isn't the end of its chain any more, and
  // the account then gives it back as if it were lost. Ask for the visit
  // itself, whatever its chain says now.
  sql::Statement row(db().GetUniqueStatement(
      "SELECT 1 FROM visits JOIN urls ON visits.url=urls.id "
      "WHERE visit_time=? AND urls.url=? "
      "AND IFNULL(originator_cache_guid,'')='' LIMIT 1"));
  row.BindTime(0, base::Time::FromDeltaSinceWindowsEpoch(base::Microseconds(
                      visit.visit_time_windows_epoch_micros())));
  row.BindString(
      1, visit.redirect_entries(visit.redirect_entries_size() - 1).url());
  return row.Step();
}

bool HistoryRecorder::WasDeleted(const sync_pb::HistorySpecifics& visit) const {
  if (pending_.empty()) {
    return false;
  }
  // Rust uses the last URL of the chain and inclusive milliseconds. It
  // filters later deliveries. Only a batch sent before confirmation can
  // still arrive here, ahead of the ack on the same history sequence.
  const auto at = base::Time::FromDeltaSinceWindowsEpoch(
      base::Microseconds(visit.visit_time_windows_epoch_micros()));
  const GURL page(
      visit.redirect_entries(visit.redirect_entries_size() - 1).url());
  return std::ranges::any_of(pending_, [&](const auto& entry) {
    const auto& scope = entry.second;
    return scope.begin <= at && at < scope.end &&
           (scope.urls.empty() || scope.urls.contains(page));
  });
}

HistoryRecorder* HistoryRecorder::From(HistoryBackend& backend) {
  return backend.history_recorder_.get();
}

HistoryRecorder::HistoryRecorder(HistoryBackend& backend)
    : DataTypeSyncBridge(
          std::make_unique<syncer::ClientTagBasedDataTypeProcessor>(
              syncer::PREFERENCES,
              base::DoNothing())),
      backend_(backend) {
  backend.SetSyncTransportState(syncer::SyncService::TransportState::ACTIVE);
  if (!backend.db_ || !Load()) {
    Fail();
    return;
  }
  backend.history_sync_bridge_->skips_ =
      base::BindRepeating(&HistoryRecorder::Skips, base::Unretained(this));
}

HistoryRecorder::~HistoryRecorder() {
  backend_->history_sync_bridge_->skips_.Reset();
}

bool HistoryRecorder::Prepare(const std::string& membership) {
  if (membership.empty() || !backend_->db_ || change_processor()->GetError()) {
    return false;
  }
  auto& meta = backend_->db_->meta_table_;
  {
    sql::Statement row(
        db().GetUniqueStatement("SELECT value FROM meta WHERE key=?"));
    row.BindString(0, kMembership);
    if (row.Step() && row.ColumnString(0) == membership) {
      return true;
    }
    if (!row.Succeeded()) {
      return false;
    }
  }
  // This runs behind any old controller's stop, before the next start.
  // Key replacement and an expired session retain the membership.
  sql::Transaction transaction(&db());
  if (!transaction.Begin()) {
    return false;
  }
  change_processor()->GetControllerDelegate()->ClearMetadataIfStopped();
  if (change_processor()->GetError() ||
      change_processor()->IsTrackingMetadata() ||
      !db().Execute("DELETE FROM tangent_history_deletions") ||
      !meta.DeleteKey(kState) || !meta.SetValue(kMembership, membership) ||
      !transaction.Commit()) {
    return false;
  }
  joined_ = false;
  pending_.clear();
  backend_->Commit();
  return true;
}

sql::Database& HistoryRecorder::db() const {
  return backend_->db_->GetDB();
}

void HistoryRecorder::Fail() {
  change_processor()->ReportError(DatabaseError());
}

bool HistoryRecorder::Load() {
  if (!db().Execute("CREATE TABLE IF NOT EXISTS tangent_history_deletions("
                    "name TEXT PRIMARY KEY,value TEXT NOT NULL,"
                    "cutoff INTEGER NOT NULL,metadata BLOB)")) {
    return false;
  }
  auto batch = std::make_unique<syncer::MetadataBatch>();
  std::string bytes;
  if (backend_->db_->meta_table_.GetValue(kState, &bytes)) {
    sync_pb::DataTypeState state;
    if (!state.ParseFromString(bytes)) {
      return false;
    }
    batch->SetDataTypeState(state);
    joined_ = true;
  }
  sql::Statement rows(
      db().GetUniqueStatement("SELECT name,value,cutoff,metadata,metadata IS "
                              "NULL FROM tangent_history_deletions"));
  bool needs_merge = false;
  while (rows.Step()) {
    auto data = Directive(rows.ColumnString(0), rows.ColumnString(1),
                          rows.ColumnTime(2));
    auto scope = Parse(*data);
    if (!scope || !ValidName(data->name)) {
      return false;
    }
    // HistoryBackend can commit the request before clearing any visits or
    // between batches. Finish locally before the processor can take an ack.
    // Keep the wire scope for arrivals, but don't round the local cutoff up.
    pending_.emplace(data->name, *scope);
    scope->end = std::min(scope->end, data->modification_time);
    if (!Apply(*scope)) {
      return false;
    }
    // A deletion recorded after a processor failure has no sequence yet.
    // Reoffer the pending rows with their original IDs in a fresh merge.
    if (rows.ColumnInt(4)) {
      needs_merge = true;
      continue;
    }
    auto metadata = std::make_unique<sync_pb::EntityMetadata>();
    if (!metadata->ParseFromString(rows.ColumnString(3))) {
      return false;
    }
    batch->AddMetadata(rows.ColumnString(0), std::move(metadata));
  }
  if (!rows.Succeeded()) {
    return false;
  }
  if (!pending_.empty()) {
    backend_->Commit();
  }
  if (needs_merge) {
    batch = std::make_unique<syncer::MetadataBatch>();
  }
  change_processor()->ModelReadyToSync(std::move(batch));
  return true;
}

void HistoryRecorder::List(int64_t before, Page reply) {
  if (!backend_->db_ || !backend_->history_sync_bridge_ ||
      !backend_->history_sync_bridge_->change_processor()
           ->IsTrackingMetadata()) {
    return std::move(reply).Run(-1, {});
  }
  // A listed visit may have no other sync receipt to recover it after a
  // crash. Commit once before reading down from the highest visit ID.
  if (before == std::numeric_limits<int64_t>::max()) {
    backend_->Commit();
  }
  // Page by immutable visit ID, including when several chains have the same
  // timestamp. Bound rows scanned even if most are older than 90 days.
  sql::Statement ids(db().GetUniqueStatement(
      "SELECT id,visit_time FROM visits WHERE id<? ORDER BY id DESC LIMIT 64"));
  ids.BindInt64(0, before);
  const base::Time since = base::Time::Now() - base::Days(90);
  std::vector<std::string> page;
  int64_t next = 0;
  while (ids.Step()) {
    next = ids.ColumnInt64(0);
    if (ids.ColumnTime(1) < since) {
      continue;
    }
    VisitRow row;
    if (!backend_->db_->GetRowForVisit(next, &row)) {
      return std::move(reply).Run(-1, {});
    }
    if (!(row.transition & ui::PAGE_TRANSITION_CHAIN_END) ||
        backend_->db_->GetVisitSource(next) == SOURCE_ACTOR) {
      continue;
    }
    for (auto& data :
         backend_->history_sync_bridge_->QueryRedirectChainAndMakeEntityData(
             row, nullptr)) {
      page.push_back(data->specifics.history().SerializeAsString());
    }
  }
  std::move(reply).Run(ids.Succeeded() ? next : -1, std::move(page));
}

void HistoryRecorder::Record(const std::set<GURL>& urls,
                             const DeletionTimeRange& range) {
  // Joining must not export earlier removals. The persisted state outlives
  // the connection and a processor error does not revoke membership.
  if (!joined_) {
    return;
  }
  const auto now = base::Time::Now();
  base::DictValue fields;
  if (range.IsValid()) {
    const auto from = std::max(base::Time::UnixEpoch(), range.begin());
    const auto end =
        range.end().is_null() || range.end().is_max() ? now : range.end();
    if (end <= from) {
      return;
    }
    fields.Set("from",
               static_cast<double>(from.InMillisecondsSinceUnixEpoch()));
    fields.Set(
        "to",
        static_cast<double>(
            (end - base::Microseconds(1)).InMillisecondsSinceUnixEpoch()));
  } else if (urls.empty()) {
    return;
  }
  sql::Transaction transaction(&db());
  if (!transaction.Begin()) {
    return Fail();
  }
  auto save = [&](const GURL& url) {
    if (!url.is_empty()) {
      fields.Set("url", url.spec());
    }
    auto json = base::WriteJsonWithOptions(
        fields, base::OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION);
    return json && Store(*json, now);
  };
  if (urls.empty()) {
    if (!save(GURL())) {
      return Fail();
    }
  } else {
    for (const auto& url : urls) {
      if (url.is_valid() && !save(url)) {
        return Fail();
      }
    }
  }
  if (!transaction.Commit()) {
    Fail();
  }
}

bool HistoryRecorder::Store(std::string value, base::Time cutoff) {
  const auto name =
      std::string(kPrefix) + base::Uuid::GenerateRandomV4().AsLowercaseString();
  sql::Statement insert(db().GetUniqueStatement(
      "INSERT INTO tangent_history_deletions(name,value,cutoff) "
      "VALUES(?,?,?)"));
  insert.BindString(0, name);
  insert.BindString(1, value);
  insert.BindTime(2, cutoff);
  if (!insert.Run()) {
    return false;
  }
  auto data = Directive(name, value, cutoff);
  auto scope = Parse(*data);
  if (!scope) {
    return false;
  }
  pending_.emplace(name, std::move(*scope));
  if (change_processor()->IsTrackingMetadata() &&
      !change_processor()->GetError()) {
    syncer::SyncMetadataStoreChangeList changes(
        this, syncer::PREFERENCES,
        base::BindRepeating(&syncer::DataTypeLocalChangeProcessor::ReportError,
                            change_processor()->GetWeakPtr()));
    change_processor()->Put(name, std::move(data), &changes);
    return !change_processor()->GetError();
  }
  return true;
}

HistoryRecorder::Error HistoryRecorder::MergeFullSyncData(
    Changes changes,
    syncer::EntityChangeList incoming) {
  auto rows = GetAllDataForDebugging();
  if (!rows) {
    changes->DropAllChanges();
    return DatabaseError();
  }
  while (rows->HasNext()) {
    auto [name, data] = rows->Next();
    change_processor()->Put(name, std::move(data), changes.get());
  }
  return ApplyIncrementalSyncChanges(std::move(changes), std::move(incoming));
}

bool HistoryRecorder::Apply(const Scope& scope) {
  // No intermediate commit. This operation and its progress marker must be
  // durable together. Expiration never emits another local directive.
  sql::Statement remaining;
  if (scope.urls.empty()) {
    backend_->expirer_.ExpireHistoryBetween({}, std::nullopt, scope.begin,
                                            scope.end, false);
    remaining.Assign(db().GetUniqueStatement(
        "SELECT 1 FROM visits JOIN urls ON visits.url=urls.id "
        "WHERE visit_time>=? AND visit_time<? LIMIT 1"));
  } else {
    // The range is usually all of history. ExpireHistoryBetween would read
    // every visit in it, once for each address.
    const GURL& url = *scope.urls.begin();
    VisitVector visits;
    if (const URLID id = backend_->db_->GetRowForURL(url, nullptr)) {
      backend_->db_->GetVisitsForURL(id, &visits);
    }
    std::erase_if(visits, [&](const VisitRow& visit) {
      return visit.visit_time < scope.begin || visit.visit_time >= scope.end;
    });
    if (!visits.empty()) {
      // ExpireVisits would announce a removal by the user on this device, and
      // that also clears the last session and recently closed tabs.
      backend_->expirer_.ExpireVisitsInternal(
          visits, DeletionTimeRange(scope.begin, scope.end), scope.urls,
          ExpireHistoryBackend::DELETION_EXPIRED, DeletionInfo::Reason::kOther);
    }
    remaining.Assign(db().GetUniqueStatement(
        "SELECT 1 FROM visits JOIN urls ON visits.url=urls.id "
        "WHERE visit_time>=? AND visit_time<? AND urls.url=? LIMIT 1"));
    remaining.BindString(2, url.spec());
  }
  remaining.BindTime(0, scope.begin);
  remaining.BindTime(1, scope.end);
  return !remaining.Step() && remaining.Succeeded();
}

HistoryRecorder::Error HistoryRecorder::ApplyIncrementalSyncChanges(
    Changes changes,
    syncer::EntityChangeList incoming) {
  if (!backend_->db_) {
    changes->DropAllChanges();
    return DatabaseError();
  }
  sql::Transaction transaction(&db());
  if (!transaction.Begin()) {
    changes->DropAllChanges();
    return DatabaseError();
  }
  for (const auto& change : incoming) {
    if (change->type() == syncer::EntityChange::ACTION_DELETE) {
      continue;
    }
    auto scope = Parse(change->data());
    if (!scope || !Apply(*scope)) {
      changes->DropAllChanges();
      return DatabaseError();
    }
  }
  syncer::SyncMetadataStoreChangeList store(
      this, syncer::PREFERENCES,
      base::BindRepeating(&syncer::DataTypeLocalChangeProcessor::ReportError,
                          change_processor()->GetWeakPtr()));
  changes->TransferChangesTo(&store);
  if (auto error = change_processor()->GetError()) {
    return error;
  }
  if (!transaction.Commit()) {
    return DatabaseError();
  }
  for (const auto& key : change_processor()->GetAllTrackedStorageKeys()) {
    if (!change_processor()->IsEntityUnsynced(key)) {
      change_processor()->UntrackEntityForStorageKey(key);
    }
  }
  backend_->ScheduleCommit();
  return std::nullopt;
}

std::unique_ptr<syncer::DataBatch> HistoryRecorder::GetAllDataForDebugging() {
  auto batch = std::make_unique<syncer::MutableDataBatch>();
  sql::Statement rows(db().GetUniqueStatement(
      "SELECT name,value,cutoff FROM tangent_history_deletions"));
  while (rows.Step()) {
    batch->Put(rows.ColumnString(0),
               Directive(rows.ColumnString(0), rows.ColumnString(1),
                         rows.ColumnTime(2)));
  }
  if (!rows.Succeeded()) {
    Fail();
    return nullptr;
  }
  return batch;
}

std::unique_ptr<syncer::DataBatch> HistoryRecorder::GetDataForCommit(
    StorageKeyList keys) {
  auto batch = std::make_unique<syncer::MutableDataBatch>();
  sql::Statement row(db().GetUniqueStatement(
      "SELECT value,cutoff FROM tangent_history_deletions WHERE name=?"));
  for (const auto& key : keys) {
    row.Reset(true);
    row.BindString(0, key);
    if (!row.Step()) {
      Fail();
      return nullptr;
    }
    batch->Put(key, Directive(key, row.ColumnString(0), row.ColumnTime(1)));
  }
  return batch;
}

std::string HistoryRecorder::GetStorageKey(
    const syncer::EntityData& data) const {
  return data.specifics.preference().name();
}

std::string HistoryRecorder::GetClientTag(
    const syncer::EntityData& data) const {
  return GetStorageKey(data);
}

bool HistoryRecorder::IsEntityDataValid(const syncer::EntityData& data) const {
  return ValidName(GetStorageKey(data)) && Parse(data).has_value();
}

sync_pb::EntitySpecifics
HistoryRecorder::TrimAllSupportedFieldsFromRemoteSpecifics(
    const sync_pb::EntitySpecifics&) const {
  return {};
}

bool HistoryRecorder::UpdateEntityMetadata(
    syncer::DataType,
    const std::string& key,
    const sync_pb::EntityMetadata& metadata) {
  // These immutable entries have no local value after confirmation. Remote
  // entries have no row to retire.
  if (metadata.sequence_number() == metadata.acked_sequence_number()) {
    sql::Statement remove(db().GetUniqueStatement(
        "DELETE FROM tangent_history_deletions WHERE name=?"));
    remove.BindString(0, key);
    if (!remove.Run()) {
      return false;
    }
    pending_.erase(key);
    return true;
  }
  sql::Statement save(db().GetUniqueStatement(
      "UPDATE tangent_history_deletions SET metadata=? WHERE name=?"));
  save.BindString(0, metadata.SerializeAsString());
  save.BindString(1, key);
  return save.Run() && db().GetLastChangeCount() == 1;
}

bool HistoryRecorder::ClearEntityMetadata(syncer::DataType,
                                          const std::string& key) {
  sql::Statement clear(db().GetUniqueStatement(
      "UPDATE tangent_history_deletions SET metadata=NULL WHERE name=?"));
  clear.BindString(0, key);
  return clear.Run();
}

bool HistoryRecorder::UpdateDataTypeState(syncer::DataType,
                                          const sync_pb::DataTypeState& state) {
  if (!backend_->db_->meta_table_.SetValue(kState, state.SerializeAsString())) {
    return false;
  }
  joined_ = true;
  return true;
}

bool HistoryRecorder::ClearDataTypeState(syncer::DataType) {
  if (!backend_->db_->meta_table_.DeleteKey(kState)) {
    return false;
  }
  joined_ = false;
  return true;
}

}  // namespace history
