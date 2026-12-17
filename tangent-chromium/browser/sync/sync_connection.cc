// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/sync_connection.h"

#include <algorithm>
#include <atomic>
#include <limits>

#include "base/functional/bind.h"
#include "base/hash/hash.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/bind_post_task.h"
#include "base/task/sequenced_task_runner.h"
#include "components/sync/protocol/sync_entity.pb.h"
#include "tangent/browser/saved_tabs/space_folder_retirement.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "third_party/protobuf/src/google/protobuf/io/coded_stream.h"
#include "third_party/protobuf/src/google/protobuf/io/zero_copy_stream_impl_lite.h"
#include "third_party/protobuf/src/google/protobuf/wire_format_lite.h"

namespace tangent {
namespace {

// Owned by the model sequence, which can outlive the connection.
class QueueProxy final : public syncer::CommitQueue {
 public:
  QueueProxy(std::shared_ptr<std::atomic_bool> posted,
             base::RepeatingClosure nudge)
      : posted_(std::move(posted)),
        nudge_(base::BindPostTaskToCurrentDefault(base::BindRepeating(
            [](std::shared_ptr<std::atomic_bool> posted,
               base::RepeatingClosure notify) {
              posted->store(false);
              notify.Run();
            },
            posted_,
            std::move(nudge)))) {}

  // Cold bookmarks can finish thousands of favicon reads in one turn.
  // One outstanding notification covers them all. Clear it on the receiving
  // sequence before fetching, so an edit during the fetch still wakes it.
  void NudgeForCommit() override {
    if (!posted_->exchange(true)) {
      nudge_.Run();
    }
  }

 private:
  const std::shared_ptr<std::atomic_bool> posted_;
  base::RepeatingClosure nudge_;
};

}  // namespace

SyncConnection::SyncConnection(
    std::unique_ptr<syncer::DataTypeController> controller,
    std::unique_ptr<SyncChannel> channel,
    std::string device,
    Report report,
    List list,
    BookmarkFolders folders,
    DeletedLinks deleted_links)
    : controller_(std::move(controller)),
      channel_(std::move(channel)),
      device_(std::move(device)),
      report_(std::move(report)),
      list_(std::move(list)),
      folders_(std::move(folders)),
      deleted_links_(std::move(deleted_links)) {}

SyncConnection::~SyncConnection() {
  Stop();
}

void SyncConnection::Start(base::ScopedClosureRunner stopped) {
  stopped_ = std::move(stopped);
  CHECK(phase_ == Phase::kNew);
  if (device_.empty() || !channel_->Listen(base::BindRepeating(
                             &SyncConnection::Receive, weak_.GetWeakPtr()))) {
    return Fail("Could not open the sync connection");
  }
  if (controller_->type() == syncer::BOOKMARKS) {
    if (!folders_.read || folders_.profile.empty() || !folders_.find_space ||
        !folders_.ensure || !folders_.is_moving || !folders_.on_moves_finished) {
      return Fail("Missing bookmark folder provider");
    }
    auto resume = base::BindRepeating(&SyncConnection::MovesFinished,
                                      weak_.GetWeakPtr());
    moves_finished_ = std::move(folders_.on_moves_finished).Run(std::move(resume));
    if (!moves_finished_) {
      return Fail("Could not subscribe to space moves");
    }
  }
  phase_ = Phase::kLoading;
  Load();
}

void SyncConnection::Load() {
  syncer::ConfigureContext context;
  context.cache_guid = device_;
  context.configuration_start_time = base::Time::Now();
  controller_->LoadModels(context, base::BindRepeating(&SyncConnection::Loaded,
                                                       weak_.GetWeakPtr()));
}

void SyncConnection::Loaded(const std::optional<syncer::ModelError>& error) {
  if (error) {
    return Fail(error->ToString());
  }
  if (!channel_->Active()) {
    return Stop();
  }
  active_ = controller_->Connect();
  if (!active_->type_processor) {
    return Fail("Missing sync processor");
  }
  if (phase_ == Phase::kClearing) {
    return Connect(true);
  }
  const auto& token = active_->data_type_state.progress_marker().token();
  int64_t marker = -1;
  if (!token.empty() && (!base::StringToInt64(token, &marker) || marker < 0)) {
    return Fail("Invalid sync progress marker");
  }
  phase_ = Phase::kStarting;
  Send(Request::kStart, marker);
}

void SyncConnection::Connect(bool fresh) {
  posted_ = std::make_shared<std::atomic_bool>(false);
  active_->type_processor->ConnectSync(std::make_unique<QueueProxy>(
      posted_, base::BindRepeating(&SyncConnection::NudgeForCommit,
                                   weak_.GetWeakPtr())));
  auto& state = active_->data_type_state;
  state.clear_encryption_key_name();
  if (fresh) {
    state.set_initial_sync_state(sync_pb::DataTypeState::INITIAL_SYNC_DONE);
    state.mutable_progress_marker()->set_data_type_id(
        syncer::GetSpecificsFieldNumberFromDataType(controller_->type()));
    if (!Give(0, first_)) {
      return;
    }
    first_.clear();
  }
  Fetch();
}

void SyncConnection::Send(Request request, int64_t marker, const Batch& data) {
  if (!channel_->Send(request, marker, data)) {
    Fail("Sync engine unavailable");
  }
}

void SyncConnection::Receive(Reply reply, int64_t number, Batch data) {
  if (!channel_->Active()) {
    return Stop();
  }
  if (reply == Reply::kReady) {
    return NudgeForCommit();
  }
  // A rejected page owns no part of the next confirmation. Release its
  // sequences on the old processor before a fresh start can disconnect it.
  if (phase_ == Phase::kCommitting &&
      (reply == Reply::kFailed || reply == Reply::kWaiting ||
       reply == Reply::kFirst)) {
    active_->type_processor->OnCommitCompleted(active_->data_type_state, {},
                                               {});
    pending_.clear();
  }
  if (reply == Reply::kFailed) {
    std::string error = data.at(0);
    if (phase_ == Phase::kStarting) {
      return Fail(std::move(error));
    }
    deferred_.clear();
    phase_ = Phase::kIdle;
    report_.Run(Result::kRetry, std::move(error));
    return;
  }
  switch (reply) {
    case Reply::kFolders:
      awaiting_folders_ = true;
      if (number) {
        folders_.ensure.Run(std::nullopt, "");
      }
      for (const auto& id : data) {
        const auto uuid = base::Uuid::ParseLowercase(id);
        if (!uuid.is_valid()) {
          continue;
        }
        const auto space = folders_.find_space.Run(id);
        if (space && space->id.value() == id &&
            space->lifetime == workspace::SpaceLifetime::kDurable &&
            space->profile_key.value() == folders_.profile) {
          folders_.ensure.Run(uuid, space->name);
        }
      }
      return;
    case Reply::kList:
      if (!list_) {
        return Fail("Missing sync listing");
      }
      list_.Run(number, base::BindPostTaskToCurrentDefault(
                            base::BindOnce(&SyncConnection::Listed,
                                           weak_.GetWeakPtr())));
      return;
    case Reply::kListed:
      // Fetch edits made while listing before asking for updates again.
      return Fetch();
    case Reply::kFatal:
      return Fail(std::move(data.front()));
    case Reply::kWaiting:
      phase_ = Phase::kIdle;
      return;
    case Reply::kFirst:
      deferred_.clear();
      nudged_ = false;
      first_ = std::move(data);
      if (active_->data_type_state.initial_sync_state() ==
          sync_pb::DataTypeState::INITIAL_SYNC_STATE_UNSPECIFIED) {
        return Connect(true);
      }
      // Rust rejected a previously initialized store. Disconnect the old
      // proxy before asking the controller to clear only sync metadata.
      phase_ = Phase::kClearing;
      active_->type_processor->DisconnectSync();
      active_.reset();
      controller_->Stop(
          syncer::CLEAR_METADATA,
          base::BindOnce(&SyncConnection::Load, weak_.GetWeakPtr()));
      return;
    case Reply::kResume:
      return Connect(false);
    case Reply::kCommitted:
      Confirm(number, data);
      return Fetch();
    case Reply::kUpdates:
      if (number && !Give(number, data)) {
        return;
      }
      deferred_.clear();
      phase_ = Phase::kSettled;
      if (nudged_) {
        return Fetch();
      }
      report_.Run(Result::kDelivered, {});
      return;
    case Reply::kReady:
    case Reply::kFailed:
      NOTREACHED();
  }
}

void SyncConnection::Listed(int64_t next, Batch page) {
  if (!channel_->Active()) {
    return Stop();
  }
  if (next < 0) {
    return Fail("Could not list sync data");
  }
  Send(Request::kPage, next, page);
}

void SyncConnection::NudgeForCommit() {
  if (phase_ == Phase::kIdle || phase_ == Phase::kSettled) {
    Fetch();
  } else if (phase_ == Phase::kUpdating || phase_ == Phase::kFetching) {
    nudged_ = true;
  }
}

void SyncConnection::MovesFinished() {
  // A move can start and finish while the processor's reply is posted.
  // Discard that page before asking for the current sequences.
  if (phase_ == Phase::kFetching) {
    phase_ = Phase::kRefetchAfterMove;
    return;
  }
  NudgeForCommit();
}

void SyncConnection::Fetch() {
  if (!channel_->Active()) {
    return Stop();
  }
  if (folders_.is_moving && folders_.is_moving.Run()) {
    phase_ = Phase::kIdle;
    return;
  }
  phase_ = Phase::kFetching;
  nudged_ = false;
  // Deferred rows may head every page, even after a successful commit.
  active_->type_processor->GetLocalChanges(
      128 + deferred_.size(), std::numeric_limits<size_t>::max(),
      base::BindOnce(
          [](scoped_refptr<base::SequencedTaskRunner> runner,
             base::WeakPtr<SyncConnection> connection,
             syncer::CommitRequestDataList&& changes, bool more) {
            runner->PostTask(FROM_HERE, base::BindOnce(&SyncConnection::Fetched,
                                                       std::move(connection),
                                                       std::move(changes), more));
          },
          base::SequencedTaskRunner::GetCurrentDefault(), weak_.GetWeakPtr()));
}

void SyncConnection::Fetched(syncer::CommitRequestDataList changes, bool more) {
  if (!channel_->Active()) {
    return Stop();
  }
  if (phase_ == Phase::kRefetchAfterMove ||
      (folders_.is_moving && folders_.is_moving.Run())) {
    if (!changes.empty()) {
      active_->type_processor->OnCommitCompleted(active_->data_type_state, {},
                                                 {});
    }
    if (phase_ == Phase::kRefetchAfterMove) {
      return Fetch();
    }
    phase_ = Phase::kIdle;
    return;
  }
  Batch batch;
  outside_space_changes_ = 0;
  for (auto& change : changes) {
    auto& entity = *change->entity;
    const auto& hash = entity.client_tag_hash.value();
    Batch local;
    bool outside = false;
    if (folders_.space_for_bookmark && !entity.is_deleted()) {
      auto space = folders_.space_for_bookmark.Run(
          entity.specifics.bookmark().guid());
      if (space) {
        auto owner = folders_.find_space.Run(*space);
        if (owner) {
          local.push_back(owner->profile_key.value());
        }
        outside = !owner || local.front() != folders_.profile;
      }
    } else if (controller_->type() == syncer::BOOKMARKS && entity.is_deleted() &&
               entity.deletion_origin &&
               entity.deletion_origin->file_name_hash() ==
                   base::PersistentHash(SpaceFolderRetirement().file_name())) {
      local.emplace_back("retired");
    } else if (deleted_links_ && entity.is_deleted()) {
      local = deleted_links_.Run(hash);
    }
    auto it = deferred_.find(hash);
    if (it != deferred_.end() && it->second == change->sequence_number) {
      // Only this exact deferred sequence is allowed to sleep until the
      // catalog wakes us. IsMoving above also guards an incomplete catalog.
      if (outside) {
        ++outside_space_changes_;
      }
      continue;
    }
    sync_pb::SyncEntity wire;
    wire.set_client_tag_hash(hash);
    wire.set_version(change->base_version);
    wire.set_mtime(entity.modification_time.InMillisecondsSinceUnixEpoch());
    wire.set_deleted(entity.is_deleted());
    *wire.mutable_specifics() = std::move(entity.specifics);
    batch.push_back(wire.SerializeAsString());
    // Our local commit reader (Entity::read) is the only reader of this
    // additional field. It is outside EntitySpecifics and the account format.
    if (!local.empty()) {
      google::protobuf::io::StringOutputStream stream(&batch.back());
      google::protobuf::io::CodedOutputStream output(&stream);
      for (const auto& value : local) {
        google::protobuf::internal::WireFormatLite::WriteString(50001, value,
                                                               &output);
      }
    }
    auto& response = pending_.emplace_back();
    response.id = hash;
    response.client_tag_hash = entity.client_tag_hash;
    response.sequence_number = change->sequence_number;
    response.specifics_hash = std::move(change->specifics_hash);
  }
  if (!batch.empty()) {
    phase_ = Phase::kCommitting;
    return Send(Request::kCommit, 0, batch);
  }
  if (!changes.empty()) {
    active_->type_processor->OnCommitCompleted(active_->data_type_state, {},
                                               {});
  }
  if (more) {
    // Nothing new was ready. The processor will nudge when it can make
    // progress. A nudge may already have arrived during this fetch.
    phase_ = Phase::kIdle;
    if (nudged_) {
      Fetch();
    }
    return;
  }
  phase_ = Phase::kUpdating;
  if (controller_->type() == syncer::BOOKMARKS) {
    awaiting_folders_ = false;
    return Send(Request::kUpdates, 0, folders_.read.Run());
  }
  Send(Request::kUpdates);
}

void SyncConnection::Confirm(int64_t number, const Batch& later) {
  std::erase_if(pending_, [&](auto& response) {
    const auto& hash = response.client_tag_hash.value();
    if (std::ranges::find(later, hash) != later.end()) {
      deferred_[hash] = response.sequence_number;
      return true;
    }
    deferred_.erase(hash);
    response.response_version = number;
    return false;
  });
  auto& state = active_->data_type_state;
  state.mutable_progress_marker()->set_token(base::NumberToString(number));
  active_->type_processor->OnCommitCompleted(state, pending_, {});
  pending_.clear();
}

bool SyncConnection::Give(int64_t number, const Batch& data) {
  syncer::UpdateResponseDataList updates;
  for (const auto& bytes : data) {
    sync_pb::SyncEntity wire;
    if (!wire.ParseFromString(bytes)) {
      Fail("Invalid SyncEntity");
      return false;
    }
    auto& update = updates.emplace_back();
    update.response_version = wire.version();
    auto& entity = update.entity;
    entity.id = wire.id_string();
    entity.server_defined_unique_tag = wire.server_defined_unique_tag();
    entity.client_tag_hash =
        syncer::ClientTagHash::FromHashed(wire.client_tag_hash());
    entity.modification_time =
        base::Time::FromMillisecondsSinceUnixEpoch(wire.mtime());
    entity.creation_time =
        base::Time::FromMillisecondsSinceUnixEpoch(wire.ctime());
    entity.specifics = std::move(*wire.mutable_specifics());
  }
  auto& state = active_->data_type_state;
  state.mutable_progress_marker()->set_token(base::NumberToString(number));
  active_->type_processor->OnUpdateReceived(state, std::move(updates),
                                            std::nullopt);
  return true;
}

void SyncConnection::Fail(std::string error) {
  Stop();
  report_.Run(Result::kFailed, std::move(error));
}

void SyncConnection::Stop() {
  if (phase_ == Phase::kStopped) {
    return;
  }
  phase_ = Phase::kStopped;
  weak_.InvalidateWeakPtrs();
  moves_finished_ = {};
  channel_.reset();
  if (active_ && active_->type_processor) {
    active_->type_processor->DisconnectSync();
  }
  active_.reset();
  // A stop while loading completes only after the delegate has started.
  // Retain the controller through that callback and retire it off its stack.
  auto* controller = controller_.get();
  controller->Stop(syncer::KEEP_METADATA,
                   base::BindPostTaskToCurrentDefault(base::BindOnce(
                       [](std::unique_ptr<syncer::DataTypeController>,
                          base::ScopedClosureRunner) {},
                       std::move(controller_), std::move(stopped_))));
}

}  // namespace tangent
