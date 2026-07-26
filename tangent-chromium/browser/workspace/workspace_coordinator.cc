// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_coordinator.h"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <utility>

#include "base/functional/bind.h"
#include "base/logging.h"

namespace tangent::workspace {
namespace {

bool ValidCreateSeed(const SpaceSeed& seed) {
  const auto unit = [](double value) {
    return std::isfinite(value) && value >= 0.0 && value <= 1.0;
  };
  const auto color = [](const std::string& value) {
    return value.size() == 7 && value.front() == '#' &&
           std::ranges::all_of(value.substr(1), [](unsigned char digit) {
             return std::isxdigit(digit) != 0;
           });
  };
  return !seed.id.value().empty() && !seed.profile_key.value().empty() &&
         !seed.name.empty() && seed.name.size() <= 256 && !seed.icon.empty() &&
         seed.icon.size() <= 256 && !seed.theme_colors.empty() &&
         seed.theme_colors.size() <= 4 &&
         std::ranges::all_of(seed.theme_colors, color) &&
         unit(seed.theme_grain) &&
         (seed.theme_appearance == 0 || seed.theme_appearance == 1) &&
         unit(seed.theme_translucency) && unit(seed.theme_sidebar_glass) &&
         unit(seed.theme_palette_glass);
}

}  // namespace

WorkspaceCoordinator::WorkspaceCoordinator(
    ProfileLoader& profile_loader,
    SpaceHostBackend& host_backend,
    FavoriteBackend& favorite_backend,
    PresentationBackend& presentation_backend,
    WorkspaceProjectionSink& projection_sink)
    : profile_loader_(profile_loader),
      host_backend_(host_backend),
      favorite_backend_(favorite_backend),
      presentation_backend_(presentation_backend),
      projection_sink_(projection_sink) {}

WorkspaceCoordinator::~WorkspaceCoordinator() = default;

void WorkspaceCoordinator::InitializeCatalog(std::vector<SpaceSeed> seeds,
                                             StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceInitializeCatalog,
                         weak_factory_.GetWeakPtr(), std::move(seeds),
                         std::move(callback)));
}

void WorkspaceCoordinator::AddSpace(SpaceSeed seed, StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceAddSpace,
                         weak_factory_.GetWeakPtr(), std::move(seed),
                         std::move(callback)));
}

void WorkspaceCoordinator::AddSpace(SpaceId space_id,
                                    ProfileKey profile_key,
                                    StatusCallback callback) {
  AddSpace(SpaceSeed{std::move(space_id), std::move(profile_key)},
           std::move(callback));
}

void WorkspaceCoordinator::CreateSpaceForViewport(
    ViewportId viewport_id,
    uint64_t client_generation,
    SpaceSeed seed,
    CreateSpaceCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCreateSpaceForViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         client_generation, std::move(seed),
                         std::move(callback)));
}

void WorkspaceCoordinator::CancelCreateSpaceForViewport(
    ViewportId viewport_id,
    uint64_t client_generation) {
  Enqueue(base::BindOnce(
      &WorkspaceCoordinator::ReduceCancelCreateSpaceForViewport,
      weak_factory_.GetWeakPtr(), std::move(viewport_id),
      client_generation));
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

void WorkspaceCoordinator::RenameSpace(SpaceId space_id,
                                       std::string name,
                                       StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRenameSpace,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(name), std::move(callback)));
}

void WorkspaceCoordinator::SetSpaceIcon(SpaceId space_id,
                                        std::string icon,
                                        StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetSpaceIcon,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(icon), std::move(callback)));
}

void WorkspaceCoordinator::SetSpaceTheme(SpaceId space_id,
                                         std::vector<std::string> colors,
                                         double grain,
                                         int appearance,
                                         double translucency,
                                         double sidebar_glass,
                                         double palette_glass,
                                         StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetSpaceTheme,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(colors), grain, appearance, translucency,
                         sidebar_glass, palette_glass, std::move(callback)));
}

void WorkspaceCoordinator::ReorderSpace(SpaceId space_id,
                                        size_t to_index,
                                        StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceReorderSpace,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         to_index, std::move(callback)));
}

void WorkspaceCoordinator::BindHost(SpaceId space_id,
                                    ProfileKey profile_key,
                                    HostHandle host,
                                    StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceBindHost,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(profile_key), host, std::move(callback)));
}

void WorkspaceCoordinator::UnbindHost(SpaceId space_id,
                                      HostHandle expected_host,
                                      StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceUnbindHost,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         expected_host, std::move(callback)));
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

void WorkspaceCoordinator::ClearFocusedViewport(ViewportId expected_viewport_id,
                                                StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceClearFocusedViewport,
                         weak_factory_.GetWeakPtr(),
                         std::move(expected_viewport_id), std::move(callback)));
}

void WorkspaceCoordinator::SelectStartupSpace(ViewportId viewport_id,
                                              SpaceId target_space_id,
                                              SelectionCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSelectStartupSpace,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target_space_id), std::move(callback)));
}

void WorkspaceCoordinator::SelectSpace(ViewportId viewport_id,
                                       SpaceId target_space_id,
                                       SelectionCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSelectSpace,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target_space_id), std::move(callback)));
}

void WorkspaceCoordinator::SelectTab(ViewportId viewport_id,
                                     TabId tab_id,
                                     TabSelectionCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSelectTab,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(tab_id), std::move(callback)));
}

void WorkspaceCoordinator::CreateSplit(ViewportId viewport_id,
                                       TabId other_tab_id,
                                       TabSelectionCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCreateSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(other_tab_id), std::move(callback)));
}

void WorkspaceCoordinator::CloseSplit(ViewportId viewport_id,
                                      TabSelectionCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCloseSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)));
}

void WorkspaceCoordinator::RefreshPresentation(ViewportId viewport_id,
                                               RefreshCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRefreshPresentation,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)));
}

void WorkspaceCoordinator::SetFavorite(SpaceId space_id,
                                       std::string saved_id,
                                       TabId tab_id,
                                       bool favorite,
                                       FavoriteMutationCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetFavorite,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(saved_id), std::move(tab_id), favorite,
                         std::move(callback)));
}

void WorkspaceCoordinator::RemoveSavedRow(SpaceId space_id,
                                          std::string saved_id,
                                          TabId tab_id,
                                          FavoriteMutationCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRemoveSavedRow,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(saved_id), std::move(tab_id),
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

void WorkspaceCoordinator::ReduceInitializeCatalog(std::vector<SpaceSeed> seeds,
                                                   StatusCallback callback) {
  const Status status = state_.InitializeCatalog(std::move(seeds));
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceAddSpace(SpaceSeed seed,
                                          StatusCallback callback) {
  const bool profile_exists = profile_loader_->Exists(seed.profile_key);
  const Status status = state_.AddSpace(std::move(seed), profile_exists);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceCreateSpaceForViewport(
    ViewportId viewport_id,
    uint64_t client_generation,
    SpaceSeed seed,
    CreateSpaceCallback callback) {
  const bool profile_exists = profile_loader_->Exists(seed.profile_key);
  const bool hostile_seed_valid =
      client_generation != 0 && ValidCreateSeed(seed) &&
      state_.ValidateCreateSpaceForViewport(
          seed, profile_exists, viewport_id, std::nullopt) == Status::kOk;
  const bool viewport_already_submitting = std::ranges::any_of(
      pending_creates_, [&](const auto& entry) {
        return entry.second.viewport_id == viewport_id;
      });
  if (!hostile_seed_valid || viewport_already_submitting) {
    if (callback) {
      std::move(callback).Run(CreateSpaceOutcome::kInvalidRequest);
    }
    return;
  }
  const uint64_t operation_generation = ++next_create_generation_;
  pending_creates_.emplace(
      operation_generation,
      PendingCreate{operation_generation, client_generation,
                    std::move(viewport_id), std::move(seed),
                    std::move(callback)});
  const ProfileKey profile_key =
      pending_creates_.at(operation_generation).seed.profile_key;
  profile_loader_->Load(
      profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator,
             uint64_t operation_generation, bool success) {
            if (coordinator) {
              coordinator->Enqueue(base::BindOnce(
                  &WorkspaceCoordinator::OnCreateProfileLoaded, coordinator,
                  operation_generation, success));
            }
          },
          weak_factory_.GetWeakPtr(), operation_generation));
}

void WorkspaceCoordinator::ReduceCancelCreateSpaceForViewport(
    ViewportId viewport_id,
    uint64_t client_generation) {
  auto found = std::ranges::find_if(
      pending_creates_, [&](const auto& entry) {
        return entry.second.viewport_id == viewport_id &&
               entry.second.client_generation == client_generation;
      });
  if (found == pending_creates_.end()) {
    return;
  }
  CreateSpaceCallback callback = std::move(found->second.callback);
  pending_creates_.erase(found);
  if (callback) {
    std::move(callback).Run(CreateSpaceOutcome::kCancelled);
  }
}

void WorkspaceCoordinator::OnCreateProfileLoaded(uint64_t operation_generation,
                                                 bool success) {
  auto found = pending_creates_.find(operation_generation);
  if (found == pending_creates_.end()) {
    return;
  }
  if (!success || !state_.FindViewport(found->second.viewport_id)) {
    CreateSpaceCallback callback = std::move(found->second.callback);
    const CreateSpaceOutcome outcome =
        success ? CreateSpaceOutcome::kCancelled
                : CreateSpaceOutcome::kProfileLoadFailed;
    pending_creates_.erase(found);
    if (callback) {
      std::move(callback).Run(outcome);
    }
    return;
  }

  PendingCreate& request = found->second;
  const ViewportId viewport_id = request.viewport_id;
  const bool profile_still_exists =
      profile_loader_->Exists(request.seed.profile_key);
  if (state_.ValidateCreateSpaceForViewport(
          request.seed, profile_still_exists, viewport_id,
          std::nullopt) != Status::kOk) {
    CreateSpaceCallback callback = std::move(request.callback);
    pending_creates_.erase(found);
    if (callback) {
      std::move(callback).Run(profile_still_exists
                                  ? CreateSpaceOutcome::kInvalidRequest
                                  : CreateSpaceOutcome::kProfileLoadFailed);
    }
    return;
  }
  const ViewportRecord* old_viewport = state_.FindViewport(viewport_id);
  const std::optional<HostHandle> old_host =
      HostForCommittedViewport(viewport_id);
  const SpaceRecord* old_space =
      old_viewport && old_viewport->committed_space_id
          ? state_.FindSpace(*old_viewport->committed_space_id)
          : nullptr;
  const ProfileKey old_profile =
      old_space ? old_space->profile_key : ProfileKey();
  const DisplayedTab* old_displayed =
      old_viewport ? old_viewport->active_displayed_tab() : nullptr;
  const std::optional<TabId> old_tab =
      old_displayed ? std::make_optional(old_displayed->tab_id) : std::nullopt;
  const PresentationReplaceResult prepared = presentation_backend_->Replace(
      viewport_id, old_host, std::nullopt, request.seed.profile_key,
      std::nullopt, /*require_target=*/false,
      TabsDisplayedByOtherViewports(viewport_id));
  if (!prepared.success || prepared.displayed_tab || prepared.displayed_split) {
    CreateSpaceCallback callback = std::move(request.callback);
    pending_creates_.erase(found);
    bool rollback_failed = !prepared.success && !prepared.previous_restored;
    if (prepared.success &&
        (prepared.displayed_tab || prepared.displayed_split)) {
      // Landing was the only acceptable preparation receipt. If a backend
      // violates that contract, explicitly invert the native effect before
      // returning; no candidate catalog row has been inserted yet.
      const PresentationReplaceResult restored =
          presentation_backend_->Replace(
              viewport_id, std::nullopt, old_host, old_profile, old_tab,
              /*require_target=*/old_tab.has_value(),
              TabsDisplayedByOtherViewports(viewport_id));
      rollback_failed = !restored.success;
    }
    if (rollback_failed) {
      DegradeViewportToLanding(
          viewport_id, "create-space presentation rollback failed");
      // Safety publication only: it carries no candidate catalog row. The
      // old logical claim cannot remain after the checked native inverse
      // reported that it failed.
      PublishIfChanged();
    }
    if (callback) {
      std::move(callback).Run(CreateSpaceOutcome::kPresentationFailed);
    }
    return;
  }

  const Status committed = state_.CreateSpaceForViewport(
      std::move(request.seed), /*profile_exists=*/true,
      viewport_id, std::nullopt);
  CreateSpaceCallback callback = std::move(request.callback);
  pending_creates_.erase(found);
  if (committed == Status::kOk) {
    // Clear the exact matching GPUI generation before the active-space
    // projection arrives; then publish the one authoritative revision.
    if (callback) {
      std::move(callback).Run(CreateSpaceOutcome::kCommitted);
    }
    presentation_backend_->Focus(viewport_id);
    PublishIfChanged();
    return;
  }

  // Defensive inverse for a state commit rejected after native Landing was
  // prepared. The serialized prevalidation above makes this unreachable in
  // normal operation, but the failure path still restores the checked effect
  // rather than publishing a partial catalog or using CHECK as rollback.
  const PresentationReplaceResult restored = presentation_backend_->Replace(
      viewport_id, std::nullopt, old_host, old_profile, old_tab,
      /*require_target=*/old_tab.has_value(),
      TabsDisplayedByOtherViewports(viewport_id));
  if (!restored.success) {
    presentation_backend_->Detach(viewport_id);
    VLOG(1) << "tangent-diag: create-space defensive rollback failed; "
               "catalog remains unpublished viewport="
            << viewport_id.value();
  }
  if (callback) {
    std::move(callback).Run(CreateSpaceOutcome::kInvalidRequest);
  }
}

void WorkspaceCoordinator::ReduceRenameSpace(SpaceId space_id,
                                             std::string name,
                                             StatusCallback callback) {
  const Status status = state_.RenameSpace(space_id, std::move(name));
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceSetSpaceIcon(SpaceId space_id,
                                              std::string icon,
                                              StatusCallback callback) {
  const Status status = state_.SetSpaceIcon(space_id, std::move(icon));
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceSetSpaceTheme(SpaceId space_id,
                                               std::vector<std::string> colors,
                                               double grain,
                                               int appearance,
                                               double translucency,
                                               double sidebar_glass,
                                               double palette_glass,
                                               StatusCallback callback) {
  const Status status =
      state_.SetSpaceTheme(space_id, std::move(colors), grain, appearance,
                           translucency, sidebar_glass, palette_glass);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceReorderSpace(SpaceId space_id,
                                              size_t to_index,
                                              StatusCallback callback) {
  const Status status = state_.ReorderSpace(space_id, to_index);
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
  // Validate against the logical authority before any native release or host
  // retirement. The FIFO keeps state stable between this dry run and commit.
  const Status validation =
      state_.ValidateRebindSpaceProfile(space_id, profile_key);
  if (validation != Status::kOk) {
    if (callback) {
      std::move(callback).Run(validation);
    }
    return;
  }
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
  const ProfileKey profile_key = space ? space->profile_key : ProfileKey();
  for (const ViewportRecord& viewport : state_.Snapshot().viewports) {
    if (viewport.pending &&
        viewport.pending->token.target_space_id == space_id) {
      FinishSelection(viewport.pending->token,
                      SelectionOutcome::kInvalidRequest);
    }
    if (viewport.committed_space_id == space_id) {
      // Detach the space's contents from the viewport (GPUI Landing owns the
      // island) while the host Browser is still alive. The state mutation
      // that follows clears both committed_space_id and the displayed
      // presentation. The
      // profile's favorites host is NOT retired here — it is per-profile and
      // outlives any one space.
      const PresentationReplaceResult detached =
          presentation_backend_->Replace(viewport.id, host, std::nullopt,
                                         profile_key, std::nullopt,
                                         /*require_target=*/false,
                                         /*excluded_tabs=*/{});
      if (!detached.success) {
        const bool full_detach = presentation_backend_->Detach(viewport.id);
        VLOG(1) << "tangent-diag: space release degraded native presentation "
                   "to Landing viewport="
                << viewport.id.value() << " space=" << space_id.value()
                << " full_detach=" << full_detach;
      }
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

void WorkspaceCoordinator::ReduceBindHost(SpaceId space_id,
                                          ProfileKey profile_key,
                                          HostHandle host,
                                          StatusCallback callback) {
  const Status status = state_.BindHost(space_id, profile_key, host);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceUnbindHost(SpaceId space_id,
                                            HostHandle expected_host,
                                            StatusCallback callback) {
  const Status status = state_.UnbindHost(space_id, expected_host);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceUnregisterViewport(ViewportId viewport_id,
                                                    StatusCallback callback) {
  VLOG(1) << "tangent-diag: unregister viewport " << viewport_id.value();
  const ViewportRecord* viewport = state_.FindViewport(viewport_id);
  if (viewport && viewport->pending) {
    FinishSelection(viewport->pending->token,
                    SelectionOutcome::kInvalidRequest);
  }
  for (auto it = pending_creates_.begin(); it != pending_creates_.end();) {
    if (it->second.viewport_id != viewport_id) {
      ++it;
      continue;
    }
    CreateSpaceCallback create_callback = std::move(it->second.callback);
    it = pending_creates_.erase(it);
    if (create_callback) {
      std::move(create_callback).Run(CreateSpaceOutcome::kCancelled);
    }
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
  if (status == Status::kOk) {
    // Host activation follows focus: the newly focused viewport's displayed tab
    // becomes its host model's active tab, so Chromium behaviors keyed on
    // activation track the window the user is in. The backend no-ops when it is
    // already active.
    ActivateDisplayedTabIfFocused(viewport_id);
  }
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceClearFocusedViewport(
    ViewportId expected_viewport_id,
    StatusCallback callback) {
  const Status status = state_.ClearFocusedViewport(expected_viewport_id);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceSelectStartupSpace(
    ViewportId viewport_id,
    SpaceId target_space_id,
    SelectionCallback callback) {
  // A startup DEFAULT is not a user intent: it fills an untouched viewport and
  // must never stomp a selection that already committed or is in flight. (The
  // deferred startup init can land after an explicit selection.) Evaluated
  // HERE, inside the serialized reducer, because an earlier-enqueued user
  // selection only becomes visible as the pending token once its own reduce has
  // run.
  if (const ViewportRecord* viewport = state_.FindViewport(viewport_id);
      viewport && (viewport->committed_space_id || viewport->pending)) {
    if (callback) {
      std::move(callback).Run(SelectionOutcome::kSuperseded);
    }
    return;
  }
  ReduceSelectSpace(std::move(viewport_id), std::move(target_space_id),
                    std::move(callback));
}

void WorkspaceCoordinator::ReduceSelectSpace(ViewportId viewport_id,
                                             SpaceId target_space_id,
                                             SelectionCallback callback) {
  std::optional<SelectionToken> superseded;
  if (const ViewportRecord* viewport = state_.FindViewport(viewport_id);
      viewport && viewport->pending) {
    superseded = viewport->pending->token;
  }

  // BeginSelection enforces no space exclusivity: any number of viewports may
  // present the same space.
  BeginSelectionResult begin =
      state_.BeginSelection(viewport_id, target_space_id);
  if (begin.status != Status::kOk || !begin.token) {
    if (callback) {
      std::move(callback).Run(SelectionOutcome::kInvalidRequest);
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
  const ProfileKey target_profile_key =
      target ? target->profile_key : ProfileKey();
  // Displayed-tab resolution at commit: prefer the viewport's REMEMBERED
  // last-displayed tab for the target space — returning to a space shows what
  // the user last viewed THERE, including a favorite instance. The memory is
  // remembered intent: the backend re-validates it (still exists, unclaimed)
  // and falls back to the host's active tab, then nearest-by-index, skipping
  // tabs displayed by other viewports. A same-space reselect is the degenerate
  // case (memory == current displayed tab).
  const DisplayedTab* remembered =
      state_.LastDisplayedForSpace(token.viewport_id, token.target_space_id);
  const std::optional<TabId> preferred_tab =
      remembered ? std::make_optional(remembered->tab_id) : std::nullopt;
  const PresentationReplaceResult replaced = presentation_backend_->Replace(
      token.viewport_id, old_host, target_host, target_profile_key,
      preferred_tab,
      /*require_target=*/false,
      TabsDisplayedByOtherViewports(token.viewport_id));
  if (!replaced.success) {
    state_.FailSelection(token);
    if (!replaced.previous_restored) {
      DegradeViewportToLanding(token.viewport_id,
                               "space selection rollback failed");
    }
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kPresentationFailed);
    return;
  }
  CHECK(!(replaced.displayed_split && replaced.displayed_tab));
  std::optional<DisplayedPresentation> presentation;
  if (replaced.displayed_split) {
    presentation = *replaced.displayed_split;
  } else if (replaced.displayed_tab) {
    presentation = *replaced.displayed_tab;
  }
  // Replace already succeeded. The serialized reducer made the token, stage,
  // presentation, and claims the backend validated unreachable to races; a
  // rejection here is a broken backend contract and native/logical divergence
  // must crash fast rather than silently strand the selection callback.
  CHECK_EQ(state_.CommitSelectionWithPresentation(token,
                                                   std::move(presentation)),
           Status::kOk);
  ActivateDisplayedTabIfFocused(token.viewport_id);
  presentation_backend_->Focus(token.viewport_id);
  PublishIfChanged();
  FinishSelection(token, SelectionOutcome::kCommitted);
}

void WorkspaceCoordinator::ReduceSelectTab(ViewportId viewport_id,
                                           TabId tab_id,
                                           TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord* viewport = state_.FindViewport(viewport_id);
  if (!viewport || tab_id.value().empty()) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  if (viewport->pending) {
    // A space transition is in flight; its commit resolves the displayed tab
    // for the NEW space, so a racing row click for the old projection fails
    // closed instead of interleaving with the attachment.
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  if (!viewport->committed_space_id) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  const ViewportRecord* claimant = state_.DisplayingViewport(tab_id);
  if (claimant && claimant->id != viewport_id) {
    // Claim transfer: resolve/copy every loser fact before effects, detach the
    // loser, attach the winner while ignoring the loser's claims, then write
    // BOTH viewport records in one state revision. Selecting either pane of a
    // Split resolves the whole host split in Replace, so both claims travel as
    // one unit.
    const ViewportRecord loser = *claimant;
    const DisplayedTab* selected = nullptr;
    for (const DisplayedTab* displayed : loser.all_displayed_tabs()) {
      if (displayed->tab_id == tab_id) {
        selected = displayed;
        break;
      }
    }
    const SpaceRecord* winner_space = state_.CommittedSpace(viewport_id);
    const SpaceRecord* loser_space = state_.CommittedSpace(loser.id);
    if (!selected || !winner_space || !loser_space) {
      finish(TabSelectionOutcome::kPresentationFailed);
      return;
    }
    if (!presentation_backend_->Detach(loser.id)) {
      DegradeViewportToLanding(loser.id,
                               "claim-transfer loser detach failed");
      PublishIfChanged();
      finish(TabSelectionOutcome::kPresentationFailed);
      return;
    }

    const PresentationReplaceResult replaced = presentation_backend_->Replace(
        viewport_id, winner_space->host, winner_space->host,
        winner_space->profile_key, tab_id, /*require_target=*/true,
        TabsDisplayedByOtherViewports(viewport_id, loser.id));
    if (!replaced.success) {
      if (!replaced.previous_restored) {
        DegradeViewportToLanding(viewport_id,
                                 "claim-transfer winner rollback failed");
      }
      // Re-resolving the selected pane at the loser normally restores a
      // losing Split whole through the same both-or-nothing machinery.
      const PresentationReplaceResult restored =
          presentation_backend_->Replace(
              loser.id, loser_space->host, loser_space->host,
              loser_space->profile_key, tab_id, /*require_target=*/true,
              TabsDisplayedByOtherViewports(loser.id));
      if (!restored.success) {
        DegradeViewportToLanding(loser.id,
                                 "claim-transfer loser restore failed");
      }
      PublishIfChanged();
      finish(TabSelectionOutcome::kPresentationFailed);
      return;
    }

    CHECK(replaced.displayed_split || replaced.displayed_tab);
    const DisplayedPresentation winner_presentation =
        replaced.displayed_split
            ? DisplayedPresentation(*replaced.displayed_split)
            : DisplayedPresentation(*replaced.displayed_tab);
    CHECK_EQ(state_.TransferDisplayedPresentation(
                 viewport_id, loser.id, *selected, winner_presentation),
             Status::kOk);
    ActivateDisplayedTabIfFocused(viewport_id);
    PublishIfChanged();
    finish(TabSelectionOutcome::kSelected);
    return;
  }
  // A hostless (empty) committed space is still selectable INTO for a
  // favorite: the instance lives in the profile's favorites host, not the
  // space host. The backend fails closed
  // when the tab resolves in neither host.
  const SpaceRecord* committed = state_.CommittedSpace(viewport_id);
  const std::optional<HostHandle> host =
      committed ? committed->host : std::nullopt;
  const ProfileKey profile_key =
      committed ? committed->profile_key : ProfileKey();
  // Run the checked native effect even when tab_id is already the displayed
  // tab: Replace re-asserts the attachment (a hidden host BrowserView
  // can transiently re-parent a newly activated contents; see the
  // production backend).
  const PresentationReplaceResult replaced = presentation_backend_->Replace(
      viewport_id, host, host, profile_key, tab_id, /*require_target=*/true,
      TabsDisplayedByOtherViewports(viewport_id));
  if (!replaced.success) {
    if (!replaced.previous_restored) {
      DegradeViewportToLanding(viewport_id, "tab selection rollback failed");
      PublishIfChanged();
    }
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  // A tab resolved INSIDE a host split records the whole split with that tab
  // as active pane (Phase 3.5): selecting the other pane's tab of the
  // currently displayed split is therefore a pure active-pane flip — same
  // split value with a moved active_pane, no native re-attach beyond the
  // focus/activation below.
  CHECK_EQ(CommitReplacedPresentation(viewport_id, replaced), Status::kOk);
  ActivateDisplayedTabIfFocused(viewport_id);
  PublishIfChanged();
  finish(TabSelectionOutcome::kSelected);
}

void WorkspaceCoordinator::ReduceCreateSplit(
    ViewportId viewport_id,
    TabId other_tab_id,
    TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord* viewport = state_.FindViewport(viewport_id);
  const SpaceRecord* space = state_.CommittedSpace(viewport_id);
  const DisplayedTab* displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  if (!viewport || viewport->pending || !space || !space->host || !displayed ||
      displayed->is_favorite || other_tab_id.value().empty() ||
      other_tab_id == displayed->tab_id ||
      (viewport->displayed &&
       !std::holds_alternative<DisplayedTab>(*viewport->displayed))) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  const ViewportRecord* claimant = state_.DisplayingViewport(other_tab_id);
  if (claimant && claimant->id != viewport_id) {
    finish(TabSelectionOutcome::kClaimedByOtherViewport);
    return;
  }

  const PresentationReplaceResult result =
      presentation_backend_->CreateSplit(
          viewport_id, *space->host, space->profile_key, displayed->tab_id,
          other_tab_id, TabsDisplayedByOtherViewports(viewport_id));
  if (!result.success) {
    if (!result.previous_restored) {
      DegradeViewportToLanding(viewport_id,
                               "split-create rollback failed");
      PublishIfChanged();
    }
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  CHECK(result.displayed_split);
  CHECK_EQ(CommitReplacedPresentation(viewport_id, result), Status::kOk);
  ActivateDisplayedTabIfFocused(viewport_id);
  PublishIfChanged();
  finish(TabSelectionOutcome::kSelected);
}

void WorkspaceCoordinator::ReduceCloseSplit(
    ViewportId viewport_id,
    TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord* viewport = state_.FindViewport(viewport_id);
  const SpaceRecord* space = state_.CommittedSpace(viewport_id);
  const DisplayedSplit* split =
      viewport && viewport->displayed
          ? std::get_if<DisplayedSplit>(&*viewport->displayed)
          : nullptr;
  if (!viewport || viewport->pending || !space || !space->host || !split) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  for (const DisplayedTab& pane : split->panes) {
    const ViewportRecord* claimant =
        state_.DisplayingViewport(pane.tab_id);
    if (claimant && claimant->id != viewport_id) {
      finish(TabSelectionOutcome::kClaimedByOtherViewport);
      return;
    }
  }

  const PresentationReplaceResult result =
      presentation_backend_->CloseSplit(
          viewport_id, *space->host, space->profile_key, *split,
          TabsDisplayedByOtherViewports(viewport_id));
  if (!result.success) {
    if (!result.previous_restored) {
      DegradeViewportToLanding(viewport_id,
                               "split-close rollback failed");
      PublishIfChanged();
    }
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  CHECK(result.displayed_tab);
  CHECK_EQ(CommitReplacedPresentation(viewport_id, result), Status::kOk);
  ActivateDisplayedTabIfFocused(viewport_id);
  PublishIfChanged();
  finish(TabSelectionOutcome::kSelected);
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
  if (const DisplayedTab* remote = viewport->remote_active_tab()) {
    // RemoteActive has no native effect to reassert. As long as the state
    // invariant's other claimant exists, preserve the overlay; when that
    // claimant changes/vanishes, the same state mutation clears orphan
    // RemoteActive records and its projection resolves to Landing.
    const ViewportRecord* displaying =
        state_.DisplayingViewport(remote->tab_id);
    CHECK(displaying && displaying->id != viewport_id);
    finish(RefreshOutcome::kRefreshed);
    return;
  }
  // Re-derivation of the committed presentation effect, never focus. The
  // displayed tab is re-validated:
  //   - focused viewport displaying a SPACE-HOST tab (or nothing): prefer
  //     the HOST'S ACTIVE tab (target_tab nullopt). Host activation follows
  //     focus, so this is normally the viewport's own displayed tab; when
  //     Chromium itself moved activation (foreground window.open,
  //     close-selects-neighbor), the focused viewport follows it — this is
  //     the displayed-tab update seam for foreground tab activation.
  //   - focused viewport displaying a FAVORITE: prefer the favorite. The space
  //     host's active tab does not follow a favorite display, so it is stale by
  //     construction and adopting it would kick the user off the favorite on
  //     every routine refresh. Explicit transitions off a favorite are
  //     SelectTab and the space switch.
  //   - unfocused viewport: prefer its current displayed tab, so it keeps
  //     its independent tab across host activation churn; only a
  //     gone/claimed tab falls back (host active, then nearest-by-index).
  // Either way the resolved tab is recorded, so a fallback updates state.
  const SpaceRecord* committed = state_.CommittedSpace(viewport_id);
  const std::optional<HostHandle> host =
      committed ? committed->host : std::nullopt;
  const ProfileKey profile_key =
      committed ? committed->profile_key : ProfileKey();
  // Refresh preference keys on the ACTIVE displayed tab (a split's active
  // pane). The backend re-derives the FULL presentation from the host model: a
  // preferred/active tab inside a host split resolves the whole split, so a
  // split created around the displayed tab materializes here, and a dissolved
  // split collapses back to Single the same way.
  const DisplayedTab* displayed = viewport->active_displayed_tab();
  const bool keep_displayed =
      displayed && (!viewport->focused || displayed->is_favorite);
  const std::optional<TabId> preferred_tab =
      keep_displayed ? std::make_optional(displayed->tab_id) : std::nullopt;
  const PresentationReplaceResult replaced = presentation_backend_->Replace(
      viewport_id, host, host, profile_key, preferred_tab,
      /*require_target=*/false, TabsDisplayedByOtherViewports(viewport_id));
  if (!replaced.success) {
    if (!replaced.previous_restored) {
      DegradeViewportToLanding(viewport_id,
                               "presentation refresh rollback failed");
      PublishIfChanged();
    }
    finish(RefreshOutcome::kPresentationFailed);
    return;
  }
  CHECK_EQ(CommitReplacedPresentation(viewport_id, replaced), Status::kOk);
  PublishIfChanged();
  finish(RefreshOutcome::kRefreshed);
}

void WorkspaceCoordinator::DegradeViewportToLanding(
    const ViewportId& viewport_id,
    const char* reason) {
  const bool detached = presentation_backend_->Detach(viewport_id);
  const Status status = state_.DegradePresentationToLanding(viewport_id);
  VLOG(1) << "tangent-diag: degraded viewport to Landing viewport="
          << viewport_id.value() << " reason=" << reason
          << " full_detach=" << detached
          << " state_status=" << static_cast<int>(status);
}

void WorkspaceCoordinator::ReduceSetFavorite(
    SpaceId space_id,
    std::string saved_id,
    TabId tab_id,
    bool favorite,
    FavoriteMutationCallback callback) {
  const auto finish = [&callback](FavoriteMutationOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const SpaceRecord* space = state_.FindSpace(space_id);
  if (!space || saved_id.empty() || tab_id.value().empty()) {
    favorite_backend_->SyncSavedTabs(space ? space->profile_key : ProfileKey());
    finish(FavoriteMutationOutcome::kInvalidRequest);
    return;
  }
  const ProfileKey profile_key = space->profile_key;
  const FavoriteRowResolution resolved =
      favorite_backend_->ResolveRowAndLiveInstance(space_id, profile_key,
                                                   saved_id, tab_id);
  if (!resolved.success) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kInvalidRequest);
    return;
  }
  const bool live_needs_move =
      resolved.live_is_favorite && *resolved.live_is_favorite != favorite;
  const bool durable_needs_move = resolved.is_favorite != favorite;
  if (!live_needs_move && !durable_needs_move) {
    // Idempotent requests still honor the failure-to-UI/snap-back contract.
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kCommitted);
    return;
  }
  FavoriteTargetPreparation prepared{true, std::nullopt};
  if (live_needs_move) {
    prepared =
        favorite_backend_->PrepareTargetHost(space_id, profile_key, favorite);
    if (!prepared.success ||
        (prepared.space_host &&
         (prepared.space_host->space_id != space_id ||
          prepared.space_host->profile_key != profile_key ||
          (space->host && space->host != prepared.space_host->handle)))) {
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kTargetPreparationFailed);
      return;
    }
  }
  if (!favorite_backend_->BeginProjectionSuppression(profile_key)) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kProjectionSuppressionFailed);
    return;
  }
  const ViewportRecord* displayed = state_.DisplayingViewport(tab_id);
  const bool activate_target = displayed && displayed->focused;
  bool live_moved = false;
  if (live_needs_move) {
    live_moved = favorite_backend_->MoveLiveInstance(space_id, profile_key,
                                                     tab_id, favorite,
                                                     activate_target);
    if (!live_moved) {
      favorite_backend_->EndProjectionSuppression(profile_key);
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kLiveMoveFailed);
      return;
    }
  }
  if (durable_needs_move &&
      !favorite_backend_->MoveBookmarkRow(space_id, profile_key, saved_id,
                                          favorite)) {
    if (live_moved) {
      CHECK(favorite_backend_->UndoLiveInstanceMove(space_id, profile_key,
                                                    tab_id, favorite,
                                                    activate_target));
    }
    favorite_backend_->EndProjectionSuppression(profile_key);
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kDurableMutationFailed);
    return;
  }
  if (live_moved) {
    RecordDisplayedFavoriteHostKind(tab_id, favorite);
  }
  if (prepared.space_host && !state_.FindSpace(space_id)->host) {
    CHECK_EQ(
        state_.BindHost(space_id, profile_key, prepared.space_host->handle),
        Status::kOk);
  }
  // Exactly one final workspace publication. SyncSavedTabsToGpui is itself
  // suppressed until EndProjectionSuppression, so both projection paths see
  // the completed state only.
  PublishIfChanged();
  favorite_backend_->EndProjectionSuppression(profile_key);
  finish(FavoriteMutationOutcome::kCommitted);
}

void WorkspaceCoordinator::ReduceRemoveSavedRow(
    SpaceId space_id,
    std::string saved_id,
    TabId tab_id,
    FavoriteMutationCallback callback) {
  const auto finish = [&callback](FavoriteMutationOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const SpaceRecord* space = state_.FindSpace(space_id);
  if (!space || saved_id.empty() || tab_id.value().empty()) {
    favorite_backend_->SyncSavedTabs(space ? space->profile_key : ProfileKey());
    finish(FavoriteMutationOutcome::kInvalidRequest);
    return;
  }
  const ProfileKey profile_key = space->profile_key;
  const FavoriteRowResolution resolved =
      favorite_backend_->ResolveRowAndLiveInstance(space_id, profile_key,
                                                   saved_id, tab_id);
  if (!resolved.success) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kInvalidRequest);
    return;
  }
  const bool demote_live =
      resolved.is_favorite && resolved.live_is_favorite.value_or(false);
  FavoriteTargetPreparation prepared{true, std::nullopt};
  if (demote_live) {
    prepared = favorite_backend_->PrepareTargetHost(space_id, profile_key,
                                                    /*favorite=*/false);
    if (!prepared.success ||
        (prepared.space_host &&
         (prepared.space_host->space_id != space_id ||
          prepared.space_host->profile_key != profile_key ||
          (space->host && space->host != prepared.space_host->handle)))) {
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kTargetPreparationFailed);
      return;
    }
  }
  if (!favorite_backend_->BeginProjectionSuppression(profile_key)) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kProjectionSuppressionFailed);
    return;
  }
  const ViewportRecord* displayed = state_.DisplayingViewport(tab_id);
  const bool activate_target = displayed && displayed->focused;
  if (demote_live &&
      !favorite_backend_->MoveLiveInstance(space_id, profile_key, tab_id,
                                           /*favorite=*/false,
                                           activate_target)) {
    favorite_backend_->EndProjectionSuppression(profile_key);
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kLiveMoveFailed);
    return;
  }
  if (!favorite_backend_->RemoveBookmarkRow(space_id, profile_key, saved_id)) {
    if (demote_live) {
      CHECK(favorite_backend_->UndoLiveInstanceMove(
          space_id, profile_key, tab_id, /*favorite=*/false,
          activate_target));
    }
    favorite_backend_->EndProjectionSuppression(profile_key);
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kDurableMutationFailed);
    return;
  }
  if (demote_live) {
    RecordDisplayedFavoriteHostKind(tab_id, /*favorite=*/false);
  }
  if (prepared.space_host && !state_.FindSpace(space_id)->host) {
    CHECK_EQ(
        state_.BindHost(space_id, profile_key, prepared.space_host->handle),
        Status::kOk);
  }
  PublishIfChanged();
  favorite_backend_->EndProjectionSuppression(profile_key);
  finish(FavoriteMutationOutcome::kCommitted);
}

Status WorkspaceCoordinator::CommitReplacedPresentation(
    const ViewportId& viewport_id,
    const PresentationReplaceResult& replaced) {
  CHECK(!(replaced.displayed_split && replaced.displayed_tab));
  if (replaced.displayed_split) {
    // Split commit claims BOTH panes; the
    // per-space memory records the active pane — the split FACT lives in the
    // host model, so remembering the active pane alone reconstitutes the
    // split on return.
    return state_.SetDisplayedPresentation(
        viewport_id, DisplayedPresentation(*replaced.displayed_split));
  }
  std::optional<DisplayedPresentation> presentation;
  if (replaced.displayed_tab) {
    presentation = DisplayedPresentation(*replaced.displayed_tab);
  }
  return state_.SetDisplayedPresentation(viewport_id,
                                         std::move(presentation));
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
  VLOG(1) << "tangent-diag: finish selection space="
          << token.target_space_id.value()
          << " generation=" << token.generation
          << " outcome=" << static_cast<int>(outcome);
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

std::vector<TabId> WorkspaceCoordinator::TabsDisplayedByOtherViewports(
    const ViewportId& viewport_id,
    std::optional<ViewportId> also_ignore) const {
  std::vector<TabId> excluded;
  for (const ViewportRecord& viewport : state_.Snapshot().viewports) {
    if (viewport.id == viewport_id ||
        (also_ignore && viewport.id == *also_ignore)) {
      continue;
    }
    // ALL panes: a split display claims both tabs.
    for (const DisplayedTab* tab : viewport.all_displayed_tabs()) {
      excluded.push_back(tab->tab_id);
    }
  }
  return excluded;
}

void WorkspaceCoordinator::ActivateDisplayedTabIfFocused(
    const ViewportId& viewport_id) {
  const ViewportRecord* viewport = state_.FindViewport(viewport_id);
  // Host activation follows the ACTIVE displayed tab (a split's active
  // pane).
  const DisplayedTab* displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  if (!viewport || !viewport->focused || !displayed) {
    return;
  }
  if (displayed->is_favorite) {
    // Favorites-host active-follows-focus: the instance activates in its OWNING
    // host — the profile's favorites host (which has no HostHandle; the backend
    // resolves it from the viewport's committed profile) — so stock tab/page
    // commands route through a physically active tab. Activating the instance
    // in a SPACE host remains forbidden: that would leak an active tab across
    // spaces.
    host_backend_->ActivateFavorite(viewport_id, displayed->tab_id);
    return;
  }
  const std::optional<HostHandle> host = HostForCommittedViewport(viewport_id);
  if (host) {
    host_backend_->ActivateTab(*host, displayed->tab_id);
  }
}

void WorkspaceCoordinator::RecordDisplayedFavoriteHostKind(const TabId& tab_id,
                                                           bool favorite) {
  const ViewportRecord* displaying = state_.DisplayingViewport(tab_id);
  if (!displaying) {
    return;
  }
  const ViewportId viewport_id = displaying->id;
  // A favorite transition detaches the tab from any host split. Re-recording
  // Single is therefore the same SelectTab-shaped state commit the old view
  // repair path performed, without a second queue operation or publication.
  CHECK_EQ(state_.SetDisplayedTab(viewport_id, DisplayedTab{tab_id, favorite}),
           Status::kOk);
}

}  // namespace tangent::workspace
