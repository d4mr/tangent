// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/workspace/workspace_state.h"

#include <set>
#include <utility>

namespace tangent::workspace {

namespace {

bool IsEmpty(const SpaceId& id) {
  return id.value().empty();
}

bool IsEmpty(const ViewportId& id) {
  return id.value().empty();
}

bool IsEmpty(const ProfileKey& key) {
  return key.value().empty();
}

bool IsEmpty(const TabId& id) {
  return id.value().empty();
}

// A viewport that loses its committed space also loses its displayed tab:
// displayed_tab_id is only meaningful against the committed space's host.
void ClearCommittedPresentation(ViewportRecord& viewport) {
  viewport.committed_space_id.reset();
  viewport.displayed_tab_id.reset();
}

}  // namespace

WorkspaceState::WorkspaceState() = default;
WorkspaceState::~WorkspaceState() = default;

Status WorkspaceState::AddSpace(SpaceId space_id, ProfileKey profile_key) {
  if (IsEmpty(space_id) || IsEmpty(profile_key)) {
    return Status::kInvalidArgument;
  }
  auto [it, inserted] = spaces_.emplace(
      space_id, SpaceRecord{space_id, std::move(profile_key), {}});
  if (!inserted) {
    return Status::kAlreadyExists;
  }
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::RemoveSpace(const SpaceId& space_id) {
  auto space_it = spaces_.find(space_id);
  if (space_it == spaces_.end()) {
    return Status::kNotFound;
  }

  if (space_it->second.host) {
    space_by_host_.erase(*space_it->second.host);
  }
  for (auto& [viewport_id, viewport] : viewports_) {
    if (viewport.committed_space_id == space_id) {
      ClearCommittedPresentation(viewport);
    }
    if (viewport.pending &&
        viewport.pending->token.target_space_id == space_id) {
      viewport.pending.reset();
    }
  }
  spaces_.erase(space_it);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::RebindSpaceProfile(const SpaceId& space_id,
                                          ProfileKey profile_key) {
  if (IsEmpty(profile_key)) {
    return Status::kInvalidArgument;
  }
  auto it = spaces_.find(space_id);
  if (it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (it->second.profile_key == profile_key) {
    return Status::kOk;
  }
  // Transactional, mirroring RemoveSpace: the old-profile host cannot
  // survive a rebind (a WebContents' BrowserContext is immutable), and any
  // viewport presenting or targeting the space loses that claim — the
  // caller re-selects explicitly. The coordinator retires the physical host.
  if (it->second.host) {
    space_by_host_.erase(*it->second.host);
    it->second.host.reset();
  }
  for (auto& [viewport_id, viewport] : viewports_) {
    if (viewport.committed_space_id == space_id) {
      ClearCommittedPresentation(viewport);
    }
    if (viewport.pending &&
        viewport.pending->token.target_space_id == space_id) {
      viewport.pending.reset();
    }
  }
  it->second.profile_key = std::move(profile_key);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::BindHost(const SpaceId& space_id,
                                const ProfileKey& profile_key,
                                HostHandle host) {
  if (host.value() == 0) {
    return Status::kInvalidArgument;
  }
  auto space_it = spaces_.find(space_id);
  if (space_it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (space_it->second.profile_key != profile_key) {
    return Status::kProfileMismatch;
  }
  if (space_it->second.host) {
    return *space_it->second.host == host ? Status::kOk : Status::kHostConflict;
  }
  if (space_by_host_.contains(host)) {
    return Status::kHostConflict;
  }
  space_it->second.host = host;
  space_by_host_.emplace(host, space_id);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::UnbindHost(const SpaceId& space_id,
                                  HostHandle expected_host) {
  auto space_it = spaces_.find(space_id);
  if (space_it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (!space_it->second.host || *space_it->second.host != expected_host) {
    return Status::kStaleRequest;
  }
  space_by_host_.erase(expected_host);
  space_it->second.host.reset();
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::RegisterViewport(ViewportId viewport_id) {
  if (IsEmpty(viewport_id)) {
    return Status::kInvalidArgument;
  }
  auto [it, inserted] = viewports_.emplace(
      viewport_id, ViewportRecord{viewport_id, {}, {}, {}, false});
  if (!inserted) {
    return Status::kAlreadyExists;
  }
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::UnregisterViewport(const ViewportId& viewport_id) {
  auto it = viewports_.find(viewport_id);
  if (it == viewports_.end()) {
    return Status::kNotFound;
  }
  viewports_.erase(it);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::SetFocusedViewport(const ViewportId& viewport_id) {
  auto it = viewports_.find(viewport_id);
  if (it == viewports_.end()) {
    return Status::kNotFound;
  }
  bool changed = false;
  for (auto& [candidate_id, candidate] : viewports_) {
    const bool should_focus = candidate_id == viewport_id;
    changed |= candidate.focused != should_focus;
    candidate.focused = should_focus;
  }
  if (changed) {
    BumpRevision();
  }
  return Status::kOk;
}

BeginSelectionResult WorkspaceState::BeginSelection(
    const ViewportId& viewport_id,
    const SpaceId& target_space_id) {
  auto viewport_it = viewports_.find(viewport_id);
  if (viewport_it == viewports_.end() || !spaces_.contains(target_space_id)) {
    return {Status::kNotFound, std::nullopt};
  }

  // Deliberately NO space-exclusivity check: any number of viewports may
  // target/commit the same space. Exclusivity moved to the per-tab display
  // claim (SetDisplayedTab).
  ViewportRecord& viewport = viewport_it->second;
  const SelectionToken token{viewport_id, target_space_id, ++next_generation_};
  viewport.pending = PendingSelection{token, SelectionStage::kLoadingProfile};
  BumpRevision();
  return {Status::kOk, token};
}

Status WorkspaceState::AdvanceSelection(const SelectionToken& token,
                                        SelectionStage next_stage) {
  if (!TokenIsCurrent(token)) {
    return Status::kStaleRequest;
  }
  ViewportRecord& viewport = viewports_.find(token.viewport_id)->second;
  const auto current = viewport.pending->stage;
  if (static_cast<int>(next_stage) < static_cast<int>(current) ||
      static_cast<int>(next_stage) > static_cast<int>(current) + 1) {
    return Status::kInvalidStage;
  }
  if (next_stage != current) {
    viewport.pending->stage = next_stage;
    BumpRevision();
  }
  return Status::kOk;
}

Status WorkspaceState::CommitSelection(const SelectionToken& token) {
  if (!TokenIsCurrent(token)) {
    return Status::kStaleRequest;
  }
  ViewportRecord& viewport = viewports_.find(token.viewport_id)->second;
  if (viewport.pending->stage != SelectionStage::kReadyToAttach) {
    return Status::kInvalidStage;
  }
  // The previous displayed tab belonged to the previous committed space's
  // host; the committing transition records its freshly resolved tab via
  // SetDisplayedTab immediately after this commit.
  viewport.displayed_tab_id.reset();
  viewport.committed_space_id = token.target_space_id;
  viewport.pending.reset();
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::FailSelection(const SelectionToken& token) {
  if (!TokenIsCurrent(token)) {
    return Status::kStaleRequest;
  }
  ViewportRecord& viewport = viewports_.find(token.viewport_id)->second;
  viewport.pending.reset();
  BumpRevision();
  return Status::kOk;
}

const SpaceRecord* WorkspaceState::FindSpace(const SpaceId& space_id) const {
  auto it = spaces_.find(space_id);
  return it == spaces_.end() ? nullptr : &it->second;
}

const ViewportRecord* WorkspaceState::FindViewport(
    const ViewportId& viewport_id) const {
  auto it = viewports_.find(viewport_id);
  return it == viewports_.end() ? nullptr : &it->second;
}

const SpaceRecord* WorkspaceState::CommittedSpace(
    const ViewportId& viewport_id) const {
  const ViewportRecord* viewport = FindViewport(viewport_id);
  return viewport && viewport->committed_space_id
             ? FindSpace(*viewport->committed_space_id)
             : nullptr;
}

const ViewportRecord* WorkspaceState::DisplayingViewport(
    const TabId& tab_id) const {
  if (IsEmpty(tab_id)) {
    return nullptr;
  }
  for (const auto& [viewport_id, viewport] : viewports_) {
    if (viewport.displayed_tab_id == tab_id) {
      return &viewport;
    }
  }
  return nullptr;
}

Status WorkspaceState::SetDisplayedTab(const ViewportId& viewport_id,
                                       std::optional<TabId> tab_id) {
  auto it = viewports_.find(viewport_id);
  if (it == viewports_.end()) {
    return Status::kNotFound;
  }
  ViewportRecord& viewport = it->second;
  if (!tab_id.has_value()) {
    if (viewport.displayed_tab_id.has_value()) {
      viewport.displayed_tab_id.reset();
      BumpRevision();
    }
    return Status::kOk;
  }
  if (IsEmpty(*tab_id)) {
    return Status::kInvalidArgument;
  }
  if (!viewport.committed_space_id) {
    return Status::kInvalidStage;
  }
  const ViewportRecord* claimant = DisplayingViewport(*tab_id);
  if (claimant && claimant->id != viewport_id) {
    return Status::kClaimedByOtherViewport;
  }
  if (viewport.displayed_tab_id == tab_id) {
    return Status::kOk;
  }
  viewport.displayed_tab_id = std::move(tab_id);
  BumpRevision();
  return Status::kOk;
}

WorkspaceSnapshot WorkspaceState::Snapshot() const {
  WorkspaceSnapshot snapshot;
  snapshot.revision = revision_;
  snapshot.spaces.reserve(spaces_.size());
  snapshot.viewports.reserve(viewports_.size());
  for (const auto& [space_id, space] : spaces_) {
    snapshot.spaces.push_back(space);
  }
  for (const auto& [viewport_id, viewport] : viewports_) {
    snapshot.viewports.push_back(viewport);
  }
  return snapshot;
}

bool WorkspaceState::CheckInvariants(std::string* error) const {
  auto fail = [error](std::string message) {
    if (error) {
      *error = std::move(message);
    }
    return false;
  };

  std::set<HostHandle> hosts;
  for (const auto& [space_id, space] : spaces_) {
    if (IsEmpty(space.id) || IsEmpty(space.profile_key) ||
        space.id != space_id) {
      return fail("invalid space identity");
    }
    if (space.host) {
      if (space.host->value() == 0 || !hosts.insert(*space.host).second) {
        return fail("invalid or duplicate host binding");
      }
      auto reverse = space_by_host_.find(*space.host);
      if (reverse == space_by_host_.end() || reverse->second != space_id) {
        return fail("host reverse binding mismatch");
      }
    }
  }
  if (hosts.size() != space_by_host_.size()) {
    return fail("orphan host reverse binding");
  }

  // Spaces are deliberately NOT exclusively claimed: several viewports may
  // commit or target the same space. Exclusivity holds per displayed TAB
  // instead.
  std::map<TabId, ViewportId> displayed_claims;
  size_t focused = 0;
  for (const auto& [viewport_id, viewport] : viewports_) {
    if (IsEmpty(viewport.id) || viewport.id != viewport_id) {
      return fail("invalid viewport identity");
    }
    focused += viewport.focused ? 1u : 0u;
    if (viewport.committed_space_id &&
        !spaces_.contains(*viewport.committed_space_id)) {
      return fail("committed space missing from catalog");
    }
    if (viewport.displayed_tab_id) {
      if (IsEmpty(*viewport.displayed_tab_id)) {
        return fail("empty displayed tab id");
      }
      if (!viewport.committed_space_id) {
        return fail("displayed tab without committed space");
      }
      auto [it, inserted] =
          displayed_claims.emplace(*viewport.displayed_tab_id, viewport_id);
      if (!inserted) {
        return fail("tab displayed by multiple viewports");
      }
    }
    if (viewport.pending) {
      const SelectionToken& token = viewport.pending->token;
      if (token.viewport_id != viewport_id || token.generation == 0 ||
          !spaces_.contains(token.target_space_id)) {
        return fail("invalid pending selection");
      }
    }
  }
  if (focused > 1) {
    return fail("multiple focused viewports");
  }
  return true;
}

bool WorkspaceState::TokenIsCurrent(const SelectionToken& token) const {
  auto it = viewports_.find(token.viewport_id);
  return it != viewports_.end() && it->second.pending &&
         it->second.pending->token == token;
}

void WorkspaceState::BumpRevision() {
  ++revision_;
}

}  // namespace tangent::workspace
