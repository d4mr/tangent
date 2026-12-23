// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/workspace/production_backends.h"

#include <algorithm>
#include <cstdlib>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/logging.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/sessions/session_restore.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabrestore.h"
#include "chrome/browser/ui/browser_init_state.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/tabs/public/tab_interface.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "ui/views/view_utils.h"

namespace tangent::production {

ProjectionSink::ProjectionSink() = default;
ProjectionSink::~ProjectionSink() = default;

std::optional<SpaceId>
ProjectionSink::StartupSpaceId(const WorkspaceSnapshot &snapshot) const {
  return workspace::ProjectDurableCatalogSnapshot(
             snapshot,
             last_durable_snapshot_.contents.startup_active_space_id)
      .contents.startup_active_space_id;
}

std::optional<SpaceId> ProjectionSink::LastUsedSpaceId(const WorkspaceSnapshot &snapshot,
                                       const ProfileKey &profile_key) const {
  const auto durable_of_profile = [&](const SpaceId &space_id) {
    const auto it =
        std::ranges::find(snapshot.spaces, space_id, &SpaceRecord::id);
    return it != snapshot.spaces.end() && it->profile_key == profile_key &&
           it->lifetime == workspace::SpaceLifetime::kDurable;
  };
  const auto remembered = last_space_by_profile_.find(profile_key);
  if (remembered != last_space_by_profile_.end() &&
      durable_of_profile(remembered->second)) {
    return remembered->second;
  }
  const std::optional<SpaceId> startup = StartupSpaceId(snapshot);
  if (startup && durable_of_profile(*startup)) {
    return startup;
  }
  for (const SpaceRecord &space : snapshot.spaces) {
    if (durable_of_profile(space.id)) {
      return space.id;
    }
  }
  return std::nullopt;
}

void ProjectionSink::SeedStartupSpaceId(std::optional<SpaceId> space_id) {
  last_durable_snapshot_.contents.startup_active_space_id =
      std::move(space_id);
}

workspace::CatalogPersistOutcome ProjectionSink::PersistCatalogMutation(
    const WorkspaceSnapshot& snapshot,
    const workspace::CatalogEdit& edit) {
  const workspace::DurableCatalogSnapshot durable =
      workspace::ProjectDurableCatalogSnapshot(
          snapshot, last_durable_snapshot_.contents.startup_active_space_id);
  std::string error;
  SpaceRegistry *registry = SpaceRegistry::GetInstance();
  if (registry->PersistSnapshotNow(durable, &error, &edit)) {
    return workspace::CatalogPersistOutcome::kCommitted;
  }
  LOG(ERROR) << "tangent-diag: rejecting workspace catalog transaction: "
             << error;
  return registry->durable_authority_unestablished()
             ? workspace::CatalogPersistOutcome::kAuthorityUnestablished
             : workspace::CatalogPersistOutcome::kWriteFailed;
}

void ProjectionSink::Publish(const WorkspaceSnapshot &snapshot) {
  // Viewports in focus order, so the most recently focused commitment of
  // a profile's space is the one remembered.
  std::vector<const ViewportRecord *> by_focus;
  for (const ViewportRecord &viewport : snapshot.viewports) {
    by_focus.push_back(&viewport);
  }
  std::ranges::sort(by_focus, {}, [](const ViewportRecord *viewport) {
    return viewport->last_focus_rank;
  });
  for (const ViewportRecord *viewport : by_focus) {
    const auto space =
        viewport->committed_space_id
            ? std::ranges::find(snapshot.spaces,
                                *viewport->committed_space_id,
                                &SpaceRecord::id)
            : snapshot.spaces.end();
    if (space != snapshot.spaces.end() &&
        space->lifetime == workspace::SpaceLifetime::kDurable) {
      last_space_by_profile_[space->profile_key] = space->id;
    }
  }
  // Persistence and profile keep-alives are write-behind projections of the
  // coordinator publication. SpaceRegistry is never read back at runtime.
  const workspace::DurableCatalogSnapshot durable =
      workspace::ProjectDurableCatalogSnapshot(
          snapshot, last_durable_snapshot_.contents.startup_active_space_id);
  if (durable.contents != last_durable_snapshot_.contents) {
    SpaceRegistry::GetInstance()->ProjectSnapshot(durable);
    last_durable_snapshot_ = durable;
  }
  const bool catalog_changed = snapshot.spaces != last_snapshot_.spaces;
  const bool peeks_changed = snapshot.peeks != last_snapshot_.peeks;
  if (peeks_changed) {
    // One committed revision feeds both disposable Peek surfaces. The overlay
    // list is independently qualified per viewport; saved rows get their
    // already-pushed has_peek/loading/favicon facts profile-wide. Immediate,
    // not coalesced: the publication barrier requires that no committed
    // revision is observable with a stale badge. It is still the ONE
    // window-walk every projection uses.
    TangentBrowserView::SyncPeekProjectionsToAllWindowsNow();
  }
  std::set<std::string> tabs_synced_viewports;
  bool any_viewport_display_changed =
      snapshot.viewports.size() != last_snapshot_.viewports.size();
  for (const ViewportRecord &viewport : snapshot.viewports) {
    const ViewportRecord *previous =
        FindViewport(last_snapshot_, viewport.id);
    const std::optional<SpaceId> old_committed =
        previous ? previous->committed_space_id : std::nullopt;
    // Change detection compares the whole DisplayedPresentation variant:
    // any pane/active-pane movement of a split re-projects, same as a
    // single-tab change.
    const std::optional<DisplayedPresentation> old_displayed =
        previous ? previous->displayed : std::nullopt;
    const NativePresentationVerification old_native_verification =
        previous ? previous->native_presentation_verification
                 : NativePresentationVerification::kVerified;
    const auto remote_of = [&viewport](const WorkspaceSnapshot &from)
        -> std::optional<DisplayedTab> {
      const auto it = from.remote_active.find(viewport.id);
      return it == from.remote_active.end() ? std::nullopt
                                            : std::make_optional(it->second);
    };
    // The viewport's profile is derived from its committed space. A rebind
    // keeps the space and changes its profile, which must re-run the
    // profile-bound projections exactly as a space switch does: otherwise
    // the window's downloads, history, palette, keybindings, reading list
    // and extension actions stay bound to a profile the catalog may no
    // longer keep alive.
    const auto committed_profile_of = [&viewport](
                                          const WorkspaceSnapshot &from)
        -> std::optional<workspace::ProfileKey> {
      if (!viewport.committed_space_id) {
        return std::nullopt;
      }
      const auto it =
          std::ranges::find(from.spaces, *viewport.committed_space_id,
                            &SpaceRecord::id);
      return it == from.spaces.end() ? std::nullopt
                                     : std::make_optional(it->profile_key);
    };
    if (old_committed != viewport.committed_space_id ||
        committed_profile_of(last_snapshot_) !=
            committed_profile_of(snapshot)) {
      any_viewport_display_changed = true;
      tabs_synced_viewports.insert(viewport.id.value());
      ProjectCommittedChange(viewport);
    } else if (old_displayed != viewport.displayed ||
               remote_of(last_snapshot_) != remote_of(snapshot)) {
      const std::optional<DisplayedTab> old_remote =
          remote_of(last_snapshot_);
      const std::optional<DisplayedTab> new_remote = remote_of(snapshot);
      any_viewport_display_changed = true;
      tabs_synced_viewports.insert(viewport.id.value());
      // Displayed-tab-only revision (multi-window same-space): the committed
      // space is unchanged, but WHAT this viewport presents moved. Re-run the
      // per-viewport projections that depend on the displayed tab: empty state
      // (a favorite displayed on an EMPTY space's Landing — and back — flips
      // it), display context, and GPUI active row/URL strip (both inside
      // SyncTabs, which also re-runs the extension Present diff for
      // window.active). Saved-row live/active state is derived in Rust from
      // SyncTabs + active tab id, so SyncSavedTabs is unchanged here.
      if (TangentBrowserView *view =
              ResolveViewportView(viewport.id.value())) {
        view->SyncRemoteActiveOverlay();
        view->UpdateSpaceEmptyState();
        view->tabs_projection().SyncTabs();
        // The Peek belongs to the displayed tab: in the same push, so no
        // frame shows its card over the page switched to.
        view->tabs_projection().SyncPeeks();
        // Action badges and contextual side panels follow the displayed tab
        // even when the committed space and profile remain unchanged.
        view->RebindExtensionActionsToDisplayedProfile();
        view->NoteDisplayedPresentationProjected();
      }
      // When the other window that held our remembered tab releases it
      // (by switching tabs, swiping to another space, or closing), auto-
      // reclaim that tab here instead of stranding this window on Landing.
      if (old_remote && !new_remote && !viewport.displayed &&
          viewport.committed_space_id) {
        if (const std::optional<workspace::ProfileKey> profile =
                committed_profile_of(snapshot)) {
          const std::string vp_id = viewport.id.value();
          const std::string profile_key = profile->value();
          const std::string tab_id = old_remote->tab_id.value();
          base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
              FROM_HERE,
              base::BindOnce(
                  [](std::string vp_id, std::string profile_key,
                     std::string tab_id) {
                    TangentWorkspaceService *service =
                        TangentWorkspaceService::GetInstance();
                    const workspace::ViewportRecord *current =
                        service->state().FindViewport(
                            workspace::ViewportId(vp_id));
                    if (!current || current->displayed || current->pending ||
                        !current->committed_space_id ||
                        service->state().RemoteActiveTab(current->id)) {
                      return;
                    }
                    if (service->DisplayingViewportId(profile_key, tab_id)
                            .empty()) {
                      service->SelectTab(
                          vp_id,
                          workspace::TabTarget{
                              workspace::ProfileKey(profile_key),
                              workspace::TabId(tab_id)},
                          base::BindOnce(
                              [](std::string vp_id,
                                 workspace::TabSelectionOutcome outcome) {
                                if (outcome !=
                                    workspace::TabSelectionOutcome::
                                        kSelected) {
                                  TangentWorkspaceService::GetInstance()
                                      ->RefreshPresentation(
                                          vp_id, base::DoNothing());
                                }
                              },
                              vp_id));
                    } else {
                      service->RefreshPresentation(vp_id, base::DoNothing());
                    }
                  },
                  vp_id, profile_key, tab_id));
        }
      }
    } else if (old_native_verification !=
               viewport.native_presentation_verification) {
      if (TangentBrowserView *view =
              ResolveViewportView(viewport.id.value())) {
        view->UpdateSpaceEmptyState();
      }
    } else if (!previous || previous->pending != viewport.pending) {
      // Pending-only revision: hide the outgoing space's native panes
      // immediately so the old page never lingers while the target profile/
      // host loads, and paint the loading target's identity — no extension
      // churn.
      if (TangentBrowserView *view =
              ResolveViewportView(viewport.id.value())) {
        view->UpdateSpaceEmptyState();
        view->SyncSpaceWindowStateToGpui();
      }
    }
  }
  if (catalog_changed) {
    account::SpaceHostsChanged();
    // Catalog identity/order/profile/theme changes affect every rail and
    // every cross-space tab/saved slice, not only a committed viewport.
    TangentBrowserView::SyncGlobalSpacesToGpui();
    for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
      if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
          window->IsDeleteScheduled()) {
        continue;
      }
      BrowserView *browser_view = BrowserView::GetBrowserViewForBrowser(
          tangent::BrowserForInterface(window));
      if (auto *view = views::AsViewClass<TangentBrowserView>(browser_view)) {
        view->SyncSpaceWindowStateToGpui();
        view->tabs_projection().SyncTabs();
        view->tabs_projection().SyncSavedTabs();
      }
    }
  } else if (any_viewport_display_changed) {
    // Multi-window tab ownership indicators (`in_other_window`) depend on
    // what EVERY viewport displays: when any viewport switches tabs, opens,
    // or closes, refresh the tab projections on the other open viewports.
    for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
      if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
          window->IsDeleteScheduled()) {
        continue;
      }
      BrowserView *browser_view = BrowserView::GetBrowserViewForBrowser(
          tangent::BrowserForInterface(window));
      if (auto *view = views::AsViewClass<TangentBrowserView>(browser_view)) {
        if (!tabs_synced_viewports.contains(view->viewport_id())) {
          view->tabs_projection().SyncTabs();
        }
      }
    }
  }
  last_snapshot_ = snapshot;
}

const ViewportRecord *ProjectionSink::FindViewport(const WorkspaceSnapshot &snapshot,
                                          const ViewportId &viewport_id) {
  for (const ViewportRecord &viewport : snapshot.viewports) {
    if (viewport.id == viewport_id) {
      return &viewport;
    }
  }
  return nullptr;
}

void ProjectionSink::ProjectCommittedChange(const ViewportRecord &viewport) {
  TangentBrowserView *view = ResolveViewportView(viewport.id.value());
  if (!view) {
    // The viewport closed (or never realized a view). Its own teardown
    // path unmounts extension topology; nothing to project here.
    return;
  }

  // The presentation-commit seam for the extension projection: Present
  // derives the viewport's logical window from the committed authority
  // (workspace service -> host TabStripModel) and emits one diff batch —
  // including the removal/creation pair when the committed profile changed.
  TangentExtensionApi::Present(viewport.id.value());

  // No DisplayContext publication step: the registry derives commitment and
  // attachment agreement from this same authority on every query, so command
  // routing and the syncs below observe the committed presentation by
  // construction.
  view->SyncRemoteActiveOverlay();
  view->UpdateSpaceEmptyState();
  view->SyncSpaceWindowStateToGpui();
  view->tabs_projection().SyncTabs();
  view->tabs_projection().SyncSavedTabs();
  view->tabs_projection().SyncPeeks();
  view->RebindExtensionActionsToDisplayedProfile();
  view->NoteDisplayedPresentationProjected();

  // The window's session SpaceId follows its committed space: the one writer,
  // at the one seam that observes the commit. An ephemeral space is not durable
  // and is recorded as none.
  std::string session_space;
  if (viewport.committed_space_id) {
    const std::optional<SpaceRecord> space =
        TangentWorkspaceService::GetInstance()->FindSpace(
            viewport.committed_space_id->value());
    if (space && !space->ephemeral_owner) {
      session_space = space->id.value();
    }
  }
  RecordViewportSessionSpace(BrowserForInterface(view->browser()),
                             session_space);
  if (viewport.committed_space_id) {
    view->OpenUrlsWaitingForSpace();
  }
}

}  // namespace tangent::production
