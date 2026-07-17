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
      viewport.committed_space_id.reset();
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
      viewport.committed_space_id.reset();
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
      viewport_id, ViewportRecord{viewport_id, {}, {}, false});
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

  const ViewportRecord* claimant = ClaimingViewport(target_space_id);
  if (claimant && claimant->id != viewport_id) {
    return {Status::kClaimedByOtherViewport, std::nullopt};
  }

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

const ViewportRecord* WorkspaceState::ClaimingViewport(
    const SpaceId& space_id) const {
  for (const auto& [viewport_id, viewport] : viewports_) {
    if (viewport.committed_space_id == space_id ||
        (viewport.pending &&
         viewport.pending->token.target_space_id == space_id)) {
      return &viewport;
    }
  }
  return nullptr;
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

  std::map<SpaceId, ViewportId> claims;
  size_t focused = 0;
  for (const auto& [viewport_id, viewport] : viewports_) {
    if (IsEmpty(viewport.id) || viewport.id != viewport_id) {
      return fail("invalid viewport identity");
    }
    focused += viewport.focused ? 1u : 0u;
    auto record_claim = [&](const SpaceId& claimed) {
      if (!spaces_.contains(claimed)) {
        return false;
      }
      auto [it, inserted] = claims.emplace(claimed, viewport_id);
      return inserted || it->second == viewport_id;
    };
    if (viewport.committed_space_id &&
        !record_claim(*viewport.committed_space_id)) {
      return fail("missing or multiply claimed committed space");
    }
    if (viewport.pending) {
      const SelectionToken& token = viewport.pending->token;
      if (token.viewport_id != viewport_id || token.generation == 0 ||
          !record_claim(token.target_space_id)) {
        return fail("invalid or multiply claimed pending space");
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
