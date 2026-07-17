// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_
#define TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_

#include <cstddef>
#include <cstdint>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_multi_source_observation.h"
#include "base/sequence_checker.h"
#include "base/types/expected.h"
#include "base/types/strong_alias.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile_observer.h"

class Profile;

namespace base {
template <typename T>
class NoDestructor;
}

namespace content {
class WebContents;
}

namespace tangent {

// Extension-facing IDs are process-lifetime identities. They deliberately do
// not reuse the physical Browser/TabStripModel IDs of presenter and parking
// browsers. Persistent workspace identity remains TangentTabUuid/ViewportId.
using LogicalWindowId = base::StrongAlias<class LogicalWindowIdTag, int32_t>;
using ExtensionTabId = base::StrongAlias<class ExtensionTabIdTag, int32_t>;
using ViewportId = base::StrongAlias<class ViewportIdTag, base::Uuid>;
using TangentTabUuid = base::StrongAlias<class TangentTabUuidTag, base::Uuid>;
using SpaceUuid = base::StrongAlias<class SpaceUuidTag, base::Uuid>;

enum class ExtensionTopologyError {
  kInvalidArgument,
  kWindowNotFound,
  kTabNotFound,
  kDuplicateWindow,
  kDuplicateTab,
  kProfileMismatch,
  kWindowNotEmpty,
  kInvariantViolation,
};

struct LogicalWindowSnapshot {
  LogicalWindowId id{0};
  ViewportId viewport_id{base::Uuid()};
  base::WeakPtr<Profile> profile;
  bool mounted = false;
  bool focused = false;
  std::vector<ExtensionTabId> tabs;
  std::optional<ExtensionTabId> active_tab;
};

struct LogicalTabSnapshot {
  TangentTabUuid tangent_tab_id{base::Uuid()};
  ExtensionTabId extension_tab_id{0};
  LogicalWindowId window_id{0};
  ViewportId viewport_id{base::Uuid()};
  SpaceUuid space_id{base::Uuid()};
  base::WeakPtr<Profile> profile;
  base::WeakPtr<content::WebContents> contents;
  size_t index = 0;
  bool active = false;
  bool highlighted = false;
  bool pinned = false;
  std::optional<int32_t> group_id;
  std::optional<int32_t> split_id;
  std::optional<ExtensionTabId> opener_tab_id;
};

struct LogicalTabRegistration {
  TangentTabUuid tangent_tab_id{base::Uuid()};
  ExtensionTabId extension_tab_id{0};
  LogicalWindowId window_id{0};
  SpaceUuid space_id{base::Uuid()};
  raw_ptr<Profile> profile = nullptr;
  raw_ptr<content::WebContents> contents = nullptr;
  size_t index = 0;
  bool make_active = false;
  bool highlighted = false;
  bool pinned = false;
  std::optional<int32_t> group_id;
  std::optional<int32_t> split_id;
  std::optional<ExtensionTabId> opener_tab_id;
};

enum class LogicalTabChange {
  kHighlighted,
  kPinned,
  kGroup,
  kSplit,
  kOpener,
};

enum class LogicalWindowChange {
  kMounted,
  kFocused,
};

struct ExtensionTopologyEvent {
  enum class Kind {
    kWindowCreated,
    kWindowRemoved,
    kWindowPresentationChanged,
    kTabCreated,
    kTabRemoved,
    kTabDetached,
    kTabAttached,
    kTabMoved,
    kTabActivated,
    kTabUpdated,
  };

  Kind kind = Kind::kTabUpdated;
  std::optional<LogicalWindowSnapshot> window;
  std::optional<LogicalTabSnapshot> tab;
  std::optional<LogicalWindowId> previous_window_id;
  std::optional<size_t> previous_index;
  bool window_closing = false;
  std::vector<LogicalWindowChange> window_changes;
  std::vector<LogicalTabChange> tab_changes;
};

// Process-wide, UI-sequence logical window/tab model presented to extension
// APIs. LEGACY SHAPE — being reduced to a read-only projection/ID index
//. Today this class still owns independently mutable copies of
// membership, order, and selection; under the target architecture those
// facts derive from the committed viewport's space-host TabStripModel, and
// only the extension-integer-ID index remains stored here. Do not add new
// mutable facts or mutation paths; new API work resolves IDs and commands
// the authoritative host model.
//
// Physical Browser ownership is intentionally absent from this class:
// native attach/detach and host-internal moves update no topology and
// therefore produce no extension event. Integration code mutates this model
// only when the user's logical world changes.
class ExtensionTopology : public ProfileObserver {
 public:
  using MutationResult = base::expected<void, ExtensionTopologyError>;
  using WindowResult = base::expected<LogicalWindowId, ExtensionTopologyError>;
  using EventBatch = std::vector<ExtensionTopologyEvent>;
  using EventSink = base::RepeatingCallback<void(EventBatch)>;

  // A transaction applies mutations immediately but defers event delivery.
  // The outer transaction keeps a complete rollback snapshot. Destruction
  // without Commit() rolls the model back and discards the event batch.
  class Transaction {
   public:
    Transaction(const Transaction&) = delete;
    Transaction& operator=(const Transaction&) = delete;
    Transaction(Transaction&& other);
    Transaction& operator=(Transaction&& other) = delete;
    ~Transaction();

    MutationResult Commit();

   private:
    friend class ExtensionTopology;
    explicit Transaction(ExtensionTopology* topology);

    raw_ptr<ExtensionTopology> topology_ = nullptr;
    bool finished_ = false;
  };

  static ExtensionTopology* GetInstance();

  void SetEventSink(EventSink sink);
  Transaction BeginTransaction();

  WindowResult RegisterWindow(ViewportId viewport_id, Profile* profile);
  MutationResult RemoveWindow(LogicalWindowId window_id);

  // At most one logical profile window is mounted per viewport and at most
  // one logical window is focused process-wide. Setting either flag true
  // atomically clears conflicting windows.
  MutationResult SetWindowPresentation(LogicalWindowId window_id,
                                       bool mounted,
                                       bool focused);

  MutationResult RegisterTab(const LogicalTabRegistration& registration);
  MutationResult RemoveTab(TangentTabUuid tab_id, bool window_closing);
  MutationResult MoveTab(TangentTabUuid tab_id,
                         LogicalWindowId target_window_id,
                         size_t target_index,
                         SpaceUuid target_space_id);
  MutationResult SetActiveTab(LogicalWindowId window_id, TangentTabUuid tab_id);
  MutationResult SetTabHighlighted(TangentTabUuid tab_id, bool highlighted);
  MutationResult SetTabPinned(TangentTabUuid tab_id, bool pinned);
  MutationResult SetTabGroup(TangentTabUuid tab_id,
                             std::optional<int32_t> group_id);
  MutationResult SetTabSplit(TangentTabUuid tab_id,
                             std::optional<int32_t> split_id);
  MutationResult SetTabOpener(TangentTabUuid tab_id,
                              std::optional<ExtensionTabId> opener_tab_id);

  std::optional<LogicalWindowSnapshot> WindowById(
      LogicalWindowId window_id) const;
  std::optional<LogicalWindowSnapshot> WindowForViewportAndProfile(
      ViewportId viewport_id,
      Profile* profile) const;
  std::vector<LogicalWindowSnapshot> WindowsForViewport(
      ViewportId viewport_id) const;
  std::vector<LogicalWindowSnapshot> WindowsForProfile(Profile* profile) const;
  std::optional<LogicalTabSnapshot> TabByUuid(TangentTabUuid tab_id) const;
  std::optional<LogicalTabSnapshot> TabByExtensionId(
      ExtensionTabId tab_id) const;
  std::optional<LogicalTabSnapshot> TabForContents(
      content::WebContents* contents) const;
  std::vector<LogicalTabSnapshot> TabsForWindow(
      LogicalWindowId window_id) const;

  bool CheckInvariants(std::string* error = nullptr) const;
  void ResetForTesting();

 private:
  friend class base::NoDestructor<ExtensionTopology>;

  struct WindowKey;
  struct WindowRecord;
  struct TabRecord;
  struct State;
  class TabLifetimeObserver;

  ExtensionTopology();
  ~ExtensionTopology() override;

  WindowRecord* FindWindow(LogicalWindowId window_id);
  const WindowRecord* FindWindow(LogicalWindowId window_id) const;
  TabRecord* FindTab(TangentTabUuid tab_id);
  const TabRecord* FindTab(TangentTabUuid tab_id) const;

  LogicalWindowSnapshot SnapshotWindow(const WindowRecord& window) const;
  LogicalTabSnapshot SnapshotTab(const TabRecord& tab) const;
  size_t IndexOfTab(const WindowRecord& window, TangentTabUuid tab_id) const;
  void QueueEvent(ExtensionTopologyEvent event);
  void FlushEvents();
  void ActivateFallback(WindowRecord& window);
  void BeginTransactionInternal();
  MutationResult CommitTransactionInternal();
  void AbortTransactionInternal();
  void ReconcileLifetimeObservers();
  void OnTabWebContentsDestroyed(TangentTabUuid tab_id);
  void RemoveFinishedTabLifetimeObserver(TangentTabUuid tab_id);

  // ProfileObserver:
  void OnProfileWillBeDestroyed(Profile* profile) override;

  std::unique_ptr<State> state_;
  std::unique_ptr<State> rollback_state_;
  EventBatch pending_events_;
  EventSink event_sink_;
  size_t transaction_depth_ = 0;
  bool abort_requested_ = false;

  // These observers are deliberately outside transactional State. They are
  // reconciled only when the outer transaction commits or rolls back, so a
  // failed mutation cannot leave lifetime wiring out of sync with the model.
  std::map<TangentTabUuid, std::unique_ptr<TabLifetimeObserver>>
      tab_lifetime_observers_;
  base::ScopedMultiSourceObservation<Profile, ProfileObserver>
      profile_observations_{this};

  SEQUENCE_CHECKER(sequence_checker_);
  base::WeakPtrFactory<ExtensionTopology> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_EXTENSION_TOPOLOGY_H_
