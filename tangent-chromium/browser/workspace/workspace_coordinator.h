// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_WORKSPACE_WORKSPACE_COORDINATOR_H_
#define TANGENT_BROWSER_WORKSPACE_WORKSPACE_COORDINATOR_H_

#include <cstdint>
#include <deque>
#include <map>
#include <optional>
#include <vector>

#include "base/functional/callback.h"
#include "base/memory/raw_ref.h"
#include "base/memory/weak_ptr.h"
#include "tangent/browser/workspace/workspace_state.h"

namespace tangent::workspace {

struct PreparedHost {
  SpaceId space_id;
  ProfileKey profile_key;
  HostHandle handle;
};

struct HostPreparationResult {
  bool success = false;
  // Empty spaces may intentionally remain hostless until their first live tab.
  std::optional<PreparedHost> host;
};

class ProfileLoader {
 public:
  using Callback = base::OnceCallback<void(bool)>;

  virtual ~ProfileLoader() = default;
  virtual void Load(const ProfileKey& profile_key, Callback callback) = 0;
};

class SpaceHostBackend {
 public:
  using Callback = base::OnceCallback<void(HostPreparationResult)>;

  virtual ~SpaceHostBackend() = default;
  virtual void PrepareSpace(const SpaceId& space_id,
                            const ProfileKey& profile_key,
                            Callback callback) = 0;
  virtual void RetireHost(HostHandle host) = 0;
  // Activates `tab_id` in `host`'s model. Host activation is a Chromium
  // mechanism that FOLLOWS the focused viewport: the coordinator issues this
  // only for the focused viewport's displayed tab, so Chromium behaviors keyed
  // on the active tab track the window the user is in. Must be a no-op when the
  // tab is already active or cannot be resolved.
  virtual void ActivateTab(HostHandle host, const TabId& tab_id) = 0;
};

// Result of a presentation replace. `displayed_tab` reports the tab the
// backend actually attached (nullopt = Landing/empty island) so the
// coordinator can record it in the same commit. This seam — rather than
// HostPreparationResult — carries the resolution because refreshes and tab
// selections also need it, and only Replace observes the host model at
// attach time.
struct PresentationReplaceResult {
  bool success = false;
  std::optional<TabId> displayed_tab;
};

class PresentationBackend {
 public:
  virtual ~PresentationBackend() = default;

  // Strong guarantee: success leaves a tab of `target_host` (or Landing)
  // attached; failure restores the previous attachment before returning.
  // Hosts may be null for an empty/Landing space.
  //
  // Displayed-tab resolution (the backend resolves contents by TangentTabId
  // uuid in the host model; the coordinator stays browser-free):
  //   - `require_target` true: attach exactly `target_tab`; fail without
  //     side effects when it is absent from the target host or listed in
  //     `excluded_tabs`.
  //   - `require_target` false: attach the first eligible of
  //       1. `target_tab` (the viewport's previous displayed tab),
  //       2. the host's active tab,
  //       3. the nearest-by-index tab to the host's active index,
  //     skipping tabs in `excluded_tabs` (displayed by other viewports) and
  //     ineligible contents; when none remains (empty host / all claimed),
  //     detach to Landing and succeed with displayed_tab = nullopt.
  virtual PresentationReplaceResult Replace(
      const ViewportId& viewport_id,
      std::optional<HostHandle> old_host,
      std::optional<HostHandle> target_host,
      std::optional<TabId> target_tab,
      bool require_target,
      const std::vector<TabId>& excluded_tabs) = 0;
  virtual void Focus(const ViewportId& viewport_id) = 0;
};

class WorkspaceProjectionSink {
 public:
  virtual ~WorkspaceProjectionSink() = default;
  virtual void Publish(const WorkspaceSnapshot& snapshot) = 0;
};

enum class SelectionOutcome {
  kCommitted,
  kSuperseded,
  kInvalidRequest,
  kProfileLoadFailed,
  kHostPreparationFailed,
  kHostIdentityMismatch,
  kPresentationFailed,
};

// Outcome of a per-viewport tab selection (SelectTab). v1 policy for a tab
// displayed by another viewport is REJECT (no steal); the GPUI layer may
// focus the displaying window as a product nicety, but the coordinator
// rejects.
enum class TabSelectionOutcome {
  kSelected,
  kInvalidRequest,
  kClaimedByOtherViewport,
  kPresentationFailed,
};

enum class RefreshOutcome {
  kRefreshed,
  // A selection is in flight for this viewport; its commit will attach the
  // correct contents, so the refresh is intentionally dropped.
  kSkippedPendingSelection,
  kNoCommittedSpace,
  kInvalidRequest,
  kPresentationFailed,
};

// Serialized orchestration shell around WorkspaceState. Backend completions,
// projection callbacks, and result callbacks may synchronously re-enter; all
// such work joins `queue_` and runs only after the current transition reaches a
// complete commit/failure boundary.
class WorkspaceCoordinator {
 public:
  using StatusCallback = base::OnceCallback<void(Status)>;
  using SelectionCallback = base::OnceCallback<void(SelectionOutcome)>;
  using TabSelectionCallback = base::OnceCallback<void(TabSelectionOutcome)>;
  using RefreshCallback = base::OnceCallback<void(RefreshOutcome)>;

  WorkspaceCoordinator(ProfileLoader& profile_loader,
                       SpaceHostBackend& host_backend,
                       PresentationBackend& presentation_backend,
                       WorkspaceProjectionSink& projection_sink);
  ~WorkspaceCoordinator();

  WorkspaceCoordinator(const WorkspaceCoordinator&) = delete;
  WorkspaceCoordinator& operator=(const WorkspaceCoordinator&) = delete;

  void AddSpace(SpaceId space_id,
                ProfileKey profile_key,
                StatusCallback callback = {});
  // Removing or rebinding a space retires its physical host through the
  // backend and clears the native presentation of any viewport that showed
  // it; the caller re-selects a fallback space explicitly.
  void RemoveSpace(SpaceId space_id, StatusCallback callback = {});
  void RebindSpaceProfile(SpaceId space_id,
                          ProfileKey profile_key,
                          StatusCallback callback = {});
  void RegisterViewport(ViewportId viewport_id, StatusCallback callback = {});
  void UnregisterViewport(ViewportId viewport_id, StatusCallback callback = {});
  void SetFocusedViewport(ViewportId viewport_id, StatusCallback callback = {});
  void SelectSpace(ViewportId viewport_id,
                   SpaceId target_space_id,
                   SelectionCallback callback = {});
  // Per-viewport tab selection:
  // attaches `tab_id` to the viewport's island (checked native effect) and
  // records it as the viewport's displayed tab. Rejects with
  // kClaimedByOtherViewport when another viewport displays it. When the
  // selecting viewport is focused, the host model additionally activates the
  // tab (host activation follows focus). Fails closed: on any failure the
  // previous logical and native presentation is unchanged.
  void SelectTab(ViewportId viewport_id,
                 TabId tab_id,
                 TabSelectionCallback callback = {});
  // Re-performs the committed presentation effect for `viewport_id` without
  // changing any logical state — used when the committed host's derived
  // presentation (e.g. its active contents) changed underneath the viewport.
  // Serialized with selections on the same queue, so a refresh can never
  // interleave with an in-flight transition; it never focuses the target.
  void RefreshPresentation(ViewportId viewport_id, RefreshCallback callback = {});

  const WorkspaceState& state() const { return state_; }

 private:
  void Enqueue(base::OnceClosure operation);
  void ReduceAddSpace(SpaceId space_id,
                      ProfileKey profile_key,
                      StatusCallback callback);
  void ReduceRemoveSpace(SpaceId space_id, StatusCallback callback);
  void ReduceRebindSpaceProfile(SpaceId space_id,
                                ProfileKey profile_key,
                                StatusCallback callback);
  // Shared teardown for remove/rebind: releases every viewport presentation
  // of `space_id` and retires its host. Must run BEFORE the state mutation
  // so the host is still resolvable.
  void ReleaseSpacePresentationAndHost(const SpaceId& space_id);
  void ReduceRegisterViewport(ViewportId viewport_id, StatusCallback callback);
  void ReduceUnregisterViewport(ViewportId viewport_id,
                                StatusCallback callback);
  void ReduceSetFocusedViewport(ViewportId viewport_id,
                                StatusCallback callback);
  void ReduceSelectSpace(ViewportId viewport_id,
                         SpaceId target_space_id,
                         SelectionCallback callback);
  void ReduceSelectTab(ViewportId viewport_id,
                       TabId tab_id,
                       TabSelectionCallback callback);
  void ReduceRefreshPresentation(ViewportId viewport_id,
                                 RefreshCallback callback);
  void OnProfileLoaded(SelectionToken token, bool success);
  void OnHostPrepared(SelectionToken token, HostPreparationResult result);

  void PublishIfChanged();
  void FinishSelection(const SelectionToken& token, SelectionOutcome outcome);
  bool IsCurrent(const SelectionToken& token) const;
  std::optional<HostHandle> HostForCommittedViewport(
      const ViewportId& viewport_id) const;
  // Tabs displayed by viewports OTHER than `viewport_id` — the exclusion set
  // the presentation backend must skip during displayed-tab resolution.
  std::vector<TabId> TabsDisplayedByOtherViewports(
      const ViewportId& viewport_id) const;
  // Host activation follows focus: activates `viewport_id`'s displayed tab
  // in its committed host when the viewport is focused. No-op otherwise.
  void ActivateDisplayedTabIfFocused(const ViewportId& viewport_id);

  raw_ref<ProfileLoader> profile_loader_;
  raw_ref<SpaceHostBackend> host_backend_;
  raw_ref<PresentationBackend> presentation_backend_;
  raw_ref<WorkspaceProjectionSink> projection_sink_;
  WorkspaceState state_;
  std::deque<base::OnceClosure> queue_;
  std::map<uint64_t, SelectionCallback> selection_callbacks_;
  uint64_t last_published_revision_ = 0;
  bool dispatching_ = false;
  base::WeakPtrFactory<WorkspaceCoordinator> weak_factory_{this};
};

}  // namespace tangent::workspace

#endif  // TANGENT_BROWSER_WORKSPACE_WORKSPACE_COORDINATOR_H_
