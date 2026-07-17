// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/spaces/space_tab_registry.h"

#include <algorithm>
#include <map>
#include <memory>
#include <set>
#include <utility>

#include "base/no_destructor.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/sessions/content/session_tab_helper.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/session/tangent_workspace_model.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tabs/tangent_tab_id.h"

namespace tangent {

namespace {

// Marks a WebContents as Tangent infrastructure (the hidden home browser's
// blank placeholder tab). Owned and automatically destroyed by the
// WebContents, so the flag can never outlive the tab. See
// SpaceTabRegistry::MarkInfrastructure.
class TangentInfrastructureContents
    : public content::WebContentsUserData<TangentInfrastructureContents> {
 public:
  ~TangentInfrastructureContents() override = default;

 private:
  explicit TangentInfrastructureContents(content::WebContents* contents)
      : WebContentsUserData(*contents) {}

  friend WebContentsUserData;
  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentInfrastructureContents);

}  // namespace

namespace {

// A live tab discovered during a sweep: its host window, model index, and
// contents. Keyed by session id.
struct LiveTab {
  raw_ptr<BrowserWindowInterface> window = nullptr;
  int model_index = -1;
  raw_ptr<content::WebContents> contents = nullptr;
  bool pinned = false;
  base::Uuid tab_id;
};

// Sweep every same-profile TYPE_NORMAL window in enumeration order, returning
// live tabs in (window, model) order plus a session-id -> LiveTab map. The
// ordered vector preserves discovery order for appends; the map is for lookup.
std::pair<std::vector<int32_t>, std::map<int32_t, LiveTab>> SweepLiveTabs(
    Profile* profile) {
  std::vector<int32_t> order;
  std::map<int32_t, LiveTab> live;
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    // A window scheduled for deletion is mid-teardown: its model/contents are
    // about to die, and handing them out as "live" would let ResolvedTab
    // raw_ptrs point into a dying window (the callers of ResolveAll deref
    // window/contents within the same task, so exclude the dying ones here).
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled() || window->GetProfile() != profile) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int i = 0; i < model->count(); i++) {
      content::WebContents* contents = model->GetWebContentsAt(i);
      if (!contents) {
        continue;
      }
      // Infrastructure tabs (the hidden home's blank placeholder) are
      // Tangent plumbing: never sweep them into a space partition and never
      // resolve them as live space tabs.
      if (TangentInfrastructureContents::FromWebContents(contents)) {
        continue;
      }
      int32_t session_id = sessions::SessionTabHelper::IdForTab(contents).id();
      order.push_back(session_id);
      live[session_id] = LiveTab{window, i, contents, model->IsTabPinned(i),
                                 TangentTabId::GetOrCreate(contents)};
    }
  }
  return {std::move(order), std::move(live)};
}

}  // namespace

SpaceTabRegistry::SpaceTabRegistry() = default;
SpaceTabRegistry::~SpaceTabRegistry() = default;

namespace {
SpaceTabRegistry::WindowSpaceResolver g_window_space_resolver = nullptr;

void NotifyWorkspaceMutation() {
  TangentWorkspaceModel::GetInstance()->NotifyMutation(
      WorkspaceMutationUrgency::kCoalesced);
}

// Chromium's TabStripModel has a hard pinned-prefix invariant: every pinned
// tab precedes every unpinned tab. The logical registry is the ordering source
// of truth, so it must carry the same partition or a later presenter mount
// cannot reproduce the registry order without violating TabStripModel.
//
// Keep this repair centralized and stable. Besides normal pin/unpin, it heals
// older snapshots and observer races where Chromium moved a newly pinned tab
// to its physical prefix before the registry learned about the pin.
void NormalizePinnedPrefix(std::vector<SpaceTabEntry>& entries) {
  std::stable_partition(
      entries.begin(), entries.end(),
      [](const SpaceTabEntry& entry) { return entry.pinned; });
}
}  // namespace

// static
SpaceTabRegistry* SpaceTabRegistry::ForSpace(const std::string& space_id) {
  static base::NoDestructor<
      std::map<std::string, std::unique_ptr<SpaceTabRegistry>>>
      registries;
  auto& map = *registries;
  auto it = map.find(space_id);
  if (it == map.end()) {
    it = map.emplace(space_id, std::make_unique<SpaceTabRegistry>()).first;
  }
  return it->second.get();
}

// static
void SpaceTabRegistry::SetWindowSpaceResolver(WindowSpaceResolver resolver) {
  g_window_space_resolver = resolver;
}

// static
void SpaceTabRegistry::MarkInfrastructure(content::WebContents* contents) {
  if (contents) {
    TangentInfrastructureContents::CreateForWebContents(contents);
  }
}

// static
bool SpaceTabRegistry::IsInfrastructure(content::WebContents* contents) {
  return contents &&
         TangentInfrastructureContents::FromWebContents(contents) != nullptr;
}

// static
void SpaceTabRegistry::ImportLegacyProfile(Profile* profile) {
  if (!profile) {
    return;
  }
  TangentWorkspaceModel* workspace = TangentWorkspaceModel::GetInstance();
  workspace->MaybeImportShadowPlacement(profile);
  const bool shadow_import_pending = workspace->HasPendingShadowImport(profile);
  auto [order, live] = SweepLiveTabs(profile);
  std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();

  // UUID is the placement identity. Session ids are merely bindings to this
  // process and may change when a restored WebContents is reconstructed.
  std::map<base::Uuid, int32_t> session_by_tab_id;
  for (const auto& [session_id, tab] : live) {
    auto [it, inserted] = session_by_tab_id.emplace(tab.tab_id, session_id);
    // Duplicate live Tangent UUIDs would make ownership ambiguous. Keep the
    // first binding in release builds and fail immediately in debug builds.
    DCHECK(inserted) << "duplicate live Tangent tab UUID: "
                     << tab.tab_id.AsLowercaseString();
  }

  // Prune + refresh every space registry of this profile, collecting the ids
  // any of them already claim.
  std::set<base::Uuid> known;
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    if (space.profile_key != profile_key) {
      continue;
    }
    SpaceTabRegistry* registry = ForSpace(SpaceRegistry::IdToString(space.id));
    std::erase_if(registry->entries_, [&](SpaceTabEntry& entry) {
      if (entry.tab_id.is_valid()) {
        auto binding = session_by_tab_id.find(entry.tab_id);
        if (binding != session_by_tab_id.end()) {
          entry.session_id = binding->second;
          return false;
        }
      }
      auto runtime_binding = live.find(entry.session_id);
      if (runtime_binding == live.end()) {
        return true;
      }
      entry.tab_id = runtime_binding->second.tab_id;
      return false;
    });
    // A split cannot span windows or survive a closed member: dissolve any
    // split whose primary or secondary is no longer live in this profile.
    std::erase_if(registry->splits_, [&](const SpaceSplit& split) {
      return !session_by_tab_id.contains(split.primary) ||
             !session_by_tab_id.contains(split.secondary);
    });
    for (SpaceTabEntry& entry : registry->entries_) {
      if (!entry.tab_id.is_valid()) {
        continue;
      }
      // A tab may be claimed by only one same-profile space. If corrupt legacy
      // state contains a duplicate, preserve the first canonical owner and
      // prune the later duplicate below.
      if (!known.insert(entry.tab_id).second) {
        entry.session_id = 0;
        continue;
      }
      auto it = session_by_tab_id.find(entry.tab_id);
      if (it == session_by_tab_id.end()) {
        entry.session_id = 0;
        continue;
      }
      auto live_it = live.find(it->second);
      DCHECK(live_it != live.end());
      entry.session_id = it->second;
      entry.pinned = live_it->second.pinned;
    }
    std::erase_if(registry->entries_, [](const SpaceTabEntry& entry) {
      return entry.session_id == 0;
    });
  }

  // Assign newly discovered live tabs to their HOSTING WINDOW's active space
  // (spaces partition a profile's tabs; a new tab belongs to the space the
  // window that created it is showing).
  for (int32_t session_id : order) {
    const LiveTab& tab = live[session_id];
    if (known.contains(tab.tab_id)) {
      continue;
    }
    std::string space_id;
    if (g_window_space_resolver && tab.window) {
      space_id = g_window_space_resolver(tab.window);
      // The resolver returns the window's DISPLAYED space, which — for a
      // window showing a cross-profile space via transplant — belongs to
      // ANOTHER profile. A tab of `profile` filed into a foreign profile's
      // space could never resolve there, and the next reconcile of the
      // foreign profile would prune it again: an assign/prune ping-pong that
      // scatters tabs across spaces ("tabs all over the place" after a
      // space-profile change). Only accept a same-profile space.
      if (!space_id.empty()) {
        std::optional<Space> space =
            SpaceRegistry::GetInstance()->FindSpace(space_id);
        if (!space || space->profile_key != profile_key) {
          space_id.clear();
        }
      }
    }
    if (space_id.empty()) {
      // Unknown physical ownership is quarantined. Assigning it to the
      // profile's first space is not recovery: parking/presenter gaps then
      // leak extension-created, duplicated, or window.open tabs into Space 1.
      // Creation paths must provide presenter metadata or call RestoreEntry
      // with an explicit logical destination.
      continue;
    }
    SpaceTabEntry entry;
    entry.tab_id = tab.tab_id;
    entry.session_id = session_id;
    entry.pinned = tab.pinned;
    ForSpace(space_id)->entries_.push_back(std::move(entry));
    known.insert(tab.tab_id);
  }
  // Refresh and discovery above can both change the pin partition. Normalize
  // only after every newly discovered tab has been assigned so one reconcile
  // always leaves every same-profile space mountable.
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    if (space.profile_key == profile_key) {
      NormalizePinnedPrefix(
          ForSpace(SpaceRegistry::IdToString(space.id))->entries_);
    }
  }
  if (!shadow_import_pending) {
    NotifyWorkspaceMutation();
  }
}

void SpaceTabRegistry::MoveToIndex(int32_t session_id, size_t index) {
  auto it = std::find_if(
      entries_.begin(), entries_.end(),
      [&](const SpaceTabEntry& e) { return e.session_id == session_id; });
  if (it == entries_.end()) {
    return;
  }
  SpaceTabEntry moved = std::move(*it);
  entries_.erase(it);
  index = std::min(index, entries_.size());
  entries_.insert(entries_.begin() + index, std::move(moved));
  NormalizePinnedPrefix(entries_);
  NotifyWorkspaceMutation();
}

void SpaceTabRegistry::SetPinned(int32_t session_id, bool pinned) {
  for (SpaceTabEntry& entry : entries_) {
    if (entry.session_id == session_id) {
      entry.pinned = pinned;
      NormalizePinnedPrefix(entries_);
      NotifyWorkspaceMutation();
      return;
    }
  }
}

void SpaceTabRegistry::Remove(int32_t session_id) {
  const SpaceTabEntry* entry = FindBySessionId(session_id);
  const base::Uuid tab_id = entry ? entry->tab_id : base::Uuid();
  std::erase_if(entries_, [&](const SpaceTabEntry& e) {
    return e.session_id == session_id;
  });
  RemoveSplitById(tab_id);
  NotifyWorkspaceMutation();
}

std::optional<std::pair<SpaceTabEntry, size_t>>
SpaceTabRegistry::ExtractForClose(const base::Uuid& tab_id) {
  if (!tab_id.is_valid()) {
    return std::nullopt;
  }
  auto it = std::ranges::find_if(entries_, [&](const SpaceTabEntry& entry) {
    return entry.tab_id == tab_id;
  });
  if (it == entries_.end()) {
    return std::nullopt;
  }
  const size_t index = static_cast<size_t>(it - entries_.begin());
  SpaceTabEntry entry = std::move(*it);
  entries_.erase(it);
  std::erase_if(splits_, [&](const SpaceSplit& split) {
    return split.primary == tab_id || split.secondary == tab_id;
  });
  return std::pair(std::move(entry), index);
}

// static
void SpaceTabRegistry::RestoreEntry(const std::string& profile_key,
                                    const std::string& target_space_id,
                                    SpaceTabEntry entry,
                                    size_t index) {
  if (!entry.tab_id.is_valid()) {
    return;
  }
  SpaceTabRegistry* target = nullptr;
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    const std::string space_id = SpaceRegistry::IdToString(space.id);
    if (space.profile_key == profile_key && space_id == target_space_id) {
      target = ForSpace(space_id);
      break;
    }
  }
  if (!target) {
    return;
  }
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    if (space.profile_key != profile_key) {
      continue;
    }
    SpaceTabRegistry* partition = ForSpace(SpaceRegistry::IdToString(space.id));
    std::erase_if(partition->entries_, [&](const SpaceTabEntry& existing) {
      return existing.tab_id == entry.tab_id;
    });
    std::erase_if(partition->splits_, [&](const SpaceSplit& split) {
      return split.primary == entry.tab_id || split.secondary == entry.tab_id;
    });
  }
  index = std::min(index, target->entries_.size());
  target->entries_.insert(target->entries_.begin() + index, std::move(entry));
  NormalizePinnedPrefix(target->entries_);
  NotifyWorkspaceMutation();
}

void SpaceTabRegistry::ResetPartition() {
  entries_.clear();
  splits_.clear();
  NotifyWorkspaceMutation();
}

void SpaceTabRegistry::ReplacePartitionForRestore(
    std::vector<SpaceTabEntry> entries,
    std::vector<SpaceSplit> splits,
    std::vector<ArchivedTab> archived) {
  entries_ = std::move(entries);
  NormalizePinnedPrefix(entries_);
  splits_ = std::move(splits);
  archived_ = std::move(archived);
  NotifyWorkspaceMutation();
}

void SpaceTabRegistry::Archive(ArchivedTab tab) {
  // Newest first, so the archive UI lists most-recent at the top and RemoveAt
  // indices line up with the pushed FFI order.
  archived_.insert(archived_.begin(), std::move(tab));
  // Cap the per-space list.
  constexpr size_t kMaxArchived = 25;
  if (archived_.size() > kMaxArchived) {
    archived_.resize(kMaxArchived);  // drops the oldest tail entries
  }
  NotifyWorkspaceMutation();
}

void SpaceTabRegistry::RemoveArchived(size_t index) {
  if (index < archived_.size()) {
    archived_.erase(archived_.begin() + index);
    NotifyWorkspaceMutation();
  }
}

void SpaceTabRegistry::AddSplit(int32_t primary, int32_t secondary) {
  const SpaceTabEntry* primary_entry = FindBySessionId(primary);
  const SpaceTabEntry* secondary_entry = FindBySessionId(secondary);
  if (!primary_entry || !secondary_entry) {
    return;
  }
  AddSplitById(primary_entry->tab_id, secondary_entry->tab_id);
}

void SpaceTabRegistry::AddSplitById(const base::Uuid& primary,
                                    const base::Uuid& secondary) {
  if (!primary.is_valid() || !secondary.is_valid() || primary == secondary ||
      IsTabInSplit(primary) || IsTabInSplit(secondary)) {
    return;
  }
  SpaceSplit split;
  split.primary = primary;
  split.secondary = secondary;
  splits_.push_back(split);
  NotifyWorkspaceMutation();
}

void SpaceTabRegistry::SetSplitRatio(int32_t any_member_session_id,
                                     double ratio) {
  const SpaceTabEntry* entry = FindBySessionId(any_member_session_id);
  if (entry) {
    SetSplitRatioById(entry->tab_id, ratio);
  }
}

void SpaceTabRegistry::SetSplitRatioById(const base::Uuid& any_member,
                                         double ratio) {
  for (SpaceSplit& split : splits_) {
    if (split.primary == any_member || split.secondary == any_member) {
      split.ratio = std::clamp(ratio, 0.1, 0.9);
      NotifyWorkspaceMutation();
      return;
    }
  }
}

void SpaceTabRegistry::SetSplitActive(int32_t any_member_session_id,
                                      uint8_t active) {
  const SpaceTabEntry* entry = FindBySessionId(any_member_session_id);
  if (entry) {
    SetSplitActiveById(entry->tab_id, active);
  }
}

void SpaceTabRegistry::SetSplitActiveById(const base::Uuid& any_member,
                                          uint8_t active) {
  for (SpaceSplit& split : splits_) {
    if (split.primary == any_member || split.secondary == any_member) {
      split.active = active == 0 ? 0 : 1;
      NotifyWorkspaceMutation();
      return;
    }
  }
}

void SpaceTabRegistry::RemoveSplit(int32_t any_member_session_id) {
  const SpaceTabEntry* entry = FindBySessionId(any_member_session_id);
  if (entry) {
    RemoveSplitById(entry->tab_id);
  }
}

void SpaceTabRegistry::RemoveSplitById(const base::Uuid& any_member) {
  if (!any_member.is_valid()) {
    return;
  }
  const size_t old_size = splits_.size();
  std::erase_if(splits_, [&](const SpaceSplit& split) {
    return split.primary == any_member || split.secondary == any_member;
  });
  if (splits_.size() != old_size) {
    NotifyWorkspaceMutation();
  }
}

uint32_t SpaceTabRegistry::SplitGroupForSession(int32_t session_id) const {
  const SpaceTabEntry* entry = FindBySessionId(session_id);
  return entry ? SplitGroupForTab(entry->tab_id) : 0;
}

uint32_t SpaceTabRegistry::SplitGroupForTab(const base::Uuid& tab_id) const {
  if (!tab_id.is_valid()) {
    return 0;
  }
  for (size_t i = 0; i < splits_.size(); i++) {
    if (splits_[i].primary == tab_id || splits_[i].secondary == tab_id) {
      return static_cast<uint32_t>(i + 1);
    }
  }
  return 0;
}

bool SpaceTabRegistry::IsInSplit(int32_t session_id) const {
  return SplitGroupForSession(session_id) != 0;
}

bool SpaceTabRegistry::IsTabInSplit(const base::Uuid& tab_id) const {
  return SplitGroupForTab(tab_id) != 0;
}

const SpaceTabEntry* SpaceTabRegistry::FindBySessionId(
    int32_t session_id) const {
  auto it = std::ranges::find_if(entries_, [&](const SpaceTabEntry& entry) {
    return entry.session_id == session_id;
  });
  return it == entries_.end() ? nullptr : &*it;
}

std::vector<ResolvedTab> SpaceTabRegistry::ResolveLiveContents(
    Profile* profile) const {
  // Only the id -> LiveTab map is needed here (not the discovery order).
  auto swept = SweepLiveTabs(profile);
  const std::map<int32_t, LiveTab>& live = swept.second;
  std::vector<ResolvedTab> resolved;
  resolved.reserve(entries_.size());
  for (const SpaceTabEntry& entry : entries_) {
    auto it = live.find(entry.session_id);
    if (it == live.end() || it->second.tab_id != entry.tab_id) {
      continue;  // Not live (defensive; Reconcile normally prunes first).
    }
    resolved.push_back(ResolvedTab{entry.tab_id, entry.session_id, entry.pinned,
                                   it->second.window, it->second.model_index,
                                   it->second.contents});
  }
  return resolved;
}

bool SpaceTabRegistry::HasLiveContents(Profile* profile) const {
  return !ResolveLiveContents(profile).empty();
}

}  // namespace tangent
