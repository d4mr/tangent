// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_WORKSPACE_STATE_H_
#define TANGENT_BROWSER_WORKSPACE_WORKSPACE_STATE_H_

#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <vector>

#include "base/types/strong_alias.h"

namespace tangent::workspace {

using SpaceId = base::StrongAlias<class SpaceIdTag, std::string>;
using ViewportId = base::StrongAlias<class ViewportIdTag, std::string>;
using ProfileKey = base::StrongAlias<class ProfileKeyTag, std::string>;
using HostHandle = base::StrongAlias<class HostHandleTag, uint64_t>;

enum class Status {
  kOk,
  kInvalidArgument,
  kAlreadyExists,
  kNotFound,
  kProfileMismatch,
  kHostConflict,
  kClaimedByOtherViewport,
  kSpaceBusy,
  kStaleRequest,
  kInvalidStage,
};

enum class SelectionStage {
  kLoadingProfile,
  kEnsuringHost,
  kReadyToAttach,
};

struct SelectionToken {
  ViewportId viewport_id;
  SpaceId target_space_id;
  uint64_t generation = 0;

  friend bool operator==(const SelectionToken&,
                         const SelectionToken&) = default;
};

struct PendingSelection {
  SelectionToken token;
  SelectionStage stage = SelectionStage::kLoadingProfile;

  friend bool operator==(const PendingSelection&,
                         const PendingSelection&) = default;
};

struct SpaceRecord {
  SpaceId id;
  ProfileKey profile_key;
  std::optional<HostHandle> host;

  friend bool operator==(const SpaceRecord&, const SpaceRecord&) = default;
};

struct ViewportRecord {
  ViewportId id;
  std::optional<SpaceId> committed_space_id;
  std::optional<PendingSelection> pending;
  bool focused = false;

  friend bool operator==(const ViewportRecord&,
                         const ViewportRecord&) = default;
};

struct WorkspaceSnapshot {
  uint64_t revision = 0;
  std::vector<SpaceRecord> spaces;
  std::vector<ViewportRecord> viewports;

  friend bool operator==(const WorkspaceSnapshot&,
                         const WorkspaceSnapshot&) = default;
};

struct BeginSelectionResult {
  Status status = Status::kInvalidArgument;
  std::optional<SelectionToken> token;
};

// Pure, browser-free authority for Tangent's space catalog, permanent host
// bindings, and per-viewport presentation selection. It deliberately contains
// no live tab collection, Profile, Browser, WebContents, NSView, extension, or
// GPUI object. See docs/tab-model.md.
class WorkspaceState {
 public:
  WorkspaceState();
  ~WorkspaceState();

  WorkspaceState(const WorkspaceState&) = delete;
  WorkspaceState& operator=(const WorkspaceState&) = delete;

  Status AddSpace(SpaceId space_id, ProfileKey profile_key);
  Status RemoveSpace(const SpaceId& space_id);
  Status RebindSpaceProfile(const SpaceId& space_id, ProfileKey profile_key);

  Status BindHost(const SpaceId& space_id,
                  const ProfileKey& profile_key,
                  HostHandle host);
  // A host may disappear while its space remains committed. Consumers derive
  // that the space is temporarily hostless and fail tab/page routing closed.
  // `expected_host` makes delayed close notifications incarnation-safe.
  Status UnbindHost(const SpaceId& space_id, HostHandle expected_host);

  Status RegisterViewport(ViewportId viewport_id);
  Status UnregisterViewport(const ViewportId& viewport_id);
  Status SetFocusedViewport(const ViewportId& viewport_id);

  BeginSelectionResult BeginSelection(const ViewportId& viewport_id,
                                      const SpaceId& target_space_id);
  Status AdvanceSelection(const SelectionToken& token,
                          SelectionStage next_stage);
  Status CommitSelection(const SelectionToken& token);
  Status FailSelection(const SelectionToken& token);

  const SpaceRecord* FindSpace(const SpaceId& space_id) const;
  const ViewportRecord* FindViewport(const ViewportId& viewport_id) const;
  const SpaceRecord* CommittedSpace(const ViewportId& viewport_id) const;

  // Returns the viewport that claims `space_id`, either as committed state or
  // as a pending target. This derived scan is the exclusive presentation
  // claim; there is intentionally no reverse lease table.
  const ViewportRecord* ClaimingViewport(const SpaceId& space_id) const;

  WorkspaceSnapshot Snapshot() const;
  bool CheckInvariants(std::string* error) const;

  uint64_t revision() const { return revision_; }

 private:
  bool TokenIsCurrent(const SelectionToken& token) const;
  void BumpRevision();

  std::map<SpaceId, SpaceRecord> spaces_;
  std::map<ViewportId, ViewportRecord> viewports_;
  std::map<HostHandle, SpaceId> space_by_host_;
  uint64_t next_generation_ = 0;
  uint64_t revision_ = 0;
};

}  // namespace tangent::workspace

#endif  // TANGENT_BROWSER_WORKSPACE_WORKSPACE_STATE_H_
