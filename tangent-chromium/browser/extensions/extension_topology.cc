// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_topology.h"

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
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_profile_domain.h"

namespace tangent {

namespace {

bool IsValid(const SpaceUuid& id) {
  return id.value().is_valid();
}

bool IsValid(LogicalWindowId id) {
  return SessionID::IsValidValue(id.value());
}

}  // namespace

ExtensionTopology::DerivedWindowState::DerivedWindowState() = default;
ExtensionTopology::DerivedWindowState::DerivedWindowState(
    const DerivedWindowState&) = default;
ExtensionTopology::DerivedWindowState&
ExtensionTopology::DerivedWindowState::operator=(const DerivedWindowState&) =
    default;
ExtensionTopology::DerivedWindowState::~DerivedWindowState() = default;

std::optional<SpaceUuid> ExtensionTopology::ProjectionSource::HostSpaceOf(
    content::WebContents* contents) {
  return std::nullopt;
}

ExtensionTopology::EmittedProjectionCache::EmittedProjectionCache() = default;
ExtensionTopology::EmittedProjectionCache::EmittedProjectionCache(
    const EmittedProjectionCache&) = default;
ExtensionTopology::EmittedProjectionCache&
ExtensionTopology::EmittedProjectionCache::operator=(
    const EmittedProjectionCache&) = default;
ExtensionTopology::EmittedProjectionCache::~EmittedProjectionCache() = default;

class ExtensionTopology::TabLifetimeObserver final
    : public content::WebContentsObserver {
 public:
  TabLifetimeObserver(ExtensionTopology* owner,
                      ProfileScopedTabId tab_id,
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

  // A discard replaces the contents under one logical tab. Re-key before the
  // old contents dies so its destruction is never read as a tab close: the
  // ExtensionTabId survives and no onRemoved/onCreated pair is emitted. An
  // in-place discard (kWebContentsDiscard) names this same contents.
  void AboutToBeDiscarded(content::WebContents* new_contents) override {
    content::WebContents* const old_contents = web_contents();
    if (!new_contents || new_contents == old_contents) {
      return;
    }
    owner_->OnTabContentsReplaced(tab_id_, old_contents, new_contents);
    Observe(new_contents);
  }

  void WebContentsDestroyed() override {
    // Stop observing before crossing into the model. The retirement path may
    // reconcile the observer map, but must not delete this object while this
    // callback is still on the stack.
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
  const ProfileScopedTabId tab_id_;
  bool finished_ = false;
  bool destruction_callback_active_ = false;
};

ExtensionTopology::ExtensionTopology() {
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

void ExtensionTopology::SetProjectionSource(ProjectionSource* source) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  source_ = source;
}

void ExtensionTopology::EmitDiffs() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (emit_suppression_depth_ > 0) {
    emit_dirty_ = true;
    return;
  }
  if (!source_) {
    return;
  }

  const std::vector<SpaceUuid> spaces = source_->Spaces();
  std::map<LogicalWindowId, EmittedProjectionCache> current;
  for (const SpaceUuid& space_id : spaces) {
    if (std::optional<EmittedProjectionCache> projection =
            ProjectSpace(space_id)) {
      const LogicalWindowId window_id = projection->window.id;
      current.emplace(window_id, std::move(*projection));
    }
  }

  // A space that disappeared from enumeration lost its live host (retired,
  // rebound, or closing). Its window id retires with it; a later host
  // re-creation is a fresh logical window (windows.onCreated), mirroring the
  // removal the diff below emits.
  const std::set<SpaceUuid> live_spaces(spaces.begin(), spaces.end());
  for (auto it = window_index_.begin(); it != window_index_.end();) {
    if (!live_spaces.contains(it->first)) {
      it = window_index_.erase(it);
    } else {
      ++it;
    }
  }

  EventBatch batch = DiffProjections(emit_diff_cache_, current);
  // Overwrite the emit-diff cache wholesale from derivation; it is never
  // partially mutated.
  emit_diff_cache_ = std::move(current);
  ReconcileLifetimeObservers();
  FlushBatch(std::move(batch));
}

void ExtensionTopology::BeginEmitSuppression() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  ++emit_suppression_depth_;
}

void ExtensionTopology::EndEmitSuppression() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK_GT(emit_suppression_depth_, 0u);
  --emit_suppression_depth_;
  if (emit_suppression_depth_ == 0 && std::exchange(emit_dirty_, false)) {
    EmitDiffs();
  }
}

std::optional<LogicalWindowSnapshot> ExtensionTopology::WindowById(
    LogicalWindowId window_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  for (const auto& [space_id, record] : window_index_) {
    if (record.id != window_id) {
      continue;
    }
    std::optional<EmittedProjectionCache> projection = ProjectSpace(space_id);
    // Deriving may have allocated a fresh id (profile changed); the requested
    // id is then stale and resolves to nothing.
    if (projection && projection->window.id == window_id) {
      return std::move(projection->window);
    }
    return std::nullopt;
  }
  return std::nullopt;
}

std::optional<LogicalWindowSnapshot>
ExtensionTopology::WindowForSpaceAndProfile(const SpaceUuid& space_id,
                                            Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!IsValid(space_id) || !profile) {
    return std::nullopt;
  }
  std::optional<EmittedProjectionCache> projection = ProjectSpace(space_id);
  if (projection && projection->window.profile.get() == profile) {
    return std::move(projection->window);
  }
  return std::nullopt;
}

std::optional<LogicalWindowId> ExtensionTopology::IndexedWindowId(
    const SpaceUuid& space_id,
    Profile* profile) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto window = window_index_.find(space_id);
  if (window == window_index_.end() || !profile ||
      window->second.profile.get() != profile) {
    return std::nullopt;
  }
  return window->second.id;
}

std::vector<LogicalWindowSnapshot> ExtensionTopology::WindowsForProfile(
    Profile* profile) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<LogicalWindowSnapshot> result;
  if (!source_ || !profile) {
    return result;
  }
  for (const SpaceUuid& space_id : source_->Spaces()) {
    std::optional<EmittedProjectionCache> projection = ProjectSpace(space_id);
    if (projection && projection->window.profile.get() == profile) {
      result.push_back(std::move(projection->window));
    }
  }
  return result;
}

std::optional<LogicalTabSnapshot> ExtensionTopology::TabByUuid(
    Profile* profile,
    const TangentTabUuid& tab_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!profile || !tab_id.value().is_valid()) {
    return std::nullopt;
  }
  return TabByKey(ProfileScopedTabId{ProfileRuntimeKey(profile), tab_id});
}

std::optional<LogicalTabSnapshot> ExtensionTopology::TabByKey(
    const ProfileScopedTabId& tab_id) {
  if (!source_ || tab_id.profile_key.empty() ||
      !tab_id.tab_id.value().is_valid()) {
    return std::nullopt;
  }
  for (const SpaceUuid& space_id : source_->Spaces()) {
    std::optional<EmittedProjectionCache> projection = ProjectSpace(space_id);
    if (!projection) {
      continue;
    }
    for (LogicalTabSnapshot& tab : projection->tabs) {
      if (tab.profile &&
          ProfileRuntimeKey(tab.profile.get()) == tab_id.profile_key &&
          tab.tangent_tab_id == tab_id.tab_id) {
        return std::move(tab);
      }
    }
  }
  return std::nullopt;
}

std::optional<LogicalTabSnapshot> ExtensionTopology::TabByExtensionId(
    ExtensionTabId tab_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = tab_by_extension_id_.find(tab_id);
  if (it == tab_by_extension_id_.end()) {
    return std::nullopt;
  }
  return TabByKey(it->second);
}

std::optional<ExtensionTopology::IndexedIds> ExtensionTopology::LookupIndexedIds(
    content::WebContents* contents, const SpaceUuid& space) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto key = tab_by_contents_.find(reinterpret_cast<uintptr_t>(contents));
  auto window = window_index_.find(space);
  if (key == tab_by_contents_.end() || window == window_index_.end()) {
    return std::nullopt;
  }
  const auto& tab = tab_index_.at(key->second);
  // A discard moves the durable identity to other contents.
  const base::Uuid* uuid = TangentTabId::Get(contents);
  if (tab.contents.get() != contents || !tab.profile ||
      tab.profile.get() != window->second.profile.get() || !uuid ||
      *uuid != key->second.tab_id.value()) {
    return std::nullopt;
  }
  return IndexedIds{tab.extension_tab_id, window->second.id};
}

std::optional<LogicalTabSnapshot> ExtensionTopology::TabForContents(
    content::WebContents* contents) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!contents || !source_) {
    return std::nullopt;
  }
  const auto find_in =
      [&](const SpaceUuid& space_id) -> std::optional<LogicalTabSnapshot> {
    std::optional<EmittedProjectionCache> projection = ProjectSpace(space_id);
    if (projection) {
      for (LogicalTabSnapshot& tab : projection->tabs) {
        if (tab.contents.get() == contents) {
          return std::move(tab);
        }
      }
    }
    return std::nullopt;
  };
  // A tab is in one space only, so the space of its host answers alone.
  if (const std::optional<SpaceUuid> space = source_->HostSpaceOf(contents)) {
    if (std::optional<LogicalTabSnapshot> tab = find_in(*space)) {
      return tab;
    }
  }
  for (const SpaceUuid& space_id : source_->Spaces()) {
    if (std::optional<LogicalTabSnapshot> tab = find_in(space_id)) {
      return tab;
    }
  }
  return std::nullopt;
}

std::optional<ExtensionTopology::IndexedIds> ExtensionTopology::IdsForContents(
    content::WebContents* contents) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!contents || !source_) {
    return std::nullopt;
  }
  if (const std::optional<SpaceUuid> space = source_->HostSpaceOf(contents)) {
    if (std::optional<IndexedIds> ids = LookupIndexedIds(contents, *space)) {
      return ids;
    }
  }
  const std::optional<LogicalTabSnapshot> tab = TabForContents(contents);
  return tab ? std::make_optional(
                   IndexedIds{tab->extension_tab_id, tab->window_id})
             : std::nullopt;
}

content::WebContents* ExtensionTopology::ContentsForTab(ExtensionTabId tab_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto key = tab_by_extension_id_.find(tab_id);
  if (key == tab_by_extension_id_.end() || !source_) {
    return nullptr;
  }
  if (content::WebContents* contents =
          tab_index_.at(key->second).contents.get()) {
    const std::optional<SpaceUuid> space = source_->HostSpaceOf(contents);
    const std::optional<IndexedIds> ids =
        space ? LookupIndexedIds(contents, *space) : std::nullopt;
    if (ids && ids->tab == tab_id) {
      return contents;
    }
  }
  const std::optional<LogicalTabSnapshot> tab = TabByKey(key->second);
  return tab ? tab->contents.get() : nullptr;
}

std::vector<LogicalTabSnapshot> ExtensionTopology::TabsForWindow(
    LogicalWindowId window_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  for (const auto& [space_id, record] : window_index_) {
    if (record.id != window_id) {
      continue;
    }
    std::optional<EmittedProjectionCache> projection = ProjectSpace(space_id);
    if (projection && projection->window.id == window_id) {
      return std::move(projection->tabs);
    }
    return {};
  }
  return {};
}

std::optional<ExtensionTopology::EmittedProjectionCache>
ExtensionTopology::ProjectSpace(const SpaceUuid& space_id) {
  if (!source_ || !IsValid(space_id)) {
    return std::nullopt;
  }
  std::optional<DerivedWindowState> derived = source_->Derive(space_id);
  if (!derived || !derived->profile) {
    return std::nullopt;
  }
  Profile* profile = derived->profile;

  WindowIndexRecord& window_record = window_index_[space_id];
  if (!IsValid(window_record.id) || window_record.profile.get() != profile) {
    window_record.id = LogicalWindowId(SessionID::NewUnique().id());
    window_record.profile = profile->GetWeakPtr();
  }

  content::WebContents* active_contents = nullptr;
  if (derived->active_index && *derived->active_index < derived->tabs.size()) {
    active_contents = derived->tabs[*derived->active_index].contents;
  }

  // First pass: make sure every derived tab has a stable index entry so
  // opener references resolve regardless of tab order, and remember the
  // window's membership — a logical opener may never cross windows.
  std::set<uintptr_t> window_contents;
  for (const DerivedTabFacts& facts : derived->tabs) {
    if (facts.contents) {
      EnsureTabIndexed(
          ProfileScopedTabId{
              ProfileRuntimeKey(profile),
              TangentTabUuid(TangentTabId::GetOrCreate(facts.contents))},
          facts.contents, profile);
      window_contents.insert(reinterpret_cast<uintptr_t>(facts.contents.get()));
    }
  }

  EmittedProjectionCache projection;
  LogicalWindowSnapshot& window = projection.window;
  window.id = window_record.id;
  window.space_id = space_id;
  window.profile = profile->GetWeakPtr();
  window.focused = derived->focused;

  for (const DerivedTabFacts& facts : derived->tabs) {
    content::WebContents* contents = facts.contents;
    if (!contents) {
      continue;
    }
    const TangentTabUuid tab_uuid(TangentTabId::GetOrCreate(contents));
    const ProfileScopedTabId scoped_tab_id{ProfileRuntimeKey(profile),
                                           tab_uuid};
    const TabIndexRecord& tab_record =
        EnsureTabIndexed(scoped_tab_id, contents, profile);

    LogicalTabSnapshot tab;
    tab.tangent_tab_id = tab_uuid;
    tab.extension_tab_id = tab_record.extension_tab_id;
    tab.window_id = window.id;
    tab.space_id = space_id;
    tab.profile = profile->GetWeakPtr();
    tab.contents = contents->GetWeakPtr();
    tab.index = projection.tabs.size();
    tab.active = contents == active_contents;
    tab.highlighted = facts.highlighted || tab.active;
    tab.pinned = facts.pinned;
    tab.is_favorite = facts.is_favorite;
    tab.group_id = facts.group_id;
    tab.split_id = facts.split_id;
    const uintptr_t opener_key =
        reinterpret_cast<uintptr_t>(facts.opener_contents.get());
    if (facts.opener_contents && facts.opener_contents != contents &&
        window_contents.contains(opener_key)) {
      auto opener_it = tab_by_contents_.find(opener_key);
      if (opener_it != tab_by_contents_.end()) {
        tab.opener_tab_id = tab_index_.at(opener_it->second).extension_tab_id;
      }
    }

    window.tabs.push_back(tab.extension_tab_id);
    if (tab.active) {
      window.active_tab = tab.extension_tab_id;
    }
    projection.tabs.push_back(std::move(tab));
  }
  return projection;
}

ExtensionTopology::TabIndexRecord& ExtensionTopology::EnsureTabIndexed(
    const ProfileScopedTabId& tab_id,
    content::WebContents* contents,
    Profile* profile) {
  CHECK(contents);
  CHECK(profile);
  CHECK_EQ(tab_id.profile_key, ProfileRuntimeKey(profile));
  CHECK_EQ(Profile::FromBrowserContext(contents->GetBrowserContext()), profile);
  const uintptr_t contents_key = reinterpret_cast<uintptr_t>(contents);
  auto it = tab_index_.find(tab_id);
  if (it != tab_index_.end()) {
    TabIndexRecord& record = it->second;
    if (record.contents_key != contents_key && !TangentTabId::Get(contents)) {
      // `contents` is being discarded. The record already points at the page
      // that takes its place, but until the strip swaps them this one is still
      // the tab there, and ending its load asks for it.
      return record;
    }
    if (record.contents_key != contents_key) {
      const base::Uuid* old_contents_id =
          record.contents ? TangentTabId::Get(record.contents.get()) : nullptr;
      // A same-profile live duplicate was rejected at TangentTabId::Restore.
      // Rebinding is reserved for identity migration/restoration after the old
      // carrier released its id; silently replacing a still-live carrier
      // would recreate the order-dependent index defect.
      CHECK(!old_contents_id ||
            *old_contents_id != tab_id.tab_id.value());
      // The durable UUID resurfaced on a new WebContents (e.g. restored after
      // the old contents was destroyed). Keep the stable extension id and
      // rebind the contents key.
      tab_by_contents_.erase(record.contents_key);
      record.contents = contents->GetWeakPtr();
      record.contents_key = contents_key;
      record.profile = profile->GetWeakPtr();
      tab_by_contents_[contents_key] = tab_id;
      tab_lifetime_observers_.erase(tab_id);
      tab_lifetime_observers_.emplace(
          tab_id,
          std::make_unique<TabLifetimeObserver>(this, tab_id, contents));
    }
    return record;
  }

  TabIndexRecord record;
  record.extension_tab_id = ExtensionTabId(SessionID::NewUnique().id());
  record.contents = contents->GetWeakPtr();
  record.contents_key = contents_key;
  record.profile = profile->GetWeakPtr();
  auto [inserted, ok] = tab_index_.emplace(tab_id, std::move(record));
  CHECK(ok);
  tab_by_extension_id_.emplace(inserted->second.extension_tab_id, tab_id);
  tab_by_contents_.emplace(contents_key, tab_id);
  if (!tab_lifetime_observers_.contains(tab_id)) {
    tab_lifetime_observers_.emplace(
        tab_id, std::make_unique<TabLifetimeObserver>(this, tab_id, contents));
  }
  if (!profile_observations_.IsObservingSource(profile)) {
    profile_observations_.AddObservation(profile);
  }
  return inserted->second;
}

void ExtensionTopology::EraseTabIndexEntry(
    const ProfileScopedTabId& tab_id) {
  auto it = tab_index_.find(tab_id);
  if (it == tab_index_.end()) {
    return;
  }
  tab_by_extension_id_.erase(it->second.extension_tab_id);
  tab_by_contents_.erase(it->second.contents_key);
  tab_index_.erase(it);
}

ExtensionTopology::EventBatch ExtensionTopology::DiffProjections(
    const std::map<LogicalWindowId, EmittedProjectionCache>& previous,
    const std::map<LogicalWindowId, EmittedProjectionCache>& current) {
  struct TabLocation {
    LogicalWindowId window_id{0};
    size_t index = 0;
    raw_ptr<const LogicalTabSnapshot> tab = nullptr;
  };
  // By-tab-id keying is correct by construction under window = Space: a tab
  // lives in exactly one space host, and a displayed favorite instance is
  // claimed by at most one viewport, so no tab appears in two windows of one
  // projection.
  auto index_tabs =
      [](const std::map<LogicalWindowId, EmittedProjectionCache>&
             projections) {
        std::map<ExtensionTabId, TabLocation> result;
        for (const auto& [window_id, projection] : projections) {
          for (const LogicalTabSnapshot& tab : projection.tabs) {
            result[tab.extension_tab_id] =
                TabLocation{window_id, tab.index, &tab};
          }
        }
        return result;
      };
  const std::map<ExtensionTabId, TabLocation> old_tabs = index_tabs(previous);
  const std::map<ExtensionTabId, TabLocation> new_tabs = index_tabs(current);

  EventBatch batch;

  // 1. Removed windows: removals for their vanished tabs, then the window.
  for (const auto& [window_id, projection] : previous) {
    if (current.contains(window_id)) {
      continue;
    }
    for (const LogicalTabSnapshot& tab : projection.tabs) {
      if (new_tabs.contains(tab.extension_tab_id)) {
        continue;  // Cross-window move: detach/attach below.
      }
      ExtensionTopologyEvent removed;
      removed.kind = ExtensionTopologyEvent::Kind::kTabRemoved;
      removed.tab = tab;
      removed.window_closing = true;
      batch.push_back(std::move(removed));
    }
    ExtensionTopologyEvent window_removed;
    window_removed.kind = ExtensionTopologyEvent::Kind::kWindowRemoved;
    window_removed.window = projection.window;
    batch.push_back(std::move(window_removed));
  }

  // 2. Tabs removed from surviving windows.
  for (const auto& [window_id, projection] : previous) {
    if (!current.contains(window_id)) {
      continue;
    }
    for (const LogicalTabSnapshot& tab : projection.tabs) {
      if (new_tabs.contains(tab.extension_tab_id)) {
        continue;
      }
      ExtensionTopologyEvent removed;
      removed.kind = ExtensionTopologyEvent::Kind::kTabRemoved;
      removed.tab = tab;
      removed.window_closing = false;
      batch.push_back(std::move(removed));
    }
  }

  // 3. New windows before their tabs.
  for (const auto& [window_id, projection] : current) {
    if (previous.contains(window_id)) {
      continue;
    }
    ExtensionTopologyEvent created;
    created.kind = ExtensionTopologyEvent::Kind::kWindowCreated;
    created.window = projection.window;
    batch.push_back(std::move(created));
  }

  // 4. Created tabs, in window/index order.
  for (const auto& [window_id, projection] : current) {
    for (const LogicalTabSnapshot& tab : projection.tabs) {
      if (old_tabs.contains(tab.extension_tab_id)) {
        continue;
      }
      ExtensionTopologyEvent created;
      created.kind = ExtensionTopologyEvent::Kind::kTabCreated;
      created.tab = tab;
      batch.push_back(std::move(created));
    }
  }

  // 5-7. Tabs present in both projections: cross-window moves, same-window
  // moves, and per-tab fact changes.
  for (const auto& [extension_tab_id, new_location] : new_tabs) {
    auto old_it = old_tabs.find(extension_tab_id);
    if (old_it == old_tabs.end()) {
      continue;
    }
    const TabLocation& old_location = old_it->second;
    const LogicalTabSnapshot& old_tab = *old_location.tab;
    const LogicalTabSnapshot& new_tab = *new_location.tab;

    if (old_location.window_id != new_location.window_id) {
      ExtensionTopologyEvent detached;
      detached.kind = ExtensionTopologyEvent::Kind::kTabDetached;
      detached.tab = new_tab;
      detached.previous_window_id = old_location.window_id;
      detached.previous_index = old_location.index;
      batch.push_back(std::move(detached));

      ExtensionTopologyEvent attached;
      attached.kind = ExtensionTopologyEvent::Kind::kTabAttached;
      attached.tab = new_tab;
      attached.previous_window_id = old_location.window_id;
      attached.previous_index = old_location.index;
      batch.push_back(std::move(attached));
    } else if (old_location.index != new_location.index) {
      ExtensionTopologyEvent moved;
      moved.kind = ExtensionTopologyEvent::Kind::kTabMoved;
      moved.tab = new_tab;
      moved.previous_index = old_location.index;
      batch.push_back(std::move(moved));
    }

    std::vector<LogicalTabChange> changes;
    if (old_tab.highlighted != new_tab.highlighted) {
      changes.push_back(LogicalTabChange::kHighlighted);
    }
    if (old_tab.pinned != new_tab.pinned) {
      changes.push_back(LogicalTabChange::kPinned);
    }
    if (old_tab.group_id != new_tab.group_id) {
      changes.push_back(LogicalTabChange::kGroup);
    }
    if (old_tab.split_id != new_tab.split_id) {
      changes.push_back(LogicalTabChange::kSplit);
    }
    if (old_tab.opener_tab_id != new_tab.opener_tab_id) {
      changes.push_back(LogicalTabChange::kOpener);
    }
    if (!changes.empty()) {
      ExtensionTopologyEvent updated;
      updated.kind = ExtensionTopologyEvent::Kind::kTabUpdated;
      updated.tab = new_tab;
      updated.tab_changes = std::move(changes);
      batch.push_back(std::move(updated));
    }
  }

  // 8. Activation changes per current window.
  for (const auto& [window_id, projection] : current) {
    if (!projection.window.active_tab) {
      continue;
    }
    auto previous_it = previous.find(window_id);
    if (previous_it != previous.end() &&
        previous_it->second.window.active_tab ==
            projection.window.active_tab) {
      continue;
    }
    for (const LogicalTabSnapshot& tab : projection.tabs) {
      if (tab.extension_tab_id == *projection.window.active_tab) {
        ExtensionTopologyEvent activated;
        activated.kind = ExtensionTopologyEvent::Kind::kTabActivated;
        activated.tab = tab;
        batch.push_back(std::move(activated));
        break;
      }
    }
  }

  // 9. Focus changes: losses before gains so the visible sequence ends on
  // the newly focused window.
  for (const bool gained : {false, true}) {
    for (const auto& [window_id, projection] : current) {
      auto previous_it = previous.find(window_id);
      const bool was_focused =
          previous_it != previous.end() && previous_it->second.window.focused;
      if (projection.window.focused != gained || was_focused == gained) {
        continue;
      }
      ExtensionTopologyEvent changed;
      changed.kind = ExtensionTopologyEvent::Kind::kWindowPresentationChanged;
      changed.window = projection.window;
      changed.window_changes = {LogicalWindowChange::kFocused};
      batch.push_back(std::move(changed));
    }
  }

  return batch;
}

// static
void ExtensionTopology::AppendRetirementEvents(
    const EmittedProjectionCache& projection,
    EventBatch& batch) {
  for (const LogicalTabSnapshot& tab : projection.tabs) {
    ExtensionTopologyEvent removed;
    removed.kind = ExtensionTopologyEvent::Kind::kTabRemoved;
    removed.tab = tab;
    removed.window_closing = true;
    batch.push_back(std::move(removed));
  }
  ExtensionTopologyEvent window_removed;
  window_removed.kind = ExtensionTopologyEvent::Kind::kWindowRemoved;
  window_removed.window = projection.window;
  batch.push_back(std::move(window_removed));
}

void ExtensionTopology::FlushBatch(EventBatch batch) {
  if (batch.empty()) {
    return;
  }
  // The sink may synchronously query the topology or trigger a re-entrant
  // EmitDiffs; the emit-diff cache was already overwritten before this
  // point, so a re-entrant diff observes a consistent baseline. Keep the
  // currently executing callback alive across the re-entrancy boundary.
  EventSink sink = event_sink_;
  if (sink) {
    sink.Run(std::move(batch));
  }
}

void ExtensionTopology::ReconcileLifetimeObservers() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);

  // Profiles referenced by the ID index or the emitted cache must be
  // observed so their ids retire before keyed-service shutdown.
  std::set<Profile*> live_profiles;
  for (const auto& [tab_id, record] : tab_index_) {
    if (Profile* profile = record.profile.get()) {
      live_profiles.insert(profile);
    }
  }
  for (const auto& [window_id, projection] : emit_diff_cache_) {
    if (Profile* profile = projection.window.profile.get()) {
      live_profiles.insert(profile);
    }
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
    if ((!tab_index_.contains(it->first) || it->second->finished()) &&
        !it->second->destruction_callback_active()) {
      it = tab_lifetime_observers_.erase(it);
    } else {
      ++it;
    }
  }
  for (const auto& [tab_id, record] : tab_index_) {
    if (!tab_lifetime_observers_.contains(tab_id) && record.contents) {
      tab_lifetime_observers_.emplace(
          tab_id, std::make_unique<TabLifetimeObserver>(
                      this, tab_id, record.contents.get()));
    }
  }
}

void ExtensionTopology::OnTabContentsReplaced(
    const ProfileScopedTabId& tab_id,
    content::WebContents* old_contents,
    content::WebContents* new_contents) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  auto it = tab_index_.find(tab_id);
  if (it == tab_index_.end() ||
      it->second.contents_key != reinterpret_cast<uintptr_t>(old_contents)) {
    return;
  }
  // Index only: the logical tab did not change, so nothing is emitted.
  TabIndexRecord& record = it->second;
  tab_by_contents_.erase(record.contents_key);
  record.contents = new_contents->GetWeakPtr();
  record.contents_key = reinterpret_cast<uintptr_t>(new_contents);
  tab_by_contents_[record.contents_key] = tab_id;
}

void ExtensionTopology::OnTabWebContentsDestroyed(
    ProfileScopedTabId tab_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  EraseTabIndexEntry(tab_id);
  // The emitted cache may still reference the destroyed tab; re-deriving no
  // longer will, so the diff emits its removal.
  EmitDiffs();
}

void ExtensionTopology::RemoveFinishedTabLifetimeObserver(
    ProfileScopedTabId tab_id) {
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

  // Retire the profile's cached windows deterministically before its keyed
  // services shut down. The events are built from the last emitted
  // projection, so this cannot depend on mid-teardown derivability.
  EventBatch batch;
  for (auto it = emit_diff_cache_.begin(); it != emit_diff_cache_.end();) {
    if (it->second.window.profile.get() == profile) {
      AppendRetirementEvents(it->second, batch);
      it = emit_diff_cache_.erase(it);
    } else {
      ++it;
    }
  }
  for (auto it = window_index_.begin(); it != window_index_.end();) {
    if (it->second.profile.get() == profile) {
      it = window_index_.erase(it);
    } else {
      ++it;
    }
  }
  std::vector<ProfileScopedTabId> tabs_to_retire;
  for (const auto& [tab_id, record] : tab_index_) {
    if (record.profile.get() == profile) {
      tabs_to_retire.push_back(tab_id);
    }
  }
  for (const ProfileScopedTabId& tab_id : tabs_to_retire) {
    EraseTabIndexEntry(tab_id);
  }
  ReconcileLifetimeObservers();
  FlushBatch(std::move(batch));
}

}  // namespace tangent
