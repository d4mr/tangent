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
// Durable Tangent tab identity (lowercase TangentTabId uuid string). The
// state never resolves it against a live model; only presentation backends
// do.
using TabId = base::StrongAlias<class TabIdTag, std::string>;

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

// What a viewport presents. Tab ids are unique across hosts, so the id alone
// identifies the instance; `is_favorite` records WHICH host kind the backend
// resolved it in. The state never resolves either — the flag exists so activation
// gating, refresh preference, and projections stay checkable without a live
// model: a favorite display does NOT require the tab to be in the committed
// space's host, and the space host's active tab must never follow it.
struct DisplayedTab {
  TabId tab_id;
  bool is_favorite = false;

  friend bool operator==(const DisplayedTab&, const DisplayedTab&) = default;
};

struct ViewportRecord {
  ViewportId id;
  std::optional<SpaceId> committed_space_id;
  // The tab this viewport presents: a per-viewport product fact, distinct from the host
  // TabStripModel's single active tab (which follows the FOCUSED viewport,
  // and only for non-favorite displays). Valid only while committed_space_id
  // is set; a tab is displayed by at most one viewport (a native contents
  // view has one parent).
  std::optional<DisplayedTab> displayed_tab;
  // Per-(viewport, space) last-displayed memory: what this viewport last
  // presented for each space, written on every displayed-tab change and
  // consulted at space-commit resolution BEFORE the host-active fallback, so
  // returning to a space shows what the user last viewed THERE. Values are
  // remembered intent, not claims: the backend re-validates
  // existence/unclaimed-ness at commit time. Keys always reference catalog
  // spaces (purged with the space).
  std::map<SpaceId, DisplayedTab> last_displayed_by_space;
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

  // Sets (or clears) the viewport's displayed tab. Validated: the viewport
  // must be registered, a non-null tab requires a committed space, and a tab
  // displayed by another viewport is rejected with kClaimedByOtherViewport
  // (since the multi-window same-space change, that status means TAB claimed
  // — spaces are no longer exclusively claimed). Setting the current value
  // is an Ok no-op without a revision bump. A successful non-null set also
  // records the value in the viewport's per-space last-displayed memory for
  // the committed space; a clear erases that space's memory entry (the
  // presentation fell back to Landing, so there is nothing to return to).
  Status SetDisplayedTab(const ViewportId& viewport_id,
                         std::optional<DisplayedTab> displayed);

  // The viewport's remembered last-displayed tab for `space_id`, or null.
  // Remembered intent only — consumers must re-validate against the live
  // backend before presenting it.
  const DisplayedTab* LastDisplayedForSpace(const ViewportId& viewport_id,
                                            const SpaceId& space_id) const;

  BeginSelectionResult BeginSelection(const ViewportId& viewport_id,
                                      const SpaceId& target_space_id);
  Status AdvanceSelection(const SelectionToken& token,
                          SelectionStage next_stage);
  Status CommitSelection(const SelectionToken& token);
  Status FailSelection(const SelectionToken& token);

  const SpaceRecord* FindSpace(const SpaceId& space_id) const;
  const ViewportRecord* FindViewport(const ViewportId& viewport_id) const;
  const SpaceRecord* CommittedSpace(const ViewportId& viewport_id) const;

  // Returns the viewport whose displayed_tab_id equals `tab_id`, or null.
  // This derived scan is the exclusive presentation claim (a tab renders in
  // at most one viewport); there is intentionally no reverse lease table.
  // Spaces themselves are NOT exclusively claimed: any number of viewports
  // may commit the same space.
  const ViewportRecord* DisplayingViewport(const TabId& tab_id) const;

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
