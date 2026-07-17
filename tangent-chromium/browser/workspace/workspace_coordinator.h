// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_WORKSPACE_WORKSPACE_COORDINATOR_H_
#define TANGENT_BROWSER_WORKSPACE_WORKSPACE_COORDINATOR_H_

#include <cstdint>
#include <deque>
#include <map>
#include <optional>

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
};

class PresentationBackend {
 public:
  virtual ~PresentationBackend() = default;

  // Strong guarantee: success leaves `target_host` attached; failure restores
  // `old_host` before returning. Both may be null for an empty/Landing space.
  virtual bool Replace(const ViewportId& viewport_id,
                       std::optional<HostHandle> old_host,
                       std::optional<HostHandle> target_host) = 0;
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
  kClaimedByOtherViewport,
  kProfileLoadFailed,
  kHostPreparationFailed,
  kHostIdentityMismatch,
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
  void ReduceRefreshPresentation(ViewportId viewport_id,
                                 RefreshCallback callback);
  void OnProfileLoaded(SelectionToken token, bool success);
  void OnHostPrepared(SelectionToken token, HostPreparationResult result);

  void PublishIfChanged();
  void FinishSelection(const SelectionToken& token, SelectionOutcome outcome);
  bool IsCurrent(const SelectionToken& token) const;
  std::optional<HostHandle> HostForCommittedViewport(
      const ViewportId& viewport_id) const;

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
