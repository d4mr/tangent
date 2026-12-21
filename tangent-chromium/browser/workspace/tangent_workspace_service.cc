// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/workspace/production_backends.h"

#include <algorithm>
#include <array>
#include <cstdlib>
#include <map>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/check_is_test.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/path_service.h"
#include "base/task/sequenced_task_runner.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/resource_coordinator/tab_lifecycle_unit_external.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/sessions/session_restore.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_init_state.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "chrome/browser/ui/tabs/tab_enums.h"
#include "chrome/browser/ui/tabs/tab_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/common/chrome_paths.h"
#include "content/public/browser/render_process_host.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/extension_topology.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/peek_navigation.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "tangent_gpui.h"
#include "url/gurl.h"
#include "ui/views/widget/widget.h"

namespace tangent {

CatalogInitializationPlan
PlanCatalogInitialization(SpaceRegistry::LoadedCatalog loaded,
                          const std::string &default_profile_key) {
  CatalogInitializationPlan plan;
  plan.load_outcome = loaded.outcome;
  switch (loaded.outcome) {
  case SpaceRegistry::LoadOutcome::kAbsent: {
    const std::string effective_default_profile = default_profile_key.empty()
        ? InitialProfileDirectory().AsUTF8Unsafe()
        : default_profile_key;
    const std::optional<workspace::DurableProfileKey> durable_profile =
        workspace::DurableProfileKey::CreateExact(effective_default_profile);
    if (!durable_profile) {
      plan.load_outcome = SpaceRegistry::LoadOutcome::kAuthorityUnestablished;
      return plan;
    }
    const std::string id = base::Uuid::GenerateRandomV4().AsLowercaseString();
    plan.seeds.push_back(workspace::SpaceSeed{
        workspace::SpaceId(id), durable_profile->runtime_key(), "Personal",
        "phosphor:house",
        /*theme_colors=*/{}, /*theme_grain=*/0.0, /*theme_appearance=*/0,
        /*theme_translucency=*/TANGENT_DEFAULT_TRANSLUCENCY});
    plan.startup_active_space_id = id;
    return plan;
  }
  case SpaceRegistry::LoadOutcome::kLoaded:
    plan.seeds.reserve(loaded.spaces.size());
    for (const Space &space : loaded.spaces) {
      plan.seeds.push_back(workspace::SpaceSeed{
          workspace::SpaceId(SpaceRegistry::IdToString(space.id)),
          space.profile_key.runtime_key(), space.name, space.icon,
          space.theme_colors, space.theme_grain, space.theme_appearance,
          space.theme_translucency});
    }
    plan.startup_active_space_id = std::move(loaded.startup_active_space_id);
    break;
  case SpaceRegistry::LoadOutcome::kAuthorityUnestablished:
    return plan;
  }
  // A future outcome must choose an explicit policy above. It may never fall
  // through into the valid-empty path and establish a new authority by
  // accident, even in builds where switch warnings are non-fatal.
  CHECK(plan.load_outcome == SpaceRegistry::LoadOutcome::kLoaded);

  if (plan.seeds.empty()) {
    // A valid empty catalog has no startup selection. It remains initialized
    // and empty until an explicit, durably committed create transaction.
    plan.startup_active_space_id.clear();
    return plan;
  }
  const auto has_id = [&](const std::string &id) {
    return std::ranges::any_of(plan.seeds,
                               [&](const workspace::SpaceSeed &seed) {
                                 return seed.id.value() == id;
                               });
  };
  if (!has_id(plan.startup_active_space_id)) {
    const std::string effective_default_profile = default_profile_key.empty()
        ? InitialProfileDirectory().AsUTF8Unsafe()
        : default_profile_key;
    auto same_profile =
        std::ranges::find_if(plan.seeds, [&](const workspace::SpaceSeed &seed) {
          return seed.profile_key.value() == effective_default_profile;
        });
    plan.startup_active_space_id =
        (same_profile != plan.seeds.end() ? same_profile : plan.seeds.begin())
            ->id.value();
  }
  return plan;
}

using workspace::DisplayedSplit;
using workspace::DisplayedTab;
using workspace::HostHandle;
using workspace::ProfileKey;
using workspace::SavedRowPlacement;
using workspace::SavedTarget;
using workspace::SpaceId;
using workspace::SpaceRecord;
using workspace::SpaceSeed;
using workspace::SplitSide;
using workspace::Status;
using workspace::TabId;
using workspace::TabTarget;
using workspace::ViewportId;
using workspace::ViewportRecord;
using workspace::WorkspaceSnapshot;

namespace {
// A rebind copies saved tabs before catalog persistence and removes the old
// folder afterwards. Cover queued work and both effects, even without a caller
// callback. A committed local change continues to wait in the recording.
template <typename Result>
base::OnceCallback<void(Result)> TrackSpaceMove(
    base::OnceCallback<void(Result)> callback) {
  return base::BindOnce(
      [](base::ScopedClosureRunner move, base::OnceCallback<void(Result)> done,
         Result result) {
        if (done)
          std::move(done).Run(std::move(result));
        move.RunAndReset();
        SpaceRegistry::GetInstance()->BookmarksOpened({});
      },
      SpaceRegistry::GetInstance()->BeginSpaceMove(), std::move(callback));
}

// Translate the destination gap back into pre-move coordinates. A gap
// inside a split snaps past the entire split, in either direction.
int MoveDestination(TabStripModel &model, int start, int length, int requested) {
  const int boundary = model.IndexOfFirstNonPinnedTab();
  const bool pinned = model.IsTabPinned(start);
  const int lo = pinned ? 0 : boundary;
  const int hi = (pinned ? boundary : model.count()) - length;
  if (hi < lo) {
    return start;
  }
  const int dest = std::clamp(requested, lo, hi);
  const int removed = start < dest ? length : 0;
  const int gap = dest + removed;
  if (dest == start || gap == 0 || gap == model.count()) {
    return dest;
  }
  const auto split = model.GetSplitForTab(gap);
  if (!split || split != model.GetSplitForTab(gap - 1)) {
    return dest;
  }
  const auto range = model.GetSplitData(*split)->GetIndexRange();
  const int after = static_cast<int>(range.end()) - removed;
  return after <= hi ? after : start;
}

// Deterministic discard for an invalid/duplicate restored internal host, off
// the restore machinery's stack.
void CloseDiscardedRestoredHost(Browser *browser) {
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<BrowserWindowInterface> window) {
                       BrowserWindowInterface *live = window.get();
                       if (!live || live->IsDeleteScheduled()) {
                         return;
                       }
                       Browser *browser = tangent::BrowserForInterface(live);
                       if (browser && browser->GetWindow()) {
                         browser->GetWindow()->Close();
                       }
                     },
                     browser->GetWeakPtr()));
}

} // namespace

void AdoptRestoredSpaceHost(const std::string &space_id, Browser *browser) {
  if (!browser) {
    return;
  }
  Profile *profile = browser->GetProfile();
  const InternalBrowserInfo *info =
      GetInternalBrowserInfo(browser->GetSessionID().id());
  bool valid = !space_id.empty() && profile && !profile->IsOffTheRecord() &&
               info && info->role == InternalBrowserRole::kSpace &&
               info->space_id == space_id;
  if (valid) {
    TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
    service->EnsureCatalogInitialized(profile->GetBaseName().AsUTF8Unsafe());
    if (service->catalog_authority_unestablished()) {
      // No authority exists to judge the record, so it is neither adopted nor
      // discarded. Discarding it would close the space's tabs and remove the
      // host from the session, and repairing the catalog file would then
      // bring the spaces back empty. Kept hidden and unadopted, the host
      // stays in this run's session and is judged by the next launch.
      LOG(WARNING) << "tangent-diag: keeping restored space host " << space_id
                   << " unjudged: the catalog authority is unestablished";
      return;
    }
    // Catalog check: the restored host's {SpaceId, profile} must match the
    // account-global catalog binding. A deleted, rebound, duplicate, or
    // malformed record fails here.
    const std::optional<SpaceRecord> space = service->FindSpace(space_id);
    valid = space.has_value() &&
            space->profile_key.value() == profile->GetBaseName().AsUTF8Unsafe();
  }
  if (valid) {
    TangentPresenterManager *hosts = TangentPresenterManager::GetInstance();
    std::optional<TangentPresenterManager::RegisteredSpaceHost> adopted =
        hosts->AdoptRestoredHost(space_id, browser);
    if (adopted) {
      TangentWorkspaceService::GetInstance()->BindHost(
          space_id, profile->GetBaseName().AsUTF8Unsafe(), adopted->handle,
          base::BindOnce(
              [](std::string space_id, HostHandle handle, Status status) {
                if (status == Status::kOk) {
                  VLOG(1) << "Adopted restored space host for space "
                          << space_id;
                  // Start loading the active restored tab immediately for a
                  // space that startup is about to display, matching stock
                  // Chromium's ShowBrowser -> LoadIfNecessary timing without
                  // showing the hidden space host. Bundled uBlock Origin is
                  // already registered during profile init (guarded by
                  // TangentStartupTest.UBlockActiveBeforeFirstNavigation).
                  TangentWorkspaceService *service =
                      TangentWorkspaceService::GetInstance();
                  if (service->IsStartupDisplayedSpace(space_id)) {
                    if (Browser *host_browser =
                            TangentPresenterManager::GetInstance()
                                ->ResolveHostBrowser(handle)) {
                      if (content::WebContents *active =
                              host_browser->tab_strip_model()
                                  ->GetActiveWebContents();
                          active && !TangentContentEngine::IsCarrier(active)) {
                        active->GetController().LoadIfNecessary();
                      }
                    }
                  }
                  return;
                }
                VLOG(1) << "Discarding restored space host after binding "
                           "rejection for space "
                        << space_id;
                TangentPresenterManager::GetInstance()->RetireHost(handle);
              },
              space_id, adopted->handle));
      return;
    }
  }
  VLOG(1) << "Discarding restored space host (catalog mismatch, duplicate, or "
             "malformed record) for space "
          << space_id;
  CloseDiscardedRestoredHost(browser);
}

void AdoptRestoredFavoritesHost(Browser *browser) {
  if (!browser) {
    return;
  }
  // Favorites host: per-profile validation only — the creation-time role must
  // be kFavoritesHost (stamped from session extra data into CreateParams before
  // Browser::Create) and the profile must be a live regular profile. There is
  // no catalog record to check: the host's identity IS its profile, and the
  // profile's session store is already per-profile.
  Profile *profile = browser->GetProfile();
  const InternalBrowserInfo *info =
      GetInternalBrowserInfo(browser->GetSessionID().id());
  const bool valid = profile && !profile->IsOffTheRecord() && info &&
                     info->role == InternalBrowserRole::kFavoritesHost;
  if (valid &&
      TangentPresenterManager::GetInstance()->AdoptRestoredFavoritesHost(
          browser)) {
    VLOG(1) << "Adopted restored favorites host for profile "
            << profile->GetBaseName().AsUTF8Unsafe();
    return;
  }
  VLOG(1) << "Discarding restored favorites host (role mismatch, OTR, or "
             "duplicate record)";
  CloseDiscardedRestoredHost(browser);
}

void CompleteTangentSessionRestore(Profile *profile, bool success) {
  if (!profile || profile->IsOffTheRecord()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->OnProfileRestoreComplete(
      profile->GetBaseName().AsUTF8Unsafe(), success);
}

void AbandonTangentSessionRestore(Profile *profile) {
  if (!profile || profile->IsOffTheRecord()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->OnProfileRestoreAbandoned(
      profile->GetBaseName().AsUTF8Unsafe());
}

// static
TangentWorkspaceService *TangentWorkspaceService::GetInstance() {
  static base::NoDestructor<TangentWorkspaceService> service;
  return service.get();
}

TangentWorkspaceService::TangentWorkspaceService()
    : profile_loader_(production::MakeProfileLoader()),
      host_backend_(production::MakeSpaceHostBackend()),
      favorite_backend_(production::MakeFavoriteBackend()),
      presentation_backend_(production::MakePresentationBackend()),
      peek_backend_(production::MakePeekBackend()),
      projection_sink_(std::make_unique<production::ProjectionSink>()),
      coordinator_(std::make_unique<workspace::WorkspaceCoordinator>(
          *profile_loader_, *host_backend_, *favorite_backend_,
          *presentation_backend_, *peek_backend_, *projection_sink_)) {}

TangentWorkspaceService::~TangentWorkspaceService() = default;

void TangentWorkspaceService::OnProfileRestoreComplete(
    const std::string &profile_key, bool success) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  host_backend_->OnProfileRestoreComplete(ProfileKey(profile_key), success);
  account::SpaceHostsChanged(profile_key);
}

void TangentWorkspaceService::OnProfileRestoreAbandoned(
    const std::string &profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  host_backend_->OnProfileRestoreAbandoned(ProfileKey(profile_key));
}

bool TangentWorkspaceService::IsProfileRestoreCompleteForTesting(
    const std::string &profile_key) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return host_backend_->IsProfileRestoreCompleteForTesting(
      ProfileKey(profile_key));
}

void TangentWorkspaceService::FailNextReplaceForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  presentation_backend_->FailNextReplaceForTesting();
}

void TangentWorkspaceService::FailNextReplaceAndDetachForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  presentation_backend_->FailNextReplaceAndDetachForTesting();
}

void TangentWorkspaceService::FailNextHostTabMoveAfterInsertForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK_IS_TEST();
  production::g_fail_next_host_tab_move_after_insert_for_testing = true;
}

void TangentWorkspaceService::FailNextRebindTabCarryForTesting() {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  CHECK_IS_TEST();
  production::g_fail_next_rebind_tab_carry_for_testing = true;
}

void TangentWorkspaceService::EnsureCatalogInitialized(
    const std::string &default_profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (catalog_initialization_state_ !=
      CatalogInitializationState::kNotStarted) {
    return;
  }
  catalog_initialization_state_ = CatalogInitializationState::kPending;

  SpaceRegistry *persistence = SpaceRegistry::GetInstance();
  CatalogInitializationPlan plan = PlanCatalogInitialization(
      persistence->TakeLoadedCatalogForHydration(), default_profile_key);
  if (plan.load_outcome ==
      SpaceRegistry::LoadOutcome::kAuthorityUnestablished) {
    catalog_initialization_state_ =
        CatalogInitializationState::kAuthorityUnestablished;
    LOG(ERROR) << "tangent-diag: workspace catalog authority could not be "
                  "established; leaving the workspace uninitialized and "
                  "surfacing TANGENT-CATALOG-UNREADABLE in every viewport";
    TangentBrowserView::SurfaceCatalogAuthorityFailureInEveryWindow();
    return;
  }
  // Seeded before the init transaction so a minted catalog's first write
  // already carries its startup space.
  projection_sink_->SeedStartupSpaceId(
      plan.startup_active_space_id.empty()
          ? std::nullopt
          : std::make_optional(SpaceId(plan.startup_active_space_id)));
  const workspace::CatalogOrigin origin =
      plan.load_outcome == SpaceRegistry::LoadOutcome::kAbsent
          ? workspace::CatalogOrigin::kMinted
          : workspace::CatalogOrigin::kLoaded;
  coordinator_->InitializeCatalog(
      std::move(plan.seeds), origin,
      base::BindOnce(
          [](TangentWorkspaceService *service, Status status) {
            // A first-run catalog that could not be written committed
            // nothing. Running on an unsaved catalog would mint a different
            // Personal space next launch, so no authority is established.
            if (status == Status::kPersistenceFailed) {
              LOG(ERROR) << "tangent-diag: the first-run workspace catalog "
                            "could not be written; leaving the workspace "
                            "uninitialized";
              service->catalog_initialization_state_ =
                  CatalogInitializationState::kAuthorityUnestablished;
              TangentBrowserView::
                  SurfaceCatalogAuthorityFailureInEveryWindow();
              return;
            }
            // SpaceRegistry's complete validation and WorkspaceState's seed
            // validation are one contract. A disagreement is a programmer bug,
            // not an external-data recovery opportunity, and must never mint a
            // replacement catalog.
            CHECK_EQ(status, Status::kOk);
            service->catalog_initialization_state_ =
                CatalogInitializationState::kInitialized;
            SpaceRegistry::GetInstance()->BookmarksOpened({});
            account::SpaceHostsChanged();
          },
          base::Unretained(this)));
}

void TangentWorkspaceService::AddSpaceForTesting(
    const std::string &space_id, const std::string &profile_key,
    const std::string &name, const std::string &icon,
    std::vector<std::string> theme_colors, double theme_grain,
    int theme_appearance, double theme_translucency, StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!durable_profile) {
    if (callback) {
      std::move(callback).Run(Status::kInvalidArgument);
    }
    return;
  }
  coordinator_->AddSpaceForTesting(SpaceSeed{SpaceId(space_id),
                                   durable_profile->runtime_key(), name, icon,
                                   std::move(theme_colors), theme_grain,
                                   theme_appearance, theme_translucency},
                         std::move(callback));
}

void TangentWorkspaceService::CreateSpaceForViewport(
    const std::string &viewport_id, uint64_t generation,
    const std::string &space_id, const std::string &profile_key,
    const std::string &name, const std::string &icon,
    std::vector<std::string> theme_colors, double theme_grain,
    int theme_appearance, double theme_translucency,
    CreateSpaceCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!durable_profile) {
    if (callback) {
      std::move(callback).Run(workspace::CreateSpaceOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->CreateSpaceForViewport(
      ViewportId(viewport_id), generation,
      SpaceSeed{SpaceId(space_id), durable_profile->runtime_key(), name, icon,
                std::move(theme_colors), theme_grain, theme_appearance,
                theme_translucency},
      TrackSpaceMove(std::move(callback)));
}

void TangentWorkspaceService::CancelCreateSpaceForViewport(
    const std::string &viewport_id, uint64_t generation) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->CancelCreateSpaceForViewport(ViewportId(viewport_id),
                                             generation);
}

void TangentWorkspaceService::RenameSpace(const std::string &space_id,
                                          const std::string &name,
                                          StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RenameSpace(SpaceId(space_id), name, std::move(callback));
}

void TangentWorkspaceService::SetSpaceIcon(const std::string &space_id,
                                           const std::string &icon,
                                           StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetSpaceIcon(SpaceId(space_id), icon, std::move(callback));
}

void TangentWorkspaceService::SetSpaceTheme(const std::string &space_id,
                                            std::vector<std::string> colors,
                                            double grain, int appearance,
                                            double translucency,
                                            StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetSpaceTheme(SpaceId(space_id), std::move(colors), grain,
                              appearance, translucency, std::move(callback));
}

void TangentWorkspaceService::ReorderSpace(const std::string &space_id,
                                           size_t to_index,
                                           StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->ReorderSpace(SpaceId(space_id), to_index, std::move(callback));
}

void TangentWorkspaceService::ReorderSpaceBefore(
    const std::string &space_id,
    std::optional<std::string> before_space_id,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::optional<SpaceId> before;
  if (before_space_id) {
    before = SpaceId(std::move(*before_space_id));
  }
  coordinator_->ReorderSpaceBefore(SpaceId(space_id), std::move(before),
                                   std::move(callback));
}

std::optional<workspace::WorkspaceState::SpaceMoveAnchor>
TangentWorkspaceService::SpaceMoveLeftAnchor(
    const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state().SpaceMoveLeftAnchor(SpaceId(space_id));
}

std::optional<workspace::WorkspaceState::SpaceMoveAnchor>
TangentWorkspaceService::SpaceMoveRightAnchor(
    const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state().SpaceMoveRightAnchor(SpaceId(space_id));
}

void TangentWorkspaceService::BindHost(const std::string &space_id,
                                       const std::string &profile_key,
                                       HostHandle host,
                                       StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->BindHost(SpaceId(space_id), ProfileKey(profile_key), host,
                         std::move(callback));
}

void TangentWorkspaceService::UnbindHost(const std::string &space_id,
                                         HostHandle expected_host,
                                         StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->UnbindHost(SpaceId(space_id), expected_host,
                           std::move(callback));
}

void TangentWorkspaceService::CreateDetachedSpace(
    const std::string &space_id, const std::string &profile_key,
    const std::string &name, const std::string &icon,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!durable_profile) {
    if (callback) {
      std::move(callback).Run(Status::kInvalidArgument);
    }
    return;
  }
  // The default space theme: one neutral seed, no grain, light appearance.
  coordinator_->CreateDetachedSpace(
      SpaceSeed{SpaceId(space_id), durable_profile->runtime_key(), name, icon,
                {"#8a8f98"}, 0.0, 0, 0.0},
      TrackSpaceMove(std::move(callback)));
}

void TangentWorkspaceService::OpenTabInSpace(const std::string &space_id,
                                             const GURL &url,
                                             OpenTabCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!url.is_valid()) {
    std::move(callback).Run(std::nullopt);
    return;
  }
  coordinator_->EnsureSpaceHost(
      SpaceId(space_id),
      base::BindOnce(
          [](std::string space_id, GURL url, OpenTabCallback callback,
             Status status) {
            TangentWorkspaceService *service = GetInstance();
            const std::optional<SpaceRecord> space =
                service->FindSpace(space_id);
            Browser *host = status == Status::kOk
                                ? service->SpaceHostBrowser(space_id)
                                : nullptr;
            // The prepared host is a receipt: it must still be the space's,
            // alive, and in the space's profile when the tab is added.
            if (!space || !host || host->IsDeleteScheduled() ||
                host->capabilities()->IsAttemptingToCloseBrowser() ||
                ProfileRuntimeKey(host->GetProfile()) !=
                    space->profile_key.value()) {
              LOG(ERROR) << "Window-free open refused: space " << space_id
                         << " has no live host in its profile";
              std::move(callback).Run(std::nullopt);
              return;
            }
            content::WebContents *contents = chrome::AddAndReturnTabAt(
                host, url, /*index=*/-1, /*foreground=*/false);
            if (!contents ||
                Profile::FromBrowserContext(contents->GetBrowserContext()) !=
                    host->GetProfile()) {
              std::move(callback).Run(std::nullopt);
              return;
            }
            const base::Uuid &tab_id = TangentTabId::GetOrCreate(contents);
            std::move(callback).Run(
                TabTarget{space->profile_key, TabId(tab_id.AsLowercaseString())});
          },
          space_id, url, std::move(callback)));
}

bool TangentWorkspaceService::CloseTab(const TabTarget &command) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ResolvedTabTarget target = Resolve(command);
  if (!target) {
    return false;
  }
  TabStripModel *model = target.host->tab_strip_model();
  const int index = model->GetIndexOfWebContents(target.contents);
  if (index == TabStripModel::kNoTab) {
    return false;
  }
  // Detach before destruction: the host's deferred TabStripModel observer
  // owns reconciling any viewport that was displaying the tab onto the next
  // active tab or Landing.
  model->CloseWebContentsAt(index,
                            TabCloseTypes::CLOSE_USER_GESTURE |
                                TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
  return true;
}

bool TangentWorkspaceService::CloseSplitTabs(
    const std::string &viewport_id, const std::vector<TabTarget> &panes) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (panes.size() < 2 || panes.size() > workspace::kMaxSplitPanes) {
    return false;
  }
  const auto lead = Resolve(panes.front());
  if (!lead || lead.is_favorite || !lead.space_id ||
      lead.host != CommittedSpaceBrowser(viewport_id) ||
      !coordinator_->CanEditHostNow(lead.space_id, panes.front().profile_key)) {
    return false;
  }
  auto *model = lead.host->tab_strip_model();
  const int start = model->GetIndexOfWebContents(lead.contents);
  const auto id = model->ContainsIndex(start) ? model->GetSplitForTab(start)
                                              : std::nullopt;
  if (!id) {
    return false;
  }

  // Chromium may ask for group-close confirmation. Recheck the same split
  // and every target again when it actually dispatches the close.
  auto resolve = base::BindRepeating(
      [](const std::string &viewport, const std::vector<TabTarget> &targets,
         split_tabs::SplitTabId split, base::WeakPtr<BrowserWindowInterface> host)
          -> std::vector<tabs::TabHandle> {
        auto *service = TangentWorkspaceService::GetInstance();
        auto *browser = host ? tangent::BrowserForInterface(host.get()) : nullptr;
        if (!browser || service->CommittedSpaceBrowser(viewport) != browser) {
          return {};
        }
        auto *strip = browser->tab_strip_model();
        if (!strip->ContainsSplit(split)) {
          return {};
        }
        const auto members = strip->GetSplitData(split)->ListTabs();
        if (members.size() != targets.size()) {
          return {};
        }
        std::vector<tabs::TabHandle> handles;
        for (size_t i = 0; i < members.size(); ++i) {
          const auto target = service->Resolve(targets[i]);
          const auto owner = service->DisplayingViewportId(
              targets[i].profile_key.value(), targets[i].tab_id.value());
          if (!target || target.is_favorite || target.host != browser ||
              target.contents != members[i]->GetContents() ||
              (!owner.empty() && owner != viewport)) {
            return {};
          }
          handles.push_back(members[i]->GetHandle());
        }
        return handles;
      },
      viewport_id, panes, *id, lead.host->GetWeakPtr());
  if (resolve.Run().empty()) {
    return false;
  }
  model->ExecuteCloseTabsCommand(resolve, /*delete_groups=*/false);
  return true;
}

std::optional<int> TangentWorkspaceService::ReorderTab(const TabTarget &command,
                                                       int final_index) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ResolvedTabTarget target = Resolve(command);
  if (!target ||
      !coordinator_->CanEditHostNow(target.space_id, command.profile_key)) {
    return std::nullopt;
  }
  TabStripModel *model = target.host->tab_strip_model();
  const int from_index = model->GetIndexOfWebContents(target.contents);
  if (from_index == TabStripModel::kNoTab || final_index < 0 ||
      final_index >= model->count()) {
    return std::nullopt;
  }

  if (const std::optional<split_tabs::SplitTabId> split =
          model->GetSplitForTab(from_index)) {
    const split_tabs::SplitTabData *split_data = model->GetSplitData(*split);
    if (!split_data) {
      return std::nullopt;
    }
    const gfx::Range range = split_data->GetIndexRange();
    const int start = static_cast<int>(range.start());
    const int len = std::max(1, static_cast<int>(range.length()));
    const bool pinned = model->IsTabPinned(start);
    const int dest = MoveDestination(*model, start, len, final_index);
    if (dest == start) {
      return start;
    }
    model->MoveSplitTo(*split, dest, pinned, model->GetTabGroupForTab(start));
    return model->GetIndexOfWebContents(target.contents);
  }

  const int dest = MoveDestination(*model, from_index, 1, final_index);
  if (dest == from_index) {
    return from_index;
  }
  return model->MoveWebContentsAt(from_index, dest,
                                  /*select_after_move=*/false);
}

void TangentWorkspaceService::RestoreTabPositionsInHost(
    const std::string &space_id,
    Browser *host,
    const std::vector<content::WebContents *> &restored_contents,
    int target_index) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!host || target_index < 0 || restored_contents.empty()) {
    return;
  }
  // Called directly from `EnsureSpaceHost`'s callback (which executes while
  // `WorkspaceCoordinator::dispatching_` is true, so `CanEditHostNow` would
  // wrongly reject it). Validate the same live-host receipt invariants used
  // by `OpenTabInSpace` instead.
  const std::optional<SpaceRecord> space = FindSpace(space_id);
  if (!space || host->IsDeleteScheduled() ||
      host->capabilities()->IsAttemptingToCloseBrowser() ||
      SpaceHostBrowser(space_id) != host ||
      ProfileRuntimeKey(host->GetProfile()) != space->profile_key.value()) {
    return;
  }
  TabStripModel *model = host->tab_strip_model();
  if (!model || model->count() <= 1) {
    return;
  }
  // A stale or partial restore receipt must never move unrelated tabs.
  const int start = model->GetIndexOfWebContents(restored_contents.front());
  if (!model->ContainsIndex(start) ||
      restored_contents.size() > static_cast<size_t>(model->count() - start)) {
    return;
  }
  const int length = static_cast<int>(restored_contents.size());
  for (int i = 0; i < length; ++i) {
    if (model->GetWebContentsAt(start + i) != restored_contents[i]) {
      return;
    }
  }
  const int dest = MoveDestination(*model, start, length, target_index);
  if (dest == start) {
    return;
  }
  const auto split = model->GetSplitForTab(start);
  const auto group = model->GetTabGroupForTab(start);
  if (split && model->GetSplitData(*split)->GetIndexRange() ==
                   gfx::Range(start, start + length)) {
    model->MoveSplitTo(*split, dest, model->IsTabPinned(start), group);
  } else if (length == 1 && !split) {
    model->MoveWebContentsAt(start, dest, /*select_after_move=*/false);
  } else if (group && model->GetTabGroupForTab(start + length - 1) == group &&
             (start == 0 || model->GetTabGroupForTab(start - 1) != group) &&
             (start + length == model->count() ||
              model->GetTabGroupForTab(start + length) != group)) {
    model->MoveGroupTo(*group, dest);
  }
}

bool TangentWorkspaceService::ActivateTabInUnpresentedSpace(
    const TabTarget &command) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ResolvedTabTarget target = Resolve(command);
  if (!target || !target.space_id ||
      !coordinator_->CanEditHostNow(target.space_id, command.profile_key)) {
    return false;
  }
  for (const ViewportRecord &viewport :
       coordinator_->state().Snapshot().viewports) {
    if (viewport.committed_space_id == target.space_id) {
      return false;
    }
  }
  TabStripModel *model = target.host->tab_strip_model();
  const int index = model->GetIndexOfWebContents(target.contents);
  if (index == TabStripModel::kNoTab) {
    return false;
  }
  model->ActivateTabAt(index);
  return model->active_index() == index;
}

void TangentWorkspaceService::EnsureSpaceHost(const std::string &space_id,
                                              StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->EnsureSpaceHost(SpaceId(space_id), std::move(callback));
}

void TangentWorkspaceService::InstallSpace(workspace::SpaceSeed seed,
                                           std::optional<SpaceId> before,
                                           uint64_t delivery,
                                           StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->InstallSpace(std::move(seed), std::move(before), delivery,
                             std::move(callback));
}

void TangentWorkspaceService::RemoveSpace(const std::string& space_id,
                                          StatusCallback callback,
                                          uint64_t delivery) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RemoveSpace(
      SpaceId(space_id),
      base::BindOnce([](StatusCallback done, Status result) {
        if (result == Status::kOk)
          SpaceRegistry::GetInstance()->BookmarksOpened({});
        if (done)
          std::move(done).Run(result);
      }, std::move(callback)), delivery);
}

void TangentWorkspaceService::RebindSpaceProfile(const std::string& space_id,
                                                 const std::string& profile_key,
                                                 RebindCallback callback,
                                                 uint64_t delivery) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<workspace::DurableProfileKey> durable_profile =
      workspace::DurableProfileKey::CreateExact(profile_key);
  if (!durable_profile) {
    if (callback) {
      std::move(callback).Run(workspace::RebindSpaceProfileResult{
          .status = Status::kInvalidArgument});
    }
    return;
  }
  coordinator_->RebindSpaceProfile(SpaceId(space_id),
                                   durable_profile->runtime_key(),
                                   TrackSpaceMove(std::move(callback)), delivery);
}

void TangentWorkspaceService::RegisterViewport(const std::string &viewport_id,
                                               StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  Browser *viewport =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(viewport_id);
  const bool sealed_ephemeral =
      viewport && viewport->GetProfile() &&
      viewport->GetProfile()->IsIncognitoProfile() &&
      !viewport->GetProfile()->IsGuestSession() &&
      GetInternalBrowserRole(viewport->GetSessionID().id()) ==
          InternalBrowserRole::kEphemeralViewport;
  if (!sealed_ephemeral) {
    EnsureCatalogInitialized(
        viewport && viewport->GetProfile()
            ? viewport->GetProfile()->GetBaseName().AsUTF8Unsafe()
            : InitialProfileDirectory().AsUTF8Unsafe());
  }
  coordinator_->RegisterViewport(ViewportId(viewport_id), std::move(callback),
                                 sealed_ephemeral);
}

void TangentWorkspaceService::OpenEphemeralViewport(
    const std::string &viewport_id, Browser *viewport_browser,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (viewport_id.empty() || !viewport_browser ||
      !viewport_browser->GetProfile() ||
      !viewport_browser->GetProfile()->IsIncognitoProfile() ||
      viewport_browser->GetProfile()->IsGuestSession() ||
      GetInternalBrowserRole(viewport_browser->GetSessionID().id()) !=
          InternalBrowserRole::kEphemeralViewport) {
    if (callback) {
      std::move(callback).Run(Status::kInvalidArgument);
    }
    return;
  }
  std::optional<TangentPresenterManager::RegisteredSpaceHost> host =
      TangentPresenterManager::GetInstance()->RegisterEphemeralViewportHost(
          viewport_browser);
  if (!host) {
    if (callback) {
      std::move(callback).Run(Status::kHostPreparationFailed);
    }
    return;
  }
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  std::optional<TabId> target_tab;
  if (content::WebContents *contents =
          viewport_browser->tab_strip_model()->GetActiveWebContents()) {
    target_tab = TabId(TangentTabId::GetOrCreate(contents).AsLowercaseString());
  }
  coordinator_->OpenEphemeralViewport(
      ViewportId(viewport_id), SpaceId(space_id),
      ProfileKey(ProfileRuntimeKey(viewport_browser->GetProfile())),
      host->handle, std::move(target_tab),
      base::BindOnce(
          [](HostHandle host, StatusCallback callback, Status status) {
            if (status != Status::kOk) {
              TangentPresenterManager::GetInstance()->RetireHost(host);
            }
            if (callback) {
              std::move(callback).Run(status);
            }
          },
          host->handle, std::move(callback)));
}

void TangentWorkspaceService::UnregisterViewport(const std::string &viewport_id,
                                                 StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->UnregisterViewport(ViewportId(viewport_id),
                                   std::move(callback));
}

void TangentWorkspaceService::SetFocusedViewport(const std::string &viewport_id,
                                                 StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetFocusedViewport(ViewportId(viewport_id),
                                   std::move(callback));
}

void TangentWorkspaceService::ClearFocusedViewport(
    const std::string &expected_viewport_id, StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->ClearFocusedViewport(ViewportId(expected_viewport_id),
                                     std::move(callback));
}

void TangentWorkspaceService::SelectSpace(const std::string &viewport_id,
                                          const std::string &space_id,
                                          SelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!coordinator_->state().FindSpace(SpaceId(space_id))) {
    if (callback) {
      std::move(callback).Run(workspace::SelectionOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->SelectSpace(ViewportId(viewport_id), SpaceId(space_id),
                            std::move(callback));
}

void TangentWorkspaceService::SelectStartupSpace(const std::string &viewport_id,
                                                 const std::string &space_id,
                                                 SelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!coordinator_->state().FindSpace(SpaceId(space_id))) {
    if (callback) {
      std::move(callback).Run(workspace::SelectionOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->SelectStartupSpace(ViewportId(viewport_id), SpaceId(space_id),
                                   std::move(callback));
}

std::optional<SpaceRecord>
TangentWorkspaceService::FindSpace(const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space = coordinator_->state().FindSpace(SpaceId(space_id));
  return space ? std::optional<SpaceRecord>(*space) : std::nullopt;
}

WorkspaceSnapshot TangentWorkspaceService::CatalogSnapshot() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state().Snapshot();
}

void TangentWorkspaceService::RecordRestoredViewportSpace(
    SessionID shell_id, std::string space_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  restored_viewport_spaces_.insert_or_assign(shell_id.id(),
                                             std::move(space_id));
}

std::optional<std::string> TangentWorkspaceService::RestoredViewportSpace(
    SessionID shell_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const auto it = restored_viewport_spaces_.find(shell_id.id());
  return it == restored_viewport_spaces_.end()
             ? std::nullopt
             : std::make_optional(it->second);
}

void TangentWorkspaceService::ForgetRestoredViewportSpace(SessionID shell_id) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  restored_viewport_spaces_.erase(shell_id.id());
}

bool TangentWorkspaceService::IsStartupDisplayedSpace(
    const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (space_id.empty()) {
    return false;
  }
  if (space_id == InitialSpaceId()) {
    return true;
  }
  return std::ranges::any_of(
      restored_viewport_spaces_,
      [&](const auto &entry) { return entry.second == space_id; });
}

std::string TangentWorkspaceService::InitialSpaceId() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<SpaceId> startup =
      projection_sink_->StartupSpaceId(
          coordinator_->state().Snapshot());
  return startup ? startup->value() : std::string();
}

std::string
TangentWorkspaceService::LastUsedSpaceId(const std::string &profile_key) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<SpaceId> space =
      projection_sink_->LastUsedSpaceId(
          coordinator_->state().Snapshot(), ProfileKey(profile_key));
  return space ? space->value() : std::string();
}

void TangentWorkspaceService::SelectTab(const std::string &viewport_id,
                                        TabTarget target,
                                        TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SelectTab(ViewportId(viewport_id), std::move(target),
                          std::move(callback));
}

namespace {

// The window a quit move may use: a durable viewport's live, shown (or
// minimized) window.
TangentBrowserView *QuitPresentableView(const ViewportRecord &viewport) {
  if (viewport.sealed_ephemeral) {
    return nullptr;
  }
  TangentBrowserView *view = production::ResolveViewportView(viewport.id.value());
  if (!view || view->browser()->IsDeleteScheduled() || !view->GetWidget()) {
    return nullptr;
  }
  views::Widget *widget = view->GetWidget();
  return widget->IsVisible() || widget->IsMinimized() ? view : nullptr;
}

void FinishQuitPresentation(std::string viewport_id, TabTarget target,
                            base::OnceCallback<void(bool)> ready,
                            workspace::TabSelectionOutcome outcome) {
  auto* service = TangentWorkspaceService::GetInstance();
  auto* view = production::ResolveViewportView(viewport_id);
  const bool presented = outcome == workspace::TabSelectionOutcome::kSelected &&
      view && view->GetWidget() &&
      service->DisplayingViewportId(target.profile_key.value(),
                                    target.tab_id.value()) == viewport_id;
  if (presented) {
    view->GetWidget()->Activate();
  }
  // Do not show an app-modal dialog inside a workspace transaction.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(std::move(ready), presented));
}

void SelectQuitPresentationTab(std::string viewport_id, TabTarget target,
                               base::OnceCallback<void(bool)> ready,
                               workspace::SelectionOutcome space_outcome) {
  if (space_outcome != workspace::SelectionOutcome::kCommitted) {
    std::move(ready).Run(false);
    return;
  }
  TangentWorkspaceService::GetInstance()->SelectTab(
      viewport_id, target,
      base::BindOnce(&FinishQuitPresentation, viewport_id, target,
                     std::move(ready)));
}

} // namespace

bool TangentWorkspaceService::HasQuitPresentationWindow() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return std::ranges::any_of(coordinator_->state().Snapshot().viewports,
                             &QuitPresentableView);
}

void TangentWorkspaceService::PresentHiddenTabForBeforeUnload(
    BrowserWindowInterface *host, content::WebContents *contents,
    base::OnceCallback<void(bool)> ready) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const InternalBrowserInfo *info =
      GetInternalBrowserInfo(host->GetSessionID().id());
  const base::Uuid *tab_uuid = contents ? TangentTabId::Get(contents) : nullptr;
  const bool space_host = info && info->role == InternalBrowserRole::kSpace &&
                          !info->space_id.empty();
  const bool favorites_host =
      info && info->role == InternalBrowserRole::kFavoritesHost;
  if ((!space_host && !favorites_host) || !tab_uuid || !host->GetProfile()) {
    std::move(ready).Run(false);
    return;
  }
  const TabTarget target{ProfileKey(ProfileRuntimeKey(host->GetProfile())),
                         TabId(tab_uuid->AsLowercaseString())};
  const WorkspaceSnapshot snapshot = coordinator_->state().Snapshot();

  if (const ViewportRecord *shown = coordinator_->state().DisplayingViewport(
          target.profile_key, target.tab_id)) {
    if (TangentBrowserView *view = QuitPresentableView(*shown)) {
      view->GetWidget()->Activate();
      std::move(ready).Run(true);
      return;
    }
  }

  // The focused durable window, else the most recently focused one.
  const ViewportRecord *viewport = nullptr;
  for (const ViewportRecord &candidate : snapshot.viewports) {
    if (!QuitPresentableView(candidate)) {
      continue;
    }
    if (!viewport || candidate.focused ||
        (!viewport->focused &&
         candidate.last_focus_rank > viewport->last_focus_rank)) {
      viewport = &candidate;
    }
  }
  if (!viewport) {
    std::move(ready).Run(false);
    return;
  }

  // The space the window must show first: the host's own space, or for a
  // favorite, the window's committed space when it is the favorite's
  // profile's, else any space of that profile. Only a space whose host is
  // already bound: quit never prepares a host (its lazy session restore
  // cannot finish once quitting has begun).
  std::optional<SpaceId> target_space;
  if (space_host) {
    target_space = SpaceId(info->space_id);
  } else {
    const auto profile_space = [&](const std::optional<SpaceId> &space_id) {
      const auto it = space_id ? std::ranges::find(snapshot.spaces, *space_id,
                                                   &SpaceRecord::id)
                               : snapshot.spaces.end();
      return it != snapshot.spaces.end() &&
             it->profile_key == target.profile_key && it->host;
    };
    if (profile_space(viewport->committed_space_id)) {
      target_space = viewport->committed_space_id;
    } else {
      const auto it = std::ranges::find_if(
          snapshot.spaces, [&](const SpaceRecord &space) {
            return space.profile_key == target.profile_key &&
                   !space.ephemeral_owner && space.host;
          });
      if (it == snapshot.spaces.end()) {
        std::move(ready).Run(false);
        return;
      }
      target_space = it->id;
    }
  }

  const std::string viewport_id = viewport->id.value();
  const bool needs_space = viewport->committed_space_id != target_space;
  // Off the dialog request stack: the move commits through the same
  // selection gateways as a click.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](std::string viewport_id, std::string space_id, bool needs_space,
             TabTarget target, base::OnceCallback<void(bool)> ready) {
            auto select_tab =
                base::BindOnce(&SelectQuitPresentationTab, viewport_id,
                               std::move(target), std::move(ready));
            if (!needs_space) {
              std::move(select_tab).Run(
                  workspace::SelectionOutcome::kCommitted);
              return;
            }
            TangentWorkspaceService::GetInstance()->SelectSpace(
                viewport_id, space_id, std::move(select_tab));
          },
          viewport_id, target_space->value(), needs_space, target,
          std::move(ready)));
}

std::optional<workspace::TabSelectionOutcome>
TangentWorkspaceService::TrySelectTabSynchronously(
    const std::string &viewport_id, TabTarget target) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->TrySelectTabSynchronously(ViewportId(viewport_id),
                                                 std::move(target));
}

void TangentWorkspaceService::CreateSplit(const std::string &viewport_id,
                                          TabTarget target,
                                          TabSelectionCallback callback,
                                          std::optional<SplitSide> side,
                                          bool place_at_target) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->CreateSplit(ViewportId(viewport_id), std::move(target),
                            std::move(callback), side, place_at_target);
}

void TangentWorkspaceService::SetSplitRatio(const std::string &viewport_id,
                                            TabTarget target, double ratio,
                                            TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetSplitRatio(ViewportId(viewport_id), std::move(target),
                              ratio, std::move(callback));
}

void TangentWorkspaceService::EditSplitPair(const std::string &viewport_id,
                                            TabTarget pane, TabTarget peer,
                                            bool swap,
                                            TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  using Outcome = workspace::TabSelectionOutcome;
  const auto a = Resolve(pane);
  const auto b = Resolve(peer);
  if (!a || !b || a.contents == b.contents || a.host != b.host ||
      a.is_favorite || b.is_favorite || !a.space_id || a.space_id != b.space_id ||
      a.host != CommittedSpaceBrowser(viewport_id) ||
      !coordinator_->CanEditHostNow(a.space_id, pane.profile_key)) {
    std::move(callback).Run(Outcome::kInvalidRequest);
    return;
  }
  TabStripModel *model = a.host->tab_strip_model();
  const int first = model->GetIndexOfWebContents(a.contents);
  const int second = model->GetIndexOfWebContents(b.contents);
  const auto id = model->ContainsIndex(first) ? model->GetSplitForTab(first)
                                              : std::nullopt;
  const auto *data = id ? model->GetSplitData(*id) : nullptr;
  if (!data || !model->ContainsIndex(second) ||
      model->GetSplitForTab(second) != id || data->ListTabs().size() != 2) {
    std::move(callback).Run(Outcome::kInvalidRequest);
    return;
  }
  if (IsTabDisplayedInAnyViewport(a.contents) ||
      IsTabDisplayedInAnyViewport(b.contents)) {
    if (swap) {
      SwapSplit(viewport_id, pane, std::move(callback));
    } else {
      CloseSplit(viewport_id, pane, std::move(callback));
    }
    return;
  }

  // An unpresented pair has no transplanted views. Edit the strip in place
  // without activating either member or changing the current presentation.
  bool applied = false;
  if (swap) {
    const double ratio = 1.0 - data->visual_data()->split_ratio();
    model->ReverseTabsInSplit(*id);
    model->UpdateSplitRatio(*id, ratio);
    const auto *after = model->GetSplitData(*id);
    applied = after && after->visual_data()->split_ratio() == ratio &&
              model->GetIndexOfWebContents(a.contents) == second &&
              model->GetIndexOfWebContents(b.contents) == first;
  } else {
    model->RemoveSplit(*id);
    applied = !model->GetSplitForTab(first) && !model->GetSplitForTab(second);
  }
  std::move(callback).Run(applied ? Outcome::kSelected
                                  : Outcome::kPresentationFailed);
}

void TangentWorkspaceService::SwapSplit(const std::string &viewport_id,
                                        TabTarget target,
                                        TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SwapSplit(ViewportId(viewport_id), std::move(target),
                          std::move(callback));
}

void TangentWorkspaceService::OpenUrlInSplit(const std::string &viewport_id,
                                             TabTarget anchor, const GURL &url,
                                             SplitSide side,
                                             TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!url.is_valid()) {
    if (callback) {
      std::move(callback).Run(workspace::TabSelectionOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->OpenUrlInSplit(ViewportId(viewport_id), std::move(anchor),
                               url.spec(), side, std::move(callback));
}

void TangentWorkspaceService::SetSplitLayout(const std::string &viewport_id,
                                             TabTarget target,
                                             workspace::SplitLayout layout,
                                             TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetSplitLayout(ViewportId(viewport_id), std::move(target),
                               layout, std::move(callback));
}

void TangentWorkspaceService::ReplaceSplitPane(const std::string &viewport_id,
                                               TabTarget target,
                                               TabTarget replacement,
                                               bool replacement_active,
                                               TabSelectionCallback callback,
                                               std::optional<workspace::SplitSide> insert_side) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->ReplaceSplitPane(ViewportId(viewport_id), std::move(target),
                                 std::move(replacement), replacement_active,
                                 std::move(callback), insert_side);
}

void TangentWorkspaceService::OpenUrlReplacingOtherPane(
    const std::string &viewport_id, TabTarget source, const GURL &url,
    TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (!url.is_valid()) {
    if (callback) {
      std::move(callback).Run(workspace::TabSelectionOutcome::kInvalidRequest);
    }
    return;
  }
  coordinator_->OpenUrlReplacingOtherPane(ViewportId(viewport_id),
                                          std::move(source), url.spec(),
                                          std::move(callback));
}

void TangentWorkspaceService::PresentSavedSplit(
    const std::string &viewport_id, workspace::ProfileKey profile_key,
    workspace::SavedSplitPresentation saved, TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->PresentSavedSplit(ViewportId(viewport_id),
                                  std::move(profile_key), std::move(saved),
                                  std::move(callback));
}

void TangentWorkspaceService::CloseSplit(const std::string &viewport_id,
                                         TabTarget target,
                                         TabSelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->CloseSplit(ViewportId(viewport_id), std::move(target),
                           std::move(callback));
}

bool TangentWorkspaceService::CanCreateSplit(
    const std::string &viewport_id, const TabTarget &target) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportId id(viewport_id);
  if (coordinator_->CreateSplitRefusal(id, target)) {
    return false;
  }
  const ResolvedTabTarget resolved = Resolve(target);
  const SpaceRecord *space = coordinator_->state().CommittedSpace(id);
  return resolved && !resolved.is_favorite && space &&
         resolved.space_id == space->id;
}

bool TangentWorkspaceService::CanCreateSplitWithTabs(
    const std::string& viewport_id,
    const TabTarget& first,
    const TabTarget& second) const {
  const ViewportId id(viewport_id);
  if (coordinator_->CreateSplitRefusal(id, second, &first)) {
    return false;
  }
  const SpaceRecord* space = coordinator_->state().CommittedSpace(id);
  const auto a = Resolve(first);
  const auto b = Resolve(second);
  if (!space || !a || !b || a.host != b.host || a.is_favorite ||
      b.is_favorite || a.space_id != space->id || b.space_id != space->id) {
    return false;
  }
  TabStripModel* model = a.host->tab_strip_model();
  const int first_index = model->GetIndexOfWebContents(a.contents);
  const int second_index = model->GetIndexOfWebContents(b.contents);
  return first_index != TabStripModel::kNoTab &&
         second_index != TabStripModel::kNoTab &&
         !model->GetSplitForTab(first_index) &&
         !model->GetSplitForTab(second_index) &&
         model->IsTabPinned(first_index) == model->IsTabPinned(second_index) &&
         model->GetTabGroupForTab(first_index) ==
             model->GetTabGroupForTab(second_index);
}

void TangentWorkspaceService::CreateSplitWithTabs(
    const std::string& viewport_id,
    TabTarget first,
    TabTarget second) {
  if (CanCreateSplitWithTabs(viewport_id, first, second)) {
    coordinator_->CreateSplitWithTabs(ViewportId(viewport_id), std::move(first),
                                      std::move(second));
  }
}

void TangentWorkspaceService::SwitchContentEngine(
    content::WebContents *contents, webkit::PageEngine engine,
    base::OnceCallback<void(bool)> done) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid *uuid = contents ? TangentTabId::Get(contents) : nullptr;
  const std::string profile_key =
      contents ? ProfileRuntimeKey(Profile::FromBrowserContext(
                     contents->GetBrowserContext()))
               : std::string();
  const std::string viewport_id =
      uuid ? DisplayingViewportId(profile_key, uuid->AsLowercaseString())
           : std::string();
  if (viewport_id.empty()) {
    std::move(done).Run(false);
    return;
  }
  coordinator_->SwitchContentEngine(
      ViewportId(viewport_id), TabId(uuid->AsLowercaseString()),
      base::BindOnce(&production::RunContentEngineEffect, viewport_id, profile_key, *uuid,
                     engine),
      base::BindOnce(
          [](base::OnceCallback<void(bool)> done,
             workspace::RefreshOutcome outcome) {
            std::move(done).Run(outcome ==
                                workspace::RefreshOutcome::kRefreshed);
          },
          std::move(done)));
}

void TangentWorkspaceService::ProjectContentEngineFacts(
    content::WebContents *contents) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid *uuid = contents ? TangentTabId::Get(contents) : nullptr;
  if (uuid) {
    const std::string viewport_id = DisplayingViewportId(
        ProfileRuntimeKey(
            Profile::FromBrowserContext(contents->GetBrowserContext())),
        uuid->AsLowercaseString());
    if (TangentBrowserView *view = production::ResolveViewportView(viewport_id)) {
      view->OnContentEngineFactsChanged(contents);
    }
  }
  TangentBrowserView::SyncTabsAfterContentEngineChange();
}

void TangentWorkspaceService::OpenUrlFromContentEngine(
    content::WebContents *contents, const GURL &url) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid *uuid = contents ? TangentTabId::Get(contents) : nullptr;
  if (!uuid) {
    return;
  }
  const std::string viewport_id = DisplayingViewportId(
      ProfileRuntimeKey(
          Profile::FromBrowserContext(contents->GetBrowserContext())),
      uuid->AsLowercaseString());
  if (TangentBrowserView *view = production::ResolveViewportView(viewport_id)) {
    view->OpenContentEngineUrl(url);
  }
}

void TangentWorkspaceService::RefreshPresentation(
    const std::string &viewport_id, RefreshCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RefreshPresentation(ViewportId(viewport_id),
                                    std::move(callback));
}

void TangentWorkspaceService::SetFavorite(
    SavedTarget target, const std::string &tab_id, bool favorite,
    FavoriteMutationCallback callback, std::optional<workspace::SavedId> before) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetFavorite(std::move(target), TabId(tab_id), favorite,
                            std::move(callback), std::move(before));
}

void TangentWorkspaceService::MoveFavoriteToFolder(
    SavedTarget target, const std::string &tab_id,
    SavedRowPlacement placement, FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->MoveFavoriteToFolder(std::move(target), TabId(tab_id),
                                     std::move(placement), std::move(callback));
}

void TangentWorkspaceService::RemoveSavedRow(
    SavedTarget target, const std::string &tab_id,
    FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RemoveSavedRow(std::move(target), TabId(tab_id),
                               std::move(callback));
}

void TangentWorkspaceService::ReconcileExternalSavedRowMove(
    const std::string &source_space_id, const std::string &target_space_id,
    const std::string &tab_id, ExternalSavedRowMoveCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->ReconcileExternalSavedRowMove(
      SpaceId(source_space_id), SpaceId(target_space_id), TabId(tab_id),
      std::move(callback));
}

void TangentWorkspaceService::MoveTabSelection(
    const std::string& viewport_id,
    const std::string& source_space_id,
    const std::string& destination_space_id,
    std::vector<workspace::SidebarTabTarget> rows,
    std::optional<workspace::OverviewPlacement> overview) {
  const auto source = FindSpace(source_space_id);
  const auto destination = FindSpace(destination_space_id);
  if (!source || !destination || source->ephemeral_owner ||
      destination->ephemeral_owner ||
      source->id == destination->id || rows.empty() ||
      (overview ? (rows.size() != 1 ||
                           overview->profile != destination->profile_key)
                        : (source->profile_key != destination->profile_key ||
                           CommittedSpaceId(viewport_id) != source_space_id))) {
    return;
  }
  EnsureSpaceHost(
      destination_space_id,
      base::BindOnce(
          [](ViewportId viewport, SpaceId source, SpaceId destination,
             std::vector<workspace::SidebarTabTarget> rows,
             std::optional<workspace::OverviewPlacement> overview, Status status) {
            if (status == Status::kOk) {
              GetInstance()->coordinator_->MoveTabSelection(
                  std::move(viewport), std::move(source),
                  std::move(destination), std::move(rows), overview);
            }
          },
          ViewportId(viewport_id), SpaceId(source_space_id),
          SpaceId(destination_space_id), std::move(rows), overview));
}

std::optional<workspace::ExternalSavedRowMoveOutcome>
TangentWorkspaceService::TryMoveTabBetweenSpacesSynchronously(
    const std::string &source_space_id, const std::string &target_space_id,
    const std::string &tab_id, std::optional<size_t> target_index) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->TryMoveTabBetweenSpacesSynchronously(
      SpaceId(source_space_id), SpaceId(target_space_id), TabId(tab_id),
      target_index);
}

void TangentWorkspaceService::DemoteFavoriteInstance(
    const std::string &profile_key, const std::string &tab_id,
    FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->DemoteFavoriteInstance(
      ProfileKey(profile_key), TabId(tab_id), std::move(callback));
}

void TangentWorkspaceService::DemoteFavoriteInstances(
    const std::string &profile_key, std::vector<std::string> tab_ids,
    FavoriteMutationCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<TabId> typed_tab_ids;
  typed_tab_ids.reserve(tab_ids.size());
  for (std::string &tab_id : tab_ids) {
    typed_tab_ids.emplace_back(std::move(tab_id));
  }
  coordinator_->DemoteFavoriteInstances(
      ProfileKey(profile_key), std::move(typed_tab_ids), std::move(callback));
}

void TangentWorkspaceService::FollowOutsideFavoriteWrites(
    const std::string &profile_key,
    std::vector<workspace::OutsideFavoriteWrite> writes,
    OutsideFavoriteWriteCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->FollowOutsideFavoriteWrites(
      ProfileKey(profile_key), std::move(writes), std::move(callback));
}

std::string TangentWorkspaceService::CommittedSpaceId(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space =
      coordinator_->state().CommittedSpace(ViewportId(viewport_id));
  return space ? space->id.value() : std::string();
}

std::string TangentWorkspaceService::PendingTargetSpaceId(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  return viewport && viewport->pending
             ? viewport->pending->token.target_space_id.value()
             : std::string();
}

Browser *TangentWorkspaceService::CommittedSpaceBrowser(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space =
      coordinator_->state().CommittedSpace(ViewportId(viewport_id));
  if (!space || !space->host) {
    return nullptr;
  }
  return TangentPresenterManager::GetInstance()->ResolveHostBrowser(
      *space->host);
}

Browser *
TangentWorkspaceService::SpaceHostBrowser(const std::string &space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space = coordinator_->state().FindSpace(SpaceId(space_id));
  if (!space || !space->host) {
    return nullptr;
  }
  return TangentPresenterManager::GetInstance()->ResolveHostBrowser(
      *space->host);
}

TangentWorkspaceService::ResolvedTabTarget
TangentWorkspaceService::Resolve(const TabTarget &target) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid parsed = base::Uuid::ParseLowercase(target.tab_id.value());
  if (target.profile_key.value().empty() || !parsed.is_valid() ||
      parsed.AsLowercaseString() != target.tab_id.value()) {
    return {};
  }

  // Identity -> carrier through the profile-scoped registry, carrier -> host
  // through Chromium's TabModel; only the host's Tangent ROLE is checked here.
  content::WebContents *contents =
      TangentTabId::FindLive(target.profile_key.value(), parsed);
  tabs::TabInterface *tab =
      production::IsPresentableContents(contents)
          ? tabs::TabInterface::MaybeGetFromContents(contents)
          : nullptr;
  BrowserWindowInterface *window =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  Browser *host = window ? tangent::BrowserForInterface(window) : nullptr;
  // A tab lives until its host's close is committed: while beforeunload runs
  // (quit shows a hidden host's tab for it) a cancel keeps it.
  if (!host || IsCloseCommitted(host) ||
      ProfileRuntimeKey(host->GetProfile()) != target.profile_key.value()) {
    return {};
  }
  if (host == TangentPresenterManager::GetInstance()
                  ->GetFavoritesBrowserForProfileKey(
                      target.profile_key.value())) {
    return {.host = host, .contents = contents, .is_favorite = true};
  }
  for (const auto &[space_id, space_host] : LiveSpaceHosts()) {
    if (space_host == host) {
      return {.host = host,
              .contents = contents,
              .space_id = SpaceId(space_id),
              .is_favorite = false};
    }
  }
  // A Peek, popup, or app window: not a workspace host.
  return {};
}

TangentWorkspaceService::ResolvedSavedTarget
TangentWorkspaceService::Resolve(const SavedTarget &target) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  const base::Uuid saved_id =
      base::Uuid::ParseLowercase(target.saved_id.value());
  const SpaceRecord *space = coordinator_->state().FindSpace(target.space_id);
  if (target.profile_key.value().empty() || !space_id.is_valid() ||
      space_id.AsLowercaseString() != target.space_id.value() ||
      !saved_id.is_valid() ||
      saved_id.AsLowercaseString() != target.saved_id.value() || !space ||
      space->profile_key != target.profile_key) {
    return {};
  }
  Profile *profile = production::LoadedProfileForKey(target.profile_key.value());
  if (!profile || ProfileRuntimeKey(profile) != target.profile_key.value()) {
    return {};
  }
  TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(profile);
  const bookmarks::BookmarkNode *node =
      bridge && bridge->ready()
          ? bridge->ResolveNodeForCommand(space_id, saved_id)
          : nullptr;
  return node ? ResolvedSavedTarget{.profile = profile,
                                    .bridge = bridge,
                                    .node = node}
              : ResolvedSavedTarget{};
}

std::string
TangentWorkspaceService::DisplayedTabId(const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  // The ACTIVE displayed tab (a split's active pane — commands, dialogs, and
  // focus target the active pane).
  const DisplayedTab *displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  return displayed ? displayed->tab_id.value() : std::string();
}

bool TangentWorkspaceService::DisplayedTabIsFavorite(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  const DisplayedTab *displayed =
      viewport ? viewport->active_displayed_tab() : nullptr;
  return displayed && displayed->is_favorite;
}

Browser *TangentWorkspaceService::FavoritesHostBrowser(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord *space =
      coordinator_->state().CommittedSpace(ViewportId(viewport_id));
  if (!space) {
    return nullptr;
  }
  return TangentPresenterManager::GetInstance()
      ->GetFavoritesBrowserForProfileKey(space->profile_key.value());
}

content::WebContents *TangentWorkspaceService::DisplayedContents(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  if (!viewport) {
    return nullptr;
  }
  // Contents resolution keys on the ACTIVE displayed tab (a split's active pane
  // — commands, dialogs, and focus target the active pane).
  const DisplayedTab *displayed = viewport->active_displayed_tab();
  if (displayed && displayed->is_favorite) {
    // Favorite display: the instance lives in the profile's favorites host; the
    // committed space may legitimately be hostless. Fails closed like the
    // space-host path when the instance vanished (until the pending refresh
    // re-resolves).
    return production::ResolveTabInHost(FavoritesHostBrowser(viewport_id),
                            displayed->tab_id);
  }
  Browser *host = CommittedSpaceBrowser(viewport_id);
  if (!host) {
    return nullptr;
  }
  // Landing is a presentation fact (every presentable tab claimed, a
  // degraded attachment, or "active in another window"): the viewport
  // presents nothing. The host's active tab is never inferred for it -- under
  // a claim transfer that tab is the one ANOTHER viewport now presents.
  // A recorded-but-vanished displayed tab likewise fails closed until the
  // pending RefreshPresentation re-resolves it.
  return displayed ? production::ResolveTabInHost(host, displayed->tab_id) : nullptr;
}

std::optional<std::vector<content::WebContents *>>
TangentWorkspaceService::DisplayedSplitContents(
    const std::string &viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  const DisplayedSplit *split =
      viewport && viewport->displayed
          ? std::get_if<DisplayedSplit>(&*viewport->displayed)
          : nullptr;
  if (!split) {
    return std::nullopt;
  }
  Browser *space_host = CommittedSpaceBrowser(viewport_id);
  Browser *favorites_host = FavoritesHostBrowser(viewport_id);
  std::vector<content::WebContents *> contents(split->panes.size());
  for (size_t pane = 0; pane < contents.size(); ++pane) {
    const DisplayedTab &displayed = split->panes[pane];
    contents[pane] = production::ResolveTabInHost(
        displayed.is_favorite ? favorites_host : space_host, displayed.tab_id);
    if (!contents[pane]) {
      return std::nullopt;
    }
  }
  return contents;
}

bool TangentWorkspaceService::IsTabDisplayedInAnyViewport(
    content::WebContents *contents) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const base::Uuid *uuid = contents ? TangentTabId::Get(contents) : nullptr;
  if (!uuid) {
    return false;
  }
  const ProfileKey profile_key(ProfileRuntimeKey(
      Profile::FromBrowserContext(contents->GetBrowserContext())));
  const TabId tab_id(uuid->AsLowercaseString());
  const workspace::WorkspaceState &state = coordinator_->state();
  return state.DisplayingViewport(profile_key, tab_id) ||
         state.IsPeekTab(profile_key, tab_id);
}

std::string
TangentWorkspaceService::DisplayingViewportId(const std::string &profile_key,
                                              const std::string &tab_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord *viewport = coordinator_->state().DisplayingViewport(
      ProfileKey(profile_key), TabId(tab_id));
  return viewport ? viewport->id.value() : std::string();
}

void TangentWorkspaceService::OpenPeek(
    workspace::PeekOpenIntent intent,
    workspace::WorkspaceCoordinator::PeekOpenCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->OpenPeek(std::move(intent), std::move(callback));
}

bool TangentWorkspaceService::TryOpenPeekNow(workspace::PeekOpenIntent intent) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->TryOpenPeekNow(std::move(intent));
}

void TangentWorkspaceService::NavigatePeek(
    workspace::PeekNavigationRequest request) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->NavigatePeek(std::move(request));
}

void TangentWorkspaceService::OpenFavoriteFallthroughTab(
    const workspace::ViewportId &viewport_id, const GURL &destination,
    bool foreground) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->OpenFavoriteFallthroughTab(viewport_id, destination,
                                           foreground);
}

void TangentWorkspaceService::CompletePeekOpening(
    workspace::PeekTarget target, PeekResponseDecision decision) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->CompletePeekOpening(std::move(target), decision);
}

void TangentWorkspaceService::DismissPeek(
    workspace::PeekCommandTarget target,
    workspace::WorkspaceCoordinator::PeekCommandCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->DismissPeek(std::move(target), std::move(callback));
}

void TangentWorkspaceService::PromotePeek(
    workspace::PeekCommandTarget target,
    workspace::WorkspaceCoordinator::PeekCommandCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->PromotePeek(std::move(target), std::move(callback));
}

void TangentWorkspaceService::PromotePeekToSplit(
    workspace::PeekCommandTarget target,
    workspace::WorkspaceCoordinator::PeekCommandCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const auto *viewport = state().FindViewport(target.source_viewport_id);
  if (viewport && viewport->peek_split_partner) {
    workspace::TabTarget partner{target.profile_key,
                                 *viewport->peek_split_partner};
    const auto live = Resolve(partner);
    if (live && !live.is_favorite && live.space_id &&
        live.space_id == viewport->committed_space_id &&
        !state().DisplayingViewport(partner.profile_key, partner.tab_id)) {
      auto *model = live.host->tab_strip_model();
      const int index = model->GetIndexOfWebContents(live.contents);
      if (index != TabStripModel::kNoTab && !model->GetSplitForTab(index)) {
        coordinator_->PromotePeekToSplit(std::move(target), std::move(partner),
                                         std::move(callback));
        return;
      }
    }
  }
  // No eligible partner. Preserve the existing no-partner promotion.
  coordinator_->PromotePeek(std::move(target), std::move(callback));
}

void TangentWorkspaceService::OnPeekResourceLost(workspace::PeekTarget target) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->OnPeekResourceLost(std::move(target));
}

void TangentWorkspaceService::RetirePeeksForProfile(
    const std::string &profile_key) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  if (profile_key.empty()) {
    return;
  }
  coordinator_->RetirePeeksForProfile(workspace::ProfileKey(profile_key));
  // The profile's spare kPeek host is physical only (no record anywhere);
  // close it with the profile's Peeks.
  TangentPresenterManager::GetInstance()->DropSparePeekHost(profile_key);
}

const workspace::WorkspaceState &TangentWorkspaceService::state() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state();
}

std::vector<std::pair<std::string, Browser *>>
TangentWorkspaceService::LiveSpaceHosts() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  std::vector<std::pair<std::string, Browser *>> result;
  TangentPresenterManager *hosts = TangentPresenterManager::GetInstance();
  // Live until the close is committed, as in Resolve.
  const auto is_live = [](Browser *host) {
    return host && !IsCloseCommitted(host);
  };
  // The fully hydrated runtime catalog. SpaceRecord::host is the only
  // binding fact; the presenter is consulted solely to resolve that handle.
  const WorkspaceSnapshot snapshot = coordinator_->state().Snapshot();
  for (const SpaceRecord &space : snapshot.spaces) {
    Browser *host =
        space.host ? hosts->ResolveHostBrowser(*space.host) : nullptr;
    if (is_live(host)) {
      result.emplace_back(space.id.value(), host);
    }
  }
  return result;
}

} // namespace tangent
