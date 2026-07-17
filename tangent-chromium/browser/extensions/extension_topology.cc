// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_topology.h"

#include <algorithm>
#include <functional>
#include <set>
#include <utility>

#include "base/check.h"
#include "base/functional/bind.h"
#include "base/no_destructor.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/profiles/profile.h"
#include "components/sessions/core/session_id.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"

namespace tangent {

namespace {

bool IsValid(ViewportId id) {
  return id.value().is_valid();
}

bool IsValid(TangentTabUuid id) {
  return id.value().is_valid();
}

bool IsValid(SpaceUuid id) {
  return id.value().is_valid();
}

bool IsValid(LogicalWindowId id) {
  return SessionID::IsValidValue(id.value());
}

bool IsValid(ExtensionTabId id) {
  return SessionID::IsValidValue(id.value());
}

void SetError(std::string* error, std::string value) {
  if (error) {
    *error = std::move(value);
  }
}

}  // namespace

struct ExtensionTopology::WindowKey {
  ViewportId viewport_id{base::Uuid()};
  raw_ptr<Profile> profile = nullptr;

  friend bool operator<(const WindowKey& left, const WindowKey& right) {
    if (left.viewport_id != right.viewport_id) {
      return left.viewport_id < right.viewport_id;
    }
    return std::less<Profile*>()(left.profile.get(), right.profile.get());
  }
};

struct ExtensionTopology::WindowRecord {
  LogicalWindowId id{0};
  ViewportId viewport_id{base::Uuid()};
  raw_ptr<Profile> profile = nullptr;
  bool mounted = false;
  bool focused = false;
  std::vector<TangentTabUuid> tabs;
  std::optional<TangentTabUuid> active_tab;
};

struct ExtensionTopology::TabRecord {
  TangentTabUuid tangent_tab_id{base::Uuid()};
  ExtensionTabId extension_tab_id{0};
  LogicalWindowId window_id{0};
  SpaceUuid space_id{base::Uuid()};
  raw_ptr<Profile> profile = nullptr;
  base::WeakPtr<content::WebContents> contents;
  uintptr_t contents_key = 0;
  bool highlighted = false;
  bool pinned = false;
  std::optional<int32_t> group_id;
  std::optional<int32_t> split_id;
  std::optional<ExtensionTabId> opener_tab_id;
};

struct ExtensionTopology::State {
  std::map<LogicalWindowId, WindowRecord> windows;
  std::map<WindowKey, LogicalWindowId> window_by_viewport_profile;
  std::map<TangentTabUuid, TabRecord> tabs;
  std::map<ExtensionTabId, TangentTabUuid> tab_by_extension_id;
  std::map<uintptr_t, TangentTabUuid> tab_by_contents;
};

class ExtensionTopology::TabLifetimeObserver final
    : public content::WebContentsObserver {
 public:
  TabLifetimeObserver(ExtensionTopology* owner,
                      TangentTabUuid tab_id,
                      content::WebContents* contents)
      : content::WebContentsObserver(contents), owner_(owner), tab_id_(tab_id) {
    CHECK(owner_);
    CHECK(contents);
  }

  TabLifetimeObserver(const TabLifetimeObserver&) = delete;
  TabLifetimeObserver& operator=(const TabLifetimeObserver&) = delete;
  ~TabLifetimeObserver() override = default;

  bool destruction_callback_active() const {
    return destruction_callback_active_;
  }
  bool finished() const { return finished_; }

  void WebContentsDestroyed() override {
    // Stop observing before crossing into the model. The model transaction
    // may reconcile its observer map, but must not delete this object while
    // this callback is still on the stack.
    Observe(nullptr);
    finished_ = true;
    destruction_callback_active_ = true;
    owner_->OnTabWebContentsDestroyed(tab_id_);
    destruction_callback_active_ = false;
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&ExtensionTopology::RemoveFinishedTabLifetimeObserver,
                       owner_->weak_factory_.GetWeakPtr(), tab_id_));
  }

 private:
  const raw_ptr<ExtensionTopology> owner_;
  const TangentTabUuid tab_id_;
  bool finished_ = false;
  bool destruction_callback_active_ = false;
};

ExtensionTopology::Transaction::Transaction(ExtensionTopology* topology)
    : topology_(topology) {
  CHECK(topology_);
  topology_->BeginTransactionInternal();
}

ExtensionTopology::Transaction::Transaction(Transaction&& other)
    : topology_(std::exchange(other.topology_, nullptr)),
      finished_(std::exchange(other.finished_, true)) {}

ExtensionTopology::Transaction::~Transaction() {
  if (topology_ && !finished_) {
    topology_->AbortTransactionInternal();
  }
}

ExtensionTopology::MutationResult ExtensionTopology::Transaction::Commit() {
  if (!topology_ || finished_) {
    return base::unexpected(ExtensionTopologyError::kInvalidArgument);
  }
  finished_ = true;
  return topology_->CommitTransactionInternal();
}

ExtensionTopology::ExtensionTopology() : state_(std::make_unique<State>()) {
  DETACH_FROM_SEQUENCE(sequence_checker_);
}

ExtensionTopology::~ExtensionTopology() = default;

// static
ExtensionTopology* ExtensionTopology::GetInstance() {
  static base::NoDestructor<ExtensionTopology> topology;
  return topology.get();
}

void ExtensionTopology::SetEventSink(EventSink sink) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  event_sink_ = std::move(sink);
}

ExtensionTopology::Transaction ExtensionTopology::BeginTransaction() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return Transaction(this);
}

ExtensionTopology::WindowResult ExtensionTopology::RegisterWindow(
    ViewportId viewport_id,
    Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!IsValid(viewport_id) || !profile) {
    return base::unexpected(ExtensionTopologyError::kInvalidArgument);
  }

  const WindowKey key{viewport_id, profile};
  if (auto existing = state_->window_by_viewport_profile.find(key);
      existing != state_->window_by_viewport_profile.end()) {
    return existing->second;
  }

  auto transaction = BeginTransaction();

  LogicalWindowId window_id{SessionID::NewUnique().id()};
  WindowRecord window;
  window.id = window_id;
  window.viewport_id = viewport_id;
  window.profile = profile;
  state_->windows.emplace(window_id, std::move(window));
  state_->window_by_viewport_profile.emplace(key, window_id);

  ExtensionTopologyEvent event;
  event.kind = ExtensionTopologyEvent::Kind::kWindowCreated;
  event.window = SnapshotWindow(state_->windows.at(window_id));
  QueueEvent(std::move(event));
  MutationResult committed = transaction.Commit();
  if (!committed.has_value()) {
    return base::unexpected(committed.error());
  }
  return window_id;
}

ExtensionTopology::MutationResult ExtensionTopology::RemoveWindow(
    LogicalWindowId window_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  WindowRecord* window = FindWindow(window_id);
  if (!window) {
    return base::unexpected(ExtensionTopologyError::kWindowNotFound);
  }
  if (!window->tabs.empty()) {
    return base::unexpected(ExtensionTopologyError::kWindowNotEmpty);
  }

  auto transaction = BeginTransaction();

  ExtensionTopologyEvent event;
  event.kind = ExtensionTopologyEvent::Kind::kWindowRemoved;
  event.window = SnapshotWindow(*window);
  const WindowKey key{window->viewport_id, window->profile};
  state_->window_by_viewport_profile.erase(key);
  state_->windows.erase(window_id);
  QueueEvent(std::move(event));
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::SetWindowPresentation(
    LogicalWindowId window_id,
    bool mounted,
    bool focused) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  WindowRecord* target = FindWindow(window_id);
  if (!target || (focused && !mounted)) {
    return base::unexpected(target ? ExtensionTopologyError::kInvalidArgument
                                   : ExtensionTopologyError::kWindowNotFound);
  }

  auto transaction = BeginTransaction();

  std::vector<std::pair<LogicalWindowId, std::vector<LogicalWindowChange>>>
      changed;
  for (auto& [candidate_id, candidate] : state_->windows) {
    bool next_mounted = candidate.mounted;
    bool next_focused = candidate.focused;
    if (candidate_id == window_id) {
      next_mounted = mounted;
      next_focused = focused;
    } else {
      if (mounted && candidate.viewport_id == target->viewport_id) {
        next_mounted = false;
        next_focused = false;
      }
      if (focused) {
        next_focused = false;
      }
    }
    std::vector<LogicalWindowChange> changes;
    if (candidate.mounted != next_mounted) {
      changes.push_back(LogicalWindowChange::kMounted);
    }
    if (candidate.focused != next_focused) {
      changes.push_back(LogicalWindowChange::kFocused);
    }
    if (!changes.empty()) {
      candidate.mounted = next_mounted;
      candidate.focused = next_focused;
      changed.emplace_back(candidate_id, std::move(changes));
    }
  }

  for (auto& [changed_id, changes] : changed) {
    ExtensionTopologyEvent event;
    event.kind = ExtensionTopologyEvent::Kind::kWindowPresentationChanged;
    event.window = SnapshotWindow(state_->windows.at(changed_id));
    event.window_changes = std::move(changes);
    QueueEvent(std::move(event));
  }
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::RegisterTab(
    const LogicalTabRegistration& registration) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!IsValid(registration.tangent_tab_id) ||
      !IsValid(registration.extension_tab_id) ||
      !IsValid(registration.window_id) || !IsValid(registration.space_id) ||
      !registration.profile || !registration.contents) {
    return base::unexpected(ExtensionTopologyError::kInvalidArgument);
  }
  WindowRecord* window = FindWindow(registration.window_id);
  if (!window) {
    return base::unexpected(ExtensionTopologyError::kWindowNotFound);
  }
  if (window->profile != registration.profile) {
    return base::unexpected(ExtensionTopologyError::kProfileMismatch);
  }
  if (state_->tabs.contains(registration.tangent_tab_id) ||
      state_->tab_by_extension_id.contains(registration.extension_tab_id)) {
    return base::unexpected(ExtensionTopologyError::kDuplicateTab);
  }
  const uintptr_t contents_key =
      reinterpret_cast<uintptr_t>(registration.contents.get());
  if (state_->tab_by_contents.contains(contents_key)) {
    return base::unexpected(ExtensionTopologyError::kDuplicateTab);
  }
  if ((registration.group_id && *registration.group_id < 0) ||
      (registration.split_id && *registration.split_id < 0)) {
    return base::unexpected(ExtensionTopologyError::kInvalidArgument);
  }
  if (registration.opener_tab_id) {
    auto opener_it =
        state_->tab_by_extension_id.find(*registration.opener_tab_id);
    if (opener_it == state_->tab_by_extension_id.end()) {
      return base::unexpected(ExtensionTopologyError::kTabNotFound);
    }
    const TabRecord& opener = state_->tabs.at(opener_it->second);
    if (opener.window_id != registration.window_id ||
        opener.extension_tab_id == registration.extension_tab_id) {
      return base::unexpected(ExtensionTopologyError::kInvalidArgument);
    }
  }

  auto transaction = BeginTransaction();

  TabRecord tab;
  tab.tangent_tab_id = registration.tangent_tab_id;
  tab.extension_tab_id = registration.extension_tab_id;
  tab.window_id = registration.window_id;
  tab.space_id = registration.space_id;
  tab.profile = registration.profile;
  tab.contents = registration.contents->GetWeakPtr();
  tab.contents_key = contents_key;
  tab.highlighted = registration.highlighted;
  tab.pinned = registration.pinned;
  tab.group_id = registration.group_id;
  tab.split_id = registration.split_id;
  tab.opener_tab_id = registration.opener_tab_id;

  const bool first_tab = window->tabs.empty();
  const size_t index = std::min(registration.index, window->tabs.size());
  window->tabs.insert(window->tabs.begin() + index,
                      registration.tangent_tab_id);
  state_->tabs.emplace(registration.tangent_tab_id, std::move(tab));
  state_->tab_by_extension_id.emplace(registration.extension_tab_id,
                                      registration.tangent_tab_id);
  state_->tab_by_contents.emplace(contents_key, registration.tangent_tab_id);

  if (first_tab || registration.make_active) {
    window->active_tab = registration.tangent_tab_id;
    state_->tabs.at(registration.tangent_tab_id).highlighted = true;
  }

  ExtensionTopologyEvent created;
  created.kind = ExtensionTopologyEvent::Kind::kTabCreated;
  created.tab = SnapshotTab(state_->tabs.at(registration.tangent_tab_id));
  QueueEvent(std::move(created));
  if (first_tab || registration.make_active) {
    ExtensionTopologyEvent activated;
    activated.kind = ExtensionTopologyEvent::Kind::kTabActivated;
    activated.tab = SnapshotTab(state_->tabs.at(registration.tangent_tab_id));
    QueueEvent(std::move(activated));
  }
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::RemoveTab(
    TangentTabUuid tab_id,
    bool window_closing) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  TabRecord* tab = FindTab(tab_id);
  if (!tab) {
    return base::unexpected(ExtensionTopologyError::kTabNotFound);
  }
  auto transaction = BeginTransaction();
  WindowRecord* window = FindWindow(tab->window_id);
  CHECK(window);
  LogicalTabSnapshot removed_snapshot = SnapshotTab(*tab);
  const bool was_active = window->active_tab == tab_id;

  // Chromium clears opener relationships when their opener disappears.
  // Keep the logical model equally self-contained before retiring the ID.
  for (auto& [candidate_id, candidate] : state_->tabs) {
    if (candidate.opener_tab_id == tab->extension_tab_id) {
      candidate.opener_tab_id.reset();
      ExtensionTopologyEvent updated;
      updated.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
      updated.tab = SnapshotTab(candidate);
      updated.tab_changes = {LogicalTabChange::kOpener};
      QueueEvent(std::move(updated));
    }
  }

  std::erase(window->tabs, tab_id);
  if (was_active) {
    window->active_tab.reset();
  }
  state_->tab_by_contents.erase(tab->contents_key);
  state_->tab_by_extension_id.erase(tab->extension_tab_id);
  state_->tabs.erase(tab_id);
  ActivateFallback(*window);

  ExtensionTopologyEvent removed;
  removed.kind = ExtensionTopologyEvent::Kind::kTabRemoved;
  removed.tab = std::move(removed_snapshot);
  removed.window_closing = window_closing;
  QueueEvent(std::move(removed));
  if (was_active && window->active_tab) {
    ExtensionTopologyEvent activated;
    activated.kind = ExtensionTopologyEvent::Kind::kTabActivated;
    activated.tab = SnapshotTab(state_->tabs.at(*window->active_tab));
    QueueEvent(std::move(activated));
  }
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::MoveTab(
    TangentTabUuid tab_id,
    LogicalWindowId target_window_id,
    size_t target_index,
    SpaceUuid target_space_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  TabRecord* tab = FindTab(tab_id);
  WindowRecord* target = FindWindow(target_window_id);
  if (!tab) {
    return base::unexpected(ExtensionTopologyError::kTabNotFound);
  }
  if (!target) {
    return base::unexpected(ExtensionTopologyError::kWindowNotFound);
  }
  if (!IsValid(target_space_id)) {
    return base::unexpected(ExtensionTopologyError::kInvalidArgument);
  }
  if (tab->profile != target->profile) {
    return base::unexpected(ExtensionTopologyError::kProfileMismatch);
  }

  auto transaction = BeginTransaction();

  WindowRecord* source = FindWindow(tab->window_id);
  CHECK(source);
  const LogicalWindowId source_window_id = source->id;
  const size_t source_index = IndexOfTab(*source, tab_id);
  const bool source_was_active = source->active_tab == tab_id;
  const bool crossing_windows = source != target;

  std::erase(source->tabs, tab_id);
  if (source_was_active && crossing_windows) {
    source->active_tab.reset();
    ActivateFallback(*source);
  }

  target_index = std::min(target_index, target->tabs.size());
  const bool target_was_empty = crossing_windows && target->tabs.empty();
  target->tabs.insert(target->tabs.begin() + target_index, tab_id);
  tab->window_id = target->id;
  tab->space_id = target_space_id;

  bool moved_opener_cleared = false;
  if (crossing_windows) {
    if (tab->opener_tab_id) {
      tab->opener_tab_id.reset();
      moved_opener_cleared = true;
    }
    for (auto& [candidate_id, candidate] : state_->tabs) {
      if (candidate.tangent_tab_id != tab_id &&
          candidate.opener_tab_id == tab->extension_tab_id) {
        candidate.opener_tab_id.reset();
        ExtensionTopologyEvent updated;
        updated.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
        updated.tab = SnapshotTab(candidate);
        updated.tab_changes = {LogicalTabChange::kOpener};
        QueueEvent(std::move(updated));
      }
    }
  }
  if (target_was_empty) {
    target->active_tab = tab_id;
    tab->highlighted = true;
  }

  if (crossing_windows) {
    if (moved_opener_cleared) {
      ExtensionTopologyEvent updated;
      updated.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
      updated.tab = SnapshotTab(*tab);
      updated.tab_changes = {LogicalTabChange::kOpener};
      QueueEvent(std::move(updated));
    }
    ExtensionTopologyEvent detached;
    detached.kind = ExtensionTopologyEvent::Kind::kTabDetached;
    detached.tab = SnapshotTab(*tab);
    detached.previous_window_id = source_window_id;
    detached.previous_index = source_index;
    QueueEvent(std::move(detached));

    ExtensionTopologyEvent attached;
    attached.kind = ExtensionTopologyEvent::Kind::kTabAttached;
    attached.tab = SnapshotTab(*tab);
    attached.previous_window_id = source_window_id;
    attached.previous_index = source_index;
    QueueEvent(std::move(attached));
  } else if (source_index != target_index) {
    ExtensionTopologyEvent moved;
    moved.kind = ExtensionTopologyEvent::Kind::kTabMoved;
    moved.tab = SnapshotTab(*tab);
    moved.previous_index = source_index;
    QueueEvent(std::move(moved));
  }

  if (crossing_windows && source_was_active && source->active_tab) {
    ExtensionTopologyEvent activated;
    activated.kind = ExtensionTopologyEvent::Kind::kTabActivated;
    activated.tab = SnapshotTab(state_->tabs.at(*source->active_tab));
    QueueEvent(std::move(activated));
  }
  if (target_was_empty) {
    ExtensionTopologyEvent activated;
    activated.kind = ExtensionTopologyEvent::Kind::kTabActivated;
    activated.tab = SnapshotTab(*tab);
    QueueEvent(std::move(activated));
  }
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::SetActiveTab(
    LogicalWindowId window_id,
    TangentTabUuid tab_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  WindowRecord* window = FindWindow(window_id);
  TabRecord* tab = FindTab(tab_id);
  if (!window) {
    return base::unexpected(ExtensionTopologyError::kWindowNotFound);
  }
  if (!tab || tab->window_id != window_id) {
    return base::unexpected(ExtensionTopologyError::kTabNotFound);
  }
  if (window->active_tab == tab_id) {
    return base::ok();
  }
  auto transaction = BeginTransaction();
  window->active_tab = tab_id;
  tab->highlighted = true;
  ExtensionTopologyEvent event;
  event.kind = ExtensionTopologyEvent::Kind::kTabActivated;
  event.tab = SnapshotTab(*tab);
  QueueEvent(std::move(event));
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::SetTabHighlighted(
    TangentTabUuid tab_id,
    bool highlighted) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  TabRecord* tab = FindTab(tab_id);
  if (!tab) {
    return base::unexpected(ExtensionTopologyError::kTabNotFound);
  }
  WindowRecord* window = FindWindow(tab->window_id);
  CHECK(window);
  if (!highlighted && window->active_tab == tab_id) {
    return base::unexpected(ExtensionTopologyError::kInvariantViolation);
  }
  if (tab->highlighted == highlighted) {
    return base::ok();
  }
  auto transaction = BeginTransaction();
  tab->highlighted = highlighted;
  ExtensionTopologyEvent event;
  event.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
  event.tab = SnapshotTab(*tab);
  event.tab_changes = {LogicalTabChange::kHighlighted};
  QueueEvent(std::move(event));
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::SetTabPinned(
    TangentTabUuid tab_id,
    bool pinned) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  TabRecord* tab = FindTab(tab_id);
  if (!tab) {
    return base::unexpected(ExtensionTopologyError::kTabNotFound);
  }
  if (tab->pinned == pinned) {
    return base::ok();
  }
  auto transaction = BeginTransaction();
  tab->pinned = pinned;
  ExtensionTopologyEvent event;
  event.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
  event.tab = SnapshotTab(*tab);
  event.tab_changes = {LogicalTabChange::kPinned};
  QueueEvent(std::move(event));
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::SetTabGroup(
    TangentTabUuid tab_id,
    std::optional<int32_t> group_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (group_id && *group_id < 0) {
    return base::unexpected(ExtensionTopologyError::kInvalidArgument);
  }
  TabRecord* tab = FindTab(tab_id);
  if (!tab) {
    return base::unexpected(ExtensionTopologyError::kTabNotFound);
  }
  if (tab->group_id == group_id) {
    return base::ok();
  }
  auto transaction = BeginTransaction();
  tab->group_id = group_id;
  ExtensionTopologyEvent event;
  event.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
  event.tab = SnapshotTab(*tab);
  event.tab_changes = {LogicalTabChange::kGroup};
  QueueEvent(std::move(event));
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::SetTabSplit(
    TangentTabUuid tab_id,
    std::optional<int32_t> split_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (split_id && *split_id < 0) {
    return base::unexpected(ExtensionTopologyError::kInvalidArgument);
  }
  TabRecord* tab = FindTab(tab_id);
  if (!tab) {
    return base::unexpected(ExtensionTopologyError::kTabNotFound);
  }
  if (tab->split_id == split_id) {
    return base::ok();
  }
  auto transaction = BeginTransaction();
  tab->split_id = split_id;
  ExtensionTopologyEvent event;
  event.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
  event.tab = SnapshotTab(*tab);
  event.tab_changes = {LogicalTabChange::kSplit};
  QueueEvent(std::move(event));
  return transaction.Commit();
}

ExtensionTopology::MutationResult ExtensionTopology::SetTabOpener(
    TangentTabUuid tab_id,
    std::optional<ExtensionTabId> opener_tab_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  TabRecord* tab = FindTab(tab_id);
  if (!tab) {
    return base::unexpected(ExtensionTopologyError::kTabNotFound);
  }
  if (opener_tab_id) {
    auto opener_it = state_->tab_by_extension_id.find(*opener_tab_id);
    if (opener_it == state_->tab_by_extension_id.end()) {
      return base::unexpected(ExtensionTopologyError::kTabNotFound);
    }
    const TabRecord& opener = state_->tabs.at(opener_it->second);
    if (opener.window_id != tab->window_id ||
        opener.extension_tab_id == tab->extension_tab_id) {
      return base::unexpected(ExtensionTopologyError::kInvalidArgument);
    }
  }
  if (tab->opener_tab_id == opener_tab_id) {
    return base::ok();
  }
  auto transaction = BeginTransaction();
  tab->opener_tab_id = opener_tab_id;
  ExtensionTopologyEvent event;
  event.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
  event.tab = SnapshotTab(*tab);
  event.tab_changes = {LogicalTabChange::kOpener};
  QueueEvent(std::move(event));
  return transaction.Commit();
}

std::optional<LogicalWindowSnapshot> ExtensionTopology::WindowById(
    LogicalWindowId window_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const WindowRecord* window = FindWindow(window_id);
  return window ? std::make_optional(SnapshotWindow(*window)) : std::nullopt;
}

std::optional<LogicalWindowSnapshot>
ExtensionTopology::WindowForViewportAndProfile(ViewportId viewport_id,
                                               Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = state_->window_by_viewport_profile.find({viewport_id, profile});
  return it == state_->window_by_viewport_profile.end()
             ? std::nullopt
             : WindowById(it->second);
}

std::vector<LogicalWindowSnapshot> ExtensionTopology::WindowsForViewport(
    ViewportId viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<LogicalWindowSnapshot> result;
  for (const auto& [id, window] : state_->windows) {
    if (window.viewport_id == viewport_id) {
      result.push_back(SnapshotWindow(window));
    }
  }
  return result;
}

std::vector<LogicalWindowSnapshot> ExtensionTopology::WindowsForProfile(
    Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<LogicalWindowSnapshot> result;
  for (const auto& [id, window] : state_->windows) {
    if (window.profile == profile) {
      result.push_back(SnapshotWindow(window));
    }
  }
  return result;
}

std::optional<LogicalTabSnapshot> ExtensionTopology::TabByUuid(
    TangentTabUuid tab_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const TabRecord* tab = FindTab(tab_id);
  return tab ? std::make_optional(SnapshotTab(*tab)) : std::nullopt;
}

std::optional<LogicalTabSnapshot> ExtensionTopology::TabByExtensionId(
    ExtensionTabId tab_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = state_->tab_by_extension_id.find(tab_id);
  return it == state_->tab_by_extension_id.end() ? std::nullopt
                                                 : TabByUuid(it->second);
}

std::optional<LogicalTabSnapshot> ExtensionTopology::TabForContents(
    content::WebContents* contents) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const uintptr_t contents_key = reinterpret_cast<uintptr_t>(contents);
  auto it = state_->tab_by_contents.find(contents_key);
  if (it == state_->tab_by_contents.end()) {
    return std::nullopt;
  }
  const TabRecord* tab = FindTab(it->second);
  if (!tab || tab->contents.get() != contents) {
    return std::nullopt;
  }
  return SnapshotTab(*tab);
}

std::vector<LogicalTabSnapshot> ExtensionTopology::TabsForWindow(
    LogicalWindowId window_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<LogicalTabSnapshot> result;
  const WindowRecord* window = FindWindow(window_id);
  if (!window) {
    return result;
  }
  result.reserve(window->tabs.size());
  for (TangentTabUuid tab_id : window->tabs) {
    result.push_back(SnapshotTab(state_->tabs.at(tab_id)));
  }
  return result;
}

bool ExtensionTopology::CheckInvariants(std::string* error) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  size_t focused_windows = 0;
  std::map<Profile*, size_t> focused_by_profile;
  std::map<ViewportId, size_t> mounted_by_viewport;
  std::map<TangentTabUuid, size_t> tab_memberships;

  if (state_->windows.size() != state_->window_by_viewport_profile.size()) {
    SetError(error, "logical window secondary index size mismatch");
    return false;
  }

  for (const auto& [window_id, window] : state_->windows) {
    if (!IsValid(window_id) || window.id != window_id ||
        !IsValid(window.viewport_id) || !window.profile) {
      SetError(error, "invalid logical window identity");
      return false;
    }
    auto key_it = state_->window_by_viewport_profile.find(
        {window.viewport_id, window.profile});
    if (key_it == state_->window_by_viewport_profile.end() ||
        key_it->second != window_id) {
      SetError(error, "logical window secondary index mismatch");
      return false;
    }
    if (window.focused && !window.mounted) {
      SetError(error, "focused logical window is not mounted");
      return false;
    }
    if (window.focused) {
      ++focused_windows;
      ++focused_by_profile[window.profile];
    }
    if (window.mounted) {
      ++mounted_by_viewport[window.viewport_id];
    }
    if (window.tabs.empty() != !window.active_tab.has_value()) {
      SetError(error, "nonempty logical window lacks exactly one active tab");
      return false;
    }
    for (TangentTabUuid tab_id : window.tabs) {
      ++tab_memberships[tab_id];
      auto tab_it = state_->tabs.find(tab_id);
      if (tab_it == state_->tabs.end() ||
          tab_it->second.window_id != window_id ||
          tab_it->second.profile != window.profile) {
        SetError(error, "logical tab/window membership mismatch");
        return false;
      }
    }
    if (window.active_tab) {
      auto active_it = state_->tabs.find(*window.active_tab);
      if (active_it == state_->tabs.end() ||
          active_it->second.window_id != window_id ||
          !active_it->second.highlighted) {
        SetError(error, "active logical tab is invalid or not highlighted");
        return false;
      }
    }
  }

  if (focused_windows > 1) {
    SetError(error, "more than one logical extension window is focused");
    return false;
  }
  for (const auto& [profile, count] : focused_by_profile) {
    if (count > 1) {
      SetError(error, "profile has more than one focused logical window");
      return false;
    }
  }
  for (const auto& [viewport, count] : mounted_by_viewport) {
    if (count > 1) {
      SetError(error, "viewport has more than one mounted profile window");
      return false;
    }
  }

  if (state_->tabs.size() != state_->tab_by_extension_id.size() ||
      state_->tabs.size() != state_->tab_by_contents.size()) {
    SetError(error, "logical tab secondary index size mismatch");
    return false;
  }
  for (const auto& [tab_id, tab] : state_->tabs) {
    if (!IsValid(tab_id) || tab.tangent_tab_id != tab_id ||
        !IsValid(tab.extension_tab_id) || !IsValid(tab.space_id) ||
        !tab.profile || !tab.contents || tab_memberships[tab_id] != 1 ||
        (tab.group_id && *tab.group_id < 0) ||
        (tab.split_id && *tab.split_id < 0)) {
      SetError(error, "invalid logical tab identity or lifetime");
      return false;
    }
    auto extension_it = state_->tab_by_extension_id.find(tab.extension_tab_id);
    auto contents_it = state_->tab_by_contents.find(tab.contents_key);
    if (extension_it == state_->tab_by_extension_id.end() ||
        extension_it->second != tab_id ||
        contents_it == state_->tab_by_contents.end() ||
        contents_it->second != tab_id) {
      SetError(error, "logical tab secondary index mismatch");
      return false;
    }
    if (tab.opener_tab_id) {
      auto opener_it = state_->tab_by_extension_id.find(*tab.opener_tab_id);
      if (opener_it == state_->tab_by_extension_id.end() ||
          state_->tabs.at(opener_it->second).window_id != tab.window_id ||
          *tab.opener_tab_id == tab.extension_tab_id) {
        SetError(error, "logical opener is missing or crosses windows");
        return false;
      }
    }
  }
  return true;
}

void ExtensionTopology::ResetForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  weak_factory_.InvalidateWeakPtrs();
  tab_lifetime_observers_.clear();
  profile_observations_.RemoveAllObservations();
  state_ = std::make_unique<State>();
  rollback_state_.reset();
  pending_events_.clear();
  event_sink_.Reset();
  transaction_depth_ = 0;
  abort_requested_ = false;
}

ExtensionTopology::WindowRecord* ExtensionTopology::FindWindow(
    LogicalWindowId window_id) {
  auto it = state_->windows.find(window_id);
  return it == state_->windows.end() ? nullptr : &it->second;
}

const ExtensionTopology::WindowRecord* ExtensionTopology::FindWindow(
    LogicalWindowId window_id) const {
  auto it = state_->windows.find(window_id);
  return it == state_->windows.end() ? nullptr : &it->second;
}

ExtensionTopology::TabRecord* ExtensionTopology::FindTab(
    TangentTabUuid tab_id) {
  auto it = state_->tabs.find(tab_id);
  return it == state_->tabs.end() ? nullptr : &it->second;
}

const ExtensionTopology::TabRecord* ExtensionTopology::FindTab(
    TangentTabUuid tab_id) const {
  auto it = state_->tabs.find(tab_id);
  return it == state_->tabs.end() ? nullptr : &it->second;
}

LogicalWindowSnapshot ExtensionTopology::SnapshotWindow(
    const WindowRecord& window) const {
  LogicalWindowSnapshot snapshot;
  snapshot.id = window.id;
  snapshot.viewport_id = window.viewport_id;
  snapshot.profile = window.profile->GetWeakPtr();
  snapshot.mounted = window.mounted;
  snapshot.focused = window.focused;
  snapshot.tabs.reserve(window.tabs.size());
  for (TangentTabUuid tab_id : window.tabs) {
    snapshot.tabs.push_back(state_->tabs.at(tab_id).extension_tab_id);
  }
  if (window.active_tab) {
    snapshot.active_tab = state_->tabs.at(*window.active_tab).extension_tab_id;
  }
  return snapshot;
}

LogicalTabSnapshot ExtensionTopology::SnapshotTab(const TabRecord& tab) const {
  LogicalTabSnapshot snapshot;
  snapshot.tangent_tab_id = tab.tangent_tab_id;
  snapshot.extension_tab_id = tab.extension_tab_id;
  snapshot.window_id = tab.window_id;
  snapshot.space_id = tab.space_id;
  snapshot.profile = tab.profile->GetWeakPtr();
  snapshot.contents = tab.contents;
  snapshot.highlighted = tab.highlighted;
  snapshot.pinned = tab.pinned;
  snapshot.group_id = tab.group_id;
  snapshot.split_id = tab.split_id;
  snapshot.opener_tab_id = tab.opener_tab_id;
  const WindowRecord* window = FindWindow(tab.window_id);
  CHECK(window);
  snapshot.viewport_id = window->viewport_id;
  snapshot.index = IndexOfTab(*window, tab.tangent_tab_id);
  snapshot.active = window->active_tab == tab.tangent_tab_id;
  return snapshot;
}

size_t ExtensionTopology::IndexOfTab(const WindowRecord& window,
                                     TangentTabUuid tab_id) const {
  auto it = std::ranges::find(window.tabs, tab_id);
  CHECK(it != window.tabs.end());
  return static_cast<size_t>(std::distance(window.tabs.begin(), it));
}

void ExtensionTopology::QueueEvent(ExtensionTopologyEvent event) {
  pending_events_.push_back(std::move(event));
  if (transaction_depth_ == 0) {
    std::string error;
    CHECK(CheckInvariants(&error)) << error;
    FlushEvents();
  }
}

void ExtensionTopology::FlushEvents() {
  if (pending_events_.empty()) {
    return;
  }
  EventBatch batch = std::move(pending_events_);
  pending_events_.clear();
  // The sink may synchronously replace itself or mutate the topology. Keep
  // the currently executing callback alive and leave the member queue empty
  // before crossing that re-entrancy boundary.
  EventSink sink = event_sink_;
  if (sink) {
    sink.Run(std::move(batch));
  }
}

void ExtensionTopology::ActivateFallback(WindowRecord& window) {
  if (window.active_tab || window.tabs.empty()) {
    return;
  }
  window.active_tab = window.tabs.front();
  state_->tabs.at(window.tabs.front()).highlighted = true;
}

void ExtensionTopology::BeginTransactionInternal() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (transaction_depth_++ == 0) {
    CHECK(pending_events_.empty());
    rollback_state_ = std::make_unique<State>(*state_);
    abort_requested_ = false;
  }
}

ExtensionTopology::MutationResult
ExtensionTopology::CommitTransactionInternal() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK_GT(transaction_depth_, 0u);
  --transaction_depth_;
  if (transaction_depth_ > 0) {
    return base::ok();
  }

  std::string error;
  if (abort_requested_ || !CheckInvariants(&error)) {
    state_ = std::move(rollback_state_);
    pending_events_.clear();
    abort_requested_ = false;
    ReconcileLifetimeObservers();
    return base::unexpected(ExtensionTopologyError::kInvariantViolation);
  }
  rollback_state_.reset();
  ReconcileLifetimeObservers();
  FlushEvents();
  return base::ok();
}

void ExtensionTopology::AbortTransactionInternal() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK_GT(transaction_depth_, 0u);
  abort_requested_ = true;
  --transaction_depth_;
  if (transaction_depth_ == 0) {
    state_ = std::move(rollback_state_);
    pending_events_.clear();
    abort_requested_ = false;
    ReconcileLifetimeObservers();
  }
}

void ExtensionTopology::ReconcileLifetimeObservers() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);

  std::set<Profile*> live_profiles;
  for (const auto& [window_id, window] : state_->windows) {
    live_profiles.insert(window.profile);
  }
  std::vector<Profile*> profiles_to_remove;
  for (Profile* profile : profile_observations_.sources()) {
    if (!live_profiles.contains(profile)) {
      profiles_to_remove.push_back(profile);
    }
  }
  for (Profile* profile : profiles_to_remove) {
    profile_observations_.RemoveObservation(profile);
  }
  for (Profile* profile : live_profiles) {
    if (!profile_observations_.IsObservingSource(profile)) {
      profile_observations_.AddObservation(profile);
    }
  }

  for (auto it = tab_lifetime_observers_.begin();
       it != tab_lifetime_observers_.end();) {
    if ((!state_->tabs.contains(it->first) || it->second->finished()) &&
        !it->second->destruction_callback_active()) {
      it = tab_lifetime_observers_.erase(it);
    } else {
      ++it;
    }
  }
  for (const auto& [tab_id, tab] : state_->tabs) {
    if (!tab_lifetime_observers_.contains(tab_id) && tab.contents) {
      tab_lifetime_observers_.emplace(
          tab_id, std::make_unique<TabLifetimeObserver>(this, tab_id,
                                                        tab.contents.get()));
    }
  }
}

void ExtensionTopology::OnTabWebContentsDestroyed(TangentTabUuid tab_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (state_->tabs.contains(tab_id)) {
    std::ignore = RemoveTab(tab_id, /*window_closing=*/false);
  }
}

void ExtensionTopology::RemoveFinishedTabLifetimeObserver(
    TangentTabUuid tab_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = tab_lifetime_observers_.find(tab_id);
  if (it != tab_lifetime_observers_.end() &&
      !it->second->destruction_callback_active() && it->second->finished()) {
    tab_lifetime_observers_.erase(it);
    ReconcileLifetimeObservers();
  }
}

void ExtensionTopology::OnProfileWillBeDestroyed(Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile) {
    return;
  }

  auto transaction = BeginTransaction();
  std::vector<TangentTabUuid> tabs_to_remove;
  std::vector<LogicalWindowId> windows_to_remove;
  for (const auto& [tab_id, tab] : state_->tabs) {
    if (tab.profile == profile) {
      tabs_to_remove.push_back(tab_id);
    }
  }
  for (const auto& [window_id, window] : state_->windows) {
    if (window.profile == profile) {
      windows_to_remove.push_back(window_id);
    }
  }
  for (TangentTabUuid tab_id : tabs_to_remove) {
    std::ignore = RemoveTab(tab_id, /*window_closing=*/true);
  }
  for (LogicalWindowId window_id : windows_to_remove) {
    std::ignore = RemoveWindow(window_id);
  }
  std::ignore = transaction.Commit();
}

}  // namespace tangent
