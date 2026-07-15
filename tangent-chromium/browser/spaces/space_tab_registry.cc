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
#include "tangent/browser/spaces/space_registry.h"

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
      int32_t session_id =
          sessions::SessionTabHelper::IdForTab(contents).id();
      order.push_back(session_id);
      live[session_id] = LiveTab{window, i, contents, model->IsTabPinned(i)};
    }
  }
  return {std::move(order), std::move(live)};
}

}  // namespace

SpaceTabRegistry::SpaceTabRegistry() = default;
SpaceTabRegistry::~SpaceTabRegistry() = default;

namespace {
SpaceTabRegistry::WindowSpaceResolver g_window_space_resolver = nullptr;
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
void SpaceTabRegistry::ReconcileProfile(Profile* profile) {
  auto [order, live] = SweepLiveTabs(profile);
  std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();

  // Prune + refresh every space registry of this profile, collecting the ids
  // any of them already claim.
  std::set<int32_t> known;
  for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
    if (space.profile_key != profile_key) {
      continue;
    }
    SpaceTabRegistry* registry =
        ForSpace(SpaceRegistry::IdToString(space.id));
    std::erase_if(registry->entries_, [&](const SpaceTabEntry& entry) {
      return !entry.saved_guid.is_valid() && !live.count(entry.session_id);
    });
    // A split cannot span windows or survive a closed member: dissolve any
    // split whose primary or secondary is no longer live in this profile.
    std::erase_if(registry->splits_, [&](const SpaceSplit& split) {
      return !live.count(split.primary) || !live.count(split.secondary);
    });
    for (SpaceTabEntry& entry : registry->entries_) {
      known.insert(entry.session_id);
      auto it = live.find(entry.session_id);
      if (it != live.end()) {
        entry.pinned = it->second.pinned;
      }
    }
  }

  // Assign newly discovered live tabs to their HOSTING WINDOW's active space
  // (spaces partition a profile's tabs; a new tab belongs to the space the
  // window that created it is showing).
  for (int32_t session_id : order) {
    if (known.count(session_id)) {
      continue;
    }
    const LiveTab& tab = live[session_id];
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
      // Fallback: the profile's first space.
      for (const Space& space : SpaceRegistry::GetInstance()->spaces()) {
        if (space.profile_key == profile_key) {
          space_id = SpaceRegistry::IdToString(space.id);
          break;
        }
      }
    }
    if (space_id.empty()) {
      continue;
    }
    SpaceTabEntry entry;
    entry.session_id = session_id;
    entry.pinned = tab.pinned;
    ForSpace(space_id)->entries_.push_back(std::move(entry));
    known.insert(session_id);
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
}

void SpaceTabRegistry::SetPinned(int32_t session_id, bool pinned) {
  for (SpaceTabEntry& entry : entries_) {
    if (entry.session_id == session_id) {
      entry.pinned = pinned;
      return;
    }
  }
}

void SpaceTabRegistry::SetSavedGuid(int32_t session_id,
                                    const base::Uuid& guid) {
  for (SpaceTabEntry& entry : entries_) {
    if (entry.session_id == session_id) {
      entry.saved_guid = guid;
      return;
    }
  }
}

void SpaceTabRegistry::Remove(int32_t session_id) {
  std::erase_if(entries_, [&](const SpaceTabEntry& e) {
    return e.session_id == session_id;
  });
  // Dissolve any split this id was part of (mirror of the entry prune).
  std::erase_if(splits_, [&](const SpaceSplit& s) {
    return s.primary == session_id || s.secondary == session_id;
  });
}

void SpaceTabRegistry::ResetPartition() {
  entries_.clear();
  splits_.clear();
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
}

void SpaceTabRegistry::RemoveArchived(size_t index) {
  if (index < archived_.size()) {
    archived_.erase(archived_.begin() + index);
  }
}

void SpaceTabRegistry::AddSplit(int32_t primary, int32_t secondary) {
  if (primary == secondary || IsInSplit(primary) || IsInSplit(secondary)) {
    return;
  }
  SpaceSplit split;
  split.primary = primary;
  split.secondary = secondary;
  splits_.push_back(split);
}

void SpaceTabRegistry::SetSplitRatio(int32_t any_member_session_id,
                                     double ratio) {
  for (SpaceSplit& split : splits_) {
    if (split.primary == any_member_session_id ||
        split.secondary == any_member_session_id) {
      split.ratio = ratio;
      return;
    }
  }
}

void SpaceTabRegistry::SetSplitActive(int32_t any_member_session_id,
                                      uint8_t active) {
  for (SpaceSplit& split : splits_) {
    if (split.primary == any_member_session_id ||
        split.secondary == any_member_session_id) {
      split.active = active;
      return;
    }
  }
}

void SpaceTabRegistry::RemoveSplit(int32_t any_member_session_id) {
  std::erase_if(splits_, [&](const SpaceSplit& split) {
    return split.primary == any_member_session_id ||
           split.secondary == any_member_session_id;
  });
}

uint32_t SpaceTabRegistry::SplitGroupForSession(int32_t session_id) const {
  for (size_t i = 0; i < splits_.size(); i++) {
    if (splits_[i].primary == session_id ||
        splits_[i].secondary == session_id) {
      return static_cast<uint32_t>(i + 1);
    }
  }
  return 0;
}

bool SpaceTabRegistry::IsInSplit(int32_t session_id) const {
  return SplitGroupForSession(session_id) != 0;
}

int32_t SpaceTabRegistry::SessionIdForSavedGuid(
    const base::Uuid& saved_guid) const {
  if (!saved_guid.is_valid()) {
    return -1;
  }
  for (const SpaceTabEntry& entry : entries_) {
    if (entry.saved_guid == saved_guid) {
      return entry.session_id;
    }
  }
  return -1;
}

std::vector<ResolvedTab> SpaceTabRegistry::ResolveAll(Profile* profile) const {
  // Only the id -> LiveTab map is needed here (not the discovery order).
  auto swept = SweepLiveTabs(profile);
  const std::map<int32_t, LiveTab>& live = swept.second;
  std::vector<ResolvedTab> resolved;
  resolved.reserve(entries_.size());
  for (const SpaceTabEntry& entry : entries_) {
    // Saved-tab placeholders render as saved rows, not live Today tabs.
    if (entry.saved_guid.is_valid()) {
      continue;
    }
    auto it = live.find(entry.session_id);
    if (it == live.end()) {
      continue;  // Not live (defensive; Reconcile normally prunes first).
    }
    resolved.push_back(ResolvedTab{entry.session_id, entry.pinned,
                                   it->second.window, it->second.model_index,
                                   it->second.contents});
  }
  return resolved;
}

}  // namespace tangent
