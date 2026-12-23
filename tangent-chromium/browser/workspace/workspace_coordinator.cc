// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_coordinator.h"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <limits>
#include <set>
#include <utility>

#include "base/containers/adapters.h"
#include "base/functional/bind.h"
#include "base/logging.h"

namespace tangent::workspace {
namespace {

// The one identity receipt on a prepared host: it is a host of exactly this
// space in exactly this profile. Every preparation completion checks it before
// binding or using the handle.
bool IsHostOf(const PreparedHost &host, const SpaceId &space_id,
              const ProfileKey &profile_key) {
  return host.space_id == space_id && host.profile_key == profile_key;
}

bool PromotionReceiptMatches(const PeekPromotionReceipt &receipt,
                             const PeekTarget &target, const PeekRecord &record,
                             const PeekCommandTarget &command,
                             const SpaceRecord &space,
                             const HostHandle &destination_host,
                             bool destination_host_was_prepared) {
  return receipt.target == target &&
         receipt.source_host == record.peek_host_incarnation &&
         receipt.source_viewport_id == command.source_viewport_id &&
         receipt.destination_space_id == space.id &&
         receipt.profile_key == space.profile_key &&
         receipt.destination_host == destination_host &&
         receipt.destination_host_was_prepared ==
             destination_host_was_prepared &&
         receipt.host_move &&
         receipt.host_move->profile_key == space.profile_key &&
         receipt.host_move->tab_id == target.peek_tab_id &&
         receipt.overlays_parked_verified && receipt.movement_verified &&
         receipt.native_verified;
}

bool DrivesSpaceHostActivation(const WorkspaceState &state,
                               const ViewportRecord &viewport) {
  if (viewport.focused) {
    return true;
  }
  if (!viewport.committed_space_id) {
    return false;
  }
  return std::ranges::none_of(
      state.Snapshot().viewports, [&](const ViewportRecord &other) {
        return other.id != viewport.id &&
               other.committed_space_id == viewport.committed_space_id &&
               (other.focused ||
                other.last_focus_rank > viewport.last_focus_rank ||
                (other.last_focus_rank == viewport.last_focus_rank &&
                 other.id.value() < viewport.id.value()));
      });
}

} // namespace

void SpaceHostBackend::PrepareSpaceForRebind(const SpaceId &space_id,
                                             const ProfileKey &profile_key,
                                             Callback callback) {
  PrepareSpace(space_id, profile_key, std::move(callback));
}

bool SpaceHostBackend::IsProfileRestoreCompleteForTesting(
    const ProfileKey &) const {
  return false;
}

std::string FavoriteBackend::SpaceFolderUuid(const SpaceId &, const ProfileKey &) {
  return {};
}

SavedSpaceLiveResolution FavoriteBackend::ResolveSavedSpaceLiveInstance(
    const SpaceId &, const SpaceId &, const ProfileKey &, const TabId &) {
  return {};
}

std::optional<SavedSpaceLiveMoveReceipt>
FavoriteBackend::MoveSavedLiveInstanceBetweenSpaces(const SpaceId &,
                                                    const SpaceId &,
                                                    const ProfileKey &,
                                                    const TabId &,
                                                    std::optional<size_t>) {
  return std::nullopt;
}

ExtensionTabMoveResolution
FavoriteBackend::ResolveExtensionTabMove(const SpaceId &, const SpaceId &,
                                         const ProfileKey &, const TabId &) {
  return {};
}

std::optional<SavedRowSpaceMoveReceipt>
FavoriteBackend::MoveSavedRowBetweenSpaces(const SpaceId &, const SpaceId &,
                                           const ProfileKey &, const TabId &,
                                           const std::string &,
                                           std::optional<size_t>) {
  return std::nullopt;
}

std::optional<SelectionTabMoveResolution>
FavoriteBackend::ResolveSelectionTabMove(const SpaceId&,
                                         const SpaceId&,
                                         const ProfileKey&,
                                         const SidebarTabTarget&,
                                         const std::optional<std::string>&) {
  return std::nullopt;
}

std::optional<ProfileTabMoveReceipt> FavoriteBackend::ReopenInProfile(
    const SpaceRecord&, const SpaceRecord&, const SelectionTabMoveResolution&) {
  return std::nullopt;
}

bool FavoriteBackend::UndoSavedSpaceLiveMove(const SavedSpaceLiveMoveReceipt&) {
  return false;
}

bool FavoriteBackend::UndoSavedRowMove(const SavedRowSpaceMoveReceipt &) {
  return false;
}

FavoriteLiveResolution
FavoriteBackend::ResolveFavoriteLiveInstance(const ProfileKey &,
                                             const TabId &) {
  return {};
}

void PresentationBackend::BeginModelMutationSuppression() {}

void PresentationBackend::EndModelMutationSuppression() {}

PresentationReplaceResult PresentationBackend::CreateSplitAtTarget(
    const ViewportId& viewport_id,
    HostHandle host,
    const ProfileKey& profile_key,
    const TabId& displayed_tab,
    const TabId& other_tab,
    std::optional<SplitSide> other_side,
    const std::vector<TabId>& excluded_tabs) {
  return CreateSplit(viewport_id, host, profile_key, displayed_tab, other_tab,
                     other_side, excluded_tabs);
}

PresentationReplaceResult PresentationBackend::CreateSplitWithTabs(
    const ViewportId& viewport_id,
    HostHandle host,
    const ProfileKey& profile_key,
    const TabId& anchor,
    const TabId& other,
    std::optional<SplitSide> side,
    const std::vector<TabId>& excluded) {
  return CreateSplit(viewport_id, host, profile_key, anchor, other, side,
                     excluded);
}

PresentationReplaceResult PresentationBackend::CreateSplitActivatingTarget(
    const ViewportId&,
    HostHandle,
    const ProfileKey&,
    const TabId&,
    const TabId&,
    std::optional<SplitSide>,
    const std::vector<TabId>&) {
  return {};
}

bool PresentationBackend::HasRoomForAnotherPane(const ViewportId&,
                                                HostHandle,
                                                const ProfileKey&,
                                                const DisplayedPresentation&) {
  return true;
}

bool PresentationBackend::IsTabLive(const ProfileKey&, const TabId&) {
  return true;
}

bool PresentationBackend::UndoCreatedSplit(
    HostHandle host,
    const ProfileKey& profile_key,
    const PresentationReplaceResult& result) {
  return result.displayed_split &&
         UnwindSplitEffect(host, profile_key, *result.displayed_split, {},
                           true);
}

PresentationReplaceResult PresentationBackend::InsertSplitPane(
    const ViewportId&, HostHandle, const ProfileKey&, const DisplayedSplit&,
    int, const TabId&, const std::vector<TabId>&) {
  return {};
}

bool PresentationBackend::UndoInsertSplitPane(
    const ViewportId&, HostHandle, const ProfileKey&, const DisplayedSplit&,
    const PresentationReplaceResult&) {
  return false;
}

void PresentationBackend::FailNextReplaceForTesting() {}

void PresentationBackend::FailNextReplaceAndDetachForTesting() {}

bool PeekBackend::ValidateAnchor(const PeekOpenIntent &) { return false; }

std::optional<PeekCreationReceipt> PeekBackend::Create(const PeekOpenIntent &,
                                                       uint64_t) {
  return std::nullopt;
}

bool PeekBackend::BeginNavigation(const PeekCreationReceipt &, const GURL &) {
  return false;
}

bool PeekBackend::ValidateOpening(const PeekRecord &) { return false; }

void PeekBackend::Retire(const PeekCreationReceipt &) {}

bool PeekBackend::Retire(const PeekRecord &) { return false; }

bool PeekBackend::Navigate(const PeekNavigationRequest &) { return false; }
std::optional<TabId> PeekBackend::OpenTabInSpaceHost(
    const HostHandle &, const ProfileKey &, const GURL &, bool) {
  return std::nullopt;
}
GURL PeekBackend::PeekRecoveryURL(const PeekRecord &) { return GURL(); }

bool RunPeekPromotionRollbackStages(
    base::OnceCallback<bool()> restore_ordinary,
    base::OnceCallback<bool()> restore_movement_and_selections,
    base::OnceCallback<bool()> restore_overlays) {
  return std::move(restore_ordinary).Run() &&
         std::move(restore_movement_and_selections).Run() &&
         std::move(restore_overlays).Run();
}

std::optional<std::vector<PeekPlacementEffectReceipt>>
PeekBackend::ApplyPlacements(const std::vector<PeekPlacementEffect> &effects) {
  return effects.empty()
             ? std::make_optional(std::vector<PeekPlacementEffectReceipt>{})
             : std::nullopt;
}

bool PeekBackend::RestorePlacements(
    const std::vector<PeekPlacementEffectReceipt> &receipts) {
  return receipts.empty();
}

std::optional<PeekPromotionReceipt>
PeekBackend::Promote(const PeekPromotionRequest &, const PeekRecord &) {
  return std::nullopt;
}

bool PeekBackend::UndoPromotion(const PeekPromotionReceipt &) { return false; }

PeekPromotionRecovery
PeekBackend::RecoverPromotion(const PeekPromotionReceipt &) {
  return PeekPromotionRecovery::kFailed;
}

void PeekBackend::RetirePromotedHost(const PeekPromotionReceipt &) {}

CatalogPersistOutcome WorkspaceProjectionSink::PersistCatalogMutation(
    const WorkspaceSnapshot&,
    const CatalogEdit&) {
  return CatalogPersistOutcome::kCommitted;
}

WorkspaceCoordinator::WorkspaceCoordinator(
    ProfileLoader &profile_loader, SpaceHostBackend &host_backend,
    FavoriteBackend &favorite_backend,
    PresentationBackend &presentation_backend, PeekBackend &peek_backend,
    WorkspaceProjectionSink &projection_sink)
    : profile_loader_(profile_loader), host_backend_(host_backend),
      favorite_backend_(favorite_backend),
      presentation_backend_(presentation_backend), peek_backend_(peek_backend),
      projection_sink_(projection_sink) {}

WorkspaceCoordinator::~WorkspaceCoordinator() = default;

void WorkspaceCoordinator::InitializeCatalog(std::vector<SpaceSeed> seeds,
                                             CatalogOrigin origin,
                                             StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceInitializeCatalog,
                         weak_factory_.GetWeakPtr(), std::move(seeds), origin,
                         std::move(callback)));
}

void WorkspaceCoordinator::AddSpaceForTesting(SpaceSeed seed, StatusCallback callback) {
  const SpaceId scope = seed.id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceAddSpaceForTesting,
                         weak_factory_.GetWeakPtr(), std::move(seed),
                         std::move(callback)),
          scope);
}

void WorkspaceCoordinator::AddSpaceForTesting(SpaceId space_id, ProfileKey profile_key,
                                    StatusCallback callback) {
  AddSpaceForTesting(SpaceSeed{std::move(space_id), std::move(profile_key)},
           std::move(callback));
}

void WorkspaceCoordinator::CreateDetachedSpace(SpaceSeed seed,
                                               StatusCallback callback) {
  const SpaceId scope = seed.id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCreateDetachedSpace,
                         weak_factory_.GetWeakPtr(), std::move(seed),
                         std::move(callback)),
          scope);
}

void WorkspaceCoordinator::CreateSpaceForViewport(
    ViewportId viewport_id, uint64_t client_generation, SpaceSeed seed,
    CreateSpaceCallback callback) {
  const ViewportId viewport_scope = viewport_id;
  const SpaceId space_scope = seed.id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCreateSpaceForViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         client_generation, std::move(seed),
                         std::move(callback)),
          space_scope, viewport_scope);
}

void WorkspaceCoordinator::CancelCreateSpaceForViewport(
    ViewportId viewport_id, uint64_t client_generation) {
  const ViewportId scope = viewport_id;
  Enqueue(
      base::BindOnce(&WorkspaceCoordinator::ReduceCancelCreateSpaceForViewport,
                     weak_factory_.GetWeakPtr(), std::move(viewport_id),
                     client_generation),
      std::nullopt, scope);
}

void WorkspaceCoordinator::OpenEphemeralViewport(
    ViewportId viewport_id, SpaceId space_id, ProfileKey profile_key,
    HostHandle host, std::optional<TabId> target_tab, StatusCallback callback) {
  const ViewportId viewport_scope = viewport_id;
  const SpaceId space_scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceOpenEphemeralViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(space_id), std::move(profile_key), host,
                         std::move(target_tab), std::move(callback)),
          space_scope, viewport_scope);
}

void WorkspaceCoordinator::RemoveSpace(SpaceId space_id,
                                       StatusCallback callback,
                                       uint64_t delivery) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRemoveSpace,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(callback), delivery),
          scope);
}

void WorkspaceCoordinator::RebindSpaceProfile(SpaceId space_id,
                                              ProfileKey profile_key,
                                              RebindCallback callback,
                                              uint64_t delivery) {
  const SpaceId scope = space_id;
  // The implementation has one pending rebind state machine, but that does
  // not require pausing unrelated commands. Serialize only another rebind.
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRebindSpaceProfile,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(profile_key), std::move(callback), delivery),
          scope, std::nullopt, /*serialize_rebind=*/true);
}

void WorkspaceCoordinator::RenameSpace(SpaceId space_id, std::string name,
                                       StatusCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRenameSpace,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(name), std::move(callback)),
          scope);
}

void WorkspaceCoordinator::SetSpaceIcon(SpaceId space_id, std::string icon,
                                        StatusCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetSpaceIcon,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(icon), std::move(callback)),
          scope);
}

void WorkspaceCoordinator::SetSpaceTheme(SpaceId space_id,
                                         std::vector<std::string> colors,
                                         double grain, int appearance,
                                         double translucency,
                                         StatusCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetSpaceTheme,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(colors), grain, appearance, translucency,
                         std::move(callback)),
          scope);
}

void WorkspaceCoordinator::ReorderSpace(SpaceId space_id, size_t to_index,
                                        StatusCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceReorderSpace,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         to_index, std::move(callback)),
          scope);
}

void WorkspaceCoordinator::ReorderSpaceBefore(SpaceId space_id,
                                              std::optional<SpaceId> before,
                                              StatusCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceReorderSpaceBefore,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(before), std::move(callback)),
          scope);
}

void WorkspaceCoordinator::BindHost(SpaceId space_id, ProfileKey profile_key,
                                    HostHandle host, StatusCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceBindHost,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(profile_key), host, std::move(callback)),
          scope);
}

void WorkspaceCoordinator::UnbindHost(SpaceId space_id,
                                      HostHandle expected_host,
                                      StatusCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceUnbindHost,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         expected_host, std::move(callback)),
          scope);
}

void WorkspaceCoordinator::EnsureSpaceHost(SpaceId space_id,
                                           EnsureSpaceHostCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceEnsureSpaceHost,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(callback)),
          scope);
}

void WorkspaceCoordinator::RegisterViewport(ViewportId viewport_id,
                                            StatusCallback callback,
                                            bool sealed_ephemeral) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRegisterViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         sealed_ephemeral, std::move(callback)),
          std::nullopt, scope);
}

// A viewport's logical identity and claims stay put. Only its physical
// endpoint changes. Run synchronously or decline before touching a pane:
// the adapter's receipts describe live native windows on this UI task.
bool WorkspaceCoordinator::TryReplaceViewportShells(
    const std::vector<ViewportId>& ids,
    base::FunctionRef<bool()> exchange,
    base::FunctionRef<bool()> verify) {
  if (dispatching_ || pending_rebind_) {
    return false;
  }
  for (const auto& id : ids) {
    const auto* viewport = state_.FindViewport(id);
    if (!viewport || viewport->sealed_ephemeral ||
        viewport->native_presentation_verification !=
            NativePresentationVerification::kVerified) {
      return false;
    }
  }
  dispatching_ = true;
  presentation_backend_->BeginModelMutationSuppression();
  const bool committed = [&] {
    auto parked = ParkPeekOverlays(ids);
    if (!parked) {
      return false;
    }
    // No reducer can run until this operation completes. The unchanged
    // authority is the exact undo receipt, including split order and pane.
    auto replay = [&](const ViewportId& id) {
      const auto* space = state_.CommittedSpace(id);
      return RestorePresentationReceipt(
          id, space ? space->host : std::nullopt,
          space ? space->profile_key : ProfileKey(),
          state_.FindViewport(id)->displayed);
    };
    size_t detached = 0;
    bool complete = true;
    for (const auto& id : ids) {
      ++detached;
      if (!presentation_backend_->Detach(id)) {
        complete = false;
        break;
      }
    }
    if (complete && exchange()) {
      if (std::ranges::all_of(ids, replay)) {
        if (auto attached = AttachPeekOverlaysForCandidate(state_, ids)) {
          if (verify()) {
            return true;
          }
          if (!peek_backend_->RestorePlacements(*attached)) {
            LOG(ERROR) << "Could not park the retiring candidate's Peeks";
          }
        }
      }
      for (const auto& id : ids) {
        if (!presentation_backend_->Detach(id)) {
          LOG(ERROR) << "Could not detach retiring candidate " << id.value();
        }
      }
      if (!exchange()) {
        LOG(ERROR) << "A viewport disappeared during shell replacement";
      }
    }
    for (size_t i = 0; i < detached; ++i) {
      if (!replay(ids[i])) {
        DegradeViewportToLanding(ids[i], "shell replacement rollback");
      }
    }
    RestoreParkedPeeksOrDegrade(*parked);
    PublishIfChanged();
    return false;
  }();
  presentation_backend_->EndModelMutationSuppression();
  dispatching_ = false;
  DrainQueue();
  return committed;
}

void WorkspaceCoordinator::UnregisterViewport(ViewportId viewport_id,
                                              StatusCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceUnregisterViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::SetFocusedViewport(ViewportId viewport_id,
                                              StatusCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetFocusedViewport,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::ClearFocusedViewport(ViewportId expected_viewport_id,
                                                StatusCallback callback) {
  const ViewportId scope = expected_viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceClearFocusedViewport,
                         weak_factory_.GetWeakPtr(),
                         std::move(expected_viewport_id), std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::SelectStartupSpace(ViewportId viewport_id,
                                              SpaceId target_space_id,
                                              SelectionCallback callback) {
  const ViewportId viewport_scope = viewport_id;
  const SpaceId space_scope = target_space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSelectStartupSpace,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target_space_id), std::move(callback)),
          space_scope, viewport_scope);
}

void WorkspaceCoordinator::SelectSpace(ViewportId viewport_id,
                                       SpaceId target_space_id,
                                       SelectionCallback callback) {
  const ViewportId viewport_scope = viewport_id;
  const SpaceId space_scope = target_space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSelectSpace,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target_space_id), std::move(callback)),
          space_scope, viewport_scope);
}

void WorkspaceCoordinator::SelectTab(ViewportId viewport_id, TabTarget target,
                                     TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSelectTab,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target), std::move(callback)),
          std::nullopt, scope);
}

std::optional<TabSelectionOutcome>
WorkspaceCoordinator::TrySelectTabSynchronously(ViewportId viewport_id,
                                                TabTarget target) {
  if (dispatching_ || (pending_rebind_ &&
                       IsBlockedByPendingRebind(std::nullopt, viewport_id))) {
    return std::nullopt;
  }
  std::optional<TabSelectionOutcome> outcome;
  SelectTab(std::move(viewport_id), std::move(target),
            base::BindOnce([](std::optional<TabSelectionOutcome> *result,
                              TabSelectionOutcome value) { *result = value; },
                           &outcome));
  return outcome;
}

void WorkspaceCoordinator::CreateSplit(ViewportId viewport_id, TabTarget target,
                                       TabSelectionCallback callback,
                                       std::optional<SplitSide> side,
                                       bool place_at_target) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCreateSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target), side, std::move(callback),
                         std::nullopt, place_at_target,
                         /*target_active=*/false),
          std::nullopt, scope);
}

void WorkspaceCoordinator::PresentPagePopup(ViewportId viewport_id,
                                            TabTarget opener, TabId popup,
                                            bool may_split,
                                            TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReducePresentPagePopup,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(opener), std::move(popup), may_split,
                         std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::CreateSplitWithTabs(ViewportId viewport_id,
                                               TabTarget first,
                                               TabTarget second) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCreateSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(second), std::nullopt,
                         TabSelectionCallback(), std::move(first),
                         /*place_at_target=*/false, /*target_active=*/false),
          std::nullopt, scope);
}

void WorkspaceCoordinator::CloseSplit(ViewportId viewport_id, TabTarget target,
                                      TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCloseSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target), std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::SetSplitRatio(ViewportId viewport_id,
                                         TabTarget target, double ratio,
                                         TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetSplitRatio,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target), ratio, std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::SwapSplit(ViewportId viewport_id, TabTarget target,
                                     TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSwapSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target), std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::OpenUrlInSplit(ViewportId viewport_id,
                                          TabTarget anchor, std::string url,
                                          SplitSide side,
                                          TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceOpenUrlInSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(anchor), std::move(url), side,
                         /*opened_active=*/true, std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::SetSplitLayout(ViewportId viewport_id,
                                          TabTarget target, SplitLayout layout,
                                          TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetSplitLayout,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target), layout, std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::ReplaceSplitPane(ViewportId viewport_id,
                                            TabTarget target,
                                            TabTarget replacement,
                                            bool replacement_active,
                                            TabSelectionCallback callback,
                                            std::optional<SplitSide> insert_side) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceReplaceSplitPane,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target), std::move(replacement),
                         replacement_active, std::move(callback), insert_side),
          std::nullopt, scope);
}

void WorkspaceCoordinator::OpenUrlReplacingOtherPane(
    ViewportId viewport_id, TabTarget source, std::string url,
    TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceOpenUrlReplacingOtherPane,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(source), std::move(url),
                         std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::PresentSavedSplit(ViewportId viewport_id,
                                             ProfileKey profile_key,
                                             SavedSplitPresentation saved,
                                             TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReducePresentSavedSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(profile_key), std::move(saved),
                         std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::RefreshPresentation(ViewportId viewport_id,
                                               RefreshCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRefreshPresentation,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::SwitchContentEngine(ViewportId viewport_id,
                                               TabId tab_id,
                                               ContentEngineEffect effect,
                                               RefreshCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSwitchContentEngine,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(tab_id), std::move(effect),
                         std::move(callback)),
          std::nullopt, scope);
}

// Favorite commands are scoped by their profile as well as their space: the
// demotion target is the space of whichever viewport displays the instance
// (DemotionTargetSpace), which may be a same-profile space mid-rebind whose
// host is about to retire.
void WorkspaceCoordinator::SetFavorite(
    SavedTarget target, TabId tab_id, bool favorite,
    FavoriteMutationCallback callback, std::optional<SavedId> before) {
  // Keep the sibling identity through queuing and live-host movement. Only
  // the bookmark model can resolve its index when the move commits.
  std::optional<SavedRowPlacement> placement;
  if (before) {
    placement.emplace().before_saved_id = before->value();
  }
  const SpaceId scope = target.space_id;
  const ProfileKey profile_scope = target.profile_key;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetFavorite,
                         weak_factory_.GetWeakPtr(), std::move(target),
                         std::move(tab_id), favorite, std::move(placement),
                         std::move(callback)),
          scope, std::nullopt, /*serialize_rebind=*/false, std::nullopt,
          profile_scope);
}

void WorkspaceCoordinator::MoveFavoriteToFolder(
    SavedTarget target, TabId tab_id, SavedRowPlacement placement,
    FavoriteMutationCallback callback) {
  const SpaceId scope = target.space_id;
  const ProfileKey profile_scope = target.profile_key;
  Enqueue(base::BindOnce(
              &WorkspaceCoordinator::ReduceSetFavorite,
              weak_factory_.GetWeakPtr(), std::move(target), std::move(tab_id),
              /*favorite=*/false, std::make_optional(std::move(placement)),
              std::move(callback)),
          scope, std::nullopt, /*serialize_rebind=*/false, std::nullopt,
          profile_scope);
}

void WorkspaceCoordinator::RemoveSavedRow(SavedTarget target, TabId tab_id,
                                          FavoriteMutationCallback callback) {
  const SpaceId scope = target.space_id;
  const ProfileKey profile_scope = target.profile_key;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRemoveSavedRow,
                         weak_factory_.GetWeakPtr(), std::move(target),
                         std::move(tab_id), std::move(callback)),
          scope, std::nullopt, /*serialize_rebind=*/false, std::nullopt,
          profile_scope);
}

void WorkspaceCoordinator::ReconcileExternalSavedRowMove(
    SpaceId source_space_id, SpaceId target_space_id, TabId tab_id,
    ExternalSavedRowMoveCallback callback) {
  const SpaceId source_scope = source_space_id;
  const SpaceId target_scope = target_space_id;
  Enqueue(
      base::BindOnce(&WorkspaceCoordinator::ReduceReconcileExternalSavedRowMove,
                     weak_factory_.GetWeakPtr(), std::move(source_space_id),
                     std::move(target_space_id), std::move(tab_id),
                     std::nullopt, std::move(callback)),
      source_scope, std::nullopt, /*serialize_rebind=*/false, target_scope);
}

void WorkspaceCoordinator::MoveTabSelection(ViewportId viewport_id,
                                            SpaceId source,
                                            SpaceId destination,
                                            std::vector<SidebarTabTarget> rows,
                                            std::optional<workspace::OverviewPlacement> overview) {
  const ViewportId viewport_scope = viewport_id;
  const SpaceId source_scope = source;
  const SpaceId destination_scope = destination;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceMoveTabSelection,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(source), std::move(destination),
                         std::move(rows), overview),
          source_scope, viewport_scope, /*serialize_rebind=*/false,
          destination_scope);
}

std::optional<ExternalSavedRowMoveOutcome>
WorkspaceCoordinator::TryMoveTabBetweenSpacesSynchronously(
    SpaceId source_space_id, SpaceId target_space_id, TabId tab_id,
    std::optional<size_t> target_index) {
  if (dispatching_ || pending_rebind_) {
    return std::nullopt;
  }
  std::optional<ExternalSavedRowMoveOutcome> outcome;
  const SpaceId source_scope = source_space_id;
  const SpaceId target_scope = target_space_id;
  Enqueue(base::BindOnce(
              &WorkspaceCoordinator::ReduceMoveTabBetweenSpaces,
              weak_factory_.GetWeakPtr(), std::move(source_space_id),
              std::move(target_space_id), std::move(tab_id), target_index,
              base::BindOnce(
                  [](std::optional<ExternalSavedRowMoveOutcome> *result,
                     ExternalSavedRowMoveOutcome value) { *result = value; },
                  &outcome)),
          source_scope, std::nullopt, /*serialize_rebind=*/false, target_scope);
  return outcome;
}

void WorkspaceCoordinator::DemoteFavoriteInstance(
    ProfileKey profile_key, TabId tab_id, FavoriteMutationCallback callback) {
  const ProfileKey profile_scope = profile_key;
  EnqueueProfileScoped(
      base::BindOnce(
          &WorkspaceCoordinator::ReduceDemoteFavoriteInstance,
          weak_factory_.GetWeakPtr(), std::move(profile_key), std::move(tab_id),
          std::move(callback)),
      profile_scope);
}

void WorkspaceCoordinator::DemoteFavoriteInstances(
    ProfileKey profile_key, std::vector<TabId> tab_ids,
    FavoriteMutationCallback callback) {
  const ProfileKey profile_scope = profile_key;
  EnqueueProfileScoped(
      base::BindOnce(
          &WorkspaceCoordinator::ReduceDemoteFavoriteInstances,
          weak_factory_.GetWeakPtr(), std::move(profile_key),
          std::move(tab_ids), std::move(callback)),
      profile_scope);
}

void WorkspaceCoordinator::FollowOutsideFavoriteWrites(
    ProfileKey profile_key, std::vector<OutsideFavoriteWrite> writes,
    OutsideFavoriteWriteCallback callback) {
  const ProfileKey profile_scope = profile_key;
  EnqueueProfileScoped(
      base::BindOnce(&WorkspaceCoordinator::ReduceFollowOutsideFavoriteWrites,
                     weak_factory_.GetWeakPtr(), std::move(profile_key),
                     std::move(writes), std::move(callback)),
      profile_scope);
}

void WorkspaceCoordinator::OpenPeek(PeekOpenIntent intent,
                                    PeekOpenCallback callback) {
  const ViewportId viewport_scope = intent.source_viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceOpenPeek,
                         weak_factory_.GetWeakPtr(), std::move(intent),
                         std::move(callback)),
          std::nullopt, viewport_scope);
}

bool WorkspaceCoordinator::TryOpenPeekNow(PeekOpenIntent intent) {
  if (dispatching_ || !queue_.empty() || pending_rebind_) {
    return false;
  }
  std::optional<PeekOpenOutcome> outcome;
  OpenPeek(std::move(intent),
           base::BindOnce([](std::optional<PeekOpenOutcome> *out,
                             PeekOpenOutcome value) { *out = value; },
                          &outcome));
  CHECK(outcome.has_value());
  return *outcome == PeekOpenOutcome::kOpened;
}

void WorkspaceCoordinator::NavigatePeek(PeekNavigationRequest request) {
  const ViewportId viewport_scope = request.target.source_viewport_id;
  if (viewport_scope.value().empty()) {
    // A stale Peek has no viewport left; its link is scoped by its profile.
    const ProfileKey profile_scope = request.target.profile_key;
    EnqueueProfileScoped(base::BindOnce(&WorkspaceCoordinator::ReduceNavigatePeek,
                                        weak_factory_.GetWeakPtr(),
                                        std::move(request)),
                         profile_scope);
    return;
  }
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceNavigatePeek,
                         weak_factory_.GetWeakPtr(), std::move(request)),
          std::nullopt, viewport_scope);
}

void WorkspaceCoordinator::CompletePeekOpening(PeekTarget target,
                                               PeekResponseDecision decision) {
  const ProfileKey profile_scope = target.profile_key;
  EnqueueProfileScoped(
      base::BindOnce(&WorkspaceCoordinator::ReduceCompletePeekOpening,
                     weak_factory_.GetWeakPtr(), std::move(target), decision),
      profile_scope);
}

void WorkspaceCoordinator::DismissPeek(PeekCommandTarget target,
                                       PeekCommandCallback callback) {
  const ViewportId viewport_scope = target.source_viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceDismissPeek,
                         weak_factory_.GetWeakPtr(), std::move(target),
                         std::move(callback)),
          std::nullopt, viewport_scope);
}

void WorkspaceCoordinator::PromotePeek(PeekCommandTarget target,
                                       PeekCommandCallback callback) {
  const ViewportId viewport_scope = target.source_viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReducePromotePeek,
                         weak_factory_.GetWeakPtr(), std::move(target),
                         std::move(callback)),
          std::nullopt, viewport_scope);
}

void WorkspaceCoordinator::PromotePeekToSplit(PeekCommandTarget target,
                                              std::string anchor_url,
                                              PeekCommandCallback callback) {
  const ViewportId viewport_scope = target.source_viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReducePromotePeekToSplit,
                         weak_factory_.GetWeakPtr(), std::move(target),
                         std::move(anchor_url), std::move(callback)),
          std::nullopt, viewport_scope);
}

void WorkspaceCoordinator::OnPeekResourceLost(PeekTarget target) {
  const ProfileKey profile_scope = target.profile_key;
  EnqueueProfileScoped(
      base::BindOnce(&WorkspaceCoordinator::ReducePeekResourceLost,
                     weak_factory_.GetWeakPtr(), std::move(target)),
      profile_scope);
}

void WorkspaceCoordinator::RetirePeeksForProfile(ProfileKey profile_key) {
  const ProfileKey scope = profile_key;
  EnqueueProfileScoped(
      base::BindOnce(&WorkspaceCoordinator::ReduceRetirePeeksForProfile,
                     weak_factory_.GetWeakPtr(), std::move(profile_key)),
      scope);
}

void WorkspaceCoordinator::Enqueue(base::OnceClosure operation,
                                   std::optional<SpaceId> space_id,
                                   std::optional<ViewportId> viewport_id,
                                   bool serialize_rebind,
                                   std::optional<SpaceId> secondary_space_id,
                                   std::optional<ProfileKey> profile_key) {
  QueuedOperation queued{std::move(operation),          std::move(space_id),
                         std::move(viewport_id),        serialize_rebind,
                         std::move(secondary_space_id), std::move(profile_key)};
  if (pending_rebind_ && (serialize_rebind ||
                          IsBlockedByPendingRebind(
                              queued.space_id, queued.viewport_id,
                              queued.secondary_space_id, queued.profile_key))) {
    rebind_scoped_queue_.push_back(std::move(queued));
    return;
  }
  queue_.push_back(std::move(queued));
  DrainQueue();
}

void WorkspaceCoordinator::EnqueueProfileScoped(base::OnceClosure operation,
                                                ProfileKey profile_key) {
  QueuedOperation queued{
      std::move(operation),       std::nullopt, std::nullopt,
      /*serialize_rebind=*/false, std::nullopt, std::move(profile_key)};
  if (pending_rebind_ &&
      IsBlockedByPendingRebind(queued.space_id, queued.viewport_id,
                               queued.secondary_space_id, queued.profile_key)) {
    rebind_scoped_queue_.push_back(std::move(queued));
    return;
  }
  queue_.push_back(std::move(queued));
  DrainQueue();
}

void WorkspaceCoordinator::DrainQueue() {
  if (dispatching_) {
    return;
  }
  dispatching_ = true;
  while (!queue_.empty()) {
    QueuedOperation next = std::move(queue_.front());
    queue_.pop_front();
    // A prior queued operation may have started an async rebind. Reclassify
    // every later entry against that new scoped barrier instead of releasing
    // a stale batch captured under the previous transaction.
    if (pending_rebind_ &&
        (next.serialize_rebind ||
         IsBlockedByPendingRebind(next.space_id, next.viewport_id,
                                  next.secondary_space_id, next.profile_key))) {
      rebind_scoped_queue_.push_back(std::move(next));
      continue;
    }
    std::move(next.operation).Run();
  }
  dispatching_ = false;
}

bool WorkspaceCoordinator::IsBlockedByPendingRebind(
    const std::optional<SpaceId> &space_id,
    const std::optional<ViewportId> &viewport_id,
    const std::optional<SpaceId> &secondary_space_id,
    const std::optional<ProfileKey> &profile_key) const {
  if (!pending_rebind_) {
    return false;
  }
  if (space_id && *space_id == pending_rebind_->space_id) {
    return true;
  }
  if (secondary_space_id && *secondary_space_id == pending_rebind_->space_id) {
    return true;
  }
  if (profile_key && *profile_key == pending_rebind_->old_profile_key) {
    return true;
  }
  return viewport_id && std::ranges::contains(
                            pending_rebind_->affected_viewports, *viewport_id);
}

bool WorkspaceCoordinator::CanEditHostNow(
    const std::optional<SpaceId> &space_id,
    const ProfileKey &profile_key) const {
  return !dispatching_ && !IsBlockedByPendingRebind(space_id, std::nullopt,
                                                    std::nullopt, profile_key);
}

void WorkspaceCoordinator::ResumeRebindScopedQueue() {
  while (!rebind_scoped_queue_.empty()) {
    queue_.push_back(std::move(rebind_scoped_queue_.front()));
    rebind_scoped_queue_.pop_front();
  }
}

void WorkspaceCoordinator::ReduceInitializeCatalog(std::vector<SpaceSeed> seeds,
                                                   CatalogOrigin origin,
                                                   StatusCallback callback) {
  WorkspaceState candidate(state_);
  Status status = candidate.InitializeCatalog(std::move(seeds));
  // A minted catalog has no copy on disk. Leaving it to the write-behind
  // projection let a crash before the deferred flush lose it, and the next
  // launch minted a different Personal space.
  if (status == Status::kOk && origin == CatalogOrigin::kMinted &&
      projection_sink_->PersistCatalogMutation(candidate.Snapshot(),
                                               {CatalogEdit::kSeed, {}}) !=
          CatalogPersistOutcome::kCommitted) {
    status = Status::kPersistenceFailed;
  }
  if (status == Status::kOk) {
    state_ = std::move(candidate);
    PublishIfChanged();
  }
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceAddSpaceForTesting(SpaceSeed seed,
                                          StatusCallback callback) {
  const bool profile_exists = profile_loader_->Exists(seed.profile_key);
  const CatalogEdit edit{CatalogEdit::kCreate, seed.id};
  RunCatalogMutation(edit,
                     base::BindOnce(
                         [](SpaceSeed seed, bool profile_exists,
                            WorkspaceState& candidate) {
                           return candidate.AddSpaceForTesting(std::move(seed),
                                                     profile_exists);
                         },
                         std::move(seed), profile_exists),
                     std::move(callback));
}

void WorkspaceCoordinator::ReduceCreateDetachedSpace(SpaceSeed seed,
                                                     StatusCallback callback) {
  const bool profile_exists = profile_loader_->Exists(seed.profile_key);
  const CatalogEdit edit{CatalogEdit::kCreate, seed.id};
  RunCatalogMutation(edit,
                     base::BindOnce(
                         [](SpaceSeed seed, bool profile_exists,
                            WorkspaceState& candidate) {
                           return candidate.CreateDetachedSpace(
                               std::move(seed), profile_exists);
                         },
                         std::move(seed), profile_exists),
                     std::move(callback));
}

void WorkspaceCoordinator::InstallSpace(SpaceSeed seed,
                                        std::optional<SpaceId> before,
                                        uint64_t request,
                                        StatusCallback callback) {
  const SpaceId scope = seed.id;
  Enqueue(
      base::BindOnce(
          [](WorkspaceCoordinator* self, SpaceSeed seed,
             std::optional<SpaceId> before, uint64_t request,
             StatusCallback callback) {
            if (!request || !self->profile_loader_->Exists(seed.profile_key)) {
              std::move(callback).Run(Status::kInvalidArgument);
              return;
            }
            const CatalogEdit edit{CatalogEdit::kInstall, seed.id, request};
            self->RunCatalogMutation(
                edit,
                base::BindOnce(
                    [](SpaceSeed seed, std::optional<SpaceId> before,
                       WorkspaceState& candidate) {
                      return candidate.InstallSpace(std::move(seed),
                                                    std::move(before));
                    },
                    std::move(seed), std::move(before)),
                std::move(callback));
          },
          base::Unretained(this), std::move(seed), std::move(before), request,
          std::move(callback)),
      scope);
}

void WorkspaceCoordinator::RunCatalogMutation(
    CatalogEdit edit,
    base::OnceCallback<Status(WorkspaceState&)> reduce,
    StatusCallback callback) {
  WorkspaceState candidate(state_);
  Status status = std::move(reduce).Run(candidate);
  // An Ok reduction that changed nothing (no revision bump) has nothing to
  // persist.
  if (status == Status::kOk && candidate.revision() != state_.revision() &&
      projection_sink_->PersistCatalogMutation(candidate.Snapshot(), edit) !=
          CatalogPersistOutcome::kCommitted) {
    status = Status::kPersistenceFailed;
  }
  if (status == Status::kOk) {
    state_ = std::move(candidate);
    PublishIfChanged();
  }
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceCreateSpaceForViewport(
    ViewportId viewport_id, uint64_t client_generation, SpaceSeed seed,
    CreateSpaceCallback callback) {
  const bool profile_exists = profile_loader_->Exists(seed.profile_key);
  const bool hostile_seed_valid =
      client_generation != 0 &&
      state_.ValidateCreateSpaceForViewport(seed, profile_exists, viewport_id,
                                            std::nullopt) == Status::kOk;
  const bool viewport_already_submitting =
      std::ranges::any_of(pending_creates_, [&](const auto &entry) {
        return entry.second.viewport_id == viewport_id;
      });
  if (!hostile_seed_valid || viewport_already_submitting) {
    if (callback) {
      std::move(callback).Run(CreateSpaceOutcome::kInvalidRequest);
    }
    return;
  }
  const uint64_t operation_generation = ++next_create_generation_;
  pending_creates_.emplace(operation_generation,
                           PendingCreate{operation_generation,
                                         client_generation,
                                         std::move(viewport_id),
                                         std::move(seed), std::move(callback)});
  const ProfileKey profile_key =
      pending_creates_.at(operation_generation).seed.profile_key;
  const SpaceId space_scope = pending_creates_.at(operation_generation).seed.id;
  const ViewportId viewport_scope =
      pending_creates_.at(operation_generation).viewport_id;
  profile_loader_->Load(
      profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator,
             uint64_t operation_generation, SpaceId space_scope,
             ViewportId viewport_scope, bool success) {
            if (coordinator) {
              coordinator->Enqueue(
                  base::BindOnce(&WorkspaceCoordinator::OnCreateProfileLoaded,
                                 coordinator, operation_generation, success),
                  std::move(space_scope), std::move(viewport_scope));
            }
          },
          weak_factory_.GetWeakPtr(), operation_generation,
          std::move(space_scope), std::move(viewport_scope)));
}

void WorkspaceCoordinator::ReduceCancelCreateSpaceForViewport(
    ViewportId viewport_id, uint64_t client_generation) {
  auto found = std::ranges::find_if(pending_creates_, [&](const auto &entry) {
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

  PendingCreate &request = found->second;
  const ViewportId viewport_id = request.viewport_id;
  const bool profile_still_exists =
      profile_loader_->Exists(request.seed.profile_key);
  if (state_.ValidateCreateSpaceForViewport(request.seed, profile_still_exists,
                                            viewport_id,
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
  const ViewportRecord *old_viewport = state_.FindViewport(viewport_id);
  const std::optional<HostHandle> old_host =
      HostForCommittedViewport(viewport_id);
  const SpaceRecord *old_space =
      old_viewport && old_viewport->committed_space_id
          ? state_.FindSpace(*old_viewport->committed_space_id)
          : nullptr;
  const ProfileKey old_profile =
      old_space ? old_space->profile_key : ProfileKey();
  const std::optional<DisplayedPresentation> old_presentation =
      old_viewport ? old_viewport->displayed : std::nullopt;
  const PresentationReplaceResult prepared = presentation_backend_->Replace(
      viewport_id, old_host, std::nullopt, request.seed.profile_key,
      std::nullopt, /*require_target=*/false,
      TabsDisplayedByOtherViewports(viewport_id, request.seed.profile_key));
  if (!prepared.success || prepared.displayed_tab || prepared.displayed_split) {
    CreateSpaceCallback callback = std::move(request.callback);
    pending_creates_.erase(found);
    bool rollback_failed = !prepared.success && !prepared.previous_restored;
    if (prepared.success &&
        (prepared.displayed_tab || prepared.displayed_split)) {
      // Landing was the only acceptable preparation receipt. If a backend
      // violates that contract, explicitly invert the native effect before
      // returning; no candidate catalog row has been inserted yet.
      rollback_failed = !RestorePresentationReceipt(
          viewport_id, old_host, old_profile, old_presentation);
    }
    if (rollback_failed) {
      DegradeViewportToLanding(viewport_id,
                               "create-space presentation rollback failed");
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

  // Persistence is a checked effect inside the create transaction, not a
  // write-behind hope. Build the exact candidate off-authority, persist it,
  // and only then replace WorkspaceState. A failed receipt inverts the
  // already-prepared native Landing before any catalog fact is published.
  WorkspaceState candidate(state_);
  const Status committed = candidate.CreateSpaceForViewport(
      request.seed, /*profile_exists=*/true, viewport_id, std::nullopt);
  const CatalogPersistOutcome persist_outcome =
      committed == Status::kOk
          ? projection_sink_->PersistCatalogMutation(
                candidate.Snapshot(), {CatalogEdit::kCreate, request.seed.id})
          : CatalogPersistOutcome::kWriteFailed;
  const bool persisted = committed == Status::kOk &&
                         persist_outcome == CatalogPersistOutcome::kCommitted;
  CreateSpaceCallback callback = std::move(request.callback);
  pending_creates_.erase(found);
  if (persisted) {
    state_ = std::move(candidate);
    // Clear the exact matching GPUI generation before the active-space
    // projection arrives; then publish the one authoritative revision.
    if (callback) {
      std::move(callback).Run(CreateSpaceOutcome::kCommitted);
    }
    presentation_backend_->Focus(viewport_id);
    PublishIfChanged();
    return;
  }

  // Exact inverse for either candidate rejection or failed durable receipt. The
  // serialized prevalidation makes candidate rejection defensive; an unwritable
  // catalog is an expected effect failure.
  if (!RestorePresentationReceipt(viewport_id, old_host, old_profile,
                                  old_presentation)) {
    DegradeViewportToLanding(viewport_id,
                             "create-space persistence rollback failed");
    // Safety publication only: the rejected candidate never enters
    // authority, but the old claim must be released when its native receipt
    // can no longer be replayed.
    PublishIfChanged();
  }
  if (callback) {
    // Carry the refusal class through: an unparseable catalog is not a disk
    // problem and must not be reported as one.
    std::move(callback).Run(
        committed != Status::kOk ? CreateSpaceOutcome::kInvalidRequest
        : persist_outcome == CatalogPersistOutcome::kAuthorityUnestablished
            ? CreateSpaceOutcome::kCatalogUnreadable
            : CreateSpaceOutcome::kPersistenceFailed);
  }
}

void WorkspaceCoordinator::ReduceRenameSpace(SpaceId space_id, std::string name,
                                             StatusCallback callback) {
  const CatalogEdit edit{CatalogEdit::kUpdate, space_id};
  RunCatalogMutation(
      edit,
      base::BindOnce(
          [](SpaceId space_id, std::string name, WorkspaceState& candidate) {
            return candidate.RenameSpace(space_id, std::move(name));
          },
          std::move(space_id), std::move(name)),
      std::move(callback));
}

void WorkspaceCoordinator::ReduceSetSpaceIcon(SpaceId space_id,
                                              std::string icon,
                                              StatusCallback callback) {
  const CatalogEdit edit{CatalogEdit::kUpdate, space_id};
  RunCatalogMutation(
      edit,
      base::BindOnce(
          [](SpaceId space_id, std::string icon, WorkspaceState& candidate) {
            return candidate.SetSpaceIcon(space_id, std::move(icon));
          },
          std::move(space_id), std::move(icon)),
      std::move(callback));
}

void WorkspaceCoordinator::ReduceSetSpaceTheme(SpaceId space_id,
                                               std::vector<std::string> colors,
                                               double grain, int appearance,
                                               double translucency,
                                               StatusCallback callback) {
  const CatalogEdit edit{CatalogEdit::kUpdate, space_id};
  RunCatalogMutation(
      edit,
      base::BindOnce(
          [](SpaceId space_id, std::vector<std::string> colors, double grain,
             int appearance, double translucency, WorkspaceState& candidate) {
            return candidate.SetSpaceTheme(space_id, std::move(colors), grain,
                                           appearance, translucency);
          },
          std::move(space_id), std::move(colors), grain, appearance,
          translucency),
      std::move(callback));
}

void WorkspaceCoordinator::ReduceReorderSpace(SpaceId space_id, size_t to_index,
                                              StatusCallback callback) {
  const CatalogEdit edit{CatalogEdit::kMove, space_id};
  RunCatalogMutation(
      edit,
      base::BindOnce(
          [](SpaceId space_id, size_t to_index, WorkspaceState& candidate) {
            return candidate.ReorderSpace(space_id, to_index);
          },
          std::move(space_id), to_index),
      std::move(callback));
}

void WorkspaceCoordinator::ReduceReorderSpaceBefore(
    SpaceId space_id,
    std::optional<SpaceId> before,
    StatusCallback callback) {
  const CatalogEdit edit{CatalogEdit::kMove, space_id};
  RunCatalogMutation(edit,
                     base::BindOnce(
                         [](SpaceId space_id, std::optional<SpaceId> before,
                            WorkspaceState& candidate) {
                           return candidate.ReorderSpaceBefore(space_id,
                                                               before);
                         },
                         std::move(space_id), std::move(before)),
                     std::move(callback));
}

void WorkspaceCoordinator::ReduceRemoveSpace(SpaceId space_id,
                                             StatusCallback callback,
                                             uint64_t delivery) {
  // Refuse an unknown, ephemeral, or last durable space before loading
  // anything.
  WorkspaceState dry_run(state_);
  const Status validation = dry_run.RemoveSpace(space_id);
  if (validation != Status::kOk) {
    if (callback) {
      std::move(callback).Run(validation);
    }
    return;
  }
  // The space's saved folder lives in its profile's BookmarkModel; the
  // profile must be loaded for the transaction to remove it.
  const ProfileKey profile_key = state_.FindSpace(space_id)->profile_key;
  const SpaceId scope = space_id;
  profile_loader_->Load(
      profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator, SpaceId space_id,
             StatusCallback callback, uint64_t delivery, bool success) {
            if (!coordinator) {
              return;
            }
            const SpaceId scope = space_id;
            coordinator->Enqueue(
                base::BindOnce(
                    &WorkspaceCoordinator::OnRemoveSpaceProfileLoaded,
                    coordinator, std::move(space_id), std::move(callback),
                    success, delivery),
                scope);
          },
          weak_factory_.GetWeakPtr(), scope, std::move(callback), delivery));
}

void WorkspaceCoordinator::OnRemoveSpaceProfileLoaded(SpaceId space_id,
                                                      StatusCallback callback,
                                                      bool profile_loaded,
                                                      uint64_t delivery) {
  const SpaceRecord *space = state_.FindSpace(space_id);
  if (!space) {
    if (callback) {
      std::move(callback).Run(Status::kNotFound);
    }
    return;
  }
  const ProfileKey profile_key = space->profile_key;
  // A profile that no longer exists on disk took its BookmarkModel with it,
  // so there is no folder to remove. One that exists but failed to load
  // still holds the folder: refuse rather than orphan it.
  const bool remove_folder = profile_loaded;
  if (!profile_loaded && profile_loader_->Exists(profile_key)) {
    if (callback) {
      std::move(callback).Run(Status::kProfileLoadFailed);
    }
    return;
  }
  if (remove_folder &&
      !favorite_backend_->CanRemoveSpaceFolder(space_id, profile_key)) {
    if (callback) {
      std::move(callback).Run(Status::kPersistenceFailed);
    }
    return;
  }
  const std::optional<HostHandle> host = space->host;
  std::vector<ViewportId> affected_viewports;
  for (const ViewportRecord &viewport : state_.Snapshot().viewports) {
    if (viewport.committed_space_id == space_id) {
      affected_viewports.push_back(viewport.id);
    }
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays(affected_viewports);
  if (!parked) {
    if (callback) {
      std::move(callback).Run(Status::kPresentationFailed);
    }
    return;
  }
  // Catalog removal has no effect-dependent persisted fields. Validate and
  // durably write the exact deleted catalog before touching any ordinary
  // presentation or host. Peek overlays are parked first because detaching an
  // ordinary pane while its child overlay is attached would violate the
  // presenter's ownership receipt; a rejected write replays those exact Peek
  // receipts while the old ordinary panes remain intact.
  WorkspaceState durable_candidate(state_);
  Status status = durable_candidate.RemoveSpace(space_id);
  if (status == Status::kOk &&
      projection_sink_->PersistCatalogMutation(
          durable_candidate.Snapshot(),
          {CatalogEdit::kRemove, space_id, delivery, profile_key.value(),
           remove_folder ? favorite_backend_->SpaceFolderUuid(space_id, profile_key)
                         : std::string()}) !=
          CatalogPersistOutcome::kCommitted) {
    status = Status::kPersistenceFailed;
  }
  if (status != Status::kOk) {
    RestoreParkedPeeksOrDegrade(*parked);
    if (callback) {
      std::move(callback).Run(status);
    }
    return;
  }
  std::vector<RebindViewportReceipt> receipts =
      ReleaseSpacePresentations(space_id);
  std::vector<ViewportId> unverified;
  for (const RebindViewportReceipt &receipt : receipts) {
    if (!receipt.native_verified) {
      unverified.push_back(receipt.viewport_id);
    }
  }
  // The pre-persisted candidate and this live commit differ only in native
  // verification receipts, which are runtime-only and never serialized.
  status = state_.RemoveSpace(space_id, unverified);
  if (status == Status::kOk) {
    for (const RebindViewportReceipt &receipt : receipts) {
      if (receipt.native_verified) {
        MarkViewportNativeVerified(receipt.viewport_id);
      }
    }
    if (host) {
      if (unverified.empty()) {
        host_backend_->RetireHost(*host);
      } else {
        QuarantineHostUntilVerified(*host, unverified);
      }
    }
    // Preflighted above in this same task, so this cannot fail; if it ever
    // did, the orphan folder is inert data, never a second authority.
    if (remove_folder &&
        !favorite_backend_->RemoveSpaceFolder(space_id, profile_key)) {
      LOG(ERROR) << "tangent-diag: preflighted space folder removal failed "
                    "space="
                 << space_id.value();
    }
  }
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceRebindSpaceProfile(SpaceId space_id,
                                                    ProfileKey profile_key,
                                                    RebindCallback callback,
                                                    uint64_t delivery) {
  // Only the affected Space and viewport set are paused across asynchronous
  // profile/host preparation. Commands for unrelated windows continue through
  // the serialized reducer while this transaction owns its scoped domains.
  const Status validation =
      state_.ValidateRebindSpaceProfile(space_id, profile_key);
  const SpaceRecord *space = state_.FindSpace(space_id);
  if (validation != Status::kOk || !space || pending_rebind_ ||
      !profile_loader_->Exists(profile_key)) {
    if (callback) {
      RebindSpaceProfileResult result;
      result.status =
          validation != Status::kOk ? validation : Status::kInvalidArgument;
      std::move(callback).Run(std::move(result));
    }
    return;
  }
  if (space->profile_key == profile_key) {
    RebindSpaceProfileResult result;
    result.status = Status::kOk;
    result.outcome = RebindOutcome::kCommitted;
    result.profile_binding_committed = true;
    for (const ViewportRecord &viewport : state_.Snapshot().viewports) {
      if (viewport.committed_space_id == space_id ||
          (viewport.pending &&
           viewport.pending->token.target_space_id == space_id)) {
        result.affected_viewports.push_back(
            {viewport.id,
             viewport.committed_space_id == space_id &&
                 !viewport.displayed.has_value(),
             /*native_verified=*/true});
      }
    }
    if (callback) {
      std::move(callback).Run(std::move(result));
    }
    return;
  }

  PendingRebind request;
  request.delivery = delivery;
  request.generation = ++next_rebind_generation_;
  request.space_id = space_id;
  request.old_profile_key = space->profile_key;
  request.new_profile_key = profile_key;
  request.old_host = space->host;
  request.callback = std::move(callback);
  for (const ViewportRecord &viewport : state_.Snapshot().viewports) {
    if (viewport.committed_space_id == space_id ||
        (viewport.pending &&
         viewport.pending->token.target_space_id == space_id)) {
      request.affected_viewports.push_back(viewport.id);
      if (viewport.pending &&
          viewport.pending->token.target_space_id == space_id) {
        const SelectionToken token = viewport.pending->token;
        request.superseded_selections.push_back(token);
        FinishSelection(token, SelectionOutcome::kSuperseded);
      }
    }
  }
  const uint64_t generation = request.generation;
  const ProfileKey old_profile_key = request.old_profile_key;
  pending_rebind_ = std::move(request);
  // A rebind moves the space, saved folder included, and that folder lives in
  // the old profile's BookmarkModel: the old profile loads first. A deleted
  // profile is still loaded here (the catalog's pin outlives its deletion
  // until its spaces have moved), even though it no longer exists on disk.
  profile_loader_->Load(
      old_profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator,
             uint64_t generation, bool success) {
            if (coordinator) {
              coordinator->Enqueue(base::BindOnce(
                  &WorkspaceCoordinator::OnRebindSourceProfileLoaded,
                  coordinator, generation, success));
            }
          },
          weak_factory_.GetWeakPtr(), generation));
}

void WorkspaceCoordinator::OnRebindSourceProfileLoaded(uint64_t generation,
                                                       bool success) {
  if (!pending_rebind_ || pending_rebind_->generation != generation) {
    return;
  }
  if (!success) {
    // A profile that is neither loadable nor on disk took its BookmarkModel
    // with it: there is no folder to move. One that exists but failed to
    // load still holds the folder: refuse rather than orphan it.
    if (profile_loader_->Exists(pending_rebind_->old_profile_key)) {
      RebindSpaceProfileResult result;
      result.status = Status::kProfileLoadFailed;
      FinishRebind(generation, std::move(result));
      return;
    }
    pending_rebind_->move_saved_folder = false;
  }
  LoadRebindTargetProfile(generation);
}

void WorkspaceCoordinator::LoadRebindTargetProfile(uint64_t generation) {
  profile_loader_->Load(
      pending_rebind_->new_profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator,
             uint64_t generation, bool success) {
            if (coordinator) {
              coordinator->Enqueue(base::BindOnce(
                  &WorkspaceCoordinator::OnRebindProfileLoaded, coordinator,
                  generation, success));
            }
          },
          weak_factory_.GetWeakPtr(), generation));
}

void WorkspaceCoordinator::OnRebindProfileLoaded(uint64_t generation,
                                                 bool success) {
  if (!pending_rebind_ || pending_rebind_->generation != generation) {
    return;
  }
  if (!success) {
    RebindSpaceProfileResult result;
    result.status = Status::kProfileLoadFailed;
    FinishRebind(generation, std::move(result));
    return;
  }
  const SpaceId space_id = pending_rebind_->space_id;
  const ProfileKey profile_key = pending_rebind_->new_profile_key;
  host_backend_->PrepareSpaceForRebind(
      space_id, profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator,
             uint64_t generation, HostPreparationResult result) {
            if (coordinator) {
              coordinator->Enqueue(
                  base::BindOnce(&WorkspaceCoordinator::OnRebindHostPrepared,
                                 coordinator, generation, std::move(result)));
            }
          },
          weak_factory_.GetWeakPtr(), generation));
}

void WorkspaceCoordinator::OnRebindHostPrepared(
    uint64_t generation, HostPreparationResult prepared) {
  if (!pending_rebind_ || pending_rebind_->generation != generation) {
    if (prepared.host) {
      host_backend_->RetireHost(prepared.host->handle);
    }
    return;
  }
  PendingRebind &request = *pending_rebind_;
  if (!prepared.success || !prepared.host ||
      !IsHostOf(*prepared.host, request.space_id, request.new_profile_key)) {
    if (prepared.host) {
      host_backend_->RetireHost(prepared.host->handle);
    }
    RebindSpaceProfileResult result;
    result.status = Status::kHostPreparationFailed;
    FinishRebind(generation, std::move(result));
    return;
  }

  const Status preflight = state_.ValidateCommitRebindSpaceProfile(
      request.space_id, request.new_profile_key, prepared.host->handle,
      request.affected_viewports, {});
  if (preflight != Status::kOk) {
    host_backend_->RetireHost(prepared.host->handle);
    RebindSpaceProfileResult result;
    result.status = preflight;
    FinishRebind(generation, std::move(result));
    return;
  }

  // The space moves with its binding (docs/tab-model.md, "Profile binding and
  // lifetime"). Its tabs and saved folder are copied into the new profile
  // after recording the candidate. Until the binding commits, the old
  // binding, host and folder remain intact. Abandoning the
  // candidate drops the new copies. The save receipt invalidates
  // the copy if either bookmark model changes while the write is in flight.
  if (request.move_saved_folder &&
      !favorite_backend_->CanMoveSpaceFolder(request.space_id,
                                             request.old_profile_key,
                                             request.new_profile_key)) {
    host_backend_->RetireHost(prepared.host->handle);
    RebindSpaceProfileResult failed;
    failed.status = Status::kPersistenceFailed;
    FinishRebind(generation, std::move(failed));
    return;
  }
  std::optional<SpaceFolderCopyReceipt> folder_copy;
  if (request.move_saved_folder) {
    folder_copy = favorite_backend_->CopySpaceFolderToProfile(
        request.space_id, request.old_profile_key, request.new_profile_key);
    if (!folder_copy || folder_copy->space_id != request.space_id ||
        folder_copy->source_profile_key != request.old_profile_key ||
        folder_copy->target_profile_key != request.new_profile_key ||
        folder_copy->copied_nodes != folder_copy->source_nodes) {
      if (folder_copy &&
          !favorite_backend_->UndoSpaceFolderCopy(*folder_copy)) {
        LOG(ERROR) << "tangent-diag: rebind could not remove its partial "
                      "saved-folder copy space="
                   << request.space_id.value();
      }
      host_backend_->RetireHost(prepared.host->handle);
      RebindSpaceProfileResult failed;
      failed.status = Status::kPersistenceFailed;
      FinishRebind(generation, std::move(failed));
      return;
    }
  }
  favorite_backend_->SaveSpaceFolderCopy(
      request.space_id,
      folder_copy ? std::make_optional(request.old_profile_key) : std::nullopt,
      request.new_profile_key, base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator,
             uint64_t generation, HostPreparationResult prepared,
             std::optional<SpaceFolderCopyReceipt> receipt, bool saved,
             bool unchanged) {
            if (coordinator)
              coordinator->Enqueue(base::BindOnce(
                  &WorkspaceCoordinator::OnRebindCopySaved, coordinator,
                  generation, std::move(prepared), std::move(receipt), saved, unchanged));
          },
          weak_factory_.GetWeakPtr(), generation, std::move(prepared),
          folder_copy));
}

void WorkspaceCoordinator::OnRebindCopySaved(
    uint64_t generation, HostPreparationResult prepared,
    std::optional<SpaceFolderCopyReceipt> folder_copy, bool saved, bool unchanged) {
  if (!pending_rebind_ || pending_rebind_->generation != generation) {
    host_backend_->RetireHost(prepared.host->handle);
    return;
  }
  PendingRebind& request = *pending_rebind_;
  // Every exit below that keeps the old binding abandons the candidate.
  auto abandon_candidate = [&] {
    if (folder_copy && !favorite_backend_->UndoSpaceFolderCopy(*folder_copy)) {
      // The old binding still owns the space. A later move can replace this
      // copy after checking that binding again.
      LOG(ERROR) << "tangent-diag: rebind could not undo its saved-folder "
                    "copy space="
                 << request.space_id.value();
    }
    host_backend_->RetireHost(prepared.host->handle);
  };

  if (saved && !unchanged && ++request.copy_attempts < 3) {
    if (!folder_copy || favorite_backend_->UndoSpaceFolderCopy(*folder_copy))
      return OnRebindHostPrepared(generation, std::move(prepared));
    folder_copy.reset();
    LOG(ERROR) << "Could not discard disturbed saved-folder copy";
  }
  if (!saved || !unchanged) {
    abandon_candidate();
    RebindSpaceProfileResult failed;
    failed.status = Status::kPersistenceFailed;
    FinishRebind(generation, std::move(failed));
    return;
  }
  // Carry the current tabs only after the asynchronous write. An edit made
  // during it must never be retired with a stale copy of the old host.
  if (request.old_host) {
    const std::optional<RebindTabCarryReceipt> carried =
        host_backend_->CarryTabsForRebind(*request.old_host,
                                          prepared.host->handle);
    if (!carried || carried->source_host != *request.old_host ||
        carried->target_host != prepared.host->handle ||
        carried->carried_tabs != carried->source_tabs ||
        carried->carried_splits != carried->source_splits) {
      abandon_candidate();
      RebindSpaceProfileResult failed;
      failed.status = Status::kHostPreparationFailed;
      FinishRebind(generation, std::move(failed));
      return;
    }
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays(request.affected_viewports);
  if (!parked) {
    abandon_candidate();
    RebindSpaceProfileResult failed;
    failed.status = Status::kPresentationFailed;
    FinishRebind(generation, std::move(failed));
    return;
  }

  // The durable profile binding is independent of later native Landing
  // receipts. Reject an unwritable catalog before replacing any viewport;
  // the prepared host is then the only effect to retire.
  WorkspaceState durable_candidate(state_);
  const Status durable_status = durable_candidate.CommitRebindSpaceProfile(
      request.space_id, request.new_profile_key, prepared.host->handle,
      request.affected_viewports, {});
  if (durable_status != Status::kOk ||
      projection_sink_->PersistCatalogMutation(
          durable_candidate.Snapshot(),
          {CatalogEdit::kRebind, request.space_id, request.delivery,
           request.old_profile_key.value(),
           folder_copy ? folder_copy->folder_uuid : std::string()}) !=
          CatalogPersistOutcome::kCommitted) {
    RestoreParkedPeeksOrDegrade(*parked);
    abandon_candidate();
    RebindSpaceProfileResult failed;
    failed.status = durable_status == Status::kOk ? Status::kPersistenceFailed
                                                  : durable_status;
    FinishRebind(generation, std::move(failed));
    return;
  }

  RebindSpaceProfileResult result;
  result.status = Status::kOk;
  result.outcome = RebindOutcome::kCommitted;
  result.affected_viewports.reserve(request.affected_viewports.size());
  // The candidate host holds the carried tabs under their own TabIds, so each
  // viewport is re-presented by the ordinary resolution chain: the tab it
  // showed, else host-active, else nearest, else Landing. Tabs a viewport
  // earlier in this loop took are claimed, exactly as another viewport's
  // displayed tabs are.
  std::map<ViewportId, std::optional<DisplayedPresentation>> presentations;
  std::vector<TabId> claimed_in_rebind;
  bool every_presented = true;
  for (const ViewportId &viewport_id : request.affected_viewports) {
    const std::optional<HostHandle> old_host =
        HostForCommittedViewport(viewport_id);
    const ViewportRecord *viewport = state_.FindViewport(viewport_id);
    const DisplayedTab *shown =
        viewport ? viewport->active_displayed_tab() : nullptr;
    std::vector<TabId> excluded =
        TabsDisplayedByOtherViewports(viewport_id, request.new_profile_key);
    excluded.insert(excluded.end(), claimed_in_rebind.begin(),
                    claimed_in_rebind.end());
    const PresentationReplaceResult replaced = presentation_backend_->Replace(
        viewport_id, old_host, prepared.host->handle, request.new_profile_key,
        shown && !shown->is_favorite ? std::make_optional(shown->tab_id)
                                     : std::nullopt,
        /*require_target=*/false, excluded);
    if (!replaced.success ||
        (replaced.displayed_tab && replaced.displayed_split)) {
      result.affected_viewports.push_back({viewport_id, false, false});
      every_presented = false;
      break;
    }
    std::optional<DisplayedPresentation> presentation;
    if (replaced.displayed_split) {
      presentation = *replaced.displayed_split;
      for (const DisplayedTab &pane : replaced.displayed_split->panes) {
        claimed_in_rebind.push_back(pane.tab_id);
      }
    } else if (replaced.displayed_tab) {
      presentation = *replaced.displayed_tab;
      claimed_in_rebind.push_back(replaced.displayed_tab->tab_id);
    }
    result.affected_viewports.push_back(
        {viewport_id, /*landing_presented=*/!presentation.has_value(),
         /*native_verified=*/true});
    presentations.emplace(viewport_id, std::move(presentation));
  }

  if (!every_presented) {
    // Forward recovery is explicit and complete: every affected viewport is
    // detached to Landing, then the new binding plus the exact affected set is
    // committed once. We never try to reconstruct the old presentation with
    // an "opposite" selection command.
    result.outcome = RebindOutcome::kCommittedWithDegradation;
    result.affected_viewports.clear();
    presentations.clear();
    for (const ViewportId &viewport_id : request.affected_viewports) {
      const bool detached = presentation_backend_->Detach(viewport_id);
      result.affected_viewports.push_back({viewport_id,
                                           /*landing_presented=*/true,
                                           /*native_verified=*/detached});
    }
  }

  std::vector<ViewportId> affected;
  std::vector<ViewportId> unverified;
  affected.reserve(result.affected_viewports.size());
  for (const RebindViewportReceipt &receipt : result.affected_viewports) {
    affected.push_back(receipt.viewport_id);
    if (!receipt.native_verified) {
      unverified.push_back(receipt.viewport_id);
    }
  }
  const Status committed = state_.CommitRebindSpaceProfile(
      request.space_id, request.new_profile_key, prepared.host->handle,
      affected, unverified);
  if (committed != Status::kOk) {
    // The serialized queue makes this unreachable after the identical
    // preflight above, but preserve a defined forward state if a future state
    // implementation adds an effect-dependent validation: keep the old
    // binding, detach every affected viewport, and publish Landing.
    RebindSpaceProfileResult failed;
    failed.status = committed;
    for (const ViewportId &viewport_id : request.affected_viewports) {
      const bool detached = presentation_backend_->Detach(viewport_id);
      state_.DegradePresentationToLanding(viewport_id, detached);
      if (detached) {
        MarkViewportNativeVerified(viewport_id);
      }
      failed.affected_viewports.push_back({viewport_id,
                                           /*landing_presented=*/true,
                                           /*native_verified=*/detached});
    }
    abandon_candidate();
    FinishRebind(generation, std::move(failed));
    return;
  }
  result.profile_binding_committed = true;
  for (RebindViewportReceipt &receipt : result.affected_viewports) {
    const auto presented = presentations.find(receipt.viewport_id);
    if (presented != presentations.end() && presented->second &&
        state_.SetDisplayedPresentation(receipt.viewport_id,
                                        presented->second) != Status::kOk) {
      // The binding is committed; a presentation the state refuses fails
      // closed to Landing, forward, like any other rejected effect result.
      const bool detached = presentation_backend_->Detach(receipt.viewport_id);
      state_.DegradePresentationToLanding(receipt.viewport_id, detached);
      receipt.landing_presented = true;
      receipt.native_verified = detached;
      result.outcome = RebindOutcome::kCommittedWithDegradation;
    }
    if (receipt.native_verified) {
      MarkViewportNativeVerified(receipt.viewport_id);
      ActivateDisplayedTabIfFocused(receipt.viewport_id);
    }
  }
  if (request.old_host) {
    if (unverified.empty()) {
      host_backend_->RetireHost(*request.old_host);
    } else {
      QuarantineHostUntilVerified(*request.old_host, unverified);
    }
  }
  // The destination file and the catalog binding are both durable.
  if (request.move_saved_folder &&
      !favorite_backend_->RemoveSpaceFolder(request.space_id,
                                            request.old_profile_key)) {
    LOG(ERROR) << "tangent-diag: preflighted saved-folder removal after a "
                  "rebind failed space="
               << request.space_id.value();
  }
  FinishRebind(generation, std::move(result));
}

void WorkspaceCoordinator::FinishRebind(uint64_t generation,
                                        RebindSpaceProfileResult result) {
  if (!pending_rebind_ || pending_rebind_->generation != generation) {
    return;
  }
  RebindCallback callback = std::move(pending_rebind_->callback);
  if (!result.profile_binding_committed) {
    for (const SelectionToken &token : pending_rebind_->superseded_selections) {
      state_.FailSelection(token);
    }
  }
  pending_rebind_.reset();
  ResumeRebindScopedQueue();
  // The transaction barrier ends only after its one coherent publication.
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(std::move(result));
  }
}

void WorkspaceCoordinator::QuarantineHostUntilVerified(
    HostHandle host, const std::vector<ViewportId> &viewports) {
  CHECK(!viewports.empty());
  quarantined_hosts_.push_back(QuarantinedHost{host, viewports});
}

void WorkspaceCoordinator::MarkViewportNativeVerified(
    const ViewportId &viewport_id) {
  for (auto it = quarantined_hosts_.begin(); it != quarantined_hosts_.end();) {
    std::erase(it->unverified_viewports, viewport_id);
    if (!it->unverified_viewports.empty()) {
      ++it;
      continue;
    }
    host_backend_->RetireHost(it->host);
    it = quarantined_hosts_.erase(it);
  }
}

std::vector<RebindViewportReceipt>
WorkspaceCoordinator::ReleaseSpacePresentations(const SpaceId &space_id) {
  // Removal. Facts/owner — WorkspaceState alone removes the catalog row,
  // commitment, claims, and remembered intent; native attachment remains a
  // checked PresentationBackend effect. Gateway — ReduceRemoveSpace is the sole
  // transaction and this helper only obtains its effect receipts. Receipt —
  // every committed viewport records logical Landing separately from whether
  // Replace-to-Landing or full Detach actually proved the native island empty.
  // Rollback/recovery — deletion commits forward to catalog removal; it never
  // issues an opposite command. An unverified exact receipt keeps the old host
  // quarantined until a later checked Replace/Detach marks that viewport
  // verified. Resources/two windows — SpaceHostBackend retires the host
  // immediately only when every showing viewport is verified; otherwise one
  // quarantine retains it until every unverified viewport independently
  // produces a checked receipt.
  const SpaceRecord *space = state_.FindSpace(space_id);
  const std::optional<HostHandle> host = space ? space->host : std::nullopt;
  const ProfileKey profile_key = space ? space->profile_key : ProfileKey();
  std::vector<RebindViewportReceipt> receipts;
  for (const ViewportRecord &viewport : state_.Snapshot().viewports) {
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
      const PresentationReplaceResult detached = presentation_backend_->Replace(
          viewport.id, host, std::nullopt, profile_key, std::nullopt,
          /*require_target=*/false,
          /*excluded_tabs=*/{});
      bool native_verified = detached.success && !detached.displayed_tab &&
                             !detached.displayed_split;
      if (!native_verified) {
        const bool full_detach = presentation_backend_->Detach(viewport.id);
        native_verified = full_detach;
        VLOG(1) << "tangent-diag: space release degraded native presentation "
                   "to Landing viewport="
                << viewport.id.value() << " space=" << space_id.value()
                << " full_detach=" << full_detach;
      }
      receipts.push_back(
          {viewport.id, /*landing_presented=*/true, native_verified});
    }
  }
  return receipts;
}

void WorkspaceCoordinator::ReduceRegisterViewport(ViewportId viewport_id,
                                                  bool sealed_ephemeral,
                                                  StatusCallback callback) {
  const Status status =
      state_.RegisterViewport(std::move(viewport_id), sealed_ephemeral);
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

void WorkspaceCoordinator::ReduceEnsureSpaceHost(
    SpaceId space_id, EnsureSpaceHostCallback callback) {
  const SpaceRecord *space = state_.FindSpace(space_id);
  if (!space) {
    std::move(callback).Run(Status::kNotFound);
    return;
  }
  if (space->host) {
    std::move(callback).Run(Status::kOk);
    return;
  }
  auto [pending, inserted] = pending_host_materializations_.try_emplace(
      space_id, PendingHostMaterialization{space->profile_key, {}});
  pending->second.callbacks.push_back(std::move(callback));
  if (!inserted) {
    return;
  }
  const ProfileKey profile_key = space->profile_key;
  profile_loader_->Load(
      profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator, SpaceId space_id,
             bool success) {
            if (coordinator) {
              const SpaceId scope = space_id;
              coordinator->Enqueue(
                  base::BindOnce(
                      &WorkspaceCoordinator::OnEnsureSpaceHostProfileLoaded,
                      coordinator, std::move(space_id), success),
                  scope);
            }
          },
          weak_factory_.GetWeakPtr(), std::move(space_id)));
}

void WorkspaceCoordinator::OnEnsureSpaceHostProfileLoaded(SpaceId space_id,
                                                          bool success) {
  auto pending = pending_host_materializations_.find(space_id);
  const SpaceRecord *space = state_.FindSpace(space_id);
  if (pending == pending_host_materializations_.end()) {
    return;
  }
  if (!success || !space || space->profile_key != pending->second.profile_key) {
    FinishEnsureSpaceHost(space_id, success ? Status::kStaleRequest
                                            : Status::kProfileLoadFailed);
    return;
  }
  if (space->host) {
    FinishEnsureSpaceHost(space_id, Status::kOk);
    return;
  }
  const ProfileKey profile_key = pending->second.profile_key;
  const SpaceId callback_space_id = space_id;
  host_backend_->PrepareSpace(
      space_id, profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator, SpaceId space_id,
             HostPreparationResult result) {
            if (coordinator) {
              const SpaceId scope = space_id;
              coordinator->Enqueue(
                  base::BindOnce(
                      &WorkspaceCoordinator::OnEnsureSpaceHostPrepared,
                      coordinator, std::move(space_id), std::move(result)),
                  scope);
            }
          },
          weak_factory_.GetWeakPtr(), callback_space_id));
}

void WorkspaceCoordinator::OnEnsureSpaceHostPrepared(
    SpaceId space_id, HostPreparationResult prepared) {
  auto pending = pending_host_materializations_.find(space_id);
  if (pending == pending_host_materializations_.end()) {
    if (prepared.host) {
      host_backend_->RetireHost(prepared.host->handle);
    }
    return;
  }
  const SpaceRecord *space = state_.FindSpace(space_id);
  if (!prepared.success || !prepared.host || !space ||
      !IsHostOf(*prepared.host, space_id, pending->second.profile_key) ||
      space->profile_key != pending->second.profile_key) {
    if (prepared.host) {
      host_backend_->RetireHost(prepared.host->handle);
    }
    FinishEnsureSpaceHost(space_id, Status::kHostPreparationFailed);
    return;
  }
  if (space->host) {
    if (*space->host != prepared.host->handle) {
      host_backend_->RetireHost(prepared.host->handle);
    }
    FinishEnsureSpaceHost(space_id, Status::kOk);
    return;
  }
  const Status status = state_.BindHost(space_id, pending->second.profile_key,
                                        prepared.host->handle);
  if (status != Status::kOk) {
    host_backend_->RetireHost(prepared.host->handle);
  } else {
    PublishIfChanged();
  }
  FinishEnsureSpaceHost(space_id, status);
}

void WorkspaceCoordinator::FinishEnsureSpaceHost(const SpaceId &space_id,
                                                 Status status) {
  auto pending = pending_host_materializations_.find(space_id);
  if (pending == pending_host_materializations_.end()) {
    return;
  }
  std::vector<EnsureSpaceHostCallback> callbacks =
      std::move(pending->second.callbacks);
  pending_host_materializations_.erase(pending);
  for (EnsureSpaceHostCallback &callback : callbacks) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceOpenEphemeralViewport(
    ViewportId viewport_id, SpaceId space_id, ProfileKey profile_key,
    HostHandle host, std::optional<TabId> target_tab, StatusCallback callback) {
  WorkspaceState validated(state_);
  Status status = validated.CreateEphemeralSpaceForViewport(
      space_id, profile_key, viewport_id, host);
  if (status == Status::kOk) {
    const PresentationReplaceResult replaced = presentation_backend_->Replace(
        viewport_id, std::nullopt, host, profile_key, target_tab,
        /*require_target=*/false, {});
    if (!replaced.success) {
      status = Status::kPresentationFailed;
    } else {
      WorkspaceState candidate(state_);
      std::optional<DisplayedPresentation> displayed;
      if (replaced.displayed_split) {
        displayed = *replaced.displayed_split;
      } else if (replaced.displayed_tab) {
        displayed = *replaced.displayed_tab;
      }
      status = candidate.CreateEphemeralSpaceForViewport(
          space_id, profile_key, viewport_id, host, std::move(displayed));
      if (status == Status::kOk) {
        state_ = std::move(candidate);
        PublishIfChanged();
      } else {
        const PresentationReplaceResult rollback =
            presentation_backend_->Replace(viewport_id, host, std::nullopt,
                                           profile_key, std::nullopt,
                                           /*require_target=*/false, {});
        if (!rollback.success) {
          LOG(ERROR) << "ephemeral viewport attach rollback was unverified";
        }
      }
    }
  }
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceUnregisterViewport(ViewportId viewport_id,
                                                    StatusCallback callback) {
  VLOG(1) << "tangent-diag: unregister viewport " << viewport_id.value();
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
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
  const WorkspaceSnapshot before_close = state_.Snapshot();
  if (!state_.FindViewport(viewport_id)) {
    if (callback) {
      std::move(callback).Run(Status::kNotFound);
    }
    return;
  }
  // A closed window is a fact, not a request: this transaction cannot be
  // refused, or the dead viewport would keep its tab claims and Peek hosts
  // forever. Live Peeks placed in the window are parked (they follow their
  // anchor tab, which another window may display later). The window may
  // already be gone when this runs behind a busy queue, so a park that cannot
  // verify retires those Peeks instead of failing the close.
  const bool last_viewport = before_close.viewports.size() == 1 &&
                             before_close.viewports.front().id == viewport_id;
  const bool parked = ParkPeekOverlays({viewport_id}).has_value();
  std::vector<PeekRecord> retiring_peeks;
  if (last_viewport) {
    retiring_peeks = before_close.peeks;
  } else if (!parked) {
    for (const PeekRecord &peek : before_close.peeks) {
      const std::optional<PeekPlacement> placement =
          state_.PlacementForPeek(peek.anchor);
      if (peek.phase == PeekPhase::kLive && placement &&
          placement->viewport_id == viewport_id) {
        retiring_peeks.push_back(peek);
      }
    }
    LOG(ERROR) << "tangent-diag: closing viewport " << viewport_id.value()
               << " could not park its Peeks; retiring "
               << retiring_peeks.size();
  }
  MarkViewportNativeVerified(viewport_id);
  for (const PeekRecord &peek : retiring_peeks) {
    CHECK_EQ(state_.ErasePeek(peek.target()), Status::kOk);
  }
  std::optional<HostHandle> retired_ephemeral_host;
  CHECK_EQ(state_.UnregisterViewport(viewport_id, &retired_ephemeral_host),
           Status::kOk);
  PublishIfChanged();
  for (const PeekRecord &peek : retiring_peeks) {
    if (!peek_backend_->Retire(peek)) {
      LOG(ERROR) << "tangent-diag: closing window's Peek retire failed "
                    "generation="
                 << peek.generation;
    }
  }
  if (retired_ephemeral_host) {
    host_backend_->RetireHost(*retired_ephemeral_host);
  }
  if (callback) {
    std::move(callback).Run(Status::kOk);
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
    //
    // A sealed viewport is the only one its host ever has, so its strip never
    // strayed to another window. A difference is a tab Chromium just put in
    // front (Open Link in Incognito Window activates the window right after),
    // whose posted refresh would otherwise find it undone.
    if (!state_.FindViewport(viewport_id)->sealed_ephemeral) {
      ActivateDisplayedTabIfFocused(viewport_id);
    }
  }
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceClearFocusedViewport(
    ViewportId expected_viewport_id, StatusCallback callback) {
  const Status status = state_.ClearFocusedViewport(expected_viewport_id);
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceSelectStartupSpace(
    ViewportId viewport_id, SpaceId target_space_id,
    SelectionCallback callback) {
  // A startup DEFAULT is not a user intent: it fills an untouched viewport and
  // must never stomp a selection that already committed or is in flight. (The
  // deferred startup init can land after an explicit selection.) Evaluated
  // HERE, inside the serialized reducer, because an earlier-enqueued user
  // selection only becomes visible as the pending token once its own reduce has
  // run.
  if (const ViewportRecord *viewport = state_.FindViewport(viewport_id);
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
  if (const ViewportRecord *viewport = state_.FindViewport(viewport_id);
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

  const SpaceRecord *space = state_.FindSpace(target_space_id);
  if (!space) {
    state_.FailSelection(*begin.token);
    PublishIfChanged();
    FinishSelection(*begin.token, SelectionOutcome::kInvalidRequest);
    return;
  }
  profile_loader_->Load(
      space->profile_key,
      base::BindOnce(
          [](base::WeakPtr<WorkspaceCoordinator> coordinator,
             SelectionToken token, bool success) {
            if (coordinator) {
              coordinator->Enqueue(
                  base::BindOnce(&WorkspaceCoordinator::OnProfileLoaded,
                                 coordinator, token, success),
                  token.target_space_id, token.viewport_id);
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

  const SpaceRecord *space = state_.FindSpace(token.target_space_id);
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
              coordinator->Enqueue(
                  base::BindOnce(&WorkspaceCoordinator::OnHostPrepared,
                                 coordinator, token, std::move(result)),
                  token.target_space_id, token.viewport_id);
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

  const SpaceRecord *target = state_.FindSpace(token.target_space_id);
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
    if (!IsHostOf(*result.host, target->id, target->profile_key) ||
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
  const DisplayedTab *remembered =
      state_.LastDisplayedForSpace(token.viewport_id, token.target_space_id);
  std::optional<TabId> preferred_tab =
      remembered ? std::make_optional(remembered->tab_id) : std::nullopt;
  if (preferred_tab) {
    if (auto opener = OpenerOfClosedPopup(target_profile_key, *preferred_tab)) {
      preferred_tab = std::move(opener);
    }
  }
  const bool committed = RunPresentationTransaction(
      token.viewport_id,
      base::BindOnce(&PresentationBackend::Replace,
                     base::Unretained(&*presentation_backend_),
                     token.viewport_id, old_host, target_host,
                     target_profile_key, preferred_tab,
                     /*require_target=*/false,
                     TabsDisplayedByOtherViewports(token.viewport_id,
                                                   target_profile_key)),
      base::BindOnce(
          [](const SelectionToken &token, WorkspaceState &candidate,
             std::optional<DisplayedPresentation> presentation) {
            return candidate.CommitSelectionWithPresentation(
                token, std::move(presentation));
          },
          token),
      {}, "space selection");
  if (!committed) {
    state_.FailSelection(token);
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kPresentationFailed);
    return;
  }
  presentation_backend_->Focus(token.viewport_id);
  PublishIfChanged();
  FinishSelection(token, SelectionOutcome::kCommitted);
}

void WorkspaceCoordinator::ReduceSelectTab(ViewportId viewport_id,
                                           TabTarget target,
                                           TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  if (!viewport || target.profile_key.value().empty() ||
      target.tab_id.value().empty()) {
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
  const SpaceRecord *committed = state_.CommittedSpace(viewport_id);
  if (!committed || committed->profile_key != target.profile_key) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  const TabId &tab_id = target.tab_id;
  const ViewportRecord *claimant =
      state_.DisplayingViewport(target.profile_key, tab_id);
  if (claimant && claimant->id != viewport_id &&
      claimant != state_.ClaimTransferSource(viewport_id, target.profile_key,
                                             tab_id)) {
    // Displayed by a viewport in another space: that host holds the tab, so no
    // presentation of this viewport's host can show it. Refused before the
    // loser is detached.
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  if (claimant && claimant->id != viewport_id) {
    // Claim transfer: resolve/copy every loser fact before effects, detach the
    // loser, attach the winner while ignoring the loser's claims, then write
    // BOTH viewport records in one state revision. Selecting either pane of a
    // Split resolves the whole host split in Replace, so both claims travel as
    // one unit.
    const ViewportRecord loser = *claimant;
    CHECK(loser.displayed);
    const DisplayedPresentation original_loser_presentation = *loser.displayed;
    const DisplayedTab *original_loser_active = loser.active_displayed_tab();
    const DisplayedTab *selected = nullptr;
    for (const DisplayedTab *displayed : loser.all_displayed_tabs()) {
      if (displayed->tab_id == tab_id) {
        selected = displayed;
        break;
      }
    }
    const SpaceRecord *winner_space = state_.CommittedSpace(viewport_id);
    const SpaceRecord *loser_space = state_.CommittedSpace(loser.id);
    if (!selected || !original_loser_active || !winner_space || !loser_space) {
      finish(TabSelectionOutcome::kPresentationFailed);
      return;
    }
    const std::optional<DisplayedPresentation> original_winner_presentation =
        viewport->displayed;
    std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
        ParkPeekOverlays({viewport_id, loser.id});
    if (!parked) {
      finish(TabSelectionOutcome::kPresentationFailed);
      return;
    }
    if (!presentation_backend_->Detach(loser.id)) {
      DegradeViewportToLanding(loser.id, "claim-transfer loser detach failed");
      PublishIfChanged();
      finish(TabSelectionOutcome::kPresentationFailed);
      return;
    }

    const PresentationReplaceResult replaced = presentation_backend_->Replace(
        viewport_id, winner_space->host, winner_space->host,
        winner_space->profile_key, tab_id, /*require_target=*/true,
        TabsDisplayedByOtherViewports(viewport_id, winner_space->profile_key,
                                      loser.id));
    if (!replaced.success) {
      if (!replaced.previous_restored) {
        DegradeViewportToLanding(viewport_id,
                                 "claim-transfer winner rollback failed");
      }
      // Restore from the loser's original presentation receipt. The requested
      // pane may differ from the split's original active pane.
      const PresentationReplaceResult restored = presentation_backend_->Replace(
          loser.id, loser_space->host, loser_space->host,
          loser_space->profile_key, original_loser_active->tab_id,
          /*require_target=*/true,
          TabsDisplayedByOtherViewports(loser.id, loser_space->profile_key));
      const std::optional<DisplayedPresentation> restored_presentation =
          restored.displayed_split
              ? std::make_optional(
                    DisplayedPresentation(*restored.displayed_split))
              : (restored.displayed_tab
                     ? std::make_optional(
                           DisplayedPresentation(*restored.displayed_tab))
                     : std::nullopt);
      if (!restored.success ||
          restored_presentation !=
              std::make_optional(original_loser_presentation)) {
        DegradeViewportToLanding(loser.id,
                                 "claim-transfer loser restore failed");
      } else {
        RestoreParkedPeeksOrDegrade(*parked);
      }
      PublishIfChanged();
      finish(TabSelectionOutcome::kPresentationFailed);
      return;
    }

    std::optional<DisplayedPresentation> winner_presentation;
    if (replaced.displayed_split) {
      winner_presentation = *replaced.displayed_split;
    } else if (replaced.displayed_tab) {
      winner_presentation = *replaced.displayed_tab;
    }
    WorkspaceState candidate(state_);
    if (!winner_presentation ||
        candidate.TransferDisplayedPresentation(viewport_id, loser.id,
                                                *selected,
                                                *winner_presentation) !=
            Status::kOk ||
        !AttachPeekOverlaysForCandidate(candidate, {viewport_id, loser.id})) {
      const bool winner_restored = RestorePresentationReceipt(
          viewport_id, winner_space->host, winner_space->profile_key,
          original_winner_presentation);
      const bool loser_restored = RestorePresentationReceipt(
          loser.id, loser_space->host, loser_space->profile_key,
          std::make_optional(original_loser_presentation));
      const bool peeks_restored = peek_backend_->RestorePlacements(*parked);
      if (!winner_restored || !loser_restored || !peeks_restored) {
        DegradeViewportToLanding(viewport_id,
                                 "claim-transfer Peek rollback failed");
        DegradeViewportToLanding(loser.id,
                                 "claim-transfer Peek rollback failed");
        PublishIfChanged();
      }
      finish(TabSelectionOutcome::kPresentationFailed);
      return;
    }
    state_ = std::move(candidate);
    MarkViewportNativeVerified(viewport_id);
    MarkViewportNativeVerified(loser.id);
    ActivateDisplayedTabIfFocused(viewport_id);
    presentation_backend_->Focus(viewport_id);
    PublishIfChanged();
    finish(TabSelectionOutcome::kSelected);
    return;
  }
  // A hostless (empty) committed space is still selectable INTO for a favorite:
  // the instance lives in the profile's favorites host, not the space host; the
  // backend fails closed when the tab resolves in neither. The effect runs even
  // when tab_id is already displayed: Replace re-asserts the attachment (a
  // hidden host BrowserView can transiently re-parent a newly activated
  // contents). A tab inside a host split resolves the whole split with that tab
  // active, so selecting the other pane is a pure active-pane flip.
  const std::optional<HostHandle> host = committed->host;
  const ProfileKey profile_key = committed->profile_key;
  const bool selected = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(&PresentationBackend::Replace,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     host, host, profile_key, std::make_optional(tab_id),
                     /*require_target=*/true,
                     TabsDisplayedByOtherViewports(viewport_id, profile_key)),
      {}, {}, "tab selection");
  if (selected) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  finish(selected ? TabSelectionOutcome::kSelected
                  : TabSelectionOutcome::kPresentationFailed);
}

std::optional<TabSelectionOutcome> WorkspaceCoordinator::CreateSplitRefusal(
    const ViewportId& viewport_id,
    const TabTarget& target,
    const TabTarget* explicit_anchor) const {
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  const DisplayedTab *displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  const TabId* anchor_id = explicit_anchor ? &explicit_anchor->tab_id
                           : displayed     ? &displayed->tab_id
                                           : nullptr;
  const TabId &other_tab_id = target.tab_id;
  if (!viewport || viewport->pending || !space || !space->host || !anchor_id ||
      anchor_id->value().empty() || space->profile_key != target.profile_key ||
      other_tab_id.value().empty() || other_tab_id == *anchor_id ||
      (explicit_anchor && explicit_anchor->profile_key != target.profile_key) ||
      (!explicit_anchor &&
       (displayed->is_favorite ||
        !std::holds_alternative<DisplayedTab>(*viewport->displayed)))) {
    return TabSelectionOutcome::kInvalidRequest;
  }
  for (const TabId* tab : {anchor_id, &other_tab_id}) {
    const ViewportRecord* claimant =
        state_.DisplayingViewport(space->profile_key, *tab);
    if (claimant && claimant->id != viewport_id) {
      return TabSelectionOutcome::kClaimedByOtherViewport;
    }
  }
  return std::nullopt;
}

void WorkspaceCoordinator::ReduceCreateSplit(
    ViewportId viewport_id,
    TabTarget target,
    std::optional<SplitSide> side,
    TabSelectionCallback callback,
    std::optional<TabTarget> explicit_anchor,
    bool place_at_target,
    bool target_active) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  if (const std::optional<TabSelectionOutcome> refusal = CreateSplitRefusal(
          viewport_id, target, explicit_anchor ? &*explicit_anchor : nullptr)) {
    finish(*refusal);
    return;
  }
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  const TabId &other_tab_id = target.tab_id;

  const HostHandle host = *space->host;
  const ProfileKey profile_key = space->profile_key;
  const std::optional<DisplayedPresentation> prior = viewport->displayed;
  const TabId& anchor = explicit_anchor
                            ? explicit_anchor->tab_id
                            : viewport->active_displayed_tab()->tab_id;
  const std::vector<TabId> excluded =
      TabsDisplayedByOtherViewports(viewport_id, profile_key);
  presentation_backend_->BeginModelMutationSuppression();
  const auto create_fn =
      explicit_anchor   ? &PresentationBackend::CreateSplitWithTabs
      : target_active   ? &PresentationBackend::CreateSplitActivatingTarget
      : place_at_target ? &PresentationBackend::CreateSplitAtTarget
                        : &PresentationBackend::CreateSplit;
  const bool created = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(create_fn,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     host, profile_key, anchor, other_tab_id, side, excluded),
      {},
      base::BindOnce(
          [](WorkspaceCoordinator* self, const ViewportId& viewport_id,
             HostHandle host, const ProfileKey& profile_key,
             const std::optional<DisplayedPresentation>& prior,
             const std::vector<TabId>& excluded, const TabId& anchor,
             const PresentationReplaceResult& created) {
            if (!created.displayed_split) {
              return false;
            }
            auto& backend = *self->presentation_backend_;
            if (created.split_original_indices) {
              return backend.Detach(viewport_id) &&
                     backend.UndoCreatedSplit(host, profile_key, created) &&
                     self->RestorePresentationReceipt(viewport_id, host,
                                                      profile_key, prior);
            }
            // Dissolve to the anchor, whichever pane the split made active.
            DisplayedSplit to_anchor = *created.displayed_split;
            const auto pane = std::ranges::find(to_anchor.panes, anchor,
                                                &DisplayedTab::tab_id);
            if (pane == to_anchor.panes.end()) {
              return false;
            }
            to_anchor.active_pane =
                static_cast<int>(pane - to_anchor.panes.begin());
            const auto closed = backend.CloseSplit(
                viewport_id, host, profile_key, to_anchor, excluded);
            return closed.success && !closed.displayed_split &&
                   closed.displayed_tab && prior &&
                   DisplayedPresentation(*closed.displayed_tab) == *prior;
          },
          base::Unretained(this), viewport_id, host, profile_key, prior,
          excluded, anchor),
      "split-create");
  if (created) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  finish(created ? TabSelectionOutcome::kSelected
                 : TabSelectionOutcome::kPresentationFailed);
}

void WorkspaceCoordinator::ReducePresentPagePopup(
    ViewportId viewport_id, TabTarget opener, TabId popup, bool may_split,
    TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  if (opener.profile_key.value().empty() || opener.tab_id.value().empty() ||
      popup.value().empty() || popup == opener.tab_id) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  ForgetUnusedPopupOpeners();
  popup_openers_.insert_or_assign({opener.profile_key, popup}, opener.tab_id);
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  const std::vector<const DisplayedTab *> shown =
      viewport ? viewport->all_displayed_tabs()
               : std::vector<const DisplayedTab *>();
  const auto shown_opener =
      std::ranges::find(shown, opener.tab_id, &DisplayedTab::tab_id);
  if (!viewport || viewport->pending || !space ||
      space->profile_key != opener.profile_key || shown_opener == shown.end()) {
    // The person moved on from the opener: its pop-up doesn't pull them back.
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  const TabTarget target{opener.profile_key, popup};
  if (may_split && !(*shown_opener)->is_favorite && space->host &&
      shown.size() < kMaxSplitPanes &&
      presentation_backend_->HasRoomForAnotherPane(
          viewport_id, *space->host, space->profile_key,
          *viewport->displayed)) {
    TabSelectionOutcome joined = TabSelectionOutcome::kInvalidRequest;
    TabSelectionCallback receipt = base::BindOnce(
        [](TabSelectionOutcome *joined, TabSelectionOutcome outcome) {
          *joined = outcome;
        },
        &joined);
    if (shown.size() == 1) {
      ReduceCreateSplit(viewport_id, target, SplitSide::kRight,
                        std::move(receipt), /*explicit_anchor=*/std::nullopt,
                        /*place_at_target=*/false, /*target_active=*/true);
    } else {
      ReduceReplaceSplitPane(viewport_id, opener, target,
                             /*replacement_active=*/true, std::move(receipt),
                             SplitSide::kRight);
    }
    if (joined == TabSelectionOutcome::kSelected) {
      finish(joined);
      return;
    }
    // A pop-up is never lost to a split that could not form.
    LOG(WARNING) << "tangent-diag: page pop-up shows as a tab; its split "
                    "could not form outcome="
                 << static_cast<int>(joined);
  }
  ReduceSelectTab(std::move(viewport_id), target, std::move(callback));
}

std::optional<TabId> WorkspaceCoordinator::OpenerOfClosedPopup(
    const ProfileKey &profile_key, const TabId &tab) const {
  if (!popup_openers_.contains({profile_key, tab})) {
    return std::nullopt;
  }
  TabId current = tab;
  // A chain can't be longer than the record, whatever ids a page's pop-ups
  // had.
  for (size_t step = 0; step <= popup_openers_.size(); ++step) {
    if (presentation_backend_->IsTabLive(profile_key, current)) {
      return step == 0 ? std::nullopt : std::make_optional(current);
    }
    const auto opener = popup_openers_.find({profile_key, current});
    if (opener == popup_openers_.end()) {
      return std::nullopt;
    }
    current = opener->second;
  }
  return std::nullopt;
}

void WorkspaceCoordinator::ForgetUnusedPopupOpeners() {
  std::set<std::pair<ProfileKey, TabId>> reachable;
  for (const auto &[popup, opener] : popup_openers_) {
    reachable.insert({popup.first, opener});
  }
  const auto snapshot = state_.Snapshot();
  for (const ViewportRecord &viewport : snapshot.viewports) {
    for (const auto &[space_id, tab] : viewport.last_displayed_by_space) {
      if (const SpaceRecord *space = state_.FindSpace(space_id)) {
        reachable.insert({space->profile_key, tab.tab_id});
      }
    }
    if (const SpaceRecord *space = state_.CommittedSpace(viewport.id)) {
      for (const DisplayedTab *tab : viewport.all_displayed_tabs()) {
        reachable.insert({space->profile_key, tab->tab_id});
      }
    }
  }
  std::erase_if(popup_openers_, [&](const auto &entry) {
    return !reachable.contains(entry.first) &&
           !presentation_backend_->IsTabLive(entry.first.first,
                                             entry.first.second);
  });
}

void WorkspaceCoordinator::ReduceCloseSplit(ViewportId viewport_id,
                                            TabTarget target,
                                            TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  const DisplayedSplit *split =
      viewport && viewport->displayed
          ? std::get_if<DisplayedSplit>(&*viewport->displayed)
          : nullptr;
  const bool target_is_pane =
      split && std::ranges::any_of(split->panes, [&](const DisplayedTab &pane) {
        return pane.tab_id == target.tab_id;
      });
  if (!viewport || viewport->pending || !space || !space->host || !split ||
      space->profile_key != target.profile_key || !target_is_pane) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  for (const DisplayedTab &pane : split->panes) {
    const ViewportRecord *claimant =
        state_.DisplayingViewport(space->profile_key, pane.tab_id);
    if (claimant && claimant->id != viewport_id) {
      finish(TabSelectionOutcome::kClaimedByOtherViewport);
      return;
    }
  }

  const bool closed = CloseDisplayedSplit(viewport_id, *space->host,
                                          space->profile_key, *split);
  finish(closed ? TabSelectionOutcome::kSelected
                : TabSelectionOutcome::kPresentationFailed);
}

bool WorkspaceCoordinator::CloseDisplayedSplit(const ViewportId &viewport_id,
                                               HostHandle host,
                                               const ProfileKey &profile_key,
                                               DisplayedSplit closing) {
  presentation_backend_->BeginModelMutationSuppression();
  const bool closed = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(&PresentationBackend::CloseSplit,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     host, profile_key, std::move(closing),
                     TabsDisplayedByOtherViewports(viewport_id, profile_key)),
      {},
      // CloseSplit already removed the host-model split identity, and a new
      // split would be a false receipt: fail closed to Landing and keep
      // every valid Peek parked.
      base::BindOnce([](const PresentationReplaceResult &) { return false; }),
      "split-close");
  if (closed) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  return closed;
}

std::variant<WorkspaceCoordinator::DisplayedSplitTarget, TabSelectionOutcome>
WorkspaceCoordinator::ResolveDisplayedSplitTarget(
    const ViewportId &viewport_id, const TabTarget &target) const {
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  const DisplayedSplit *split =
      viewport && viewport->displayed
          ? std::get_if<DisplayedSplit>(&*viewport->displayed)
          : nullptr;
  const bool target_is_pane =
      split && std::ranges::any_of(split->panes, [&](const DisplayedTab &pane) {
        return pane.tab_id == target.tab_id;
      });
  if (!viewport || viewport->pending || !space || !space->host || !split ||
      space->profile_key != target.profile_key || !target_is_pane) {
    return TabSelectionOutcome::kInvalidRequest;
  }
  for (const DisplayedTab &pane : split->panes) {
    const ViewportRecord *claimant =
        state_.DisplayingViewport(space->profile_key, pane.tab_id);
    if (claimant && claimant->id != viewport_id) {
      return TabSelectionOutcome::kClaimedByOtherViewport;
    }
  }
  return DisplayedSplitTarget{*space->host, space->profile_key, *split};
}

void WorkspaceCoordinator::ReduceSetSplitRatio(ViewportId viewport_id,
                                               TabTarget target, double ratio,
                                               TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  // A ratio outside (0, 1) is a malformed request, not a layout to clamp:
  // the UI's own clamp (320 pt panes) already ran.
  if (!std::isfinite(ratio) || ratio <= 0.0 || ratio >= 1.0) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  auto resolved = ResolveDisplayedSplitTarget(viewport_id, target);
  if (const auto *refusal = std::get_if<TabSelectionOutcome>(&resolved)) {
    finish(*refusal);
    return;
  }
  const DisplayedSplitTarget &split = std::get<DisplayedSplitTarget>(resolved);
  // The ratio is the host model's fact and the presentation record carries
  // none of it: there is nothing to stage in WorkspaceState. The backend's
  // model read-back is the receipt; a refusal leaves the old ratio standing.
  presentation_backend_->BeginModelMutationSuppression();
  const bool committed = presentation_backend_->SetSplitRatio(
      viewport_id, split.host, split.profile_key, split.split, ratio);
  presentation_backend_->EndModelMutationSuppression();
  if (!committed) {
    LOG(ERROR) << "tangent-diag: split-ratio failed for viewport "
               << viewport_id.value() << ": the ratio did not read back";
  }
  finish(committed ? TabSelectionOutcome::kSelected
                   : TabSelectionOutcome::kPresentationFailed);
}

void WorkspaceCoordinator::ReduceSwapSplit(ViewportId viewport_id,
                                           TabTarget target,
                                           TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  auto resolved = ResolveDisplayedSplitTarget(viewport_id, target);
  if (const auto *refusal = std::get_if<TabSelectionOutcome>(&resolved)) {
    finish(*refusal);
    return;
  }
  const DisplayedSplitTarget split = std::get<DisplayedSplitTarget>(resolved);
  const std::vector<TabId> excluded =
      TabsDisplayedByOtherViewports(viewport_id, split.profile_key);
  presentation_backend_->BeginModelMutationSuppression();
  const bool swapped = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(&PresentationBackend::SwapSplit,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     split.host, split.profile_key, split.split, excluded),
      {},
      // A swap is its own inverse: the receipt for undoing one is swapping
      // the swapped split back and reading back the original order.
      base::BindOnce(
          [](PresentationBackend *backend, const ViewportId &viewport_id,
             HostHandle host, const ProfileKey &profile_key,
             const DisplayedSplit &original, const std::vector<TabId> &excluded,
             const PresentationReplaceResult &swapped) {
            if (!swapped.displayed_split) {
              return false;
            }
            const PresentationReplaceResult back = backend->SwapSplit(
                viewport_id, host, profile_key, *swapped.displayed_split,
                excluded);
            return back.success && back.displayed_split == original;
          },
          base::Unretained(&*presentation_backend_), viewport_id, split.host,
          split.profile_key, split.split, excluded),
      "split-swap");
  if (swapped) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  finish(swapped ? TabSelectionOutcome::kSelected
                 : TabSelectionOutcome::kPresentationFailed);
}

void WorkspaceCoordinator::ReduceOpenUrlInSplit(ViewportId viewport_id,
                                                TabTarget anchor,
                                                std::string url, SplitSide side,
                                                bool opened_active,
                                                TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  const DisplayedTab *displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  // The same anchor rule as CreateSplitRefusal: a settled Single of an
  // ordinary tab of the committed space, still the tab the request named.
  if (url.empty() || !viewport || viewport->pending || !space ||
      !space->host || !displayed || displayed->is_favorite ||
      space->profile_key != anchor.profile_key ||
      displayed->tab_id != anchor.tab_id ||
      (viewport->displayed &&
       !std::holds_alternative<DisplayedTab>(*viewport->displayed))) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  const HostHandle host = *space->host;
  const ProfileKey profile_key = space->profile_key;
  const TabId anchor_tab = displayed->tab_id;
  const std::vector<TabId> excluded =
      TabsDisplayedByOtherViewports(viewport_id, profile_key);
  presentation_backend_->BeginModelMutationSuppression();
  const bool opened = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(&PresentationBackend::OpenUrlInSplit,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     host, profile_key, anchor_tab, std::move(url), side,
                     opened_active, excluded),
      {},
      // The opened tab is part of the effect: undoing it closes that tab as
      // well as dissolving the split, and only the anchor's Single reading
      // back counts as replayed.
      base::BindOnce(
          [](PresentationBackend *backend, const ViewportId &viewport_id,
             HostHandle host, const ProfileKey &profile_key,
             const TabId &anchor_tab, const std::vector<TabId> &excluded,
             const PresentationReplaceResult &opened) {
            return opened.displayed_split &&
                   backend->UndoOpenUrlInSplit(viewport_id, host, profile_key,
                                               *opened.displayed_split,
                                               anchor_tab, excluded);
          },
          base::Unretained(&*presentation_backend_), viewport_id, host,
          profile_key, anchor_tab, excluded),
      "split-open-url");
  if (opened) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  finish(opened ? TabSelectionOutcome::kSelected
                : TabSelectionOutcome::kPresentationFailed);
}

void WorkspaceCoordinator::ReduceSetSplitLayout(ViewportId viewport_id,
                                                TabTarget target,
                                                SplitLayout layout,
                                                TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  auto resolved = ResolveDisplayedSplitTarget(viewport_id, target);
  if (const auto *refusal = std::get_if<TabSelectionOutcome>(&resolved)) {
    finish(*refusal);
    return;
  }
  const DisplayedSplitTarget &split = std::get<DisplayedSplitTarget>(resolved);
  // Like the ratio, the layout is the host model's fact; the presentation
  // record carries none of it, so the backend's read-back is the receipt.
  presentation_backend_->BeginModelMutationSuppression();
  const bool committed = presentation_backend_->SetSplitLayout(
      viewport_id, split.host, split.profile_key, split.split, layout);
  presentation_backend_->EndModelMutationSuppression();
  if (!committed) {
    LOG(ERROR) << "tangent-diag: split-layout failed for viewport "
               << viewport_id.value() << ": the layout did not read back";
  }
  finish(committed ? TabSelectionOutcome::kSelected
                   : TabSelectionOutcome::kPresentationFailed);
}

void WorkspaceCoordinator::ReduceReplaceSplitPane(
    ViewportId viewport_id, TabTarget target, TabTarget replacement,
    bool replacement_active, TabSelectionCallback callback,
    std::optional<SplitSide> insert_side) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  auto resolved = ResolveDisplayedSplitTarget(viewport_id, target);
  if (const auto *refusal = std::get_if<TabSelectionOutcome>(&resolved)) {
    finish(*refusal);
    return;
  }
  const DisplayedSplitTarget split = std::get<DisplayedSplitTarget>(resolved);
  const auto found = std::ranges::find(split.split.panes, target.tab_id, &DisplayedTab::tab_id);
  if (found == split.split.panes.end() ||
      (insert_side && split.split.panes.size() >= kMaxSplitPanes)) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  const int pane = static_cast<int>(found - split.split.panes.begin());
  const bool replacement_is_pane =
      std::ranges::any_of(split.split.panes, [&](const DisplayedTab &shown) {
        return shown.tab_id == replacement.tab_id;
      });
  if (replacement.tab_id.value().empty() || replacement_is_pane ||
      replacement.profile_key != split.profile_key) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  // A tab another window shows stays there: replace never steals a claim.
  if (state_.DisplayingViewport(split.profile_key, replacement.tab_id)) {
    finish(TabSelectionOutcome::kClaimedByOtherViewport);
    return;
  }
  const std::vector<TabId> excluded =
      TabsDisplayedByOtherViewports(viewport_id, split.profile_key);
  presentation_backend_->BeginModelMutationSuppression();
  if (insert_side) {
    const int at = pane + (*insert_side == SplitSide::kRight ? 1 : 0);
    const bool inserted = RunPresentationTransaction(
        viewport_id,
        base::BindOnce(&PresentationBackend::InsertSplitPane,
                       base::Unretained(&*presentation_backend_), viewport_id,
                       split.host, split.profile_key, split.split, at,
                       replacement.tab_id, excluded),
        {},
        base::BindOnce(&PresentationBackend::UndoInsertSplitPane,
                       base::Unretained(&*presentation_backend_), viewport_id,
                       split.host, split.profile_key, split.split),
        "split-insert-pane");
    if (inserted) {
      presentation_backend_->Focus(viewport_id);
    }
    PublishIfChanged();
    presentation_backend_->EndModelMutationSuppression();
    finish(inserted ? TabSelectionOutcome::kSelected
                    : TabSelectionOutcome::kPresentationFailed);
    return;
  }
  // A background replacement keeps the existing focus, or the adjacent
  // survivor when the outgoing pane itself was active.
  int active = replacement_active ? pane : split.split.active_pane;
  if (!replacement_active && active == pane) {
    active = pane == 0 ? 1 : pane - 1;
  }
  const bool replaced = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(&PresentationBackend::ReplaceSplitPane,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     split.host, split.profile_key, split.split, pane,
                     replacement.tab_id, active, excluded),
      {},
      // The replaced tab stayed open, so replacing it back is the inverse;
      // only the exact original order and focus count as replayed.
      base::BindOnce(
          [](PresentationBackend *backend, const ViewportId &viewport_id,
             HostHandle host, const ProfileKey &profile_key,
             const DisplayedSplit &original, int pane,
             const std::vector<TabId> &excluded,
             const PresentationReplaceResult &replaced) {
            if (!replaced.displayed_split) {
              return false;
            }
            const PresentationReplaceResult back = backend->ReplaceSplitPane(
                viewport_id, host, profile_key, *replaced.displayed_split,
                pane, original.panes[pane].tab_id,
                original.active_pane, excluded);
            return back.success && back.displayed_split == original;
          },
          base::Unretained(&*presentation_backend_), viewport_id, split.host,
          split.profile_key, split.split, pane, excluded),
      "split-replace-pane");
  if (replaced) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  finish(replaced ? TabSelectionOutcome::kSelected
                  : TabSelectionOutcome::kPresentationFailed);
}

void WorkspaceCoordinator::ReduceOpenUrlReplacingOtherPane(
    ViewportId viewport_id, TabTarget source, std::string url,
    TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  if (url.empty()) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  auto resolved = ResolveDisplayedSplitTarget(viewport_id, source);
  if (const auto *refusal = std::get_if<TabSelectionOutcome>(&resolved)) {
    finish(*refusal);
    return;
  }
  const DisplayedSplitTarget split = std::get<DisplayedSplitTarget>(resolved);
  if (split.split.panes.size() != 2) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  // The OTHER pane is replaced; the source pane keeps the user's focus.
  const int pane = split.split.panes[0].tab_id == source.tab_id ? 1 : 0;
  const std::vector<TabId> excluded =
      TabsDisplayedByOtherViewports(viewport_id, split.profile_key);
  presentation_backend_->BeginModelMutationSuppression();
  const bool opened = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(&PresentationBackend::OpenUrlReplacingPane,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     split.host, split.profile_key, split.split, pane,
                     std::move(url), excluded),
      {},
      // The opened tab is part of the effect: put the replaced tab back,
      // read the original pair back, then close exactly the opened tab.
      base::BindOnce(
          [](PresentationBackend *backend, const ViewportId &viewport_id,
             HostHandle host, const ProfileKey &profile_key,
             const DisplayedSplit &original, int pane,
             const std::vector<TabId> &excluded,
             const PresentationReplaceResult &opened) {
            if (!opened.displayed_split) {
              return false;
            }
            const PresentationReplaceResult back = backend->ReplaceSplitPane(
                viewport_id, host, profile_key, *opened.displayed_split, pane,
                original.panes[pane].tab_id,
                original.active_pane, excluded);
            return back.success && back.displayed_split == original &&
                   backend->UnwindSplitEffect(host, profile_key, original,
                                              opened.opened_tabs,
                                              /*formed_split=*/false);
          },
          base::Unretained(&*presentation_backend_), viewport_id, split.host,
          split.profile_key, split.split, pane, excluded),
      "split-open-url-other-pane");
  if (opened) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  finish(opened ? TabSelectionOutcome::kSelected
                : TabSelectionOutcome::kPresentationFailed);
}

bool SavedSplitPresentation::IsValid() const {
  if (!IsValidSplitPaneCount(panes.size()) || active_pane < 0 ||
      static_cast<size_t>(active_pane) >= panes.size() ||
      !std::isfinite(ratio) || ratio <= 0.0 || ratio >= 1.0) {
    return false;
  }
  std::set<TabId> seen;
  for (const Pane &pane : panes) {
    if (pane.tab_id.value().empty() || pane.url.empty() ||
        !seen.insert(pane.tab_id).second) {
      return false;
    }
  }
  return true;
}

void WorkspaceCoordinator::ReducePresentSavedSplit(
    ViewportId viewport_id, ProfileKey profile_key,
    SavedSplitPresentation saved, TabSelectionCallback callback) {
  const auto finish = [&callback](TabSelectionOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  if (!viewport || viewport->pending || !space || !space->host ||
      space->profile_key != profile_key || !saved.IsValid()) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  for (const SavedSplitPresentation::Pane &pane : saved.panes) {
    const ViewportRecord *claimant =
        state_.DisplayingViewport(profile_key, pane.tab_id);
    if (claimant && claimant->id != viewport_id) {
      finish(TabSelectionOutcome::kClaimedByOtherViewport);
      return;
    }
  }
  const HostHandle host = *space->host;
  const std::optional<DisplayedPresentation> prior = viewport->displayed;
  const std::vector<TabId> excluded =
      TabsDisplayedByOtherViewports(viewport_id, profile_key);
  presentation_backend_->BeginModelMutationSuppression();
  const bool presented = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(&PresentationBackend::PresentSavedSplit,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     host, profile_key, std::move(saved), excluded),
      {},
      // Detach the split, unwind exactly what the effect created (the split
      // it formed and the rows it loaded), then replay the prior
      // presentation. A saved split is never left half loaded; a step that
      // fails leaves the rest to the Landing fail-closed path.
      base::BindOnce(
          [](WorkspaceCoordinator *self, const ViewportId &viewport_id,
             HostHandle host, const ProfileKey &profile_key,
             const std::optional<DisplayedPresentation> &prior,
             const PresentationReplaceResult &presented) {
            PresentationBackend &backend = *self->presentation_backend_;
            return presented.displayed_split && backend.Detach(viewport_id) &&
                   backend.UnwindSplitEffect(
                       host, profile_key, *presented.displayed_split,
                       presented.opened_tabs, presented.formed_split) &&
                   self->RestorePresentationReceipt(viewport_id, host,
                                                    profile_key, prior);
          },
          base::Unretained(this), viewport_id, host, profile_key, prior),
      "saved-split-present");
  if (presented) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  finish(presented ? TabSelectionOutcome::kSelected
                   : TabSelectionOutcome::kPresentationFailed);
}

void WorkspaceCoordinator::ReduceRefreshPresentation(ViewportId viewport_id,
                                                     RefreshCallback callback) {
  const auto finish = [&callback](RefreshOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  if (!viewport) {
    finish(RefreshOutcome::kInvalidRequest);
    return;
  }
  if (viewport->pending) {
    finish(RefreshOutcome::kSkippedPendingSelection);
    return;
  }
  if (!viewport->committed_space_id) {
    if (viewport->native_presentation_verification ==
        NativePresentationVerification::kUnverified) {
      // A removed Space has no host from which to reconstruct a presentation.
      // Retry the same checked full-detach effect retained by its quarantine
      // receipt; success verifies Landing and releases every host waiting on
      // this viewport. This is forward recovery, not an inferred inverse.
      if (!presentation_backend_->Detach(viewport_id)) {
        finish(RefreshOutcome::kPresentationFailed);
        return;
      }
      const Status verified =
          state_.SetDisplayedPresentation(viewport_id, std::nullopt);
      if (verified != Status::kOk) {
        finish(RefreshOutcome::kPresentationFailed);
        return;
      }
      MarkViewportNativeVerified(viewport_id);
      PublishIfChanged();
      finish(RefreshOutcome::kRefreshed);
      return;
    }
    finish(RefreshOutcome::kNoCommittedSpace);
    return;
  }
  const SpaceRecord *committed = state_.CommittedSpace(viewport_id);
  if (!committed) {
    finish(RefreshOutcome::kInvalidRequest);
    return;
  }
  if (state_.RemoteActiveTab(viewport_id)) {
    // The bring-it-here overlay has no native effect to reassert, and
    // auto-filling this Landing would steal the user's choice to leave the
    // tab where it is. Once the other viewport lets the tab go the derived
    // overlay is gone and the next refresh fills Landing as usual.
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
  const std::optional<HostHandle> host = committed->host;
  const ProfileKey profile_key = committed->profile_key;
  // Refresh preference keys on the ACTIVE displayed tab (a split's active
  // pane). The backend re-derives the FULL presentation from the host model: a
  // preferred/active tab inside a host split resolves the whole split, so a
  // split created around the displayed tab materializes here, and a dissolved
  // split collapses back to Single the same way.
  const DisplayedTab *displayed = viewport->active_displayed_tab();
  const bool keep_displayed =
      displayed &&
      (displayed->is_favorite || !DrivesSpaceHostActivation(state_, *viewport));
  std::optional<TabId> preferred_tab =
      keep_displayed ? std::make_optional(displayed->tab_id) : std::nullopt;
  // A shown pop-up that closed gives the viewport back to its opener.
  // Chromium's own pick after a close can be another tab, and never is a
  // favorite. A viewport that shows something else isn't touched.
  if (displayed) {
    if (auto opener = OpenerOfClosedPopup(profile_key, displayed->tab_id)) {
      preferred_tab = std::move(opener);
    }
  }
  // A focused fallback (the displayed tab closed and Chromium activated a
  // neighbour another viewport shows) moves host activation with it inside the
  // transaction, or stock commands keep targeting the neighbour.
  const bool refreshed = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(&PresentationBackend::Replace,
                     base::Unretained(&*presentation_backend_), viewport_id,
                     host, host, profile_key, preferred_tab,
                     /*require_target=*/false,
                     TabsDisplayedByOtherViewports(viewport_id, profile_key)),
      {}, {}, "presentation refresh");
  PublishIfChanged();
  finish(refreshed ? RefreshOutcome::kRefreshed
                   : RefreshOutcome::kPresentationFailed);
}

void WorkspaceCoordinator::ReduceSwitchContentEngine(
    ViewportId viewport_id, TabId tab_id, ContentEngineEffect effect,
    RefreshCallback callback) {
  const auto finish = [&callback](RefreshOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  if (!viewport || !effect) {
    finish(RefreshOutcome::kInvalidRequest);
    return;
  }
  if (viewport->pending) {
    finish(RefreshOutcome::kSkippedPendingSelection);
    return;
  }
  if (!viewport->committed_space_id || !viewport->displayed) {
    finish(RefreshOutcome::kNoCommittedSpace);
    return;
  }
  // A Peek's anchor recedes behind it; the swap waits for the Peek to close.
  const std::vector<const DisplayedTab *> displayed =
      viewport->all_displayed_tabs();
  if (state_.LivePeekPlacedIn(viewport_id) ||
      !std::ranges::any_of(displayed, [&tab_id](const DisplayedTab *tab) {
        return tab->tab_id == tab_id;
      })) {
    finish(RefreshOutcome::kInvalidRequest);
    return;
  }
  // The transaction re-commits exactly what is displayed: the engine is not a
  // WorkspaceState fact, and a tab keeps its claim through the switch.
  PresentationReplaceResult unchanged;
  if (const auto *single =
          std::get_if<DisplayedTab>(&*viewport->displayed)) {
    unchanged.displayed_tab = *single;
  } else {
    unchanged.displayed_split = std::get<DisplayedSplit>(*viewport->displayed);
  }
  const bool switched = RunPresentationTransaction(
      viewport_id,
      base::BindOnce(
          [](ContentEngineEffect run, PresentationReplaceResult result) {
            const ContentEngineEffectResult applied = std::move(run).Run();
            result.success = applied == ContentEngineEffectResult::kApplied;
            result.previous_restored =
                applied != ContentEngineEffectResult::kLost;
            return result;
          },
          std::move(effect), std::move(unchanged)),
      {}, {}, "content engine switch");
  if (switched) {
    presentation_backend_->Focus(viewport_id);
  }
  PublishIfChanged();
  finish(switched ? RefreshOutcome::kRefreshed
                  : RefreshOutcome::kPresentationFailed);
}

bool WorkspaceCoordinator::RunPresentationTransaction(
    const ViewportId &viewport_id,
    base::OnceCallback<PresentationReplaceResult()> effect,
    StagePresentationCallback stage, UndoPresentationCallback undo,
    const char *reason, base::OnceCallback<bool()> before_commit) {
  const SpaceRecord *prior_space = state_.CommittedSpace(viewport_id);
  const std::optional<HostHandle> prior_host =
      prior_space ? prior_space->host : std::nullopt;
  const ProfileKey prior_profile =
      prior_space ? prior_space->profile_key : ProfileKey();
  const ViewportRecord *prior_viewport = state_.FindViewport(viewport_id);
  const std::optional<DisplayedPresentation> prior_presentation =
      prior_viewport ? prior_viewport->displayed : std::nullopt;

  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays({viewport_id});
  if (!parked) {
    LOG(ERROR) << "tangent-diag: " << reason << " failed for viewport "
               << viewport_id.value() << ": its Peeks could not be parked";
    return false;
  }
  const PresentationReplaceResult replaced = std::move(effect).Run();
  if (!replaced.success) {
    LOG(ERROR) << "tangent-diag: " << reason << " failed for viewport "
               << viewport_id.value() << ": the native replace failed"
               << (replaced.previous_restored ? "" : " and did not restore");
    RestoreParkedPeeksOrDegrade(*parked);
    if (!replaced.previous_restored) {
      DegradeViewportToLanding(viewport_id, reason);
    }
    return false;
  }
  std::optional<DisplayedPresentation> presentation;
  if (replaced.displayed_split) {
    presentation = *replaced.displayed_split;
  } else if (replaced.displayed_tab) {
    presentation = *replaced.displayed_tab;
  }
  WorkspaceState candidate(state_);
  const Status staged =
      stage ? std::move(stage).Run(candidate, presentation)
            : candidate.SetDisplayedPresentation(viewport_id, presentation);
  const bool attached = staged == Status::kOk &&
      !(replaced.displayed_split && replaced.displayed_tab) &&
      AttachPeekOverlaysForCandidate(candidate, {viewport_id});
  if (!attached || (before_commit && !std::move(before_commit).Run())) {
    LOG(ERROR) << "tangent-diag: " << reason << " failed for viewport "
               << viewport_id.value() << ": "
               << (staged != Status::kOk
                       ? "the authority refused the attached presentation"
                   : attached ? "the final durable mutation failed"
                   : replaced.displayed_split && replaced.displayed_tab
                       ? "the backend reported both a split and a tab"
                       : "its Peeks could not be re-attached")
               << " (stage status " << static_cast<int>(staged) << ")";
    // The effect succeeded but its result cannot commit: replay the exact
    // pre-effect receipt, then the parked overlays. Whatever cannot be replayed
    // fails closed to Landing; nothing CHECKs.
    const bool ordinary_restored =
        undo ? std::move(undo).Run(replaced)
             : RestorePresentationReceipt(viewport_id, prior_host,
                                          prior_profile, prior_presentation);
    if (ordinary_restored) {
      RestoreParkedPeeksOrDegrade(*parked);
    } else {
      DegradeViewportToLanding(viewport_id, reason);
    }
    return false;
  }
  state_ = std::move(candidate);
  MarkViewportNativeVerified(viewport_id);
  ActivateDisplayedTabIfFocused(viewport_id);
  return true;
}

void WorkspaceCoordinator::RestoreParkedPeeksOrDegrade(
    const std::vector<PeekPlacementEffectReceipt> &parked) {
  if (peek_backend_->RestorePlacements(parked)) {
    return;
  }
  // A Peek that cannot be re-placed stays Parked. Its placement is derived from
  // the anchor favorite's display, so degrading the viewport that held it makes
  // the authority agree with the parked overlay instead of CHECK-crashing the
  // browser.
  for (const PeekPlacementEffectReceipt &receipt : parked) {
    if (receipt.effect.old_placement) {
      DegradeViewportToLanding(receipt.effect.old_placement->viewport_id,
                               "Peek placement replay failed");
    }
  }
  PublishIfChanged();
}

void WorkspaceCoordinator::DegradeViewportToLanding(
    const ViewportId &viewport_id, const char *reason) {
  const bool detached = presentation_backend_->Detach(viewport_id);
  const Status status =
      state_.DegradePresentationToLanding(viewport_id, detached);
  if (detached) {
    MarkViewportNativeVerified(viewport_id);
  }
  VLOG(1) << "tangent-diag: degraded viewport to Landing viewport="
          << viewport_id.value() << " reason=" << reason
          << " full_detach=" << detached
          << " state_status=" << static_cast<int>(status);
}

bool WorkspaceCoordinator::RestorePresentationReceipt(
    const ViewportId &viewport_id, std::optional<HostHandle> old_host,
    const ProfileKey &profile_key,
    const std::optional<DisplayedPresentation> &receipt) {
  if (!receipt) {
    return presentation_backend_->Detach(viewport_id);
  }

  std::optional<TabId> required_tab;
  if (const auto *single = std::get_if<DisplayedTab>(&*receipt)) {
    required_tab = single->tab_id;
  } else if (const auto *split = std::get_if<DisplayedSplit>(&*receipt)) {
    required_tab = split->panes[split->active_pane].tab_id;
  }
  CHECK(required_tab);
  const PresentationReplaceResult restored = presentation_backend_->Replace(
      viewport_id, std::nullopt, old_host, profile_key, required_tab,
      /*require_target=*/true,
      TabsDisplayedByOtherViewports(viewport_id, profile_key));
  if (!restored.success) {
    return false;
  }
  if (const auto *single = std::get_if<DisplayedTab>(&*receipt)) {
    return restored.displayed_tab == *single && !restored.displayed_split;
  }
  const auto *split = std::get_if<DisplayedSplit>(&*receipt);
  return split && restored.displayed_split == *split && !restored.displayed_tab;
}

void WorkspaceCoordinator::ReduceSetFavorite(
    SavedTarget target, TabId tab_id, bool favorite,
    std::optional<SavedRowPlacement> placement,
    FavoriteMutationCallback callback) {
  const auto finish = [&callback](FavoriteMutationOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const SpaceId &space_id = target.space_id;
  const std::string &saved_id = target.saved_id.value();
  const SpaceRecord *space = state_.FindSpace(space_id);
  if (!space || space->profile_key != target.profile_key || saved_id.empty() ||
      tab_id.value().empty()) {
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
  const bool placement_requested = placement.has_value();
  if (placement && favorite &&
      (resolved.is_favorite || !placement->folder_id.empty())) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kInvalidRequest);
    return;
  }
  const bool durable_needs_move =
      resolved.is_favorite != favorite || placement_requested;
  if (!live_needs_move && !durable_needs_move) {
    // Idempotent requests still honor the failure-to-UI/snap-back contract.
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kCommitted);
    return;
  }
  // Moving the tab out of its host dissolves any host split it is a pane of. A
  // displayed split is presentation, so it closes first through the one exact
  // split gateway, as its own receipted and published transition; the favorite
  // transaction below then moves a single tab whose undo is exact.
  if (const ViewportRecord *claimant =
          state_.DisplayingViewport(profile_key, tab_id)) {
    const DisplayedSplit *split =
        claimant->displayed
            ? std::get_if<DisplayedSplit>(&*claimant->displayed)
            : nullptr;
    if (split) {
      const ViewportId claimant_id = claimant->id;
      const DisplayedSplit closing = *split;
      const SpaceRecord *claimant_space = state_.CommittedSpace(claimant_id);
      if (claimant->pending || !claimant_space || !claimant_space->host ||
          claimant_space->profile_key != profile_key ||
          !CloseDisplayedSplit(claimant_id, *claimant_space->host,
                               profile_key, closing)) {
        favorite_backend_->SyncSavedTabs(profile_key);
        finish(FavoriteMutationOutcome::kLiveMoveFailed);
        return;
      }
    }
  }
  // An unfavorited row and its live instance land in ONE space, chosen by
  // the one demotion policy. A folder in another space than the one the
  // instance is on screen in cannot be honoured atomically, so it is refused
  // before any effect (rule 17).
  SpaceId row_space_id = space_id;
  if (!favorite) {
    row_space_id = DemotionTargetSpace(profile_key, tab_id, space_id);
    if (placement_requested && row_space_id != space_id) {
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kInvalidRequest);
      return;
    }
  }
  FavoriteTransaction transaction;
  transaction.profile_key = profile_key;
  transaction.recover_to_favorite = resolved.is_favorite;
  if (live_needs_move) {
    const FavoriteMutationOutcome planned = PlanFavoriteLiveMove(
        profile_key, tab_id, favorite, row_space_id, &transaction.moves);
    if (planned != FavoriteMutationOutcome::kCommitted) {
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(planned);
      return;
    }
  }
  if (!favorite) {
    if (const PeekRecord *peek =
            state_.FindPeek(ProfileScopedAnchor{profile_key, tab_id})) {
      transaction.peeks_to_retire.push_back(*peek);
    }
  }
  if (durable_needs_move) {
    transaction.durable_effect = base::BindOnce(
        [](FavoriteBackend *backend, SpaceId space_id, ProfileKey profile_key,
           std::string saved_id, bool favorite,
           std::optional<SavedRowPlacement> placement) {
          return backend->MoveBookmarkRow(space_id, profile_key, saved_id,
                                          favorite, std::move(placement));
        },
        base::Unretained(&*favorite_backend_), row_space_id, profile_key,
        saved_id, favorite, std::move(placement));
  }
  finish(RunFavoriteTransaction(std::move(transaction)));
}

SpaceId WorkspaceCoordinator::DemotionTargetSpace(
    const ProfileKey &profile_key, const TabId &tab_id,
    std::optional<SpaceId> command_space_id) const {
  // The ONE demotion policy. The instance follows the viewport that shows it,
  // so no viewport ever displays a tab from a space it has not committed.
  const ViewportRecord *claimant = state_.DisplayingViewport(profile_key, tab_id);
  if (claimant && claimant->committed_space_id) {
    return *claimant->committed_space_id;
  }
  if (command_space_id) {
    return *command_space_id;
  }
  const WorkspaceSnapshot snapshot = state_.Snapshot();
  for (const ViewportRecord &viewport : snapshot.viewports) {
    const SpaceRecord *space = viewport.committed_space_id
                                   ? state_.FindSpace(*viewport.committed_space_id)
                                   : nullptr;
    if (viewport.focused && space && space->profile_key == profile_key) {
      return space->id;
    }
  }
  for (const SpaceRecord &space : snapshot.spaces) {
    if (space.profile_key == profile_key) {
      return space.id;
    }
  }
  return SpaceId(std::string());
}

FavoriteMutationOutcome WorkspaceCoordinator::PlanFavoriteLiveMove(
    const ProfileKey &profile_key, const TabId &tab_id, bool to_favorites,
    const SpaceId &target_space_id, std::vector<FavoriteLiveMovePlan> *plans) {
  const SpaceRecord *target = state_.FindSpace(target_space_id);
  if (!target || target->profile_key != profile_key) {
    return FavoriteMutationOutcome::kTargetPreparationFailed;
  }
  const auto prior = std::ranges::find_if(*plans, [&](const auto &plan) {
    return plan.to_favorites == to_favorites &&
           plan.target_space_id == target_space_id;
  });
  const FavoriteTargetPreparation prepared =
      prior != plans->end()
          ? FavoriteTargetPreparation{true, prior->destination_host}
          : favorite_backend_->PrepareTargetHost(target_space_id, profile_key,
                                                 to_favorites);
  const bool newly_prepared = prepared.space_host && !target->host &&
                              prior == plans->end();
  if (!prepared.success ||
      (prepared.space_host &&
       (!IsHostOf(*prepared.space_host, target_space_id, profile_key) ||
        (target->host && target->host != prepared.space_host->handle)))) {
    if (newly_prepared) {
      host_backend_->RetireHost(prepared.space_host->handle);
    }
    return FavoriteMutationOutcome::kTargetPreparationFailed;
  }
  const ViewportRecord *claimant = state_.DisplayingViewport(profile_key, tab_id);
  plans->push_back(FavoriteLiveMovePlan{
      tab_id, to_favorites, target_space_id, claimant && claimant->focused,
      prepared.space_host, newly_prepared});
  return FavoriteMutationOutcome::kCommitted;
}

FavoriteMutationOutcome WorkspaceCoordinator::RunFavoriteTransaction(
    FavoriteTransaction transaction) {
  const ProfileKey &profile_key = transaction.profile_key;
  const auto retire_prepared_hosts = [&] {
    for (const FavoriteLiveMovePlan &plan : transaction.moves) {
      if (plan.bind_destination_host) {
        host_backend_->RetireHost(plan.destination_host->handle);
      }
    }
  };
  const auto reject = [&](FavoriteMutationOutcome outcome) {
    retire_prepared_hosts();
    favorite_backend_->SyncSavedTabs(profile_key);
    return outcome;
  };

  // Validate: every resulting fact is staged on a candidate before any
  // effect, so the commit after the effects cannot fail.
  WorkspaceState candidate(state_);
  for (const FavoriteLiveMovePlan &plan : transaction.moves) {
    if (plan.bind_destination_host &&
        !candidate.FindSpace(plan.target_space_id)->host &&
        candidate.BindHost(plan.target_space_id, profile_key,
                           plan.destination_host->handle) != Status::kOk) {
      return reject(FavoriteMutationOutcome::kTargetPreparationFailed);
    }
    // The claimant shows the tab single; it re-records the destination host's
    // kind. A displayed split closes through its own gateway before any
    // favorite transaction and is never edited inside one.
    const ViewportRecord *claimant =
        candidate.DisplayingViewport(profile_key, plan.tab_id);
    if (claimant && claimant->displayed &&
        std::holds_alternative<DisplayedSplit>(*claimant->displayed)) {
      return reject(FavoriteMutationOutcome::kInvalidRequest);
    }
    if (claimant &&
        candidate.SetDisplayedTab(
            claimant->id, DisplayedTab{plan.tab_id, plan.to_favorites}) !=
            Status::kOk) {
      return reject(FavoriteMutationOutcome::kInvalidRequest);
    }
  }
  for (const PeekRecord &peek : transaction.peeks_to_retire) {
    if (candidate.ErasePeek(peek.target()) != Status::kOk) {
      return reject(FavoriteMutationOutcome::kInvalidRequest);
    }
  }
  if (!favorite_backend_->BeginProjectionSuppression(profile_key)) {
    return reject(FavoriteMutationOutcome::kProjectionSuppressionFailed);
  }

  // Effects, each with its exact receipt.
  std::vector<FavoriteLiveMoveReceipt> receipts;
  const auto undo_live_moves = [&]() -> bool {
    bool exact = true;
    for (auto it = receipts.rbegin(); it != receipts.rend(); ++it) {
      exact = favorite_backend_->UndoLiveInstanceMove(*it) && exact;
    }
    if (exact) {
      return true;
    }
    // A foreign writer invalidated an exact receipt. Fail the displaying
    // viewports closed, then forward-recover each instance to the durable
    // membership the bookmark row keeps after this rejection.
    for (const FavoriteLiveMoveReceipt &receipt : receipts) {
      if (const ViewportRecord *claimant =
              state_.DisplayingViewport(profile_key, receipt.tab_id)) {
        DegradeViewportToLanding(claimant->id,
                                 "favorite exact rollback failed");
      }
    }
    for (const FavoriteLiveMoveReceipt &receipt : receipts) {
      if (!favorite_backend_->RecoverLiveInstanceToDurableState(
              receipt.space_id, profile_key, receipt.tab_id,
              transaction.recover_to_favorite, receipt.prepared_space_host)) {
        LOG(ERROR) << "tangent-diag: favorite rollback and fail-closed "
                      "forward recovery both failed tab="
                   << receipt.tab_id.value();
        continue;
      }
      // Recovery into a host this transaction prepared puts a tab in it, so
      // that host is bound, never retired with the tab inside.
      if (!transaction.recover_to_favorite && receipt.prepared_space_host) {
        for (FavoriteLiveMovePlan &plan : transaction.moves) {
          if (plan.bind_destination_host &&
              plan.destination_host->handle == *receipt.prepared_space_host &&
              state_.BindHost(receipt.space_id, profile_key,
                              *receipt.prepared_space_host) == Status::kOk) {
            plan.bind_destination_host = false;
          }
        }
      }
    }
    PublishIfChanged();
    return false;
  };
  // An outside writer's rows stay as written, so replaying the exact receipts
  // would put instances back where no row wants them. Every planned instance
  // converges on its destination instead; one already moved there is left
  // alone.
  const auto recover_planned_forward = [&] {
    for (const FavoriteLiveMovePlan &plan : transaction.moves) {
      if (const ViewportRecord *claimant =
              state_.DisplayingViewport(profile_key, plan.tab_id)) {
        DegradeViewportToLanding(claimant->id,
                                 "outside favorite write could not be followed");
      }
    }
    for (FavoriteLiveMovePlan &plan : transaction.moves) {
      const std::optional<HostHandle> prepared =
          plan.bind_destination_host
              ? std::make_optional(plan.destination_host->handle)
              : std::nullopt;
      if (!favorite_backend_->RecoverLiveInstanceToDurableState(
              plan.target_space_id, profile_key, plan.tab_id,
              plan.to_favorites, prepared)) {
        LOG(ERROR) << "tangent-diag: an instance could not follow its "
                      "outside-written row tab="
                   << plan.tab_id.value();
        continue;
      }
      if (prepared && !plan.to_favorites &&
          state_.BindHost(plan.target_space_id, profile_key, *prepared) ==
              Status::kOk) {
        plan.bind_destination_host = false;
      }
    }
    PublishIfChanged();
  };
  // Set only once every Peek retirement placement verified.
  std::optional<std::vector<PeekPlacementEffectReceipt>> peek_receipts;
  const auto fail = [&](FavoriteMutationOutcome outcome) {
    if (transaction.follows_outside_writer) {
      recover_planned_forward();
      if (peek_receipts) {
        RestoreParkedPeeksOrDegrade(*peek_receipts);
      }
      favorite_backend_->EndProjectionSuppression(profile_key);
      return reject(outcome);
    }
    const bool exact = undo_live_moves();
    if (peek_receipts) {
      RestoreParkedPeeksOrDegrade(*peek_receipts);
    }
    favorite_backend_->EndProjectionSuppression(profile_key);
    return reject(exact ? outcome : FavoriteMutationOutcome::kRollbackFailed);
  };
  for (const FavoriteLiveMovePlan &plan : transaction.moves) {
    std::optional<FavoriteLiveMoveReceipt> receipt =
        favorite_backend_->MoveLiveInstance(
            plan.target_space_id, profile_key, plan.tab_id, plan.to_favorites,
            plan.activate_target,
            plan.destination_host
                ? std::make_optional(plan.destination_host->handle)
                : std::nullopt);
    if (!receipt || receipt->space_id != plan.target_space_id ||
        receipt->profile_key != profile_key || receipt->tab_id != plan.tab_id ||
        receipt->moved_to_favorite != plan.to_favorites) {
      return fail(FavoriteMutationOutcome::kLiveMoveFailed);
    }
    receipts.push_back(std::move(*receipt));
  }
  std::vector<PeekPlacementEffect> effects;
  for (const PeekRecord &peek : transaction.peeks_to_retire) {
    // Only a Live Peek can be attached. An Opening Peek has no native placement
    // yet (attaching is the Live commit's effect), so the candidate erases it
    // and it retires after the commit with no detach, as an Opening dismissal
    // does. Building an "old placement" for it made every unfavorite of its
    // anchor fail validation and roll back.
    if (peek.phase == PeekPhase::kLive) {
      effects.push_back(PeekPlacementEffect{
          peek.target(), state_.PlacementForPeek(peek.anchor), std::nullopt});
    }
  }
  if (!effects.empty()) {
    // ApplyPlacements replays the old placement itself on failure.
    std::optional<std::vector<PeekPlacementEffectReceipt>> applied =
        peek_backend_->ApplyPlacements(effects);
    if (!applied || applied->size() != effects.size() ||
        std::ranges::any_of(*applied, [](const auto &receipt) {
          return !receipt.new_verified;
        })) {
      return fail(FavoriteMutationOutcome::kLiveMoveFailed);
    }
    peek_receipts = std::move(applied);
  }
  if (transaction.durable_effect &&
      !std::move(transaction.durable_effect).Run()) {
    return fail(FavoriteMutationOutcome::kDurableMutationFailed);
  }

  // Where each Opening Peek's anchor is shown, read before the commit: an
  // unfavorited anchor stops being a Peek placement in the committed state.
  std::vector<std::optional<PeekPlacement>> retired_placements;
  for (const PeekRecord &peek : transaction.peeks_to_retire) {
    retired_placements.push_back(state_.PlacementForPeek(peek.anchor));
  }

  // Commit and publish exactly once. SyncSavedTabsToGpui is suppressed until
  // EndProjectionSuppression, so both projections see the completed state.
  state_ = std::move(candidate);
  PublishIfChanged();
  favorite_backend_->EndProjectionSuppression(profile_key);
  for (size_t i = 0; i < transaction.peeks_to_retire.size(); ++i) {
    const PeekRecord &peek = transaction.peeks_to_retire[i];
    // The user clicked a link to open this Peek; the transaction, not the
    // user, cancelled it, so the consumed navigation opens as a space tab.
    // Its URL is read before retirement destroys the Peek's contents.
    if (peek.phase == PeekPhase::kOpening) {
      RecoverConsumedPeekNavigation(peek, retired_placements[i]);
    }
    if (!peek_backend_->Retire(peek)) {
      LOG(ERROR) << "tangent-diag: committed Peek retirement failed";
    }
  }
  return FavoriteMutationOutcome::kCommitted;
}

void WorkspaceCoordinator::ReduceMoveTabSelection(
    ViewportId viewport_id,
    SpaceId source_id,
    SpaceId destination_id,
    std::vector<SidebarTabTarget> rows,
    std::optional<workspace::OverviewPlacement> overview) {
  const auto* viewport = state_.FindViewport(viewport_id);
  const auto* source = state_.FindSpace(source_id);
  const auto* destination = state_.FindSpace(destination_id);
  if (!viewport || viewport->pending || viewport->sealed_ephemeral || !source ||
      !destination || !destination->host || rows.empty() ||
      destination->id == source_id || source->ephemeral_owner ||
      destination->ephemeral_owner ||
      (overview ? (rows.size() != 1 ||
                           overview->profile != destination->profile_key)
                        : (source != state_.CommittedSpace(viewport_id) ||
                           source->profile_key != destination->profile_key))) {
    return;
  }

  const ProfileKey profile = source->profile_key;
  const ProfileKey target_profile = destination->profile_key;
  const bool reopen = profile != target_profile;
  const auto prior = viewport->displayed;
  std::vector<SelectionTabMoveResolution> plan;
  std::set<TabId> seen;
  bool replace_displayed = false;
  for (const auto& row : rows) {
    auto tab = favorite_backend_->ResolveSelectionTabMove(
        source_id, destination_id, profile, row,
        overview ? overview->before : std::nullopt);
    if (!tab || !seen.insert(tab->tab_id).second) {
      return;
    }
    const auto* claimant = state_.DisplayingViewport(profile, tab->tab_id);
    if (claimant && (claimant->id != viewport_id || !source->host ||
                     source != state_.CommittedSpace(viewport_id))) {
      return;
    }
    replace_displayed |= claimant != nullptr;
    plan.push_back(std::move(*tab));
  }
  if (!favorite_backend_->BeginProjectionSuppression(profile)) {
    return;
  }

  if (reopen && !favorite_backend_->BeginProjectionSuppression(target_profile)) {
    favorite_backend_->EndProjectionSuppression(profile);
    return;
  }
  std::optional<ProfileTabMoveReceipt> transfer;
  const auto finish = [&]() {
    return !transfer || !transfer->remove_original_row ||
           std::move(transfer->remove_original_row).Run();
  };
  using MoveReceipt =
      std::variant<SavedRowSpaceMoveReceipt, SavedSpaceLiveMoveReceipt>;
  std::vector<MoveReceipt> receipts;
  const auto replay = [&]() {
    bool restored = !transfer || std::move(transfer->undo).Run();
    for (const auto& receipt : base::Reversed(receipts)) {
      if (const auto* saved = std::get_if<SavedRowSpaceMoveReceipt>(&receipt)) {
        restored = favorite_backend_->UndoSavedRowMove(*saved) && restored;
      } else {
        restored = favorite_backend_->UndoSavedSpaceLiveMove(
                       std::get<SavedSpaceLiveMoveReceipt>(receipt)) &&
                   restored;
      }
    }
    if (!restored) {
      LOG(ERROR) << "tangent-diag: tab selection move rollback failed";
    }
    return restored;
  };
  const auto move = [&]() {
    if (reopen) {
      transfer = favorite_backend_->ReopenInProfile(*source, *destination,
                                                    plan.front());
      return transfer.has_value();
    }
    for (const auto& tab : plan) {
      if (tab.saved_id) {
        auto durable = favorite_backend_->MoveSavedRowBetweenSpaces(
            source_id, destination_id, profile, tab.tab_id, *tab.saved_id,
            tab.insertion);
        if (!durable) {
          return false;
        }
        const bool placed = !tab.insertion || durable->target_index == *tab.insertion;
        receipts.emplace_back(std::move(*durable));
        if (!placed) {
          return false;
        }
      }
      if (tab.live) {
        auto live = favorite_backend_->MoveSavedLiveInstanceBetweenSpaces(
            source_id, destination_id, profile, tab.tab_id,
            tab.saved_id ? std::nullopt : tab.insertion);
        if (!live) {
          return false;
        }
        const bool placed = tab.saved_id || !tab.insertion ||
            (live->host_move && live->host_move->target_index == *tab.insertion);
        receipts.emplace_back(std::move(*live));
        if (!placed) {
          return false;
        }
      }
    }
    return true;
  };
  if (replace_displayed) {
    const HostHandle host = *source->host;
    const auto restore = [&]() {
      const bool restored = replay();
      return RestorePresentationReceipt(viewport_id, host, profile, prior) &&
             restored;
    };
    const auto effect = [&]() {
      if (presentation_backend_->Detach(viewport_id) && move()) {
        const auto replaced = presentation_backend_->Replace(
            viewport_id, host, host, profile, std::nullopt,
            /*require_target=*/false,
            TabsDisplayedByOtherViewports(viewport_id, profile));
        if (replaced.success) {
          return replaced;
        }
      }
      PresentationReplaceResult failed;
      failed.previous_restored = restore();
      return failed;
    };
    RunPresentationTransaction(
        viewport_id,
        base::BindOnce([](const decltype(effect)* run) { return (*run)(); },
                       base::Unretained(&effect)),
        {},
        base::BindOnce(
            [](const decltype(restore)* run, const PresentationReplaceResult&) {
              return (*run)();
            },
            base::Unretained(&restore)),
        "move tab selection",
        base::BindOnce([](const decltype(finish)* run) { return (*run)(); },
                       base::Unretained(&finish)));
    PublishIfChanged();
  } else if (!move() || !finish()) {
    replay();
  }
  // Destroy the retired source under the same observation barrier.
  transfer.reset();
  if (reopen) {
    favorite_backend_->EndProjectionSuppression(target_profile);
  }
  favorite_backend_->EndProjectionSuppression(profile);
  favorite_backend_->SyncSavedTabs(profile);
}

void WorkspaceCoordinator::ReduceMoveTabBetweenSpaces(
    SpaceId source_space_id, SpaceId target_space_id, TabId tab_id,
    std::optional<size_t> target_index, ExternalSavedRowMoveCallback callback) {
  const auto finish = [&callback](ExternalSavedRowMoveOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const SpaceRecord *source = state_.FindSpace(source_space_id);
  const SpaceRecord *target = state_.FindSpace(target_space_id);
  if (!source || !target || source_space_id == target_space_id ||
      source->profile_key != target->profile_key || tab_id.value().empty()) {
    finish(ExternalSavedRowMoveOutcome::kInvalidRequest);
    return;
  }
  const ProfileKey profile_key = source->profile_key;
  const ExtensionTabMoveResolution resolved =
      favorite_backend_->ResolveExtensionTabMove(
          source_space_id, target_space_id, profile_key, tab_id);
  if (!resolved.success) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(ExternalSavedRowMoveOutcome::kInvalidRequest);
    return;
  }
  if (state_.DisplayingViewport(profile_key, tab_id)) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(ExternalSavedRowMoveOutcome::kClaimedByViewport);
    return;
  }
  if (!favorite_backend_->BeginProjectionSuppression(profile_key)) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(ExternalSavedRowMoveOutcome::kProjectionSuppressionFailed);
    return;
  }

  std::optional<SavedRowSpaceMoveReceipt> durable_receipt;
  if (resolved.saved_id) {
    durable_receipt = favorite_backend_->MoveSavedRowBetweenSpaces(
        source_space_id, target_space_id, profile_key, tab_id,
        *resolved.saved_id, target_index);
    if (!durable_receipt ||
        durable_receipt->source_space_id != source_space_id ||
        durable_receipt->target_space_id != target_space_id ||
        durable_receipt->profile_key != profile_key ||
        durable_receipt->tab_id != tab_id ||
        durable_receipt->saved_id != *resolved.saved_id) {
      favorite_backend_->EndProjectionSuppression(profile_key);
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(ExternalSavedRowMoveOutcome::kDurableMutationFailed);
      return;
    }
  }

  const std::optional<SavedSpaceLiveMoveReceipt> live_receipt =
      favorite_backend_->MoveSavedLiveInstanceBetweenSpaces(
          source_space_id, target_space_id, profile_key, tab_id, target_index);
  if (!live_receipt || live_receipt->source_space_id != source_space_id ||
      live_receipt->target_space_id != target_space_id ||
      live_receipt->profile_key != profile_key ||
      live_receipt->tab_id != tab_id) {
    const bool durable_restored =
        !durable_receipt ||
        favorite_backend_->UndoSavedRowMove(*durable_receipt);
    favorite_backend_->EndProjectionSuppression(profile_key);
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(durable_restored ? ExternalSavedRowMoveOutcome::kLiveMoveFailed
                            : ExternalSavedRowMoveOutcome::kRollbackFailed);
    return;
  }

  favorite_backend_->EndProjectionSuppression(profile_key);
  favorite_backend_->SyncSavedTabs(profile_key);
  finish(ExternalSavedRowMoveOutcome::kCommitted);
}

void WorkspaceCoordinator::ReduceReconcileExternalSavedRowMove(
    SpaceId source_space_id, SpaceId target_space_id, TabId tab_id,
    std::optional<size_t> target_index, ExternalSavedRowMoveCallback callback) {
  const auto finish = [&callback](ExternalSavedRowMoveOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const SpaceRecord *source = state_.FindSpace(source_space_id);
  const SpaceRecord *target = state_.FindSpace(target_space_id);
  if (!source || !target || source_space_id == target_space_id ||
      source->profile_key != target->profile_key || tab_id.value().empty()) {
    finish(ExternalSavedRowMoveOutcome::kInvalidRequest);
    return;
  }
  const ProfileKey profile_key = source->profile_key;
  const SavedSpaceLiveResolution resolved =
      favorite_backend_->ResolveSavedSpaceLiveInstance(
          source_space_id, target_space_id, profile_key, tab_id);
  if (!resolved.success) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(ExternalSavedRowMoveOutcome::kInvalidRequest);
    return;
  }
  if (!resolved.has_live_instance || resolved.live_in_target) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(ExternalSavedRowMoveOutcome::kCommitted);
    return;
  }
  // Moving a claimed contents would require a native presentation
  // transaction as well. Reject this external write so the bridge restores
  // its BookmarkModel receipt instead of splitting presentation ownership.
  if (state_.DisplayingViewport(profile_key, tab_id)) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(ExternalSavedRowMoveOutcome::kClaimedByViewport);
    return;
  }
  if (!favorite_backend_->BeginProjectionSuppression(profile_key)) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(ExternalSavedRowMoveOutcome::kProjectionSuppressionFailed);
    return;
  }
  const std::optional<SavedSpaceLiveMoveReceipt> receipt =
      favorite_backend_->MoveSavedLiveInstanceBetweenSpaces(
          source_space_id, target_space_id, profile_key, tab_id, target_index);
  favorite_backend_->EndProjectionSuppression(profile_key);
  favorite_backend_->SyncSavedTabs(profile_key);
  if (!receipt || receipt->source_space_id != source_space_id ||
      receipt->target_space_id != target_space_id ||
      receipt->profile_key != profile_key || receipt->tab_id != tab_id) {
    finish(ExternalSavedRowMoveOutcome::kLiveMoveFailed);
    return;
  }
  finish(ExternalSavedRowMoveOutcome::kCommitted);
}

void WorkspaceCoordinator::ReduceDemoteFavoriteInstance(
    ProfileKey profile_key, TabId tab_id, FavoriteMutationCallback callback) {
  std::vector<TabId> tab_ids;
  tab_ids.push_back(std::move(tab_id));
  ReduceDemoteFavoriteInstances(
      std::move(profile_key), std::move(tab_ids), std::move(callback));
}

void WorkspaceCoordinator::ReduceDemoteFavoriteInstances(
    ProfileKey profile_key, std::vector<TabId> tab_ids,
    FavoriteMutationCallback callback) {
  const auto finish = [&callback](FavoriteMutationOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  if (profile_key.value().empty() || tab_ids.empty()) {
    finish(FavoriteMutationOutcome::kInvalidRequest);
    return;
  }
  std::ranges::sort(tab_ids, [](const TabId &left, const TabId &right) {
    return left.value() < right.value();
  });
  if (std::ranges::adjacent_find(tab_ids) != tab_ids.end() ||
      std::ranges::any_of(tab_ids, [](const TabId &tab_id) {
        return tab_id.value().empty();
      })) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kInvalidRequest);
    return;
  }
  // Tangent rebound the row before calling (the deliberate demotion), and the
  // bridge undoes that write if this transaction is rejected, so recovery
  // targets favorite membership.
  FavoriteTransaction transaction;
  transaction.profile_key = profile_key;
  transaction.recover_to_favorite = true;
  const auto reject_planning = [&](FavoriteMutationOutcome outcome) {
    for (const FavoriteLiveMovePlan &plan : transaction.moves) {
      if (plan.bind_destination_host) {
        host_backend_->RetireHost(plan.destination_host->handle);
      }
    }
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(outcome);
  };
  for (const TabId &tab_id : tab_ids) {
    if (const PeekRecord *peek =
            state_.FindPeek(ProfileScopedAnchor{profile_key, tab_id})) {
      transaction.peeks_to_retire.push_back(*peek);
    }
    const FavoriteLiveResolution resolved =
        favorite_backend_->ResolveFavoriteLiveInstance(profile_key, tab_id);
    if (!resolved.success) {
      reject_planning(FavoriteMutationOutcome::kInvalidRequest);
      return;
    }
    if (!resolved.has_live_instance || !resolved.live_is_favorite) {
      continue;
    }
    const FavoriteMutationOutcome planned = PlanFavoriteLiveMove(
        profile_key, tab_id, /*to_favorites=*/false,
        DemotionTargetSpace(profile_key, tab_id, std::nullopt),
        &transaction.moves);
    if (planned != FavoriteMutationOutcome::kCommitted) {
      reject_planning(planned);
      return;
    }
  }
  if (transaction.moves.empty() && transaction.peeks_to_retire.empty()) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kCommitted);
    return;
  }
  finish(RunFavoriteTransaction(std::move(transaction)));
}

void WorkspaceCoordinator::ReduceFollowOutsideFavoriteWrites(
    ProfileKey profile_key, std::vector<OutsideFavoriteWrite> writes,
    OutsideFavoriteWriteCallback callback) {
  // The rows already changed and stay changed: the BookmarkModel is the
  // authority and an outside writer's change is a fact, not a request. Each
  // live instance follows its row. One that cannot is recovered forward to the
  // row, and no outcome here asks the bridge to restore a bookmark.
  FavoriteTransaction transaction;
  transaction.profile_key = profile_key;
  transaction.follows_outside_writer = true;
  std::vector<OutsideFavoriteWrite> unfollowable;
  std::set<std::string> seen;
  for (const OutsideFavoriteWrite &write : writes) {
    if (profile_key.value().empty() || write.tab_id.value().empty() ||
        !seen.insert(write.tab_id.value()).second) {
      continue;
    }
    if (!write.favorite) {
      if (const PeekRecord *peek = state_.FindPeek(
              ProfileScopedAnchor{profile_key, write.tab_id})) {
        transaction.peeks_to_retire.push_back(*peek);
      }
    }
    const FavoriteLiveResolution resolved =
        favorite_backend_->ResolveFavoriteLiveInstance(profile_key,
                                                       write.tab_id);
    if (resolved.success &&
        (!resolved.has_live_instance ||
         resolved.live_is_favorite == write.favorite)) {
      continue;
    }
    const SpaceId target =
        DemotionTargetSpace(profile_key, write.tab_id, write.space_id);
    if (!resolved.success ||
        PlanFavoriteLiveMove(profile_key, write.tab_id, write.favorite, target,
                             &transaction.moves) !=
            FavoriteMutationOutcome::kCommitted) {
      unfollowable.push_back(
          OutsideFavoriteWrite{write.tab_id, write.favorite, target});
    }
  }
  for (const OutsideFavoriteWrite &write : unfollowable) {
    if (const ViewportRecord *claimant =
            state_.DisplayingViewport(profile_key, write.tab_id)) {
      DegradeViewportToLanding(claimant->id,
                               "outside favorite write could not be planned");
    }
  }
  FavoriteMutationOutcome outcome = FavoriteMutationOutcome::kCommitted;
  if (!transaction.moves.empty() || !transaction.peeks_to_retire.empty()) {
    outcome = RunFavoriteTransaction(std::move(transaction));
  }
  for (const OutsideFavoriteWrite &write : unfollowable) {
    // With no host for the row's space this unloads the instance: the row
    // is the complete durable state, and nothing else may hold the tab.
    if (!favorite_backend_->RecoverLiveInstanceToDurableState(
            *write.space_id, profile_key, write.tab_id, write.favorite)) {
      LOG(ERROR) << "tangent-diag: an instance could not follow its "
                    "outside-written row tab="
                 << write.tab_id.value();
    }
  }
  PublishIfChanged();
  favorite_backend_->SyncSavedTabs(profile_key);
  if (callback) {
    std::move(callback).Run(unfollowable.empty() &&
                                    outcome ==
                                        FavoriteMutationOutcome::kCommitted
                                ? OutsideFavoriteWriteOutcome::kFollowed
                                : OutsideFavoriteWriteOutcome::kRecoveredForward);
  }
}

void WorkspaceCoordinator::ReduceRemoveSavedRow(
    SavedTarget target, TabId tab_id, FavoriteMutationCallback callback) {
  const auto finish = [&callback](FavoriteMutationOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const SpaceId &space_id = target.space_id;
  const std::string &saved_id = target.saved_id.value();
  const SpaceRecord *space = state_.FindSpace(space_id);
  if (!space || space->profile_key != target.profile_key || saved_id.empty() ||
      tab_id.value().empty()) {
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
  FavoriteTransaction transaction;
  transaction.profile_key = profile_key;
  transaction.recover_to_favorite = resolved.is_favorite;
  // A live favorite is demoted first, by the same policy as unfavoriting,
  // then its row is removed.
  if (resolved.is_favorite && resolved.live_is_favorite.value_or(false)) {
    const FavoriteMutationOutcome planned = PlanFavoriteLiveMove(
        profile_key, tab_id, /*to_favorites=*/false,
        DemotionTargetSpace(profile_key, tab_id, space_id),
        &transaction.moves);
    if (planned != FavoriteMutationOutcome::kCommitted) {
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(planned);
      return;
    }
  }
  if (const PeekRecord *peek =
          state_.FindPeek(ProfileScopedAnchor{profile_key, tab_id})) {
    transaction.peeks_to_retire.push_back(*peek);
  }
  transaction.durable_effect = base::BindOnce(
      [](FavoriteBackend *backend, SpaceId space_id, ProfileKey profile_key,
         std::string saved_id) {
        return backend->RemoveBookmarkRow(space_id, profile_key, saved_id);
      },
      base::Unretained(&*favorite_backend_), space_id, profile_key, saved_id);
  finish(RunFavoriteTransaction(std::move(transaction)));
}

std::optional<HostHandle>
WorkspaceCoordinator::ResolveOrPrepareSpaceHost(const SpaceRecord &space) {
  if (space.host) {
    return *space.host;
  }
  const FavoriteTargetPreparation prepared = favorite_backend_->PrepareTargetHost(
      space.id, space.profile_key, /*favorite=*/false);
  if (!prepared.success || !prepared.space_host ||
      !IsHostOf(*prepared.space_host, space.id, space.profile_key)) {
    if (prepared.space_host) {
      host_backend_->RetireHost(prepared.space_host->handle);
    }
    return std::nullopt;
  }
  // An unbound host is invisible to every later reducer, so the next caller
  // would prepare another one and strand this one's tabs. Bind it before any
  // effect puts a tab in it.
  const HostHandle handle = prepared.space_host->handle;
  if (state_.BindHost(space.id, space.profile_key, handle) != Status::kOk) {
    host_backend_->RetireHost(handle);
    return std::nullopt;
  }
  PublishIfChanged();
  return handle;
}

void WorkspaceCoordinator::RecoverConsumedPeekNavigation(
    const PeekRecord &record, std::optional<PeekPlacement> placement) {
  const GURL url = peek_backend_->PeekRecoveryURL(record);
  if (!url.is_valid() || !placement) {
    VLOG(1) << "tangent-diag: consumed peek navigation lost, no recovery "
               "route (url valid=" << url.is_valid() << ")";
    return;
  }
  VLOG(1) << "tangent-diag: peek completion failed; rerouting consumed "
             "navigation to the committed space";
  OpenFavoriteFallthroughTab(placement->viewport_id, url, /*foreground=*/true);
}

void WorkspaceCoordinator::ReduceNavigatePeek(PeekNavigationRequest request) {
  const PeekTarget target = request.target.resource_target();
  const PeekRecord *current = state_.FindPeek(target);
  const std::optional<PeekPlacement> placement =
      current ? state_.PlacementForPeek(current->anchor) : std::nullopt;
  bool valid = current && current->phase == PeekPhase::kLive && placement &&
               placement->viewport_id == request.target.source_viewport_id &&
               request.destination.is_valid();
  if (valid && request.route_to_committed_space) {
    const SpaceRecord *space =
        state_.CommittedSpace(request.target.source_viewport_id);
    valid = space && space->profile_key == request.target.profile_key &&
            space->id == request.destination_space_id;
    if (valid) {
      // A viewport displaying a favourite is exactly the hostless case
      // promotion prepares lazily; routed navigation gets the same treatment —
      // the alternative dropped a link the gateway had already consumed.
      const std::optional<HostHandle> host = ResolveOrPrepareSpaceHost(*space);
      valid = host.has_value();
      if (valid) {
        request.destination_host = *host;
      }
    }
    if (!valid) {
      // The click must stay visible: degrade to navigating the Peek's own
      // page rather than discarding the consumed navigation.
      VLOG(1) << "tangent-diag: peek routed navigation degraded to in-peek "
                 "load, space routing unavailable";
      request.route_to_committed_space = false;
      request.destination_space_id = SpaceId(std::string());
      request.destination_host.reset();
      valid = current && current->phase == PeekPhase::kLive && placement;
    }
  } else if (valid) {
    valid = request.destination_space_id.value().empty() &&
            !request.destination_host;
  }
  if (valid && peek_backend_->Navigate(request)) {
    return;
  }
  // The renderer gateway consumed Chromium's navigation, so the URL must land
  // somewhere. The Peek is gone, moved, or refused the load: open it as a tab
  // in the source viewport's committed space instead.
  if (!request.destination.is_valid()) {
    VLOG(1) << "tangent-diag: peek navigation without a valid destination";
    return;
  }
  const std::optional<ViewportId> landing = PeekLinkLandingViewport(request.target);
  if (!landing) {
    LOG(ERROR) << "tangent-diag: peek navigation has no window on its profile";
    return;
  }
  VLOG(1) << "tangent-diag: peek navigation falls through to a space tab "
             "valid="
          << valid;
  OpenFavoriteFallthroughTab(*landing, request.destination, request.foreground);
}

std::optional<ViewportId> WorkspaceCoordinator::PeekLinkLandingViewport(
    const PeekCommandTarget &target) const {
  const auto lands = [&](const ViewportRecord *viewport) {
    const SpaceRecord *space =
        viewport ? state_.CommittedSpace(viewport->id) : nullptr;
    return space && space->profile_key == target.profile_key;
  };
  // The Peek's own viewport, while it still has a committed space.
  if (const ViewportRecord *source =
          state_.FindViewport(target.source_viewport_id);
      source && state_.CommittedSpace(source->id)) {
    return source->id;
  }
  // A stale Peek has no viewport. Its link lands where its anchor is shown,
  // else in the focused window on its profile, else in any window on it. The
  // profile must match, so an Incognito Peek's link never reaches a durable
  // window.
  if (!target.anchor_tab_id.value().empty()) {
    const ViewportRecord *anchor_viewport =
        state_.DisplayingViewport(target.profile_key, target.anchor_tab_id);
    if (lands(anchor_viewport)) {
      return anchor_viewport->id;
    }
  }
  const WorkspaceSnapshot snapshot = state_.Snapshot();
  std::optional<ViewportId> any;
  for (const ViewportRecord &viewport : snapshot.viewports) {
    if (!lands(state_.FindViewport(viewport.id))) {
      continue;
    }
    if (viewport.focused) {
      return viewport.id;
    }
    if (!any) {
      any = viewport.id;
    }
  }
  return any;
}

void WorkspaceCoordinator::OpenFavoriteFallthroughTab(ViewportId viewport_id,
                                                      GURL destination,
                                                      bool foreground) {
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  if (!space || !viewport) {
    return;
  }
  const DisplayedTab *source = viewport->active_displayed_tab();
  std::optional<TabId> anchor;
  if (foreground && source && source->is_favorite && !viewport->pending) {
    anchor = source->tab_id;
  }
  Enqueue(base::BindOnce(
              &WorkspaceCoordinator::ReduceOpenFavoriteFallthroughTab,
              weak_factory_.GetWeakPtr(), viewport_id, space->id,
              space->profile_key, anchor, std::move(destination), foreground),
          std::nullopt, viewport_id);
}

void WorkspaceCoordinator::ReduceOpenFavoriteFallthroughTab(
    ViewportId viewport_id, SpaceId space_id, ProfileKey profile_key,
    std::optional<TabId> anchor, GURL destination, bool foreground) {
  const SpaceRecord *space = state_.FindSpace(space_id);
  if (!space || space->profile_key != profile_key || !destination.is_valid()) {
    VLOG(1) << "tangent-diag: favourite fallthrough dropped, no committed "
               "space for viewport";
    return;
  }
  const std::optional<HostHandle> host = ResolveOrPrepareSpaceHost(*space);
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  const DisplayedTab *shown = viewport ? viewport->active_displayed_tab() : nullptr;
  const bool present = anchor && shown && shown->is_favorite &&
                       shown->tab_id == *anchor && !viewport->pending &&
                       viewport->committed_space_id == space_id;
  // The host's active tab cannot replace a displayed favorite on refresh.
  // Select the exact inserted tab through the ordinary checked transaction.
  // If presentation fails, keep the consumed URL reachable in Today.
  const auto opened = host ? peek_backend_->OpenTabInSpaceHost(
                                 *host, profile_key, destination,
                                 foreground && (!anchor || present))
                           : std::nullopt;
  if (!opened) {
    VLOG(1) << "tangent-diag: favourite fallthrough failed to open tab";
    return;
  }
  if (present) {
    ReduceSelectTab(viewport_id, TabTarget{profile_key, *opened}, {});
  }
}

void WorkspaceCoordinator::ReduceOpenPeek(PeekOpenIntent intent,
                                          PeekOpenCallback callback) {
  const auto finish = [&callback](PeekOpenOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportRecord *source = state_.FindViewport(intent.source_viewport_id);
  const SpaceRecord *committed =
      source ? state_.CommittedSpace(intent.source_viewport_id) : nullptr;
  const ProfileScopedAnchor anchor{intent.profile_key, intent.anchor_tab_id};
  const std::optional<PeekPlacement> placement =
      state_.PlacementForPeek(anchor);
  if (!source || source->pending || !committed ||
      committed->profile_key != intent.profile_key || !placement ||
      placement->viewport_id != intent.source_viewport_id ||
      intent.anchor_saved_id.value().empty() ||
      ClassifyPeekTrigger(intent.trigger) != PeekTriggerDecision::kOpenPeek ||
      !peek_backend_->ValidateAnchor(intent)) {
    finish(PeekOpenOutcome::kPreservedNormalNavigation);
    return;
  }
  const PeekRecord *existing = state_.FindPeek(anchor);
  if (existing && existing->phase == PeekPhase::kLive) {
    finish(PeekOpenOutcome::kPreservedNormalNavigation);
    return;
  }
  CHECK_NE(next_peek_generation_, std::numeric_limits<uint64_t>::max());
  const uint64_t generation = ++next_peek_generation_;
  std::optional<PeekCreationReceipt> created =
      peek_backend_->Create(intent, generation);
  if (!created || created->anchor != anchor ||
      created->generation != generation ||
      created->anchor_saved_id != intent.anchor_saved_id ||
      created->peek_tab_id.value().empty() ||
      created->peek_tab_id == intent.anchor_tab_id ||
      created->host.value() == 0) {
    if (created) {
      peek_backend_->Retire(*created);
    }
    finish(PeekOpenOutcome::kCreationFailed);
    return;
  }

  const std::optional<PeekRecord> superseded =
      existing ? std::make_optional(*existing) : std::nullopt;
  WorkspaceState candidate(state_);
  if (superseded) {
    CHECK_EQ(candidate.ErasePeek(superseded->target()), Status::kOk);
  }
  if (candidate.InstallOpeningPeek(PeekRecord{anchor, PeekPhase::kOpening,
                                              generation,
                                              intent.anchor_saved_id,
                                              created->peek_tab_id,
                                              created->host}) != Status::kOk) {
    peek_backend_->Retire(*created);
    finish(PeekOpenOutcome::kCreationFailed);
    return;
  }
  state_ = std::move(candidate);
  PublishIfChanged();
  if (superseded) {
    peek_backend_->Retire(*superseded);
  }
  if (!peek_backend_->BeginNavigation(*created,
                                      intent.trigger.destination_url)) {
    CHECK_EQ(state_.ErasePeek(created->target()), Status::kOk);
    PublishIfChanged();
    peek_backend_->Retire(*created);
    finish(PeekOpenOutcome::kNavigationFailed);
    return;
  }
  finish(PeekOpenOutcome::kOpened);
}

void WorkspaceCoordinator::ReduceCompletePeekOpening(
    PeekTarget target, PeekResponseDecision decision) {
  const PeekRecord *current = state_.FindPeek(target);
  if (!current || current->phase != PeekPhase::kOpening) {
    return;
  }
  const PeekRecord record = *current;
  if (decision != PeekResponseDecision::kCommitLive) {
    CHECK_EQ(state_.ErasePeek(target), Status::kOk);
    PublishIfChanged();
    peek_backend_->Retire(record);
    return;
  }
  if (!peek_backend_->ValidateOpening(record)) {
    CHECK_EQ(state_.ErasePeek(target), Status::kOk);
    PublishIfChanged();
    peek_backend_->Retire(record);
    return;
  }

  const std::optional<PeekPlacement> placement =
      state_.PlacementForPeek(record.anchor);
  const PeekPlacementEffect effect{target, std::nullopt, placement};
  std::optional<std::vector<PeekPlacementEffectReceipt>> receipts =
      peek_backend_->ApplyPlacements({effect});
  if (!receipts || receipts->size() != 1 || !receipts->front().new_verified) {
    // The original navigation is already consumed; reroute it before the retire
    // destroys the only copy of the destination.
    RecoverConsumedPeekNavigation(record, placement);
    CHECK_EQ(state_.ErasePeek(target), Status::kOk);
    PublishIfChanged();
    peek_backend_->Retire(record);
    return;
  }
  if (state_.CommitPeekLive(target) != Status::kOk) {
    // An unrestorable placement fails the viewport closed to Landing; nothing
    // CHECKs.
    if (!peek_backend_->RestorePlacements(*receipts) && placement) {
      DegradeViewportToLanding(placement->viewport_id,
                               "peek open commit rollback failed");
    }
    RecoverConsumedPeekNavigation(record, placement);
    CHECK_EQ(state_.ErasePeek(target), Status::kOk);
    PublishIfChanged();
    peek_backend_->Retire(record);
    return;
  }
  PublishIfChanged();
}

void WorkspaceCoordinator::ReduceDismissPeek(PeekCommandTarget command,
                                             PeekCommandCallback callback) {
  const auto finish = [&callback](PeekCommandOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const PeekTarget target = command.resource_target();
  const PeekRecord *current = state_.FindPeek(target);
  const std::optional<PeekPlacement> placement =
      current ? state_.PlacementForPeek(current->anchor) : std::nullopt;
  // An ATTACHED Peek's UI command must come from the claimant viewport; a
  // PARKED Peek (no placement) uses the same gateway without a native detach —
  // requiring a placement made a Parked Peek unreleasable.
  if (!current ||
      (placement && placement->viewport_id != command.source_viewport_id)) {
    VLOG(1) << "tangent-diag: peek dismiss invalid: "
            << (current ? "claimant viewport mismatch" : "no such record")
            << " generation=" << target.generation;
    PublishIfChanged();
    finish(PeekCommandOutcome::kInvalidRequest);
    return;
  }
  const PeekRecord record = *current;
  if (record.phase == PeekPhase::kOpening) {
    // An explicit dismiss while OPENING cancels the open. Nothing is attached
    // yet (attachment is the Live commit's effect), so there is no native
    // detach; the record is erased and the exact generation retired (tab + host
    // destroyed). The in-flight navigation is NOT rerouted to a tab: the user
    // asked for nothing. A response completion that lands later finds no
    // Opening record and is a no-op.
    if (state_.ErasePeek(target) != Status::kOk) {
      PublishIfChanged();
      finish(PeekCommandOutcome::kInvalidRequest);
      return;
    }
    PublishIfChanged();
    if (!peek_backend_->Retire(record)) {
      VLOG(1) << "tangent-diag: dismissed opening peek host retirement failed";
    }
    finish(PeekCommandOutcome::kCommitted);
    return;
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> receipts;
  if (placement) {
    receipts = peek_backend_->ApplyPlacements({{target, placement, std::nullopt}});
    if (!receipts || receipts->size() != 1 ||
        !receipts->front().new_verified) {
      // Loud by design (docs/engineering-rules.md rule 8): the record stays
      // Live and attached, GPUI keeps its held close; a silent reject here
      // would leave the window unreachable.
      LOG(ERROR) << "tangent: peek dismiss REJECTED -- native detach "
                    "unverified for generation "
                 << target.generation << " in viewport "
                 << placement->viewport_id.value()
                 << " (receipts=" << (receipts ? "present" : "none") << ")";
      finish(PeekCommandOutcome::kNativeEffectFailed);
      return;
    }
  }
  if (state_.ErasePeek(target) != Status::kOk) {
    if (receipts && !peek_backend_->RestorePlacements(*receipts) &&
        placement) {
      DegradeViewportToLanding(placement->viewport_id,
                               "peek dismissal rollback failed");
    }
    PublishIfChanged();
    finish(PeekCommandOutcome::kInvalidRequest);
    return;
  }
  if (placement) {
    presentation_backend_->Focus(placement->viewport_id);
  }
  PublishIfChanged();
  if (!peek_backend_->Retire(record)) {
    VLOG(1) << "tangent-diag: dismissed peek host retirement failed";
  }
  finish(PeekCommandOutcome::kCommitted);
}

bool WorkspaceCoordinator::RecoverFailedPeekPromotion(
    const PeekCommandTarget &command, const PeekTarget &target,
    const PeekRecord &record, const PeekPromotionReceipt &receipt) {
  const PeekPromotionRecovery recovery =
      peek_backend_->RecoverPromotion(receipt);
  switch (recovery) {
  case PeekPromotionRecovery::kPromoted:
    if (state_.CommitPromotedPeek(
            command.source_viewport_id, target,
            receipt.destination_host_was_prepared
                ? std::make_optional(receipt.destination_host)
                : std::nullopt) == Status::kOk) {
      PublishIfChanged();
      peek_backend_->RetirePromotedHost(receipt);
      return true;
    }
    return false;
  case PeekPromotionRecovery::kPeekParked:
    DegradeViewportToLanding(command.source_viewport_id,
                             "promotion rollback recovered Peek Parked");
    PublishIfChanged();
    return false;
  case PeekPromotionRecovery::kCleared:
    state_.ErasePeek(target);
    DegradeViewportToLanding(command.source_viewport_id,
                             "promotion recovery cleared lost Peek");
    PublishIfChanged();
    peek_backend_->Retire(record);
    return false;
  case PeekPromotionRecovery::kFailed:
    return false;
  }
}

void WorkspaceCoordinator::ReducePromotePeek(PeekCommandTarget command,
                                             PeekCommandCallback callback) {
  const auto finish = [&callback](PeekCommandOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const PeekTarget target = command.resource_target();
  const PeekRecord *current = state_.FindPeek(target);
  const ViewportRecord *viewport =
      state_.FindViewport(command.source_viewport_id);
  const SpaceRecord *space =
      viewport ? state_.CommittedSpace(command.source_viewport_id) : nullptr;
  const std::optional<PeekPlacement> placement =
      current ? state_.PlacementForPeek(current->anchor) : std::nullopt;
  if (!current || current->phase != PeekPhase::kLive || !viewport ||
      viewport->pending || !space ||
      space->profile_key != command.profile_key || !placement ||
      placement->viewport_id != command.source_viewport_id) {
    PublishIfChanged();
    finish(PeekCommandOutcome::kInvalidRequest);
    return;
  }
  const PeekRecord record = *current;
  FavoriteTargetPreparation prepared{true, std::nullopt};
  if (!space->host) {
    prepared = favorite_backend_->PrepareTargetHost(
        space->id, space->profile_key, /*favorite=*/false);
  }
  if (!prepared.success ||
      (prepared.space_host &&
       (!IsHostOf(*prepared.space_host, space->id, space->profile_key) ||
        (space->host && space->host != prepared.space_host->handle))) ||
      (!space->host && !prepared.space_host)) {
    if (prepared.space_host && !space->host) {
      host_backend_->RetireHost(prepared.space_host->handle);
    }
    finish(PeekCommandOutcome::kPromotionFailed);
    return;
  }
  const HostHandle destination_host =
      space->host ? *space->host : prepared.space_host->handle;
  // The kPeek→space-host detach/insert below must not fan out through the
  // saved-tab projection mid-transaction; observers see one coherent revision
  // at the end.
  if (!favorite_backend_->BeginProjectionSuppression(command.profile_key)) {
    if (!space->host && prepared.space_host) {
      host_backend_->RetireHost(prepared.space_host->handle);
    }
    finish(PeekCommandOutcome::kPromotionFailed);
    return;
  }
  const PeekPromotionRequest request{
      command, space->id, destination_host,
      !space->host && prepared.space_host.has_value(), viewport->displayed};
  std::optional<PeekPromotionReceipt> receipt =
      peek_backend_->Promote(request, record);
  const bool destination_host_was_prepared =
      !space->host && prepared.space_host.has_value();
  if (!receipt || !PromotionReceiptMatches(*receipt, target, record, command,
                                           *space, destination_host,
                                           destination_host_was_prepared)) {
    if (receipt) {
      if (!peek_backend_->UndoPromotion(*receipt) &&
          RecoverFailedPeekPromotion(command, target, record, *receipt)) {
        favorite_backend_->EndProjectionSuppression(command.profile_key);
        finish(PeekCommandOutcome::kCommitted);
        return;
      }
    }
    if (!space->host && prepared.space_host) {
      host_backend_->RetireHost(prepared.space_host->handle);
    }
    favorite_backend_->EndProjectionSuppression(command.profile_key);
    finish(PeekCommandOutcome::kPromotionFailed);
    return;
  }
  if (state_.CommitPromotedPeek(
          command.source_viewport_id, target,
          destination_host_was_prepared
              ? std::make_optional(prepared.space_host->handle)
              : std::nullopt) != Status::kOk) {
    if (!peek_backend_->UndoPromotion(*receipt) &&
        RecoverFailedPeekPromotion(command, target, record, *receipt)) {
      favorite_backend_->EndProjectionSuppression(command.profile_key);
      finish(PeekCommandOutcome::kCommitted);
      return;
    }
    if (!space->host && prepared.space_host) {
      host_backend_->RetireHost(prepared.space_host->handle);
    }
    favorite_backend_->EndProjectionSuppression(command.profile_key);
    finish(PeekCommandOutcome::kPromotionFailed);
    return;
  }
  PublishIfChanged();
  peek_backend_->RetirePromotedHost(*receipt);
  favorite_backend_->EndProjectionSuppression(command.profile_key);
  ActivateDisplayedTabIfFocused(command.source_viewport_id);
  presentation_backend_->Focus(command.source_viewport_id);
  finish(PeekCommandOutcome::kCommitted);
}

void WorkspaceCoordinator::ReducePromotePeekToSplit(
    PeekCommandTarget command, std::string anchor_url,
    PeekCommandCallback callback) {
  const auto finish = [&callback](PeekCommandOutcome outcome) {
    if (callback) {
      std::move(callback).Run(outcome);
    }
  };
  const ViewportId viewport_id = command.source_viewport_id;
  // Checked before promotion so a refused request never costs the Peek.
  if (anchor_url.empty()) {
    finish(PeekCommandOutcome::kInvalidRequest);
    return;
  }
  PeekCommandOutcome promoted = PeekCommandOutcome::kPromotionFailed;
  ReducePromotePeek(command,
                    base::BindOnce([](PeekCommandOutcome *out,
                                      PeekCommandOutcome outcome) {
                      *out = outcome;
                    }, base::Unretained(&promoted)));
  if (promoted != PeekCommandOutcome::kCommitted) {
    finish(promoted);
    return;
  }
  // The promoted page is now the viewport's Single. The page it was opened
  // from joins on its left, and the peeked page stays the active one.
  TabSelectionOutcome split = TabSelectionOutcome::kPresentationFailed;
  ReduceOpenUrlInSplit(viewport_id,
                       TabTarget{command.profile_key, command.peek_tab_id},
                       std::move(anchor_url), SplitSide::kLeft,
                       /*opened_active=*/false,
                       base::BindOnce([](TabSelectionOutcome *out,
                                         TabSelectionOutcome outcome) {
                         *out = outcome;
                       }, base::Unretained(&split)));
  if (split != TabSelectionOutcome::kSelected) {
    LOG(ERROR) << "tangent-diag: peek-to-split promoted the Peek in viewport "
               << viewport_id.value() << " but the split refused ("
               << static_cast<int>(split) << ")";
    finish(PeekCommandOutcome::kPromotedWithoutSplit);
    return;
  }
  finish(PeekCommandOutcome::kCommitted);
}

void WorkspaceCoordinator::ReducePeekResourceLost(PeekTarget target) {
  const PeekRecord *current = state_.FindPeek(target);
  if (!current) {
    return;
  }
  const PeekRecord record = *current;
  CHECK_EQ(state_.ErasePeek(target), Status::kOk);
  PublishIfChanged();
  peek_backend_->Retire(record);
}

void WorkspaceCoordinator::ReduceRetirePeeksForProfile(ProfileKey profile_key) {
  std::vector<PeekRecord> records;
  const WorkspaceSnapshot snapshot = state_.Snapshot();
  std::vector<PeekPlacementEffect> effects;
  for (const PeekRecord &record : snapshot.peeks) {
    if (record.anchor.profile_key != profile_key) {
      continue;
    }
    records.push_back(record);
    if (record.phase == PeekPhase::kLive) {
      effects.push_back(PeekPlacementEffect{
          record.target(),
          state_.PlacementForPeek(record.anchor), std::nullopt});
    }
  }
  if (records.empty()) {
    return;
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> receipts;
  if (!effects.empty()) {
    receipts = peek_backend_->ApplyPlacements(effects);
    if (!receipts || receipts->size() != effects.size() ||
        std::ranges::any_of(*receipts, [](const auto &receipt) {
          return !receipt.new_verified;
        })) {
      return;
    }
  }
  std::vector<PeekRecord> erased;
  if (state_.ErasePeeksForProfile(profile_key, &erased) != Status::kOk) {
    if (receipts) {
      RestoreParkedPeeksOrDegrade(*receipts);
    }
    return;
  }
  PublishIfChanged();
  for (const PeekRecord &record : erased) {
    peek_backend_->Retire(record);
  }
}

std::optional<std::vector<PeekPlacementEffectReceipt>>
WorkspaceCoordinator::ParkPeekOverlays(
    const std::vector<ViewportId> &viewports) {
  std::vector<PeekPlacementEffect> effects;
  for (const PeekRecord &record : state_.Snapshot().peeks) {
    if (record.phase != PeekPhase::kLive) {
      continue;
    }
    const std::optional<PeekPlacement> placement =
        state_.PlacementForPeek(record.anchor);
    if (!placement ||
        !std::ranges::contains(viewports, placement->viewport_id)) {
      continue;
    }
    effects.push_back(PeekPlacementEffect{
        record.target(),
        placement, std::nullopt});
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> receipts =
      peek_backend_->ApplyPlacements(effects);
  if (!receipts || receipts->size() != effects.size() ||
      std::ranges::any_of(*receipts, [](const auto &receipt) {
        return !receipt.old_verified || !receipt.new_verified;
      })) {
    return std::nullopt;
  }
  return receipts;
}

std::optional<std::vector<PeekPlacementEffectReceipt>>
WorkspaceCoordinator::AttachPeekOverlaysForCandidate(
    const WorkspaceState &candidate, const std::vector<ViewportId> &viewports) {
  std::vector<PeekPlacementEffect> effects;
  for (const PeekRecord &record : candidate.Snapshot().peeks) {
    if (record.phase != PeekPhase::kLive) {
      continue;
    }
    const std::optional<PeekPlacement> placement =
        candidate.PlacementForPeek(record.anchor);
    if (!placement ||
        !std::ranges::contains(viewports, placement->viewport_id)) {
      continue;
    }
    effects.push_back(PeekPlacementEffect{
        record.target(),
        std::nullopt, placement});
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> receipts =
      peek_backend_->ApplyPlacements(effects);
  if (!receipts || receipts->size() != effects.size() ||
      std::ranges::any_of(*receipts, [](const auto &receipt) {
        return !receipt.old_verified || !receipt.new_verified;
      })) {
    return std::nullopt;
  }
  return receipts;
}

void WorkspaceCoordinator::PublishIfChanged() {
  if (last_published_revision_ == state_.revision()) {
    return;
  }
  WorkspaceSnapshot snapshot = state_.Snapshot();
  last_published_revision_ = snapshot.revision;
  projection_sink_->Publish(snapshot);
}

void WorkspaceCoordinator::FinishSelection(const SelectionToken &token,
                                           SelectionOutcome outcome) {
  VLOG(1) << "tangent-diag: finish selection space="
          << token.target_space_id.value() << " generation=" << token.generation
          << " outcome=" << static_cast<int>(outcome);
  auto callback = selection_callbacks_.find(token.generation);
  if (callback == selection_callbacks_.end()) {
    return;
  }
  SelectionCallback result = std::move(callback->second);
  selection_callbacks_.erase(callback);
  std::move(result).Run(outcome);
}

bool WorkspaceCoordinator::IsCurrent(const SelectionToken &token) const {
  const ViewportRecord *viewport = state_.FindViewport(token.viewport_id);
  return viewport && viewport->pending && viewport->pending->token == token;
}

std::optional<HostHandle> WorkspaceCoordinator::HostForCommittedViewport(
    const ViewportId &viewport_id) const {
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  return space ? space->host : std::nullopt;
}

std::vector<TabId> WorkspaceCoordinator::TabsDisplayedByOtherViewports(
    const ViewportId &viewport_id, const ProfileKey &profile_key,
    std::optional<ViewportId> also_ignore) const {
  std::vector<TabId> excluded;
  for (const ViewportRecord &viewport : state_.Snapshot().viewports) {
    if (viewport.id == viewport_id ||
        (also_ignore && viewport.id == *also_ignore)) {
      continue;
    }
    const SpaceRecord *committed = state_.CommittedSpace(viewport.id);
    if (!committed || committed->profile_key != profile_key) {
      continue;
    }
    // ALL panes: a split display claims both tabs. The backend receives only
    // claims in the target profile namespace, so an equal UUID in another
    // profile is not excluded.
    for (const DisplayedTab *tab : viewport.all_displayed_tabs()) {
      excluded.push_back(tab->tab_id);
    }
  }
  return excluded;
}

void WorkspaceCoordinator::ActivateDisplayedTabIfFocused(
    const ViewportId &viewport_id) {
  const ViewportRecord *viewport = state_.FindViewport(viewport_id);
  // Host activation follows the ACTIVE displayed tab (a split's active
  // pane).
  const DisplayedTab *displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  if (!viewport || !displayed) {
    return;
  }
  if (displayed->is_favorite) {
    // The profile shares one favorites host across spaces. A space's
    // most recent viewport has no authority over that shared selection.
    if (!viewport->focused) {
      return;
    }
    // Favorites-host active-follows-focus: the instance activates in its OWNING
    // host — the profile's favorites host (which has no HostHandle; the backend
    // resolves it from the viewport's committed profile) — so stock tab/page
    // commands route through a physically active tab. Activating the instance
    // in a SPACE host remains forbidden: that would leak an active tab across
    // spaces.
    host_backend_->ActivateFavorite(viewport_id, displayed->tab_id);
    return;
  }
  if (!DrivesSpaceHostActivation(state_, *viewport)) {
    return;
  }
  const std::optional<HostHandle> host = HostForCommittedViewport(viewport_id);
  if (host) {
    host_backend_->ActivateTab(*host, displayed->tab_id);
  }
}

} // namespace tangent::workspace
