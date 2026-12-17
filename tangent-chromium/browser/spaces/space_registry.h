// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_
#define TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_

#include <array>
#include <cstddef>
#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <vector>

#include "base/files/file_path.h"
#include "base/functional/callback.h"
#include "base/functional/function_ref.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/scoped_observation.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "base/values.h"
#include "chrome/browser/profiles/profile_manager_observer.h"
#include "chrome/browser/profiles/profile_metrics.h"
#include "tangent/browser/workspace/profile_key.h"

class Profile;
class ProfileManager;
class ScopedProfileKeepAlive;

namespace tangent {

class TangentSavedTabBridge;
class ProfileRecorder;

namespace workspace {
class WorkspaceState;
struct DurableCatalogSnapshot;
struct CatalogEdit;
struct RebindSpaceProfileResult;
struct WorkspaceSnapshot;
}

// Why a profile deletion was cancelled with the profile and its spaces left
// intact. Crosses the C-FFI as TANGENT_PROFILE_DELETION_REFUSED_*; GPUI owns
// the wording. Append new values, never renumber.
enum class ProfileDeletionRefusal : uint8_t {
  kNoProfileForSpaces = 1,
  kSpaceCouldNotMove = 2,
};

// Serialized, coalescing forward-recovery state for profile deletion. Chromium
// owns the deletion and cannot be rolled back, so each affected space remains
// queued until the workspace gateway durably commits its replacement binding
// or returns a typed terminal rejection. Terminal entries are logged and
// removed so they cannot starve unrelated recoveries behind them.
class ProfileDeletionRebindQueue {
 public:
  enum class Result {
    kCommitted,
    kRetryableFailure,
    kTerminalFailure,
  };
  using Completion = base::OnceCallback<void(Result)>;
  using Operation = base::RepeatingCallback<void(
      const std::string&,
      const std::string&,
      Completion)>;

  explicit ProfileDeletionRebindQueue(Operation operation);
  ~ProfileDeletionRebindQueue();

  void Start(std::vector<std::string> space_ids, std::string profile_key);

 private:
  // Each space keeps its own backoff. A retrying space never blocks the others,
  // and after kProfileDeletionMaxFailures it ends terminal.
  struct Pending {
    std::string profile_key;
    size_t failures = 0;
    base::TimeTicks not_before;
  };

  void Pump();
  void OnComplete(std::string space_id,
                  std::string profile_key,
                  Result result);
  void SchedulePump(base::TimeDelta delay);

  Operation operation_;
  std::map<std::string, Pending> pending_;
  bool in_flight_ = false;
  base::OneShotTimer retry_timer_;
  base::WeakPtrFactory<ProfileDeletionRebindQueue> weak_factory_{this};
};

// A space (workspace): a named set of tabs pinned to exactly one Chrome
// profile. Profiles give full isolation (storage, cookies, extensions) and
// per-profile Chrome sync — which is how multi-profile cross-device sync
// works without any custom backend.
struct Space {
  explicit Space(workspace::DurableProfileKey profile_key);
  ~Space();
  Space(const Space&);
  Space& operator=(const Space&);

  std::array<uint8_t, 16> id{};
  std::string name;
  std::string icon;
  // Permanent lowercase profile UUID and directory basename.
  workspace::DurableProfileKey profile_key;
  // Per-space theme (persisted). `theme_colors` holds up to 3 "#rrggbb" seed
  // strings (empty = default dark), `theme_grain` and `theme_translucency`
  // are 0..1, `theme_appearance` is 0 (dark) or 1 (light).
  std::vector<std::string> theme_colors;
  double theme_grain = 0.0;
  int theme_appearance = 0;
  double theme_translucency = 0.0;
};

// Persistence adapter for the process-global space catalog stored outside any
// profile in User Data/TangentSpaces.json. It loads DTOs once for coordinator
// hydration and thereafter only saves exact DurableCatalogSnapshots; it is
// never a mutable runtime catalog.
//
// Profile lifetime: with DestroyProfileOnBrowserClose (default-on for macOS)
// Chromium destroys a Profile when its last browser window closes — but a
// profile that BACKS A SPACE must stay loaded (its KeyedServices feed
// ActiveSpaceProfile / saved tabs / favicons even while it has zero windows,
// e.g. between the new-profile ceremony window closing and the space's hidden
// home browser existing). The registry therefore owns one
// ScopedProfileKeepAlive per referenced profile: acquired when a referenced
// profile is (or becomes) loaded, released when no space references it, when
// the user permanently deletes the profile, or at ProfileManager teardown.
class SpaceRegistry : public ProfileManagerObserver {
 public:
  enum class LoadOutcome {
    // The storage object was checked and does not exist. This is the only
    // state in which workspace initialization may seed a first-run catalog.
    kAbsent,
    // The complete storage object parsed and passed every structural bound.
    // A loaded catalog may legitimately contain zero spaces.
    kLoaded,
    // An existing object could not be read or validated completely (or its
    // location could not be established). No projection may reinterpret this
    // as absence, and no mutation may replace the durable bytes.
    kAuthorityUnestablished,
  };

  struct LoadedCatalog {
    // Fail closed for every default-constructed/early-return parse result.
    LoadOutcome outcome = LoadOutcome::kAuthorityUnestablished;
    std::vector<Space> spaces;
    base::DictValue recording;
    std::string startup_active_space_id;
  };

  enum class PersistenceStatus {
    kClean,
    kDirty,
    kRetrying,
    kFailed,
  };

  struct PersistenceReceipt {
    PersistenceStatus status = PersistenceStatus::kClean;
    uint64_t revision = 0;
    size_t attempts = 0;
    std::string error;
  };

  using WriteCallback =
      base::RepeatingCallback<bool(const base::FilePath&, std::string_view)>;

  static SpaceRegistry* GetInstance();
  static std::unique_ptr<SpaceRegistry> CreateForTesting(
      base::FilePath storage_path,
      WriteCallback write_callback);

  SpaceRegistry(const SpaceRegistry&) = delete;
  SpaceRegistry& operator=(const SpaceRegistry&) = delete;
  // Public so CreateForTesting() can return normal unique ownership. The
  // production NoDestructor singleton still intentionally never destroys it.
  ~SpaceRegistry() override;

  // Startup-only DTO reads. Production calls these exactly once while
  // constructing the InitializeCatalog transaction; runtime consumers read
  // TangentWorkspaceService snapshots instead.
  LoadedCatalog TakeLoadedCatalogForHydration();
  static LoadedCatalog ParseCatalogForTesting(const std::string& contents,
                                               bool* structurally_valid);
  static std::string ProfileDeletionTargetForTesting(
      std::string_view deleted_key,
      const workspace::WorkspaceSnapshot& snapshot,
      const std::vector<std::string>& available_profile_keys);

  // Write-behind subscriber invoked when exact persisted content changes.
  // Saves catalog rows in snapshot order, derives keep-alives, and carries
  // the already-projected startup default.
  void ProjectSnapshot(const workspace::DurableCatalogSnapshot& snapshot);
  // Synchronous checked gateway for a catalog-changing coordinator
  // transaction. A false receipt leaves the previously durable catalog
  // untouched and must prevent the candidate WorkspaceState from committing.
  bool PersistSnapshotNow(const workspace::DurableCatalogSnapshot& snapshot,
                          std::string* error,
                          const workspace::CatalogEdit* edit = nullptr);

  // Installed for the lifetime of the recorder, including connection stops.
  // A failed write must also retire the speculative processor state.
  class Recorder {
   public:
    virtual bool Prepare(const workspace::DurableCatalogSnapshot& snapshot,
                         const workspace::CatalogEdit& edit,
                         base::DictValue& recording) = 0;
    virtual void Rejected() = 0;
    virtual bool IsMoving() const = 0;
    virtual void MovesFinished() = 0;

   protected:
    virtual ~Recorder() = default;
  };
  void SetRecorder(Recorder* recorder);
  void SetProfileRecorder(base::WeakPtr<ProfileRecorder> recorder) {
    profile_recorder_ = std::move(recorder);
  }
  // Hold through the coordinator callback, including cancellation or rollback.
  base::ScopedClosureRunner BeginSpaceMove();
  bool moving() const { return moves_in_flight_ != 0; }
  const base::DictValue& recording() const { return recording_; }
  bool PersistRecording(const workspace::DurableCatalogSnapshot& snapshot,
                        base::DictValue recording);
  // Before a move binds the space, its candidate is the folder to retire.
  bool RecordFolderCopy(const workspace::WorkspaceState& state,
                        const std::string& id,
                        const std::string& target,
                        const std::string& folder);
  // Replay only explicit folder removals. A missing bridge means its file
  // is not available. Only a freshly opened file can retire a receipt.
  void RecoverFolderMoves(const workspace::WorkspaceState& state,
                          const std::string& opened,
                          base::FunctionRef<TangentSavedTabBridge*(
                              const std::string&)> loaded,
                          base::FunctionRef<bool(const std::string&)> gone =
                              [](const std::string&) { return false; });
  void BookmarksOpened(const std::string& profile,
                       const std::string& deleted_profile = {});

  // True when startup could not parse the existing catalog, so every
  // replacement is refused to keep a bad read from destroying real spaces.
  // Callers must distinguish this from an IO failure when telling a user what
  // happened: nothing they do to the disk will help.
  bool durable_authority_unestablished() const {
    return load_outcome_ == LoadOutcome::kAuthorityUnestablished;
  }

  bool older_schema() const { return older_schema_; }

  // Startup found the primary file corrupt and loaded its backup. The rejected
  // bytes are kept beside it as TangentSpaces.json.corrupt.
  bool recovered_from_backup() const { return recovered_from_backup_; }
  // TangentSpaces.json.bak: a copy of the catalog, written by every save.
  static base::FilePath BackupPathFor(const base::FilePath& path);

  const PersistenceReceipt& persistence_receipt() const {
    return persistence_receipt_;
  }
  bool has_dirty_snapshot_for_testing() const {
    return pending_snapshot_ != nullptr;
  }
  size_t project_snapshot_call_count_for_testing() const {
    return project_snapshot_call_count_for_testing_;
  }

  // Canonical lowercase-UUID string for a space id (for callers that hold a
  // Space/active-id and need the string form used across the FFI + handlers).
  static std::string IdToString(const std::array<uint8_t, 16>& id);

  // ProfileManagerObserver — keeps profile_keep_alives_ in sync with which
  // referenced profiles are actually loaded, and implements the
  // profile-deletion rebind (docs/tab-model.md, "Profile binding and
  // lifetime"). A surviving or newly created profile takes the spaces.
  // The workspace service retires the old hosts in a posted task.
  void OnProfileAdded(Profile* profile) override;
  void OnProfileMarkedForPermanentDeletion(Profile* profile) override;
  void OnProfileManagerDestroying() override;

  // The profile-deletion gateway. Every deletion of a profile reaches Chromium
  // through DeleteProfileHelper::MaybeScheduleProfileForDeletion, which asks
  // this first (wired). Chromium's deletion closes the profile's windows, space
  // hosts included, before any observer hears of it, so a space bound to the
  // profile must move before the deletion starts.
  //
  // Returns false, leaving `callback` untouched, when no space is bound to
  // the profile: the deletion proceeds. Otherwise it takes the deletion over
  // and returns true. It moves each bound space to the surviving profile
  // (creating one, as Chromium would, when none survives) through the rebind
  // transaction: open tabs and saved folder, with their read-back receipts.
  // The moves run one at a time. Only after every one committed does it
  // re-enter Chromium's deletion, which then finds nothing bound. A move that
  // fails cancels the deletion: that space and the profile stay as they were,
  // and spaces already moved stay moved (each move is a complete transaction).
  bool DivertProfileDeletion(const base::FilePath& profile_dir,
                             base::OnceCallback<void(Profile*)>& callback,
                             ProfileMetrics::ProfileDelete deletion_source);

 private:
  struct PendingProfileDeletion {
    PendingProfileDeletion();
    PendingProfileDeletion(PendingProfileDeletion&&);
    PendingProfileDeletion& operator=(PendingProfileDeletion&&);
    ~PendingProfileDeletion();

    base::FilePath profile_dir;
    base::OnceCallback<void(Profile*)> callback;
    ProfileMetrics::ProfileDelete deletion_source;
    std::string target_key;
  };

  SpaceRegistry();
  SpaceRegistry(base::FilePath storage_path, WriteCallback write_callback);
  friend class base::NoDestructor<SpaceRegistry>;

  void Load();
  void AdoptLoadedCatalog(LoadedCatalog catalog, std::string contents);
  bool WriteDurably(const base::FilePath& path, std::string_view contents);
  bool Save(const workspace::DurableCatalogSnapshot& snapshot,
            std::string* error);
  void FlushPendingSnapshot();
  void ScheduleFlush(base::TimeDelta delay);
  base::FilePath StoragePath() const;

  // Re-derives the keep-alive set from the last published snapshot's profile
  // keys: acquires for every referenced profile currently loaded, releases
  // for keys no space references. Lazily
  // registers the ProfileManager observation on first use (GetInstance can
  // run before/without a ProfileManager, e.g. unit tests).
  void UpdateProfileKeepAlives();

  // DivertProfileDeletion's steps: settle the surviving profile, move the
  // next bound space, and finish (re-enter Chromium) or cancel.
  void OnProfileDeletionTargetReady(std::string deleted_key, Profile* target);
  void MoveNextSpaceForDeletion(std::string deleted_key);
  void OnSpaceMovedForDeletion(std::string deleted_key,
                               std::string space_id,
                               workspace::RebindSpaceProfileResult result);

  // The startup storage fact. It remains available after the DTO payload is
  // moved into the one-shot hydration hand-off, so the shared save gate cannot
  // drift from the outcome observed by the workspace service.
  LoadOutcome load_outcome_ = LoadOutcome::kAuthorityUnestablished;
  bool older_schema_ = false;
  bool recovered_from_backup_ = false;
  // The bytes of the catalog on disk, as last proven readable (parsed at load
  // or written by Save). A failed save puts them back into the backup.
  std::string last_good_contents_;
  base::DictValue recording_;
  void EndSpaceMove();
  size_t moves_in_flight_ = 0;
  raw_ptr<Recorder> recorder_ = nullptr;
  base::WeakPtr<ProfileRecorder> profile_recorder_;
  std::vector<Space> loaded_spaces_;
  std::string startup_active_space_id_;
  std::set<std::string> projected_profile_keys_;
  std::unique_ptr<workspace::DurableCatalogSnapshot> pending_snapshot_;
  size_t project_snapshot_call_count_for_testing_ = 0;
  bool persistence_write_pending_ = false;
  size_t persistence_attempts_ = 0;
  PersistenceReceipt persistence_receipt_;
  uint64_t synchronously_persisted_revision_ = 0;
  base::OneShotTimer persistence_retry_timer_;
  std::unique_ptr<ProfileDeletionRebindQueue> profile_deletion_rebind_queue_;
  // Deletions DivertProfileDeletion holds, by deleted profile key.
  std::map<std::string, PendingProfileDeletion> pending_profile_deletions_;
  base::FilePath storage_path_for_testing_;
  WriteCallback write_callback_for_testing_;

  // profile_key (user-data-dir basename) -> keep-alive pinning that profile
  // while at least one space references it. See the class comment.
  std::map<std::string, std::unique_ptr<ScopedProfileKeepAlive>>
      profile_keep_alives_;
  // Lazily attached because GetInstance may run before ProfileManager exists.
  // ScopedObservation guarantees symmetric teardown against the same source
  // even when g_browser_process has already dropped its manager pointer.
  base::ScopedObservation<ProfileManager, ProfileManagerObserver>
      profile_manager_observation_{this};
  base::WeakPtrFactory<SpaceRegistry> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SPACES_SPACE_REGISTRY_H_
