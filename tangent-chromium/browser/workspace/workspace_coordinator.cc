// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_coordinator.h"

#include <utility>

#include "base/functional/bind.h"

namespace tangent::workspace {

WorkspaceCoordinator::WorkspaceCoordinator(
    ProfileLoader& profile_loader,
    SpaceHostBackend& host_backend,
    PresentationBackend& presentation_backend,
    WorkspaceProjectionSink& projection_sink)
    : profile_loader_(profile_loader),
      host_backend_(host_backend),
      presentation_backend_(presentation_backend),
      projection_sink_(projection_sink) {}

WorkspaceCoordinator::~WorkspaceCoordinator() = default;

void WorkspaceCoordinator::AddSpace(SpaceId space_id,
                                    ProfileKey profile_key,
                                    StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceAddSpace,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(profile_key), std::move(callback)));
}

void WorkspaceCoordinator::RemoveSpace(SpaceId space_id,
                                       StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRemoveSpace,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(callback)));
}

void WorkspaceCoordinator::RebindSpaceProfile(SpaceId space_id,
                                              ProfileKey profile_key,
                                              StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRebindSpaceProfile,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(profile_key), std::move(callback)));
}

void WorkspaceCoordinator::RegisterViewport(ViewportId viewport_id,
                                            StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRegisterViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)));
}

void WorkspaceCoordinator::UnregisterViewport(ViewportId viewport_id,
                                              StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceUnregisterViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)));
}

void WorkspaceCoordinator::SetFocusedViewport(ViewportId viewport_id,
                                              StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetFocusedViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)));
}

void WorkspaceCoordinator::SelectSpace(ViewportId viewport_id,
                                       SpaceId target_space_id,
                                       SelectionCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSelectSpace,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target_space_id), std::move(callback)));
}

void WorkspaceCoordinator::RefreshPresentation(ViewportId viewport_id,
                                               RefreshCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRefreshPresentation,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)));
}

void WorkspaceCoordinator::Enqueue(base::OnceClosure operation) {
  queue_.push_back(std::move(operation));
  if (dispatching_) {
    return;
  }
  dispatching_ = true;
  while (!queue_.empty()) {
    base::OnceClosure next = std::move(queue_.front());
    queue_.pop_front();
    std::move(next).Run();
  }
  dispatching_ = false;
}

void WorkspaceCoordinator::ReduceAddSpace(SpaceId space_id,
                                          ProfileKey profile_key,
                                          StatusCallback callback) {
  const Status status =
      state_.AddSpace(std::move(space_id), std::move(profile_key));
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceRemoveSpace(SpaceId space_id,
                                             StatusCallback callback) {
  if (state_.FindSpace(space_id)) {
    ReleaseSpacePresentationAndHost(space_id);
  }
  const Status status = state_.RemoveSpace(space_id);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceRebindSpaceProfile(SpaceId space_id,
                                                    ProfileKey profile_key,
                                                    StatusCallback callback) {
  const SpaceRecord* space = state_.FindSpace(space_id);
  if (space && space->profile_key != profile_key) {
    ReleaseSpacePresentationAndHost(space_id);
  }
  const Status status =
      state_.RebindSpaceProfile(space_id, std::move(profile_key));
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReleaseSpacePresentationAndHost(
    const SpaceId& space_id) {
  const SpaceRecord* space = state_.FindSpace(space_id);
  const std::optional<HostHandle> host = space ? space->host : std::nullopt;
  for (const ViewportRecord& viewport : state_.Snapshot().viewports) {
    if (viewport.pending &&
        viewport.pending->token.target_space_id == space_id) {
      FinishSelection(viewport.pending->token,
                      SelectionOutcome::kInvalidRequest);
    }
    if (viewport.committed_space_id == space_id) {
      // Detach the space's contents from the viewport (GPUI Landing owns the
      // island) while the host Browser is still alive.
      presentation_backend_->Replace(viewport.id, host, std::nullopt);
    }
  }
  if (host) {
    host_backend_->RetireHost(*host);
  }
}

void WorkspaceCoordinator::ReduceRegisterViewport(ViewportId viewport_id,
                                                  StatusCallback callback) {
  const Status status = state_.RegisterViewport(std::move(viewport_id));
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceUnregisterViewport(ViewportId viewport_id,
                                                    StatusCallback callback) {
  const ViewportRecord* viewport = state_.FindViewport(viewport_id);
  if (viewport && viewport->pending) {
    FinishSelection(viewport->pending->token,
                    SelectionOutcome::kInvalidRequest);
  }
  const Status status = state_.UnregisterViewport(viewport_id);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceSetFocusedViewport(ViewportId viewport_id,
                                                    StatusCallback callback) {
  const Status status = state_.SetFocusedViewport(viewport_id);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceSelectSpace(ViewportId viewport_id,
                                             SpaceId target_space_id,
                                             SelectionCallback callback) {
  std::optional<SelectionToken> superseded;
  if (const ViewportRecord* viewport = state_.FindViewport(viewport_id);
      viewport && viewport->pending) {
    superseded = viewport->pending->token;
  }

  BeginSelectionResult begin =
      state_.BeginSelection(viewport_id, target_space_id);
  if (begin.status != Status::kOk || !begin.token) {
    if (callback) {
      std::move(callback).Run(begin.status == Status::kClaimedByOtherViewport
                                  ? SelectionOutcome::kClaimedByOtherViewport
                                  : SelectionOutcome::kInvalidRequest);
    }
    return;
  }

  if (superseded) {
    FinishSelection(*superseded, SelectionOutcome::kSuperseded);
  }
  if (callback) {
    selection_callbacks_.emplace(begin.token->generation, std::move(callback));
  }
  PublishIfChanged();

  const SpaceRecord* space = state_.FindSpace(target_space_id);
  if (!space) {
    state_.FailSelection(*begin.token);
    PublishIfChanged();
    FinishSelection(*begin.token, SelectionOutcome::kInvalidRequest);
    return;
  }
  profile_loader_->Load(space->profile_key,
                        base::BindOnce(
                            [](base::WeakPtr<WorkspaceCoordinator> coordinator,
                               SelectionToken token, bool success) {
                              if (coordinator) {
                                coordinator->Enqueue(base::BindOnce(
                                    &WorkspaceCoordinator::OnProfileLoaded,
                                    coordinator, std::move(token), success));
                              }
                            },
                            weak_factory_.GetWeakPtr(), *begin.token));
}

void WorkspaceCoordinator::OnProfileLoaded(SelectionToken token, bool success) {
  if (!IsCurrent(token)) {
    return;
  }
  if (!success) {
    state_.FailSelection(token);
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kProfileLoadFailed);
    return;
  }
  if (state_.AdvanceSelection(token, SelectionStage::kEnsuringHost) !=
      Status::kOk) {
    return;
  }
  PublishIfChanged();

  const SpaceRecord* space = state_.FindSpace(token.target_space_id);
  if (!space) {
    state_.FailSelection(token);
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kInvalidRequest);
    return;
  }
  host_backend_->PrepareSpace(
      space->id, space->profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator,
             SelectionToken token, HostPreparationResult result) {
            if (coordinator) {
              coordinator->Enqueue(base::BindOnce(
                  &WorkspaceCoordinator::OnHostPrepared, coordinator,
                  std::move(token), std::move(result)));
            }
          },
          weak_factory_.GetWeakPtr(), token));
}

void WorkspaceCoordinator::OnHostPrepared(SelectionToken token,
                                          HostPreparationResult result) {
  if (!result.success) {
    if (!IsCurrent(token)) {
      return;
    }
    state_.FailSelection(token);
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kHostPreparationFailed);
    return;
  }

  const SpaceRecord* target = state_.FindSpace(token.target_space_id);
  if (!target) {
    if (result.host) {
      host_backend_->RetireHost(result.host->handle);
    }
    if (!IsCurrent(token)) {
      return;
    }
    state_.FailSelection(token);
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kInvalidRequest);
    return;
  }
  if (result.host) {
    if (result.host->space_id != target->id ||
        result.host->profile_key != target->profile_key ||
        state_.BindHost(target->id, target->profile_key, result.host->handle) !=
            Status::kOk) {
      host_backend_->RetireHost(result.host->handle);
      if (!IsCurrent(token)) {
        return;
      }
      state_.FailSelection(token);
      PublishIfChanged();
      FinishSelection(token, SelectionOutcome::kHostIdentityMismatch);
      return;
    }
    PublishIfChanged();
  }
  if (!IsCurrent(token)) {
    return;
  }
  if (state_.AdvanceSelection(token, SelectionStage::kReadyToAttach) !=
      Status::kOk) {
    return;
  }
  PublishIfChanged();

  const std::optional<HostHandle> old_host =
      HostForCommittedViewport(token.viewport_id);
  target = state_.FindSpace(token.target_space_id);
  const std::optional<HostHandle> target_host =
      target ? target->host : std::nullopt;
  if (!presentation_backend_->Replace(token.viewport_id, old_host,
                                      target_host)) {
    state_.FailSelection(token);
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kPresentationFailed);
    return;
  }
  if (state_.CommitSelection(token) != Status::kOk) {
    return;
  }
  presentation_backend_->Focus(token.viewport_id);
  PublishIfChanged();
  FinishSelection(token, SelectionOutcome::kCommitted);
}

void WorkspaceCoordinator::ReduceRefreshPresentation(ViewportId viewport_id,
                                                     RefreshCallback callback) {
  const auto finish = [&callback](RefreshOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord* viewport = state_.FindViewport(viewport_id);
  if (!viewport) {
    finish(RefreshOutcome::kInvalidRequest);
    return;
  }
  if (viewport->pending) {
    finish(RefreshOutcome::kSkippedPendingSelection);
    return;
  }
  if (!viewport->committed_space_id) {
    finish(RefreshOutcome::kNoCommittedSpace);
    return;
  }
  // No logical state changes and no focus: this is a pure re-derivation of
  // the committed presentation effect (the backend resolves the host's
  // current active contents at Replace time).
  const std::optional<HostHandle> host =
      HostForCommittedViewport(viewport_id);
  if (!presentation_backend_->Replace(viewport_id, host, host)) {
    finish(RefreshOutcome::kPresentationFailed);
    return;
  }
  finish(RefreshOutcome::kRefreshed);
}

void WorkspaceCoordinator::PublishIfChanged() {
  if (last_published_revision_ == state_.revision()) {
    return;
  }
  WorkspaceSnapshot snapshot = state_.Snapshot();
  last_published_revision_ = snapshot.revision;
  projection_sink_->Publish(snapshot);
}

void WorkspaceCoordinator::FinishSelection(const SelectionToken& token,
                                           SelectionOutcome outcome) {
  auto callback = selection_callbacks_.find(token.generation);
  if (callback == selection_callbacks_.end()) {
    return;
  }
  SelectionCallback result = std::move(callback->second);
  selection_callbacks_.erase(callback);
  std::move(result).Run(outcome);
}

bool WorkspaceCoordinator::IsCurrent(const SelectionToken& token) const {
  const ViewportRecord* viewport = state_.FindViewport(token.viewport_id);
  return viewport && viewport->pending && viewport->pending->token == token;
}

std::optional<HostHandle> WorkspaceCoordinator::HostForCommittedViewport(
    const ViewportId& viewport_id) const {
  const SpaceRecord* space = state_.CommittedSpace(viewport_id);
  return space ? space->host : std::nullopt;
}

}  // namespace tangent::workspace
