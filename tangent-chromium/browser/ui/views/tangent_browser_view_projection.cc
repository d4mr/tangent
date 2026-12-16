// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_extensions_controller.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"
#include "tangent/browser/ui/views/tangent_settings_controller.h"

namespace tangent {

using browser_view_internal::RunAllWindowProjectionFanout;
using browser_view_internal::FindLoadedSpaceProfile;
using browser_view_internal::FindProfileLiveTab;
using browser_view_internal::GlobalSavedProjectionSources;
using browser_view_internal::LiveFaviconPng;
using browser_view_internal::LoadedSpaceProfiles;
using browser_view_internal::SavedProjectionSources;
using browser_view_internal::SavedTargetForRow;
using browser_view_internal::TabTargetForContents;
using browser_view_internal::TangentDisplayUrl;
using browser_view_internal::UuidBytesFromString;
using browser_view_internal::VisibleSecurityLevel;

// static
void TangentBrowserView::SyncPeekProjectionsToAllWindowsNow() {
  RunAllWindowProjectionFanout(/*sync_tabs=*/false, /*sync_saved=*/true,
                               /*sync_peeks=*/true);
}

void TangentBrowserView::SyncDisplayedLoadingToGpui() {
  if (!gpui_handle_ || !displayed_loading_observer_) {
    return;
  }
  // Use the product's per-viewport presentation authority directly. A
  // displayed favorite is resolved in the favorites host; no Today-row or
  // space-host active-tab fallback is involved.
  content::WebContents* displayed = viewport_id_.empty()
                                        ? GetActiveWebContents()
                                        : EffectivePageWebContents();
  if (displayed && displayed->IsBeingDestroyed()) {
    displayed = nullptr;
  }
  SyncDisplayedFullscreenToGpui();
  if (displayed_loading_observer_->web_contents() == displayed) {
    return;
  }
  displayed_loading_observer_->ObserveDisplayedContents(displayed);
  const bool loading = TangentContentEngine::IsLoading(displayed);
  if (loading != last_loading_) {
    OnDisplayedLoadingChanged(loading, false);
  }
}

void TangentBrowserView::OnDisplayedLoadingChanged(bool loading,
                                                   bool is_reload) {
  last_loading_ = loading;
  if (loading && is_reload) {
    ++displayed_reload_starts_;
  }
  WindowSetDisplayedLoadingGpuiMac(gpui_handle_, loading, is_reload);
  // The sidebar row's spinner reads TabInfo::is_loading, which is only
  // recomputed by a tab sync. Sync is driven by OnTabChangedAt, and that fires
  // for THIS view's own Browser -- but Tangent's tabs live in space-host
  // Browsers, which nothing here observes. So the per-row loading state never
  // refreshed and the favicon never twirled, even though the URL-bar signal
  // above was arriving correctly the whole time.
  //
  // DisplayedContentsObserver is already watching exactly the contents whose
  // load state just changed, so this is the one place that knows. Background
  // tabs in a host still cannot twirl; that needs an observer on the host
  // model, which is a larger change than restoring the affordance you lost.
  SyncTabsToAllWindows();
}

void TangentBrowserView::OnContentEngineFactsChanged(
    content::WebContents* contents) {
  if (!gpui_handle_ || EffectivePageWebContents() != contents) {
    return;
  }
  SyncDisplayedFullscreenToGpui();
  const bool loading = TangentContentEngine::IsLoading(contents);
  if (loading != last_loading_) {
    OnDisplayedLoadingChanged(loading, /*is_reload=*/false);
  }
}

void TangentBrowserView::SyncTabsAfterContentEngineChange() {
  SyncTabsToAllWindows();
}

void TangentBrowserView::OpenContentEngineUrl(const GURL& url) {
  OpenGpuiUrl("new_tab", url);
}

void TangentBrowserView::SyncZoomToGpui() {
  if (!gpui_handle_) {
    return;
  }
  // Chromium persists per-host zoom via HostZoomMap; reflect the current
  // percent of the page this viewport shows: the attached Peek's (its
  // indicator is the Peek bar's), else the EFFECTIVE active tab (the
  // transplanted foreign tab when a cross-profile space is shown, else this
  // window's active tab — mirrors the URL/nav-state push above). Re-point the
  // zoom observer to that tab's ZoomController so OnZoomChanged re-pushes on
  // Cmd+= / Cmd+- / Cmd+0, which fire NO tab-strip change.
  const std::optional<AttachedPeek> peek = AttachedPeekPage();
  content::WebContents* active =
      peek ? peek->contents.get() : EffectiveActiveWebContents();
  SetTranslationGpuiMac(gpui_handle_, active, peek.has_value());
  zoom::ZoomController* controller =
      active ? zoom::ZoomController::FromWebContents(active) : nullptr;
  if (controller != zoom_controller_observation_.GetSource()) {
    zoom_controller_observation_.Reset();
    if (controller) {
      zoom_controller_observation_.Observe(controller);
    }
  }
  SetZoomGpuiMac(gpui_handle_, controller ? controller->GetZoomPercent() : 100,
                 /*on_peek=*/peek.has_value());
  // Same trigger, the page the viewport's commands route to changed: an
  // open site menu describes the page it opened on, so it closes.
  if (site_controls_ && site_controls_->contents() != active) {
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentBrowserView::OnSiteControlsStale,
                                  weak_factory_.GetWeakPtr(),
                                  site_controls_->generation()));
  }
}

void TangentBrowserView::ZoomChangedForActiveTab(bool can_show_bubble) {}

void TangentBrowserView::OnZoomChanged(
    const zoom::ZoomController::ZoomChangedEventData& data) {
  // The active tab's zoom changed (Cmd+= / Cmd+- / Cmd+0, or a per-host change
  // from another tab of the same site). Re-push the current percent.
  SyncZoomToGpui();
}

void TangentBrowserView::OnZoomControllerDestroyed(
    zoom::ZoomController* zoom_controller) {
  // The observed controller is being torn down (its tab is closing). Reset the
  // observation before the object frees (ObserverList tolerates removal during
  // this notification, and FromWebContents() already returns null).
  if (zoom_controller_observation_.IsObservingSource(zoom_controller)) {
    zoom_controller_observation_.Reset();
  }
}

void TangentBrowserView::RebindExtensionActionsToDisplayedProfile() {
  if (!gpui_handle_) {
    return;
  }
  Profile* profile = DisplayedProfile();
  const std::string profile_key =
      profile ? ProfileRuntimeKey(profile) : std::string();
  if (saved_data_controller_)
    saved_data_controller_->ProfileChanged(profile);
  // Same-profile tab switches do not change the bound profile's controllers,
  // keybindings, app menus, or reading list — only refresh toolbar actions.
  if (!profile_key.empty() && reading_list_profile_key_ == profile_key &&
      (!profile->IsRegularProfile() || reading_list_bridge_)) {
    extensions_->SyncActions();
    return;
  }

  // This method is the profile-bound feature seam for a viewport. A space
  // switch does not recreate the visible Browser, so every per-profile service
  // observation must follow the displayed context explicitly.
  if (downloads_controller_) {
    downloads_controller_->RebindProfile(profile);
  }
  if (history_controller_) {
    history_controller_->RebindProfile(profile);
  }
  if (palette_controller_) {
    palette_controller_->RebindProfile(profile);
  }
  if (settings_controller_) {
    settings_controller_->RebindProfile(profile);
  }

  // The registry is owned by this physical viewport and takes its fallback
  // tab list from it, never from the transient displayed presenter (retaining
  // a presenter's TabListInterface would make space switching a
  // use-after-free boundary). DisplayContext still resolves the actual
  // displayed tab before the stable viewport fallback is considered.
  browser()->GetFeatures().RebindExtensionKeybindingRegistry(profile);

  // The app-level menus (History › Recently Closed) follow the main
  // window's displayed profile; windowDidBecomeMain covers a window change,
  // this covers a space switch inside the main window.
  if (GetWidget() && GetWidget()->IsActive()) {
    FollowDisplayedProfileForAppMenus(profile);
  }

  if (reading_list_profile_key_ != profile_key ||
      (profile && profile->IsRegularProfile() && !reading_list_bridge_)) {
    reading_list_bridge_.reset();
    reading_list_profile_key_ = profile_key;
    if (profile && profile->IsRegularProfile()) {
      reading_list_bridge_ = std::make_unique<ReadingListBridge>(
          profile,
          base::BindRepeating(&TangentBrowserView::SyncReadingListToGpui,
                              weak_factory_.GetWeakPtr()));
    }
  }
  SyncReadingListToGpui();

  extensions_->FollowProfile(profile);
}

void TangentBrowserView::SyncReadingListToGpui() {
  if (!gpui_handle_) {
    return;
  }
  // The reading list is a per-profile synced list (Chromium's
  // ReadingListModel); this viewport follows the displayed profile. Push
  // newest-first so GPUI renders the most-recently-added entry at the top.
  std::vector<GpuiReadingListEntryInfo> entries;
  Profile* profile = DisplayedProfile();
  ReadingListModel* model =
      profile ? ReadingListModelFactory::GetForBrowserContext(profile)
              : nullptr;
  if (model && model->loaded()) {
    for (const GURL& url : model->GetKeys()) {
      scoped_refptr<const ReadingListEntry> entry = model->GetEntryByURL(url);
      if (!entry) {
        continue;
      }
      GpuiReadingListEntryInfo info;
      info.url = entry->URL().spec();
      info.title = entry->Title();
      info.is_read = entry->IsRead();
      // CreationTime() is microseconds since the Unix epoch.
      info.added_time_unix_sec =
          entry->CreationTime() / base::Time::kMicrosecondsPerSecond;
      entries.push_back(std::move(info));
    }
    std::sort(entries.begin(), entries.end(),
              [](const GpuiReadingListEntryInfo& a,
                 const GpuiReadingListEntryInfo& b) {
                return a.added_time_unix_sec > b.added_time_unix_sec;
              });
  }
  SetReadingListGpuiMac(gpui_handle_, entries);
}

}  // namespace tangent
