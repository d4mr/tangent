// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/workspace/tangent_workspace_service.h"

#include <optional>
#include <utility>
#include <vector>

#include "base/check.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/common/chrome_paths.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/session/tangent_session_restore.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_infrastructure_tab.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "ui/views/view_utils.h"

namespace tangent {

namespace {

using workspace::HostHandle;
using workspace::HostPreparationResult;
using workspace::PreparedHost;
using workspace::ProfileKey;
using workspace::SpaceId;
using workspace::SpaceRecord;
using workspace::ViewportId;
using workspace::ViewportRecord;
using workspace::WorkspaceSnapshot;

// Lookup only — never loads (profiles are re-resolved fresh at use time and
// never retained across tasks; docs/tab-model.md "Profile binding and
// lifetime").
Profile* LoadedProfileForKey(const std::string& profile_key) {
  ProfileManager* manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  base::FilePath user_data_dir;
  if (!manager || profile_key.empty() ||
      !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return nullptr;
  }
  return manager->GetProfileByPath(user_data_dir.Append(profile_key));
}

TangentBrowserView* ResolveViewportView(const std::string& viewport_id) {
  Browser* viewport_browser =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(viewport_id);
  if (!viewport_browser) {
    return nullptr;
  }
  BrowserView* view = BrowserView::GetBrowserViewForBrowser(viewport_browser);
  return view ? views::AsViewClass<TangentBrowserView>(view) : nullptr;
}

Browser* ResolveRestoreSpaceHost(const std::string& space_id,
                                 Profile* profile) {
  return TangentPresenterManager::GetInstance()->GetOrCreateSpaceBrowser(
      space_id, profile);
}

// Custom-restore trigger for a lazily loaded profile (legacy restore stack;
// dies with the phase-5 SessionService cutover). The coordinator is internally
// once-per-profile, so repeated PrepareSpace calls are cheap no-ops.
bool EnsureProfileRestoredIntoHosts(Profile* profile) {
  if (!profile || !OwnsRegularSession(profile)) {
    return true;
  }
  return RestoreTangentProfileIntoSpaceHosts(
      profile, base::BindRepeating(&ResolveRestoreSpaceHost));
}

// ProfileLoader over ProfileManager. The already-loaded fast path completes
// synchronously (R7: a same-profile selection must not gain a task hop).
class ProductionProfileLoader : public workspace::ProfileLoader {
 public:
  void Load(const ProfileKey& profile_key, Callback callback) override {
    ProfileManager* manager =
        g_browser_process ? g_browser_process->profile_manager() : nullptr;
    base::FilePath user_data_dir;
    if (!manager || profile_key.value().empty() ||
        !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
      std::move(callback).Run(false);
      return;
    }
    const base::FilePath path = user_data_dir.Append(profile_key.value());
    if (manager->GetProfileByPath(path)) {
      std::move(callback).Run(true);
      return;
    }
    // Loads from disk, never creates. With DestroyProfileOnBrowserClose this
    // is the normal path for a profile whose last window closed. No Browser
    // window is created, shown, or focused here: host
    // materialization is PrepareSpace's job, after the load completes and is
    // generation-checked by the coordinator.
    manager->LoadProfileByPath(
        path, /*incognito=*/false,
        base::BindOnce([](Callback callback,
                          Profile* profile) { std::move(callback).Run(profile != nullptr); },
                       std::move(callback)));
  }
};

// SpaceHostBackend over the permanent-host registry. Host binding is the
// coordinator's job (R8) — this only materializes/retires physical hosts.
class ProductionSpaceHostBackend : public workspace::SpaceHostBackend {
 public:
  void PrepareSpace(const SpaceId& space_id,
                    const ProfileKey& profile_key,
                    Callback callback) override {
    // Re-resolve the Profile by key: it may have been destroyed between the
    // load completion and this queue slot.
    Profile* profile = LoadedProfileForKey(profile_key.value());
    if (!profile) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    if (!EnsureProfileRestoredIntoHosts(profile)) {
      LOG(ERROR) << "Workspace restore into space hosts failed for profile "
                 << profile_key.value();
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    TangentPresenterManager* hosts = TangentPresenterManager::GetInstance();
    Browser* host = hosts->GetOrCreateSpaceBrowser(space_id.value(), profile);
    const HostHandle handle = hosts->HostHandleForSpace(space_id.value());
    if (!host || handle.value() == 0) {
      std::move(callback).Run(HostPreparationResult{false, std::nullopt});
      return;
    }
    std::move(callback).Run(HostPreparationResult{
        true, PreparedHost{space_id, profile_key, handle}});
  }

  void RetireHost(HostHandle host) override {
    TangentPresenterManager::GetInstance()->RetireHost(host);
  }
};

// PresentationBackend over the viewport's TransplantController. The native
// attach never focuses; Focus runs post-commit.
class ProductionPresentationBackend : public workspace::PresentationBackend {
 public:
  bool Replace(const ViewportId& viewport_id,
               std::optional<HostHandle> old_host,
               std::optional<HostHandle> target_host) override {
    TangentBrowserView* view = ResolveViewportView(viewport_id.value());
    TransplantController* transplant =
        view ? view->transplant_controller() : nullptr;
    if (!transplant) {
      return false;
    }
    Browser* target =
        target_host ? TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                          *target_host)
                    : nullptr;
    content::WebContents* contents =
        target ? target->tab_strip_model()->GetActiveWebContents() : nullptr;
    if (contents &&
        (contents->IsBeingDestroyed() || IsInfrastructureTab(contents))) {
      contents = nullptr;
    }
    if (!contents) {
      // Detach-only: an empty (or hostless) space presents Landing — the
      // GPUI empty state owns the island.
      transplant->Detach();
      return true;
    }
    return transplant->ReplaceAttached(contents, target);
  }

  void Focus(const ViewportId& viewport_id) override {
    TangentBrowserView* view = ResolveViewportView(viewport_id.value());
    TransplantController* transplant =
        view ? view->transplant_controller() : nullptr;
    if (transplant && transplant->transplanted_contents()) {
      transplant->transplanted_contents()->Focus();
    }
  }
};

// WorkspaceProjectionSink: diffs committed presentation per viewport and runs
// the ordered projection fan-out (R4): Unmount old profile (only on profile
// change) -> Present -> UpdateSpaceEmptyState -> SyncSpaces -> SyncTabs ->
// SyncSaved -> RebindExtensionActionsToDisplayedProfile.
class ProductionProjectionSink : public workspace::WorkspaceProjectionSink {
 public:
  void Publish(const WorkspaceSnapshot& snapshot) override {
    for (const ViewportRecord& viewport : snapshot.viewports) {
      const ViewportRecord* previous = FindViewport(last_snapshot_, viewport.id);
      const std::optional<SpaceId> old_committed =
          previous ? previous->committed_space_id : std::nullopt;
      if (old_committed != viewport.committed_space_id) {
        ProjectCommittedChange(snapshot, viewport, old_committed);
      } else if (!previous || previous->pending != viewport.pending) {
        // Pending-only revision: GPUI may render the loading target's
        // identity, nothing else changes — no extension churn.
        if (TangentBrowserView* view =
                ResolveViewportView(viewport.id.value())) {
          view->SyncSpacesToGpui();
        }
      }
    }
    last_snapshot_ = snapshot;
  }

 private:
  static const ViewportRecord* FindViewport(const WorkspaceSnapshot& snapshot,
                                            const ViewportId& viewport_id) {
    for (const ViewportRecord& viewport : snapshot.viewports) {
      if (viewport.id == viewport_id) {
        return &viewport;
      }
    }
    return nullptr;
  }

  static const SpaceRecord* FindSpace(const WorkspaceSnapshot& snapshot,
                                      const SpaceId& space_id) {
    for (const SpaceRecord& space : snapshot.spaces) {
      if (space.id == space_id) {
        return &space;
      }
    }
    return nullptr;
  }

  void ProjectCommittedChange(const WorkspaceSnapshot& snapshot,
                              const ViewportRecord& viewport,
                              const std::optional<SpaceId>& old_committed) {
    TangentBrowserView* view = ResolveViewportView(viewport.id.value());
    if (!view) {
      // The viewport closed (or never realized a view). Its own teardown
      // path unmounts extension topology; nothing to project here.
      return;
    }

    Profile* old_profile = nullptr;
    if (old_committed) {
      if (const SpaceRecord* old_space =
              FindSpace(last_snapshot_, *old_committed)) {
        old_profile = LoadedProfileForKey(old_space->profile_key.value());
      }
    }
    const SpaceRecord* new_space =
        viewport.committed_space_id
            ? FindSpace(snapshot, *viewport.committed_space_id)
            : nullptr;
    Profile* new_profile =
        new_space ? LoadedProfileForKey(new_space->profile_key.value())
                  : nullptr;

    if (old_profile && old_profile != new_profile) {
      TangentExtensionApi::Unmount(viewport.id.value(), old_profile);
    }
    if (new_space && new_profile && new_space->host) {
      Browser* host = TangentPresenterManager::GetInstance()->ResolveHostBrowser(
          *new_space->host);
      if (host && host->profile() == new_profile) {
        TabStripModel* model = host->tab_strip_model();
        std::vector<content::WebContents*> ordered_contents;
        ordered_contents.reserve(model->count());
        for (int index = 0; index < model->count(); ++index) {
          ordered_contents.push_back(model->GetWebContentsAt(index));
        }
        TangentExtensionApi::Present(
            viewport.id.value(), new_profile, new_space->id.value(),
            ordered_contents, model->GetActiveWebContents(),
            view->GetWidget() && view->GetWidget()->IsActive());
      }
    }

    // DisplayContext publication precedes the GPUI pushes so command routing
    // and the syncs below observe the same committed presentation.
    view->RefreshDisplayContext();
    view->UpdateSpaceEmptyState();
    view->SyncSpacesToGpui();
    view->SyncTabsToGpui();
    view->SyncSavedTabsToGpui();
    view->RebindExtensionActionsToDisplayedProfile();
  }

  WorkspaceSnapshot last_snapshot_;
};

}  // namespace

// static
TangentWorkspaceService* TangentWorkspaceService::GetInstance() {
  static base::NoDestructor<TangentWorkspaceService> service;
  return service.get();
}

TangentWorkspaceService::TangentWorkspaceService()
    : profile_loader_(std::make_unique<ProductionProfileLoader>()),
      host_backend_(std::make_unique<ProductionSpaceHostBackend>()),
      presentation_backend_(std::make_unique<ProductionPresentationBackend>()),
      projection_sink_(std::make_unique<ProductionProjectionSink>()),
      coordinator_(std::make_unique<workspace::WorkspaceCoordinator>(
          *profile_loader_,
          *host_backend_,
          *presentation_backend_,
          *projection_sink_)) {}

TangentWorkspaceService::~TangentWorkspaceService() = default;

void TangentWorkspaceService::AddSpace(const std::string& space_id,
                                       const std::string& profile_key,
                                       StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->AddSpace(SpaceId(space_id), ProfileKey(profile_key),
                         std::move(callback));
}

void TangentWorkspaceService::RemoveSpace(const std::string& space_id,
                                          StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RemoveSpace(SpaceId(space_id), std::move(callback));
}

void TangentWorkspaceService::RebindSpaceProfile(
    const std::string& space_id,
    const std::string& profile_key,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RebindSpaceProfile(SpaceId(space_id), ProfileKey(profile_key),
                                   std::move(callback));
}

void TangentWorkspaceService::RegisterViewport(const std::string& viewport_id,
                                               StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RegisterViewport(ViewportId(viewport_id), std::move(callback));
}

void TangentWorkspaceService::UnregisterViewport(
    const std::string& viewport_id,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->UnregisterViewport(ViewportId(viewport_id),
                                   std::move(callback));
}

void TangentWorkspaceService::SetFocusedViewport(
    const std::string& viewport_id,
    StatusCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->SetFocusedViewport(ViewportId(viewport_id),
                                   std::move(callback));
}

void TangentWorkspaceService::SelectSpace(const std::string& viewport_id,
                                          const std::string& space_id,
                                          SelectionCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const std::optional<Space> space =
      SpaceRegistry::GetInstance()->FindSpace(space_id);
  if (!space) {
    if (callback) {
      std::move(callback).Run(workspace::SelectionOutcome::kInvalidRequest);
    }
    return;
  }
  // Lazily mirror the catalog DTO into the runtime authority. SpaceRegistry
  // is persistence I/O only; once mirrored, the coordinator state's record
  // (including its profile binding) is what selection runs against. These
  // enqueue ahead of the selection on the same FIFO.
  const SpaceRecord* record = coordinator_->state().FindSpace(SpaceId(space_id));
  if (!record) {
    coordinator_->AddSpace(SpaceId(space_id), ProfileKey(space->profile_key));
  } else if (record->profile_key.value() != space->profile_key) {
    coordinator_->RebindSpaceProfile(SpaceId(space_id),
                                     ProfileKey(space->profile_key));
  }
  coordinator_->SelectSpace(ViewportId(viewport_id), SpaceId(space_id),
                            std::move(callback));
}

void TangentWorkspaceService::RefreshPresentation(
    const std::string& viewport_id,
    RefreshCallback callback) {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  coordinator_->RefreshPresentation(ViewportId(viewport_id),
                                    std::move(callback));
}

std::string TangentWorkspaceService::CommittedSpaceId(
    const std::string& viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord* space =
      coordinator_->state().CommittedSpace(ViewportId(viewport_id));
  return space ? space->id.value() : std::string();
}

std::string TangentWorkspaceService::PendingTargetSpaceId(
    const std::string& viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord* viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  return viewport && viewport->pending
             ? viewport->pending->token.target_space_id.value()
             : std::string();
}

bool TangentWorkspaceService::HasPendingSelection(
    const std::string& viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const ViewportRecord* viewport =
      coordinator_->state().FindViewport(ViewportId(viewport_id));
  return viewport && viewport->pending.has_value();
}

Browser* TangentWorkspaceService::CommittedSpaceBrowser(
    const std::string& viewport_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord* space =
      coordinator_->state().CommittedSpace(ViewportId(viewport_id));
  if (!space || !space->host) {
    return nullptr;
  }
  return TangentPresenterManager::GetInstance()->ResolveHostBrowser(
      *space->host);
}

Browser* TangentWorkspaceService::SpaceHostBrowser(
    const std::string& space_id) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  const SpaceRecord* space =
      coordinator_->state().FindSpace(SpaceId(space_id));
  if (!space || !space->host) {
    return nullptr;
  }
  return TangentPresenterManager::GetInstance()->ResolveHostBrowser(
      *space->host);
}

bool TangentWorkspaceService::IsCommittedPresentation(
    const std::string& viewport_id,
    const std::string& space_id,
    Browser* space_browser) const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return !viewport_id.empty() && !space_id.empty() && space_browser &&
         CommittedSpaceId(viewport_id) == space_id &&
         CommittedSpaceBrowser(viewport_id) == space_browser;
}

const workspace::WorkspaceState& TangentWorkspaceService::state() const {
  DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
  return coordinator_->state();
}

}  // namespace tangent
