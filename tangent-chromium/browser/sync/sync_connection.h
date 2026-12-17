// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_SYNC_CONNECTION_H_
#define TANGENT_BROWSER_SYNC_SYNC_CONNECTION_H_

#include <atomic>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/callback_list.h"
#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/weak_ptr.h"
#include "base/uuid.h"
#include "components/sync/engine/commit_queue.h"
#include "components/sync/engine/data_type_activation_response.h"
#include "components/sync/service/data_type_controller.h"

namespace tangent {

namespace workspace {
struct SpaceRecord;
}

struct SyncPort;
extern "C" void tangent_sync_stop(const SyncPort* port, bool quitting = false);
bool WakeSyncPort(const SyncPort* port);
void DropSyncPort(SyncPort* port);
void ForgetDeletedProfile(const SyncPort& port, const std::string& profile);

struct BookmarkCopy {
  std::string hash;
  std::string position;
  int64_t source_version;  // -2 when no source tracker row exists.
  int64_t target_version;
};

void CopyBookmarkBases(const SyncPort& port,
                       const std::string& from,
                       const std::string& to,
                       const std::vector<BookmarkCopy>& rows,
                       base::OnceCallback<void(bool)> done);

// In display order, one (previous order or empty, native ID) per row.
std::vector<std::string> ArrangeCatalog(
    const std::vector<std::pair<std::string, std::string>>& entries);

// One ordered stream. Batches are serialized SyncEntity messages. Commit
// replies contain the client tag hashes deferred by the bridge.
class SyncChannel {
 public:
  enum class Request : uint32_t { kStart, kCommit, kUpdates, kPage };
  enum class Reply : uint32_t {
    kReady,
    kResume,
    kFirst,
    kCommitted,
    kUpdates,
    kFailed,
    kWaiting,
    kFatal,
    kList,
    kListed,
    kFolders
  };
  using Batch = std::vector<std::string>;
  using Profiles = base::RepeatingCallback<Batch()>;
  using Receive = base::RepeatingCallback<void(Reply, int64_t, Batch)>;

  static std::unique_ptr<SyncChannel> Create(const SyncPort& port,
                                             std::string profile,
                                             syncer::DataType type,
                                             uint32_t store = 0,
                                             Profiles profiles = {});
  virtual ~SyncChannel() = default;
  virtual bool Listen(Receive receive) = 0;
  virtual bool Active() const = 0;
  virtual bool Send(Request request, int64_t marker, const Batch& data) = 0;
};

// Owned on the controller sequence. A new instance represents a new start.
class SyncConnection final : public syncer::CommitQueue {
 public:
  enum class Result { kDelivered, kRetry, kFailed };
  using Report = base::RepeatingCallback<void(Result, std::string)>;

  // The owner lists earlier entries on its model sequence. A positive cursor
  // requests another page, zero ends the listing and a negative value fails it.
  using Page = base::OnceCallback<void(int64_t, SyncChannel::Batch)>;
  using List = base::RepeatingCallback<void(int64_t, Page)>;

  // Only bookmarks have device-local containers. Read their BookmarkSpecifics
  // before asking for updates. A kFolders reply requests favorites and/or
  // spaces by local ID and always precedes the ordinary updates reply.
  struct BookmarkFolders {
    base::RepeatingCallback<SyncChannel::Batch()> read;
    // Resolve each request against the current workspace binding. A null
    // UUID asks the profile's saved-tab bridge for Favorites.
    std::string profile;
    base::RepeatingCallback<std::optional<workspace::SpaceRecord>(
        const std::string&)> find_space;
    base::RepeatingCallback<void(const std::optional<base::Uuid>&,
                                 const std::string&)> ensure;
    // All profiles share one move barrier. A deletion question alone is
    // not a move. Notify on the controller sequence after the last move.
    base::RepeatingCallback<bool()> is_moving;
    base::OnceCallback<base::CallbackListSubscription(base::RepeatingClosure)>
        on_moves_finished;
    base::RepeatingCallback<std::optional<std::string>(const std::string&)>
        space_for_bookmark;
  };

  // Profile key followed by the links it held. Empty means unknown.
  using DeletedLinks = base::RepeatingCallback<SyncChannel::Batch(const std::string&)>;

  SyncConnection(std::unique_ptr<syncer::DataTypeController> controller,
                 std::unique_ptr<SyncChannel> channel,
                 std::string device,
                 Report report,
                 List list = {},
                 BookmarkFolders folders = {},
                 DeletedLinks deleted_links = {});
  ~SyncConnection() override;
  // A controller stopped during loading may outlive this connection. Release
  // its successor only once OnSyncStopping is queued on the model sequence.
  void Start(base::ScopedClosureRunner stopped = {});
  void Stop();
  void NudgeForCommit() override;
  // Independent updates can settle while a required container is missing.
  // Only a subsequent exchange with that folder can clear the deletion gate.
  bool WaitingForBookmarkFolders() const {
    return awaiting_folders_ || (folders_.is_moving && folders_.is_moving.Run());
  }
  bool HasOpenChanges(size_t count) const {
    return count != outside_space_changes_;
  }
  bool IsSettled() const {
    return phase_ == Phase::kSettled && !posted_->load();
  }

 private:
  using Request = SyncChannel::Request;
  using Reply = SyncChannel::Reply;
  using Batch = SyncChannel::Batch;
  enum class Phase {
    kNew,
    kLoading,
    kStarting,
    kClearing,
    kFetching,
    kRefetchAfterMove,
    kCommitting,
    kUpdating,
    kIdle,
    kSettled,
    kStopped
  };

  void Load();
  void Loaded(const std::optional<syncer::ModelError>& error);
  void Connect(bool fresh);
  void Send(Request request, int64_t marker = 0, const Batch& data = {});
  void Receive(Reply reply, int64_t number, Batch data);
  void Listed(int64_t next, Batch page);
  void MovesFinished();
  void Fetch();
  void Fetched(syncer::CommitRequestDataList changes, bool more);
  void Confirm(int64_t number, const Batch& later);
  bool Give(int64_t number, const Batch& data);
  void Fail(std::string error);

  base::ScopedClosureRunner stopped_;
  std::unique_ptr<syncer::DataTypeController> controller_;
  std::unique_ptr<SyncChannel> channel_;
  const std::string device_;
  Report report_;
  List list_;
  BookmarkFolders folders_;
  DeletedLinks deleted_links_;
  base::CallbackListSubscription moves_finished_;
  Phase phase_ = Phase::kNew;
  std::unique_ptr<syncer::DataTypeActivationResponse> active_;
  Batch first_;
  syncer::CommitResponseDataList pending_;
  std::map<std::string, int64_t> deferred_;
  // A model edit invalidates settlement before its UI task can run.
  std::shared_ptr<std::atomic_bool> posted_;
  size_t outside_space_changes_ = 0;
  bool awaiting_folders_ = false;
  bool nudged_ = false;
  base::WeakPtrFactory<SyncConnection> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_SYNC_CONNECTION_H_
