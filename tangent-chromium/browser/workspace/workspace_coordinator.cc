// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_coordinator.h"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <limits>
#include <utility>

#include "base/functional/bind.h"
#include "base/logging.h"

namespace tangent::workspace {
namespace {

bool ValidCreateSeed(const SpaceSeed &seed) {
  const auto unit = [](double value) {
    return std::isfinite(value) && value >= 0.0 && value <= 1.0;
  };
  const auto color = [](const std::string &value) {
    return value.size() == 7 && value.front() == '#' &&
           std::ranges::all_of(value.substr(1), [](char digit) {
             return (digit >= '0' && digit <= '9') ||
                    (digit >= 'a' && digit <= 'f');
           });
  };
  return !seed.id.value().empty() && !seed.profile_key.value().empty() &&
         !seed.name.empty() && seed.name.size() <= 256 && !seed.icon.empty() &&
         seed.icon.size() <= 256 && !seed.theme_colors.empty() &&
         seed.theme_colors.size() <= 3 &&
         std::ranges::all_of(seed.theme_colors, color) &&
         unit(seed.theme_grain) &&
         (seed.theme_appearance == 0 || seed.theme_appearance == 1) &&
         unit(seed.theme_translucency);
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
bool PeekBackend::OpenTabInSpaceHost(const HostHandle &, const ProfileKey &,
                                     const GURL &, bool) {
  return false;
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

CatalogPersistOutcome
WorkspaceProjectionSink::PersistCatalogMutation(const WorkspaceSnapshot &) {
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
                                             StatusCallback callback) {
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceInitializeCatalog,
                         weak_factory_.GetWeakPtr(), std::move(seeds),
                         std::move(callback)));
}

void WorkspaceCoordinator::AddSpace(SpaceSeed seed, StatusCallback callback) {
  const SpaceId scope = seed.id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceAddSpace,
                         weak_factory_.GetWeakPtr(), std::move(seed),
                         std::move(callback)),
          scope);
}

void WorkspaceCoordinator::AddSpace(SpaceId space_id, ProfileKey profile_key,
                                    StatusCallback callback) {
  AddSpace(SpaceSeed{std::move(space_id), std::move(profile_key)},
           std::move(callback));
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
                                       StatusCallback callback) {
  const SpaceId scope = space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRemoveSpace,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(callback)),
          scope);
}

void WorkspaceCoordinator::RebindSpaceProfile(SpaceId space_id,
                                              ProfileKey profile_key,
                                              RebindCallback callback) {
  const SpaceId scope = space_id;
  // The implementation has one pending rebind state machine, but that does
  // not require pausing unrelated commands. Serialize only another rebind.
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRebindSpaceProfile,
                         weak_factory_.GetWeakPtr(), std::move(space_id),
                         std::move(profile_key), std::move(callback)),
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
                                       TabSelectionCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceCreateSplit,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(target), std::move(callback)),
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

void WorkspaceCoordinator::RefreshPresentation(ViewportId viewport_id,
                                               RefreshCallback callback) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRefreshPresentation,
                         weak_factory_.GetWeakPtr(), std::move(viewport_id),
                         std::move(callback)),
          std::nullopt, scope);
}

void WorkspaceCoordinator::SetFavorite(SavedTarget target, TabId tab_id,
                                       bool favorite,
                                       FavoriteMutationCallback callback) {
  const SpaceId scope = target.space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceSetFavorite,
                         weak_factory_.GetWeakPtr(), std::move(target),
                         std::move(tab_id), favorite, std::nullopt,
                         std::nullopt, std::move(callback)),
          scope);
}

void WorkspaceCoordinator::MoveFavoriteToFolder(
    SavedTarget target, TabId tab_id, std::string folder_id,
    std::optional<size_t> index, FavoriteMutationCallback callback) {
  const SpaceId scope = target.space_id;
  Enqueue(base::BindOnce(
              &WorkspaceCoordinator::ReduceSetFavorite,
              weak_factory_.GetWeakPtr(), std::move(target), std::move(tab_id),
              /*favorite=*/false, std::make_optional(std::move(folder_id)),
              index, std::move(callback)),
          scope);
}

void WorkspaceCoordinator::RemoveSavedRow(SavedTarget target, TabId tab_id,
                                          FavoriteMutationCallback callback) {
  const SpaceId scope = target.space_id;
  Enqueue(base::BindOnce(&WorkspaceCoordinator::ReduceRemoveSavedRow,
                         weak_factory_.GetWeakPtr(), std::move(target),
                         std::move(tab_id), std::move(callback)),
          scope);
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

bool WorkspaceCoordinator::TryNavigatePeekNow(PeekNavigationRequest request) {
  if (dispatching_ || !queue_.empty() || pending_rebind_) {
    return false;
  }
  std::optional<bool> outcome;
  Enqueue(base::BindOnce(
      &WorkspaceCoordinator::ReduceNavigatePeek, weak_factory_.GetWeakPtr(),
      std::move(request),
      base::BindOnce([](std::optional<bool> *out, bool value) { *out = value; },
                     &outcome)));
  CHECK(outcome.has_value());
  return *outcome;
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
                                   std::optional<SpaceId> secondary_space_id) {
  QueuedOperation queued{std::move(operation),          std::move(space_id),
                         std::move(viewport_id),        serialize_rebind,
                         std::move(secondary_space_id), std::nullopt};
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

void WorkspaceCoordinator::ResumeRebindScopedQueue() {
  while (!rebind_scoped_queue_.empty()) {
    queue_.push_back(std::move(rebind_scoped_queue_.front()));
    rebind_scoped_queue_.pop_front();
  }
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
  WorkspaceState candidate(state_);
  Status status = candidate.AddSpace(std::move(seed), profile_exists);
  if (status == Status::kOk &&
      projection_sink_->PersistCatalogMutation(candidate.Snapshot()) !=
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
      client_generation != 0 && ValidCreateSeed(seed) &&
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
          ? projection_sink_->PersistCatalogMutation(candidate.Snapshot())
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
  WorkspaceState candidate(state_);
  Status status = candidate.RenameSpace(space_id, std::move(name));
  if (status == Status::kOk &&
      projection_sink_->PersistCatalogMutation(candidate.Snapshot()) !=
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

void WorkspaceCoordinator::ReduceSetSpaceIcon(SpaceId space_id,
                                              std::string icon,
                                              StatusCallback callback) {
  WorkspaceState candidate(state_);
  Status status = candidate.SetSpaceIcon(space_id, std::move(icon));
  if (status == Status::kOk &&
      projection_sink_->PersistCatalogMutation(candidate.Snapshot()) !=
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

void WorkspaceCoordinator::ReduceSetSpaceTheme(SpaceId space_id,
                                               std::vector<std::string> colors,
                                               double grain, int appearance,
                                               double translucency,
                                               StatusCallback callback) {
  WorkspaceState candidate(state_);
  Status status = candidate.SetSpaceTheme(space_id, std::move(colors), grain,
                                          appearance, translucency);
  if (status == Status::kOk &&
      projection_sink_->PersistCatalogMutation(candidate.Snapshot()) !=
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

void WorkspaceCoordinator::ReduceReorderSpace(SpaceId space_id, size_t to_index,
                                              StatusCallback callback) {
  WorkspaceState candidate(state_);
  Status status = candidate.ReorderSpace(space_id, to_index);
  if (status == Status::kOk &&
      projection_sink_->PersistCatalogMutation(candidate.Snapshot()) !=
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

void WorkspaceCoordinator::ReduceRemoveSpace(SpaceId space_id,
                                             StatusCallback callback) {
  const SpaceRecord *space = state_.FindSpace(space_id);
  const std::optional<HostHandle> host = space ? space->host : std::nullopt;
  std::vector<ViewportId> affected_viewports;
  if (space) {
    for (const ViewportRecord &viewport : state_.Snapshot().viewports) {
      if (viewport.committed_space_id == space_id) {
        affected_viewports.push_back(viewport.id);
      }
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
      projection_sink_->PersistCatalogMutation(durable_candidate.Snapshot()) !=
          CatalogPersistOutcome::kCommitted) {
    status = Status::kPersistenceFailed;
  }
  if (status != Status::kOk) {
    CHECK(peek_backend_->RestorePlacements(*parked));
    if (callback) {
      std::move(callback).Run(status);
    }
    return;
  }
  std::vector<RebindViewportReceipt> receipts;
  if (space) {
    receipts = ReleaseSpacePresentations(space_id);
  }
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
  }
  PublishIfChanged();
  if (callback) {
    std::move(callback).Run(status);
  }
}

void WorkspaceCoordinator::ReduceRebindSpaceProfile(SpaceId space_id,
                                                    ProfileKey profile_key,
                                                    RebindCallback callback) {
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
  pending_rebind_ = std::move(request);
  profile_loader_->Load(
      profile_key, base::BindOnce(
                       [](base::WeakPtr<WorkspaceCoordinator> coordinator,
                          uint64_t generation, bool success) {
                         if (coordinator) {
                           coordinator->Enqueue(base::BindOnce(
                               &WorkspaceCoordinator::OnRebindProfileLoaded,
                               coordinator, generation, success));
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
      prepared.host->space_id != request.space_id ||
      prepared.host->profile_key != request.new_profile_key) {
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

  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays(request.affected_viewports);
  if (!parked) {
    host_backend_->RetireHost(prepared.host->handle);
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
      projection_sink_->PersistCatalogMutation(durable_candidate.Snapshot()) !=
          CatalogPersistOutcome::kCommitted) {
    CHECK(peek_backend_->RestorePlacements(*parked));
    host_backend_->RetireHost(prepared.host->handle);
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
  bool every_presented = true;
  for (const ViewportId &viewport_id : request.affected_viewports) {
    const std::optional<HostHandle> old_host =
        HostForCommittedViewport(viewport_id);
    const PresentationReplaceResult replaced = presentation_backend_->Replace(
        viewport_id, old_host, prepared.host->handle, request.new_profile_key,
        std::nullopt,
        /*require_target=*/false,
        /*excluded_tabs=*/{});
    const bool landing = replaced.success && !replaced.displayed_tab &&
                         !replaced.displayed_split;
    result.affected_viewports.push_back({viewport_id, landing, landing});
    if (!landing) {
      every_presented = false;
      break;
    }
  }

  if (!every_presented) {
    // Forward recovery is explicit and complete: every affected viewport is
    // detached to Landing, then the new binding plus the exact affected set is
    // committed once. We never try to reconstruct the old presentation with
    // an "opposite" selection command.
    result.outcome = RebindOutcome::kCommittedWithDegradation;
    result.affected_viewports.clear();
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
    host_backend_->RetireHost(prepared.host->handle);
    FinishRebind(generation, std::move(failed));
    return;
  }
  result.profile_binding_committed = true;
  for (const RebindViewportReceipt &receipt : result.affected_viewports) {
    if (receipt.native_verified) {
      MarkViewportNativeVerified(receipt.viewport_id);
    }
  }
  if (request.old_host) {
    if (unverified.empty()) {
      host_backend_->RetireHost(*request.old_host);
    } else {
      QuarantineHostUntilVerified(*request.old_host, unverified);
    }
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
      prepared.host->space_id != space_id ||
      prepared.host->profile_key != pending->second.profile_key ||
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
  const bool last_viewport = before_close.viewports.size() == 1 &&
                             before_close.viewports.front().id == viewport_id;
  std::vector<PeekRecord> retiring_peeks =
      last_viewport ? before_close.peeks : std::vector<PeekRecord>{};
  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays({viewport_id});
  if (!parked) {
    if (callback) {
      std::move(callback).Run(Status::kPresentationFailed);
    }
    return;
  }
  MarkViewportNativeVerified(viewport_id);
  if (last_viewport) {
    for (const PeekRecord &peek : retiring_peeks) {
      CHECK_EQ(state_.ErasePeek(peek.target()),
               Status::kOk);
    }
  }
  std::optional<HostHandle> retired_ephemeral_host;
  const Status status =
      state_.UnregisterViewport(viewport_id, &retired_ephemeral_host);
  if (status != Status::kOk) {
    if (last_viewport) {
      for (const PeekRecord &peek : retiring_peeks) {
        CHECK_EQ(state_.InstallOpeningPeek(
                     PeekRecord{peek.anchor, PeekPhase::kOpening,
                                peek.generation, peek.anchor_saved_id,
                                peek.peek_tab_id, peek.peek_host_incarnation,
                                peek.origin_in_screen}),
                 Status::kOk);
        if (peek.phase == PeekPhase::kLive) {
          CHECK_EQ(state_.CommitPeekLive(peek.target()),
                   Status::kOk);
        }
      }
    }
    CHECK(peek_backend_->RestorePlacements(*parked));
  }
  PublishIfChanged();
  if (status == Status::kOk && last_viewport) {
    for (const PeekRecord &peek : retiring_peeks) {
      CHECK(peek_backend_->Retire(peek));
    }
  }
  if (retired_ephemeral_host) {
    host_backend_->RetireHost(*retired_ephemeral_host);
  }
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
  const ViewportRecord *prior_viewport = state_.FindViewport(token.viewport_id);
  const SpaceRecord *prior_space = state_.CommittedSpace(token.viewport_id);
  const std::optional<DisplayedPresentation> prior_presentation =
      prior_viewport ? prior_viewport->displayed : std::nullopt;
  const ProfileKey prior_profile =
      prior_space ? prior_space->profile_key : ProfileKey();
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
  const std::optional<TabId> preferred_tab =
      remembered ? std::make_optional(remembered->tab_id) : std::nullopt;
  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays({token.viewport_id});
  if (!parked) {
    state_.FailSelection(token);
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kPresentationFailed);
    return;
  }
  const PresentationReplaceResult replaced = presentation_backend_->Replace(
      token.viewport_id, old_host, target_host, target_profile_key,
      preferred_tab,
      /*require_target=*/false,
      TabsDisplayedByOtherViewports(token.viewport_id, target_profile_key));
  if (!replaced.success) {
    CHECK(peek_backend_->RestorePlacements(*parked));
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
  WorkspaceState candidate(state_);
  CHECK_EQ(
      candidate.CommitSelectionWithPresentation(token, std::move(presentation)),
      Status::kOk);
  if (!AttachPeekOverlaysForCandidate(candidate, {token.viewport_id})) {
    const bool ordinary_restored = RestorePresentationReceipt(
        token.viewport_id, old_host, prior_profile, prior_presentation);
    const bool peeks_restored = peek_backend_->RestorePlacements(*parked);
    state_.FailSelection(token);
    if (!ordinary_restored || !peeks_restored) {
      DegradeViewportToLanding(token.viewport_id,
                               "space selection Peek rollback failed");
    }
    PublishIfChanged();
    FinishSelection(token, SelectionOutcome::kPresentationFailed);
    return;
  }
  state_ = std::move(candidate);
  MarkViewportNativeVerified(token.viewport_id);
  ActivateDisplayedTabIfFocused(token.viewport_id);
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
        CHECK(peek_backend_->RestorePlacements(*parked));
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
    WorkspaceState candidate(state_);
    CHECK_EQ(candidate.TransferDisplayedPresentation(
                 viewport_id, loser.id, *selected, winner_presentation),
             Status::kOk);
    if (!AttachPeekOverlaysForCandidate(candidate, {viewport_id, loser.id})) {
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
    PublishIfChanged();
    finish(TabSelectionOutcome::kSelected);
    return;
  }
  // A hostless (empty) committed space is still selectable INTO for a
  // favorite: the instance lives in the profile's favorites host, not the
  // space host. The backend fails closed
  // when the tab resolves in neither host.
  const std::optional<HostHandle> host =
      committed ? committed->host : std::nullopt;
  const ProfileKey profile_key =
      committed ? committed->profile_key : ProfileKey();
  const std::optional<DisplayedPresentation> prior_presentation =
      viewport->displayed;
  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays({viewport_id});
  if (!parked) {
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  // Run the checked native effect even when tab_id is already the displayed
  // tab: Replace re-asserts the attachment (a hidden host BrowserView
  // can transiently re-parent a newly activated contents; see the
  // production backend).
  const PresentationReplaceResult replaced = presentation_backend_->Replace(
      viewport_id, host, host, profile_key, tab_id, /*require_target=*/true,
      TabsDisplayedByOtherViewports(viewport_id, profile_key));
  if (!replaced.success) {
    CHECK(peek_backend_->RestorePlacements(*parked));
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
  WorkspaceState candidate(state_);
  std::optional<DisplayedPresentation> candidate_presentation;
  if (replaced.displayed_split) {
    candidate_presentation = *replaced.displayed_split;
  } else if (replaced.displayed_tab) {
    candidate_presentation = *replaced.displayed_tab;
  }
  CHECK_EQ(
      candidate.SetDisplayedPresentation(viewport_id, candidate_presentation),
      Status::kOk);
  if (!AttachPeekOverlaysForCandidate(candidate, {viewport_id})) {
    const bool ordinary_restored = RestorePresentationReceipt(
        viewport_id, host, profile_key, prior_presentation);
    const bool peeks_restored = peek_backend_->RestorePlacements(*parked);
    if (!ordinary_restored || !peeks_restored) {
      DegradeViewportToLanding(viewport_id,
                               "tab selection Peek rollback failed");
      PublishIfChanged();
    }
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  state_ = std::move(candidate);
  MarkViewportNativeVerified(viewport_id);
  ActivateDisplayedTabIfFocused(viewport_id);
  PublishIfChanged();
  finish(TabSelectionOutcome::kSelected);
}

void WorkspaceCoordinator::ReduceCreateSplit(ViewportId viewport_id,
                                             TabTarget target,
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
  const TabId &other_tab_id = target.tab_id;
  if (!viewport || viewport->pending || !space || !space->host || !displayed ||
      space->profile_key != target.profile_key || displayed->is_favorite ||
      other_tab_id.value().empty() || other_tab_id == displayed->tab_id ||
      (viewport->displayed &&
       !std::holds_alternative<DisplayedTab>(*viewport->displayed))) {
    finish(TabSelectionOutcome::kInvalidRequest);
    return;
  }
  const ViewportRecord *claimant =
      state_.DisplayingViewport(space->profile_key, other_tab_id);
  if (claimant && claimant->id != viewport_id) {
    finish(TabSelectionOutcome::kClaimedByOtherViewport);
    return;
  }

  presentation_backend_->BeginModelMutationSuppression();
  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays({viewport_id});
  if (!parked) {
    presentation_backend_->EndModelMutationSuppression();
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  const PresentationReplaceResult result = presentation_backend_->CreateSplit(
      viewport_id, *space->host, space->profile_key, displayed->tab_id,
      other_tab_id,
      TabsDisplayedByOtherViewports(viewport_id, space->profile_key));
  if (!result.success) {
    CHECK(peek_backend_->RestorePlacements(*parked));
    if (!result.previous_restored) {
      DegradeViewportToLanding(viewport_id, "split-create rollback failed");
      PublishIfChanged();
    }
    presentation_backend_->EndModelMutationSuppression();
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  CHECK(result.displayed_split);
  WorkspaceState candidate(state_);
  CHECK_EQ(candidate.SetDisplayedPresentation(
               viewport_id, DisplayedPresentation(*result.displayed_split)),
           Status::kOk);
  if (!AttachPeekOverlaysForCandidate(candidate, {viewport_id})) {
    const PresentationReplaceResult ordinary_rollback =
        presentation_backend_->CloseSplit(
            viewport_id, *space->host, space->profile_key,
            *result.displayed_split,
            TabsDisplayedByOtherViewports(viewport_id, space->profile_key));
    const bool peeks_restored =
        ordinary_rollback.success &&
        ordinary_rollback.displayed_tab == std::make_optional(*displayed) &&
        peek_backend_->RestorePlacements(*parked);
    if (!peeks_restored) {
      DegradeViewportToLanding(viewport_id,
                               "split-create Peek rollback failed");
      PublishIfChanged();
    }
    presentation_backend_->EndModelMutationSuppression();
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  state_ = std::move(candidate);
  MarkViewportNativeVerified(viewport_id);
  ActivateDisplayedTabIfFocused(viewport_id);
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  finish(TabSelectionOutcome::kSelected);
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

  presentation_backend_->BeginModelMutationSuppression();
  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays({viewport_id});
  if (!parked) {
    presentation_backend_->EndModelMutationSuppression();
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  const PresentationReplaceResult result = presentation_backend_->CloseSplit(
      viewport_id, *space->host, space->profile_key, *split,
      TabsDisplayedByOtherViewports(viewport_id, space->profile_key));
  if (!result.success) {
    CHECK(peek_backend_->RestorePlacements(*parked));
    if (!result.previous_restored) {
      DegradeViewportToLanding(viewport_id, "split-close rollback failed");
      PublishIfChanged();
    }
    presentation_backend_->EndModelMutationSuppression();
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  CHECK(result.displayed_tab);
  WorkspaceState candidate(state_);
  CHECK_EQ(candidate.SetDisplayedPresentation(
               viewport_id, DisplayedPresentation(*result.displayed_tab)),
           Status::kOk);
  if (!AttachPeekOverlaysForCandidate(candidate, {viewport_id})) {
    // CloseSplit has already removed the host-model split identity. Recreating
    // a different split would be a false rollback receipt, so the specified
    // forward/fail-closed branch releases the stale ordinary claims and keeps
    // every valid Peek parked.
    DegradeViewportToLanding(viewport_id, "split-close Peek attachment failed");
    PublishIfChanged();
    presentation_backend_->EndModelMutationSuppression();
    finish(TabSelectionOutcome::kPresentationFailed);
    return;
  }
  state_ = std::move(candidate);
  MarkViewportNativeVerified(viewport_id);
  ActivateDisplayedTabIfFocused(viewport_id);
  PublishIfChanged();
  presentation_backend_->EndModelMutationSuppression();
  finish(TabSelectionOutcome::kSelected);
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
  if (const DisplayedTab *remote = viewport->remote_active_tab()) {
    // RemoteActive has no native effect to reassert. As long as the state
    // invariant's other claimant exists, preserve the overlay; when that
    // claimant changes/vanishes, the same state mutation clears orphan
    // RemoteActive records and its projection resolves to Landing.
    const ViewportRecord *displaying =
        state_.DisplayingViewport(committed->profile_key, remote->tab_id);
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
  const std::optional<HostHandle> host = committed->host;
  const ProfileKey profile_key = committed->profile_key;
  // Refresh preference keys on the ACTIVE displayed tab (a split's active
  // pane). The backend re-derives the FULL presentation from the host model: a
  // preferred/active tab inside a host split resolves the whole split, so a
  // split created around the displayed tab materializes here, and a dissolved
  // split collapses back to Single the same way.
  const DisplayedTab *displayed = viewport->active_displayed_tab();
  const bool keep_displayed =
      displayed && (!viewport->focused || displayed->is_favorite);
  const std::optional<TabId> preferred_tab =
      keep_displayed ? std::make_optional(displayed->tab_id) : std::nullopt;
  const std::optional<DisplayedPresentation> prior_presentation =
      viewport->displayed;
  std::optional<std::vector<PeekPlacementEffectReceipt>> parked =
      ParkPeekOverlays({viewport_id});
  if (!parked) {
    finish(RefreshOutcome::kPresentationFailed);
    return;
  }
  const PresentationReplaceResult replaced = presentation_backend_->Replace(
      viewport_id, host, host, profile_key, preferred_tab,
      /*require_target=*/false,
      TabsDisplayedByOtherViewports(viewport_id, profile_key));
  if (!replaced.success) {
    CHECK(peek_backend_->RestorePlacements(*parked));
    if (!replaced.previous_restored) {
      DegradeViewportToLanding(viewport_id,
                               "presentation refresh rollback failed");
      PublishIfChanged();
    }
    finish(RefreshOutcome::kPresentationFailed);
    return;
  }
  WorkspaceState candidate(state_);
  std::optional<DisplayedPresentation> candidate_presentation;
  if (replaced.displayed_split) {
    candidate_presentation = *replaced.displayed_split;
  } else if (replaced.displayed_tab) {
    candidate_presentation = *replaced.displayed_tab;
  }
  CHECK_EQ(
      candidate.SetDisplayedPresentation(viewport_id, candidate_presentation),
      Status::kOk);
  if (!AttachPeekOverlaysForCandidate(candidate, {viewport_id})) {
    const bool ordinary_restored = RestorePresentationReceipt(
        viewport_id, host, profile_key, prior_presentation);
    const bool peeks_restored = peek_backend_->RestorePlacements(*parked);
    if (!ordinary_restored || !peeks_restored) {
      DegradeViewportToLanding(viewport_id,
                               "presentation refresh Peek rollback failed");
      PublishIfChanged();
    }
    finish(RefreshOutcome::kPresentationFailed);
    return;
  }
  state_ = std::move(candidate);
  MarkViewportNativeVerified(viewport_id);
  PublishIfChanged();
  finish(RefreshOutcome::kRefreshed);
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
  if (!receipt || std::holds_alternative<RemoteActive>(*receipt)) {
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
    std::optional<std::string> target_folder_id,
    std::optional<size_t> target_index, FavoriteMutationCallback callback) {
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
  const bool placement_requested = target_folder_id.has_value();
  if (placement_requested && favorite) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kInvalidRequest);
    return;
  }
  const bool durable_needs_move =
      resolved.is_favorite != favorite || placement_requested;
  const PeekRecord *keyed_peek =
      !favorite ? state_.FindPeek(ProfileScopedAnchor{profile_key, tab_id})
                : nullptr;
  const std::optional<PeekRecord> peek_to_retire =
      keyed_peek ? std::make_optional(*keyed_peek) : std::nullopt;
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
  const ViewportRecord *displayed =
      state_.DisplayingViewport(profile_key, tab_id);
  const bool activate_target = displayed && displayed->focused;
  std::optional<FavoriteLiveMoveReceipt> live_move_receipt;
  if (live_needs_move) {
    live_move_receipt = favorite_backend_->MoveLiveInstance(
        space_id, profile_key, tab_id, favorite, activate_target,
        prepared.space_host ? std::make_optional(prepared.space_host->handle)
                            : std::nullopt);
    if (!live_move_receipt) {
      favorite_backend_->EndProjectionSuppression(profile_key);
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kLiveMoveFailed);
      return;
    }
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> peek_receipts;
  if (peek_to_retire) {
    const PeekTarget peek_target{peek_to_retire->anchor.profile_key,
                                 peek_to_retire->anchor.anchor_tab_id,
                                 peek_to_retire->generation,
                                 peek_to_retire->peek_tab_id};
    peek_receipts = peek_backend_->ApplyPlacements({PeekPlacementEffect{
        peek_target, state_.PlacementForPeek(peek_to_retire->anchor),
        std::nullopt}});
    if (!peek_receipts || peek_receipts->size() != 1 ||
        !peek_receipts->front().new_verified) {
      if (live_move_receipt) {
        CHECK(favorite_backend_->UndoLiveInstanceMove(*live_move_receipt));
      }
      favorite_backend_->EndProjectionSuppression(profile_key);
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kLiveMoveFailed);
      return;
    }
  }
  if (durable_needs_move && !favorite_backend_->MoveBookmarkRow(
                                space_id, profile_key, saved_id, favorite,
                                target_folder_id, target_index)) {
    if (live_move_receipt &&
        !favorite_backend_->UndoLiveInstanceMove(*live_move_receipt)) {
      if (displayed) {
        const ViewportId displayed_viewport = displayed->id;
        DegradeViewportToLanding(
            displayed_viewport,
            "favorite exact rollback failed before forward recovery");
      }
      const bool recovered =
          favorite_backend_->RecoverLiveInstanceToDurableState(
              space_id, profile_key, tab_id, resolved.is_favorite);
      if (!recovered) {
        LOG(ERROR) << "tangent-diag: favorite rollback and fail-closed "
                      "forward recovery both failed tab="
                   << tab_id.value();
      }
      if (peek_receipts && !peek_backend_->RestorePlacements(*peek_receipts) &&
          displayed) {
        DegradeViewportToLanding(displayed->id,
                                 "favorite forward recovery left Peek Parked");
      }
      PublishIfChanged();
      favorite_backend_->EndProjectionSuppression(profile_key);
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kRollbackFailed);
      return;
    }
    if (peek_receipts) {
      CHECK(peek_backend_->RestorePlacements(*peek_receipts));
    }
    favorite_backend_->EndProjectionSuppression(profile_key);
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kDurableMutationFailed);
    return;
  }
  if (live_move_receipt) {
    RecordDisplayedFavoriteHostKind(profile_key, tab_id, favorite);
  }
  if (prepared.space_host && !state_.FindSpace(space_id)->host) {
    CHECK_EQ(
        state_.BindHost(space_id, profile_key, prepared.space_host->handle),
        Status::kOk);
  }
  if (peek_to_retire) {
    CHECK_EQ(state_.ErasePeek(PeekTarget{peek_to_retire->anchor.profile_key,
                                         peek_to_retire->anchor.anchor_tab_id,
                                         peek_to_retire->generation,
                                         peek_to_retire->peek_tab_id}),
             Status::kOk);
  }
  // Exactly one final workspace publication. SyncSavedTabsToGpui is itself
  // suppressed until EndProjectionSuppression, so both projection paths see
  // the completed state only.
  PublishIfChanged();
  favorite_backend_->EndProjectionSuppression(profile_key);
  if (peek_to_retire) {
    CHECK(peek_backend_->Retire(*peek_to_retire));
  }
  finish(FavoriteMutationOutcome::kCommitted);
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

  struct DemotionPlan {
    TabId tab_id;
    SpaceId target_space_id;
    bool activate_target = false;
    std::optional<PreparedHost> prepared_host;
  };
  std::vector<DemotionPlan> plans;
  plans.reserve(tab_ids.size());
  std::vector<HostHandle> uncommitted_prepared_hosts;
  const auto retire_uncommitted_prepared_hosts = [&uncommitted_prepared_hosts,
                                                  this]() {
    for (HostHandle host : uncommitted_prepared_hosts) {
      host_backend_->RetireHost(host);
    }
    uncommitted_prepared_hosts.clear();
  };
  const WorkspaceSnapshot snapshot = state_.Snapshot();
  std::vector<PeekRecord> peeks_to_retire;
  for (const TabId &tab_id : tab_ids) {
    if (const PeekRecord *peek =
            state_.FindPeek(ProfileScopedAnchor{profile_key, tab_id})) {
      peeks_to_retire.push_back(*peek);
    }
  }
  for (const TabId &tab_id : tab_ids) {
    const FavoriteLiveResolution resolved =
        favorite_backend_->ResolveFavoriteLiveInstance(profile_key, tab_id);
    if (!resolved.success) {
      retire_uncommitted_prepared_hosts();
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kInvalidRequest);
      return;
    }
    if (!resolved.has_live_instance || !resolved.live_is_favorite) {
      continue;
    }

    // The target is a validated transaction fact, chosen before any effect:
    // claimant's space, then focused same-profile space, then catalog order.
    std::optional<SpaceId> target_space_id;
    const ViewportRecord *displayed =
        state_.DisplayingViewport(profile_key, tab_id);
    if (displayed && displayed->committed_space_id) {
      target_space_id = displayed->committed_space_id;
    }
    if (!target_space_id) {
      for (const ViewportRecord &viewport : snapshot.viewports) {
        const SpaceRecord *space =
            viewport.committed_space_id
                ? state_.FindSpace(*viewport.committed_space_id)
                : nullptr;
        if (viewport.focused && space && space->profile_key == profile_key) {
          target_space_id = space->id;
          break;
        }
      }
    }
    if (!target_space_id) {
      for (const SpaceRecord &space : snapshot.spaces) {
        if (space.profile_key == profile_key) {
          target_space_id = space.id;
          break;
        }
      }
    }
    const SpaceRecord *target =
        target_space_id ? state_.FindSpace(*target_space_id) : nullptr;
    if (!target) {
      retire_uncommitted_prepared_hosts();
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kTargetPreparationFailed);
      return;
    }
    const auto prior_target =
        std::ranges::find(plans, target->id, &DemotionPlan::target_space_id);
    const FavoriteTargetPreparation prepared =
        prior_target != plans.end()
            ? FavoriteTargetPreparation{true, prior_target->prepared_host}
            : favorite_backend_->PrepareTargetHost(target->id, profile_key,
                                                   /*favorite=*/false);
    if (!prepared.success ||
        (prepared.space_host &&
         (prepared.space_host->space_id != target->id ||
          prepared.space_host->profile_key != profile_key ||
          (target->host && target->host != prepared.space_host->handle)))) {
      retire_uncommitted_prepared_hosts();
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kTargetPreparationFailed);
      return;
    }
    if (prepared.space_host && !target->host &&
        !std::ranges::contains(uncommitted_prepared_hosts,
                               prepared.space_host->handle)) {
      uncommitted_prepared_hosts.push_back(prepared.space_host->handle);
    }
    plans.push_back({tab_id, target->id, displayed && displayed->focused,
                     prepared.space_host});
  }

  if (plans.empty() && peeks_to_retire.empty()) {
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kCommitted);
    return;
  }

  // Preflight the entire logical commit on a candidate. No observer can see
  // one demotion while another is still pending.
  WorkspaceState candidate(state_);
  for (const DemotionPlan &plan : plans) {
    const SpaceRecord *target = candidate.FindSpace(plan.target_space_id);
    if (!target) {
      retire_uncommitted_prepared_hosts();
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kTargetPreparationFailed);
      return;
    }
    if (plan.prepared_host) {
      if (target->host && target->host != plan.prepared_host->handle) {
        retire_uncommitted_prepared_hosts();
        favorite_backend_->SyncSavedTabs(profile_key);
        finish(FavoriteMutationOutcome::kTargetPreparationFailed);
        return;
      }
      if (!target->host &&
          candidate.BindHost(plan.target_space_id, profile_key,
                             plan.prepared_host->handle) != Status::kOk) {
        retire_uncommitted_prepared_hosts();
        favorite_backend_->SyncSavedTabs(profile_key);
        finish(FavoriteMutationOutcome::kTargetPreparationFailed);
        return;
      }
    }
    const ViewportRecord *displaying =
        candidate.DisplayingViewport(profile_key, plan.tab_id);
    if (displaying &&
        candidate.SetDisplayedTab(
            displaying->id, DisplayedTab{plan.tab_id, /*is_favorite=*/false}) !=
            Status::kOk) {
      retire_uncommitted_prepared_hosts();
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kInvalidRequest);
      return;
    }
  }
  for (const PeekRecord &peek : peeks_to_retire) {
    CHECK_EQ(candidate.ErasePeek(peek.target()),
             Status::kOk);
  }

  if (!favorite_backend_->BeginProjectionSuppression(profile_key)) {
    retire_uncommitted_prepared_hosts();
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kProjectionSuppressionFailed);
    return;
  }

  std::vector<FavoriteLiveMoveReceipt> receipts;
  receipts.reserve(plans.size());
  bool all_effects_verified = true;
  for (const DemotionPlan &plan : plans) {
    std::optional<FavoriteLiveMoveReceipt> receipt =
        favorite_backend_->MoveLiveInstance(
            plan.target_space_id, profile_key, plan.tab_id,
            /*favorite=*/false, plan.activate_target,
            plan.prepared_host ? std::make_optional(plan.prepared_host->handle)
                               : std::nullopt);
    if (!receipt || receipt->space_id != plan.target_space_id ||
        receipt->profile_key != profile_key || receipt->tab_id != plan.tab_id ||
        receipt->moved_to_favorite) {
      all_effects_verified = false;
      break;
    }
    receipts.push_back(std::move(*receipt));
  }

  if (!all_effects_verified) {
    bool exact_rollback = true;
    for (auto it = receipts.rbegin(); it != receipts.rend(); ++it) {
      exact_rollback =
          favorite_backend_->UndoLiveInstanceMove(*it) && exact_rollback;
    }
    if (!exact_rollback) {
      // The bridge will replay the deleted durable subtree after this
      // rejection. If a synchronous foreign writer invalidated an exact live
      // receipt, forward-recover those instances to that durable favorite
      // state instead of issuing an inverse command.
      for (const FavoriteLiveMoveReceipt &receipt : receipts) {
        favorite_backend_->RecoverLiveInstanceToDurableState(
            receipt.space_id, receipt.profile_key, receipt.tab_id,
            /*durable_favorite=*/true, receipt.prepared_space_host);
      }
    }
    favorite_backend_->EndProjectionSuppression(profile_key);
    retire_uncommitted_prepared_hosts();
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(exact_rollback ? FavoriteMutationOutcome::kLiveMoveFailed
                          : FavoriteMutationOutcome::kRollbackFailed);
    return;
  }

  std::vector<PeekPlacementEffect> peek_effects;
  for (const PeekRecord &peek : peeks_to_retire) {
    peek_effects.push_back(PeekPlacementEffect{
        peek.target(),
        state_.PlacementForPeek(peek.anchor), std::nullopt});
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> peek_receipts =
      peek_backend_->ApplyPlacements(peek_effects);
  if (!peek_receipts || peek_receipts->size() != peek_effects.size() ||
      std::ranges::any_of(*peek_receipts, [](const auto &receipt) {
        return !receipt.new_verified;
      })) {
    bool exact_rollback = true;
    for (auto it = receipts.rbegin(); it != receipts.rend(); ++it) {
      exact_rollback =
          favorite_backend_->UndoLiveInstanceMove(*it) && exact_rollback;
    }
    favorite_backend_->EndProjectionSuppression(profile_key);
    retire_uncommitted_prepared_hosts();
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(exact_rollback ? FavoriteMutationOutcome::kLiveMoveFailed
                          : FavoriteMutationOutcome::kRollbackFailed);
    return;
  }

  state_ = std::move(candidate);
  PublishIfChanged();
  favorite_backend_->EndProjectionSuppression(profile_key);
  favorite_backend_->SyncSavedTabs(profile_key);
  for (const PeekRecord &peek : peeks_to_retire) {
    CHECK(peek_backend_->Retire(peek));
  }
  finish(FavoriteMutationOutcome::kCommitted);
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
  const bool demote_live =
      resolved.is_favorite && resolved.live_is_favorite.value_or(false);
  const PeekRecord *keyed_peek =
      state_.FindPeek(ProfileScopedAnchor{profile_key, tab_id});
  const std::optional<PeekRecord> peek_to_retire =
      keyed_peek ? std::make_optional(*keyed_peek) : std::nullopt;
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
  const ViewportRecord *displayed =
      state_.DisplayingViewport(profile_key, tab_id);
  const bool activate_target = displayed && displayed->focused;
  std::optional<FavoriteLiveMoveReceipt> live_move_receipt;
  if (demote_live) {
    live_move_receipt = favorite_backend_->MoveLiveInstance(
        space_id, profile_key, tab_id, /*favorite=*/false, activate_target,
        prepared.space_host ? std::make_optional(prepared.space_host->handle)
                            : std::nullopt);
  }
  if (demote_live && !live_move_receipt) {
    favorite_backend_->EndProjectionSuppression(profile_key);
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kLiveMoveFailed);
    return;
  }
  std::optional<std::vector<PeekPlacementEffectReceipt>> peek_receipts;
  if (peek_to_retire) {
    const PeekTarget peek_target{peek_to_retire->anchor.profile_key,
                                 peek_to_retire->anchor.anchor_tab_id,
                                 peek_to_retire->generation,
                                 peek_to_retire->peek_tab_id};
    peek_receipts = peek_backend_->ApplyPlacements({PeekPlacementEffect{
        peek_target, state_.PlacementForPeek(peek_to_retire->anchor),
        std::nullopt}});
    if (!peek_receipts || peek_receipts->size() != 1 ||
        !peek_receipts->front().new_verified) {
      if (live_move_receipt) {
        CHECK(favorite_backend_->UndoLiveInstanceMove(*live_move_receipt));
      }
      favorite_backend_->EndProjectionSuppression(profile_key);
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kLiveMoveFailed);
      return;
    }
  }
  if (!favorite_backend_->RemoveBookmarkRow(space_id, profile_key, saved_id)) {
    if (live_move_receipt &&
        !favorite_backend_->UndoLiveInstanceMove(*live_move_receipt)) {
      if (displayed) {
        const ViewportId displayed_viewport = displayed->id;
        DegradeViewportToLanding(
            displayed_viewport,
            "saved-row removal exact rollback failed before forward recovery");
      }
      const bool recovered =
          favorite_backend_->RecoverLiveInstanceToDurableState(
              space_id, profile_key, tab_id, resolved.is_favorite);
      if (!recovered) {
        LOG(ERROR)
            << "tangent-diag: saved-row removal rollback and fail-closed "
               "forward recovery both failed tab="
            << tab_id.value();
      }
      if (peek_receipts && !peek_backend_->RestorePlacements(*peek_receipts) &&
          displayed) {
        DegradeViewportToLanding(displayed->id,
                                 "saved-row removal recovery left Peek Parked");
      }
      PublishIfChanged();
      favorite_backend_->EndProjectionSuppression(profile_key);
      favorite_backend_->SyncSavedTabs(profile_key);
      finish(FavoriteMutationOutcome::kRollbackFailed);
      return;
    }
    if (peek_receipts) {
      CHECK(peek_backend_->RestorePlacements(*peek_receipts));
    }
    favorite_backend_->EndProjectionSuppression(profile_key);
    favorite_backend_->SyncSavedTabs(profile_key);
    finish(FavoriteMutationOutcome::kDurableMutationFailed);
    return;
  }
  if (demote_live) {
    RecordDisplayedFavoriteHostKind(profile_key, tab_id,
                                    /*favorite=*/false);
  }
  if (prepared.space_host && !state_.FindSpace(space_id)->host) {
    CHECK_EQ(
        state_.BindHost(space_id, profile_key, prepared.space_host->handle),
        Status::kOk);
  }
  if (peek_to_retire) {
    CHECK_EQ(state_.ErasePeek(PeekTarget{peek_to_retire->anchor.profile_key,
                                         peek_to_retire->anchor.anchor_tab_id,
                                         peek_to_retire->generation,
                                         peek_to_retire->peek_tab_id}),
             Status::kOk);
  }
  PublishIfChanged();
  favorite_backend_->EndProjectionSuppression(profile_key);
  if (peek_to_retire) {
    CHECK(peek_backend_->Retire(*peek_to_retire));
  }
  finish(FavoriteMutationOutcome::kCommitted);
}

std::optional<HostHandle>
WorkspaceCoordinator::ResolveOrPrepareSpaceHost(const SpaceRecord &space) {
  if (space.host) {
    return *space.host;
  }
  const FavoriteTargetPreparation prepared = favorite_backend_->PrepareTargetHost(
      space.id, space.profile_key, /*favorite=*/false);
  if (!prepared.success || !prepared.space_host ||
      prepared.space_host->space_id != space.id ||
      prepared.space_host->profile_key != space.profile_key) {
    if (prepared.space_host) {
      host_backend_->RetireHost(prepared.space_host->handle);
    }
    return std::nullopt;
  }
  return prepared.space_host->handle;
}

void WorkspaceCoordinator::RecoverConsumedPeekNavigation(
    const PeekRecord &record) {
  const GURL url = peek_backend_->PeekRecoveryURL(record);
  const std::optional<PeekPlacement> placement =
      state_.PlacementForPeek(record.anchor);
  if (!url.is_valid() || !placement) {
    VLOG(1) << "tangent-diag: consumed peek navigation lost, no recovery "
               "route (url valid=" << url.is_valid() << ")";
    return;
  }
  VLOG(1) << "tangent-diag: peek completion failed; rerouting consumed "
             "navigation to the committed space";
  OpenFavoriteFallthroughTab(placement->viewport_id, url, /*foreground=*/true);
}

void WorkspaceCoordinator::ReduceNavigatePeek(
    PeekNavigationRequest request, base::OnceCallback<void(bool)> callback) {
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
  const bool handled = valid && peek_backend_->Navigate(request);
  if (!handled) {
    VLOG(1) << "tangent-diag: peek navigation dropped valid=" << valid;
  }
  if (callback) {
    std::move(callback).Run(handled);
  }
}

void WorkspaceCoordinator::OpenFavoriteFallthroughTab(ViewportId viewport_id,
                                                      GURL destination,
                                                      bool foreground) {
  const ViewportId scope = viewport_id;
  Enqueue(base::BindOnce(
              &WorkspaceCoordinator::ReduceOpenFavoriteFallthroughTab,
              weak_factory_.GetWeakPtr(), std::move(viewport_id),
              std::move(destination), foreground),
          std::nullopt, scope);
}

void WorkspaceCoordinator::ReduceOpenFavoriteFallthroughTab(
    ViewportId viewport_id, GURL destination, bool foreground) {
  const SpaceRecord *space = state_.CommittedSpace(viewport_id);
  if (!state_.FindViewport(viewport_id) || !space || !destination.is_valid()) {
    VLOG(1) << "tangent-diag: favourite fallthrough dropped, no committed "
               "space for viewport";
    return;
  }
  const std::optional<HostHandle> host = ResolveOrPrepareSpaceHost(*space);
  if (!host || !peek_backend_->OpenTabInSpaceHost(*host, space->profile_key,
                                                  destination, foreground)) {
    VLOG(1) << "tangent-diag: favourite fallthrough failed to open tab in "
               "space host";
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

  std::optional<PeekRecord> superseded;
  if (existing) {
    superseded = *existing;
    CHECK_EQ(state_.ErasePeek(PeekTarget{
                 existing->anchor.profile_key, existing->anchor.anchor_tab_id,
                 existing->generation, existing->peek_tab_id}),
             Status::kOk);
  }
  PeekRecord opening{anchor,
                     PeekPhase::kOpening,
                     generation,
                     intent.anchor_saved_id,
                     created->peek_tab_id,
                     created->host,
                     intent.origin_in_screen};
  if (state_.InstallOpeningPeek(opening) != Status::kOk) {
    if (superseded) {
      CHECK_EQ(state_.InstallOpeningPeek(*superseded), Status::kOk);
    }
    peek_backend_->Retire(*created);
    finish(PeekOpenOutcome::kCreationFailed);
    return;
  }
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
    RecoverConsumedPeekNavigation(record);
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
    RecoverConsumedPeekNavigation(record);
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
       (prepared.space_host->space_id != space->id ||
        prepared.space_host->profile_key != space->profile_key ||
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
      CHECK(peek_backend_->RestorePlacements(*receipts));
    }
    return;
  }
  PublishIfChanged();
  for (const PeekRecord &record : erased) {
    peek_backend_->Retire(record);
  }
}

Status WorkspaceCoordinator::CommitReplacedPresentation(
    const ViewportId &viewport_id, const PresentationReplaceResult &replaced) {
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
  return state_.SetDisplayedPresentation(viewport_id, std::move(presentation));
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

void WorkspaceCoordinator::RecordDisplayedFavoriteHostKind(
    const ProfileKey &profile_key, const TabId &tab_id, bool favorite) {
  const ViewportRecord *displaying =
      state_.DisplayingViewport(profile_key, tab_id);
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

} // namespace tangent::workspace
