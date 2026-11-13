// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"

namespace tangent {

using browser_view_internal::RunAllWindowProjectionFanout;
using browser_view_internal::FindLoadedSpaceProfile;
using browser_view_internal::FindProfileLiveTab;
using browser_view_internal::GlobalSavedProjectionSources;
using browser_view_internal::LiveFaviconPng;
using browser_view_internal::LoadedSpaceProfiles;
using browser_view_internal::SavedProjectionSources;
using browser_view_internal::SavedTargetForRow;
using browser_view_internal::TabCustomTitles;
using browser_view_internal::TabTargetForContents;
using browser_view_internal::TangentDisplayUrl;
using browser_view_internal::UuidBytesFromString;
using browser_view_internal::VisibleSecurityLevel;

// static
void TangentBrowserView::SyncPeekProjectionsToAllWindowsNow() {
  RunAllWindowProjectionFanout(/*sync_tabs=*/false, /*sync_saved=*/true,
                               /*sync_peeks=*/true);
}

void TangentBrowserView::SyncTabsToGpui() {
  if (!gpui_handle_) {
    return;
  }
  if (media_controller_) {
    media_controller_->RefreshTabs();
  }

  // Re-run the extension projection seam: Present derives from the committed
  // authority and diffs against the last emitted projection, so this is a
  // cheap no-op when nothing changed (it also carries window-focus diffs,
  // since activation changes route through SyncTabsToGpui).
  if (!viewport_id_.empty()) {
    TangentExtensionApi::Present(viewport_id_);
  }

  // Owned surfaces follow the displayed tabs: the same coherent sync that
  // moves the presentation re-derives which prompts this window shows.
  if (surfaces_controller_) {
    surfaces_controller_->Refresh();
  }

  // Live order, selection, and pinned state come directly from each permanent
  // space host's TabStripModel. There is no reconciliation pass and no second
  // live tab vector. Unloaded spaces contribute identity only until their host
  // is prepared.
  const std::map<std::string, Profile*> space_profiles =
      LoadedSpaceProfiles(browser()->GetProfile());
  std::vector<GpuiTabInfo> tabs;
  std::map<split_tabs::SplitTabId, uint32_t> split_group_ids;
  uint32_t next_split_group_id = 1;
  std::array<uint8_t, 16> active_tab_uuid{};
  std::string active_tab_profile_key;
  bool have_active = false;
  const std::optional<workspace::SpaceRecord> active_space =
      TangentWorkspaceService::GetInstance()->FindSpace(ActiveSpaceIdString());
  const bool dark_favicon_background =
      !active_space || active_space->theme_appearance == 0;
  // What this window displays: THIS viewport's displayed tab (multi-window
  // same-space — several windows can project the same host with different
  // active rows), resolved through the committed display context; the shell
  // model's active tab only for an unregistered/headless view.
  content::WebContents* effective_active = EffectiveActiveWebContents();
  // One serializer for every live tab this window can render, whichever host
  // owns it. `space_id_bytes` is all-zero for the profile's FAVORITES host:
  // those instances belong to no space, and Rust's per-space filter drops them
  // from every Today list by construction while still counting them as LIVE
  // when it derives whether a favourite row is loaded.
  auto append_tab = [&](TabStripModel* model, int model_index,
                        const std::array<uint8_t, 16>& space_id_bytes,
                        const std::string& profile_key) {
    content::WebContents* contents = model->GetWebContentsAt(model_index);
    if (!contents || contents->IsBeingDestroyed()) {
      return;
    }
    const base::Uuid tab_uuid = TangentTabId::GetOrCreate(contents);
    GpuiTabInfo tab;
    tab.id = TangentTabId::ToBytes(tab_uuid);
    // Choice (a), authority ledger: a live tab's profile is a primitive fact
    // owned by its Chromium TabModel/Profile and is one half of its scoped
    // identity. WorkspaceState separately owns space -> profile binding. Even
    // though that binding agrees for a space-host tab, using it to reconstruct
    // the tab fact would infer across authorities and is not total for the
    // profile's FAVORITES host (whose space_id is nil). Push the primitive
    // profile fact and make it Rust's sole path to a live tab's profile.
    const std::string owning_profile_key = ProfileRuntimeKey(
        Profile::FromBrowserContext(contents->GetBrowserContext()));
    CHECK(!owning_profile_key.empty())
        << "live tab projection requires an initialized profile runtime key";
    CHECK_EQ(owning_profile_key, profile_key)
        << "tab projection profile must match its Chromium owner";
    tab.profile_key = owning_profile_key;
    // The owning space: GPUI filters its renders to the active space and
    // feeds the swipe's neighbor columns from the other tags.
    tab.space_id = space_id_bytes;
    const std::map<std::string, std::u16string>& custom_titles =
        TabCustomTitles();
    auto custom_it = custom_titles.find(
        ProfileScopedProjectionKey(profile_key, tab_uuid.AsLowercaseString()));
    if (custom_it != custom_titles.end() && !custom_it->second.empty()) {
      tab.title = base::UTF16ToUTF8(custom_it->second);
    } else {
      tab.title = base::UTF16ToUTF8(contents->GetTitle());
      if (tab.title.empty() || tab.title == "about:blank") {
        std::string host(contents->GetVisibleURL().host());
        tab.title = host.empty() ? "Untitled" : host;
      }
    }
    tab.url = TangentDisplayUrl(contents->GetVisibleURL());
    if (tab.url == "about:blank") {
      tab.url.clear();
    }
    // Split grouping is projected directly from Chromium's TabInterface.
    // FFI needs only a per-snapshot non-zero grouping key, not a durable id.
    if (std::optional<split_tabs::SplitTabId> split =
            model->GetTabAtIndex(model_index)->GetSplit()) {
      auto [group, inserted] =
          split_group_ids.try_emplace(*split, next_split_group_id);
      tab.split_group = group->second;
      if (inserted) {
        ++next_split_group_id;
      }
    }
    tab.is_loading = contents->IsLoading();
    // Audio: speaker icon (audible) / slashed speaker (muted). Audibility
    // changes fire content::INVALIDATE_TYPE_AUDIO, which Browser maps to
    // NotifyTabUIChanged(kAll) -> OnTabChangedAt -> SyncTabsToAllWindows,
    // so no extra observer is needed here.
    tab.is_audible = contents->IsCurrentlyAudible();
    tab.is_muted = contents->IsAudioMuted();
    // Favicon bitmap (Design B: bytes over FFI, since the embedded GPUI app
    // has no HttpClient to fetch favicon URLs).
    tab.favicon_png = LiveFaviconPng(favicon_controller_.get(), contents,
                                     dark_favicon_background);
    // ACTIVE is per-window: the row backing what this window DISPLAYS —
    // its viewport's displayed tab, which for an unfocused window sharing
    // a space is intentionally NOT the host model's active tab. A tab
    // lives in exactly one model, so pointer equality is exact.
    if (contents == effective_active) {
      active_tab_uuid = tab.id;
      active_tab_profile_key = profile_key;
      have_active = true;
    }
    tabs.push_back(std::move(tab));
  };

  for (const workspace::SpaceRecord& space :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    Profile* space_profile =
        FindLoadedSpaceProfile(space_profiles, space.profile_key.value());
    if (!space_profile) {
      continue;
    }
    const std::string space_id = space.id.value();
    Browser* space_host =
        TangentWorkspaceService::GetInstance()->SpaceHostBrowser(space_id);
    if (!space_host) {
      continue;
    }
    TabStripModel* space_model = space_host->tab_strip_model();
    std::vector<std::string> live_tab_ids;
    live_tab_ids.reserve(space_model->count());
    for (int index = 0; index < space_model->count(); ++index) {
      content::WebContents* contents = space_model->GetWebContentsAt(index);
      if (!contents || contents->IsBeingDestroyed()) {
        continue;
      }
      live_tab_ids.push_back(
          TangentTabId::GetOrCreate(contents).AsLowercaseString());
    }
    // Identity validity is C++'s own business and stays here: a host model
    // that lists the same TangentTabId twice is a corrupt authority, not a
    // rendering question. What used to follow -- filtering this list down to
    // the Today SECTION by joining it against the space's saved rows -- has
    // moved to Rust. That rule ("a live tab with a durable row renders only
    // under Saved") is product logic with no Chromium content, and computing
    // it here meant shipping a conclusion instead of a fact. See
    // GpuiSavedTabInfo::tab_id.
    CHECK_EQ(std::set<std::string>(live_tab_ids.begin(), live_tab_ids.end())
                 .size(),
             live_tab_ids.size())
        << "duplicate TangentTabId in space host " << space_id;
    for (int model_index = 0; model_index < space_model->count();
         ++model_index) {
      append_tab(space_model, model_index,
                 UuidBytesFromString(space.id.value()),
                 space.profile_key.value());
    }
  }

  // The profile FAVORITES hosts. A favourite's live instance never sits in a
  // space host, so without this pass Rust
  // would have no way to tell a loaded favourite from an unloaded one -- which
  // is exactly the `is_loaded` bit C++ used to compute and ship. Tagged with
  // the nil space id: no space's Today list can contain them.
  for (const auto& [profile_key, space_profile] : space_profiles) {
    if (!space_profile) {
      continue;
    }
    // Lookup only -- projecting must never create a host.
    Browser* favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
            space_profile);
    if (!favorites_host) {
      continue;
    }
    TabStripModel* favorites_model = favorites_host->tab_strip_model();
    for (int index = 0; index < favorites_model->count(); ++index) {
      append_tab(favorites_model, index, std::array<uint8_t, 16>{},
                 profile_key);
    }
  }

  SetTabsGpuiMac(gpui_handle_, tabs);
  VLOG(1) << "Tangent GPUI tabs push: " << tabs.size()
          << " space_profiles=" << space_profiles.size()
          << " active_space=" << ActiveSpaceIdString();
  if (!have_active && effective_active) {
    // The displayed tab can be a saved materialization — excluded from the
    // Today push by design — so no resolved row matched. Push its uuid
    // anyway: GPUI has no Today row with that id, so the stale highlight
    // clears and the saved row alone reads active (user bug: saved click
    // left the LAST Today row lit).
    active_tab_uuid =
        TangentTabId::ToBytes(TangentTabId::GetOrCreate(effective_active));
    active_tab_profile_key = ProfileRuntimeKey(Profile::FromBrowserContext(
        effective_active->GetBrowserContext()));
    have_active = true;
  }
  if (have_active) {
    WindowSetActiveTabGpuiMac(gpui_handle_, active_tab_uuid.data(),
                              active_tab_profile_key);
  } else {
    // Selection is a nullable projection of the committed host, not sticky UI
    // state. Clearing here prevents a closed saved materialization from
    // leaving a phantom active row while Landing is shown.
    WindowSetActiveTabGpuiMac(gpui_handle_, nullptr, std::string());
  }
  // The bar projects only a committed content surface. Landing, RemoteActive
  // and an unverified attachment show no page of this window's, so a window
  // that lost its tab to another window clears the URL, nav state and colour
  // instead of keeping the lost tab's. empty_state_ was false for
  // RemoteActive, and with no effective contents nothing was pushed at all.
  content::WebContents* active =
      ProjectCommittedSurface() == CommittedSurface::kContent
          ? EffectiveActiveWebContents()
          : nullptr;
  if (active && active->IsBeingDestroyed()) {
    active = nullptr;
  }
  if (window_page_security_observer_) {
    window_page_security_observer_->Watch(active);
  }
  if (!active) {
    WindowSetPageGpuiMac(gpui_handle_, std::string(), security_state::NONE);
    SetNavStateGpuiMac(gpui_handle_, false, false);
    WindowSetUrlBarColorGpuiMac(gpui_handle_, 0);
  } else {
    // The WINDOW bar projects the window's own page (the anchor while a Peek
    // is open) -- URL, nav state, strip colour. The Peek has its own bar
    // EffectivePageWebContents (attached Peek first) is the COMMAND routing
    // resolution, never this projection: projecting it here dressed the
    // window bar in the Peek's colour and URL.
    //
    WindowSetPageGpuiMac(gpui_handle_,
                         TangentDisplayUrl(active->GetVisibleURL()),
                         VisibleSecurityLevel(active));
    // Nav state from the effective contents' own NavigationController: the
    // transplanted foreign tab when a cross-profile space is shown, else this
    // window's active tab. Using the controller (not
    // chrome::CanGoBack(browser()), which keys off THIS window's Browser) stays
    // correct for a transplanted tab. The null guard above keeps the original
    // SEGV protection during InitGpuiBridge (no active tab yet -> reset).
    SetNavStateGpuiMac(gpui_handle_, active->GetController().CanGoBack(),
                       active->GetController().CanGoForward());
    WindowSetUrlBarColorGpuiMac(
        gpui_handle_, ResolveStripColor(active, url_strip_color_hold_));
  }
  // Per-site zoom indicator: (re)bind the active tab's ZoomController and push
  // its current percent so the URL strip shows a pill when zoom != 100%.
  SyncDisplayedLoadingToGpui();
  SyncZoomToGpui();
}

// static
uint32_t TangentBrowserView::ResolveStripColor(content::WebContents* contents,
                                               StripColorHold& hold) {
  if (!contents || contents->IsBeingDestroyed()) {
    return 0;
  }
  // The PAGE's colour: the committed document's own
  // CSS background as the renderer reports it, else its theme-color. Never
  // the RenderWidgetHostView's background — that is the HOST's default (the
  // owning BrowserView's ContentsWebView theme colour) until the renderer
  // reports one, which for a Peek is the hidden kPeek host's theme, not the
  // page. And never before a document has committed: the initial empty
  // document has no colour of its own.
  std::optional<SkColor> tc;
  if (!contents->GetLastCommittedURL().is_empty()) {
    const std::optional<SkColor> bg = contents->GetBackgroundColor();
    tc = bg && SkColorGetA(*bg) == 0xFF ? bg : contents->GetThemeColor();
  }
  const base::Uuid tab_id = TangentTabId::GetOrCreate(contents);
  if (tc.has_value()) {
    SkColor c = *tc;
    // Force opaque: theme-color may carry alpha (YouTube declares
    // rgba(255,255,255,0.98)); the strip is a solid surface.
    const uint32_t packed = (static_cast<uint32_t>(SkColorGetR(c)) << 24) |
                            (static_cast<uint32_t>(SkColorGetG(c)) << 16) |
                            (static_cast<uint32_t>(SkColorGetB(c)) << 8) |
                            0xFFu;
    hold = {tab_id, packed};
    return packed;
  }
  if (tab_id.is_valid() && tab_id == hold.tab_id) {
    return hold.packed;
  }
  return 0;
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
  if (displayed_loading_observer_->web_contents() == displayed) {
    return;
  }
  displayed_loading_observer_->ObserveDisplayedContents(displayed);
  OnDisplayedLoadingChanged(displayed && displayed->IsLoading(), false);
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

void TangentBrowserView::SyncExtensionActionsToGpui() {
  if (!gpui_handle_) {
    return;
  }
  // Stage 0: the action strip shows the
  // DISPLAYED SPACE profile's extensions — on a transplanted cross-profile
  // space that is the foreign profile (its uBlock icon/badge/popup), NOT the
  // window's home profile. DisplayedProfile is null while the foreign
  // profile is unloaded, and the window's own profile for same-profile spaces.
  Profile* profile = DisplayedProfile();
  ToolbarActionsModel* model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!model) {
    SetExtensionActionsGpuiMac(gpui_handle_, {});
    return;
  }
  extensions::ExtensionActionManager* action_manager =
      extensions::ExtensionActionManager::Get(profile);
  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile);
  if (!action_manager || !registry) {
    SetExtensionActionsGpuiMac(gpui_handle_, {});
    return;
  }
  // Per-tab action state (title/badge/popup/icon) keys off the one
  // extension-visible identity gateway. Tangent tabs use their logical tab
  // id; non-Tangent tabs retain Chromium's SessionID fallback.
  int tab_id = extensions::ExtensionAction::kDefaultTabId;
  if (content::WebContents* active = EffectiveActiveWebContents()) {
    if (Profile::FromBrowserContext(active->GetBrowserContext()) == profile) {
      tab_id = extensions::ExtensionTabUtil::GetTabId(active);
    }
  }

  std::vector<GpuiExtensionActionInfo> actions;
  // Preserve Chromium's explicit pinned order, then append every unpinned
  // action in the model's stable id order for the complete extensions menu.
  std::vector<ToolbarActionsModel::ActionId> ordered_ids(
      model->pinned_action_ids().begin(), model->pinned_action_ids().end());
  for (const ToolbarActionsModel::ActionId& action_id : model->action_ids()) {
    if (!model->IsActionPinned(action_id)) {
      ordered_ids.push_back(action_id);
    }
  }
  for (const ToolbarActionsModel::ActionId& action_id : ordered_ids) {
    const extensions::Extension* extension =
        registry->enabled_extensions().GetByID(action_id);
    if (!extension) {
      continue;
    }
    extensions::ExtensionAction* action =
        action_manager->GetExtensionAction(*extension);
    if (!action) {
      continue;
    }
    GpuiExtensionActionInfo info;
    info.id = action_id;
    info.title = action->GetTitle(tab_id);
    if (info.title.empty()) {
      info.title = base::UTF16ToUTF8(model->GetExtensionName(action_id));
    }
    info.badge = action->GetDisplayBadgeText(tab_id);
    info.pinned = model->IsActionPinned(action_id);
    // Icon precedence mirrors ExtensionActionIconFactory::GetIcon: an
    // explicitly set per-tab icon, then a declarative icon, then the manifest
    // default (which falls back to the puzzle placeholder). GetDefaultIconImage
    // is safe to call — GetExtensionAction sets the default IconImage whenever
    // the action has a default_icon (extension_action_manager.cc:112-117), and
    // it returns the placeholder otherwise. During async IconImage decode the
    // first push may carry the fallback; the OnToolbarActionUpdated re-push
    // then delivers the real bitmap. Encoded as 1x PNG like the favicon path.
    gfx::Image icon = action->GetExplicitlySetIcon(tab_id);
    if (icon.IsEmpty()) {
      icon = action->GetDeclarativeIcon(tab_id);
    }
    if (icon.IsEmpty()) {
      icon = action->GetDefaultIconImage();
    }
    if (!icon.IsEmpty()) {
      scoped_refptr<base::RefCountedMemory> png = icon.As1xPNGBytes();
      if (png && png->size() > 0) {
        info.icon_png = std::vector<uint8_t>(png->begin(), png->end());
      }
    }
    actions.push_back(std::move(info));
  }

  SetExtensionActionsGpuiMac(gpui_handle_, actions);
}

void TangentBrowserView::RebindExtensionActionsToDisplayedProfile() {
  if (!gpui_handle_) {
    return;
  }
  Profile* profile = DisplayedProfile();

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

  const std::string profile_key =
      profile ? ProfileRuntimeKey(profile) : std::string();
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

  // Follow the displayed space's profile so badge/install/unload updates keep
  // flowing from the profile whose actions are shown (Stage 0). Same-profile
  // spaces resolve to the window's own profile — the observation simply stays
  // put. ScopedObservation: Reset before observing a different source.
  ToolbarActionsModel* model =
      profile ? ToolbarActionsModel::Get(profile) : nullptr;
  if (!model || !toolbar_actions_model_observation_.IsObservingSource(model)) {
    toolbar_actions_model_observation_.Reset();
    if (model) {
      toolbar_actions_model_observation_.Observe(model);
    }
  }
  SyncExtensionActionsToGpui();
}

// ToolbarActionsModel::Observer — every change re-pushes the whole action strip
// (the set is tiny; a full re-push is simpler than diffing).
void TangentBrowserView::OnToolbarActionAdded(
    const ToolbarActionsModel::ActionId& id) {
  SyncExtensionActionsToGpui();
}

void TangentBrowserView::OnToolbarActionRemoved(
    const ToolbarActionsModel::ActionId& id) {
  SyncExtensionActionsToGpui();
}

void TangentBrowserView::OnToolbarActionUpdated(
    const ToolbarActionsModel::ActionId& id) {
  SyncExtensionActionsToGpui();
}

void TangentBrowserView::OnToolbarModelInitialized() {
  SyncExtensionActionsToGpui();
}

void TangentBrowserView::OnToolbarPinnedActionsChanged() {
  SyncExtensionActionsToGpui();
}

void TangentBrowserView::OnToolbarActionsModelShutdown() {
  toolbar_actions_model_observation_.Reset();
}

void TangentBrowserView::SyncSavedTabsToGpui() {
  // Phase-4 SetFavorite barrier: a workspace snapshot publication and the
  // BookmarkModel observer may both reach this method during the serialized
  // transaction. Coalesce both until the bridge releases the barrier, when
  // its one pending invalidation pushes the completed state.
  if (TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed()) {
    return;
  }
  if (!gpui_handle_) {
    return;
  }
  // Saved rows live in each space profile's BookmarkModel: one hidden
  // Tangent root per profile with one folder per space, plus one
  // profile-wide Favorites folder. Serialize every space whose profile is
  // loaded (rule 9: the swipe's cross-profile neighbor columns render from
  // already-pushed rows); the sidebar filters to the active space. Unloaded
  // profiles are skipped — identity-only fallback.
  //
  // Two walks per space:
  //  1. the profile's Favorites folder in child order — THE favorite order.
  //     Favorites are profile-level and shared across that profile's spaces,
  //     so each space's slice re-emits them tagged with that space id (the
  //     wire stays space-keyed; membership/order authority stays the single
  //     folder walk). Their LIVE instance exists only in the profile's
  //     FAVORITES host, which SyncTabsToGpui pushes under the nil space id;
  //     whether such a row is loaded or active is derived in Rust from that
  //     list rather than resolved here.
  //  2. the committed space's folder depth-first and FLAT, folder rows
  //     included (`is_folder` + `depth` carry the tree given the push
  //     order). These rows are never favorites — the
  //     folders are disjoint by construction.
  SavedProjectionSources::SourceMap saved_sources;
  if (!browser()->GetProfile()->IsOffTheRecord()) {
    saved_sources = GlobalSavedProjectionSources().Resolve();
  }
  std::vector<GpuiSavedTabInfo> saved;
  for (const workspace::SpaceRecord& space :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    auto source = saved_sources.find(space.profile_key.value());
    if (source == saved_sources.end()) {
      continue;
    }
    Profile* space_profile = source->second.profile;
    TangentSavedTabBridge* bridge = source->second.bridge;
    const base::Uuid space_uuid = base::Uuid::ParseLowercase(space.id.value());
    if (!bridge || !bridge->ready() || !space_uuid.is_valid()) {
      continue;
    }
    std::vector<TangentSavedTabBridge::Row> rows = bridge->FavoriteRows();
    std::vector<TangentSavedTabBridge::Row> space_rows =
        bridge->RowsForSpace(space_uuid);
    rows.insert(rows.end(), std::make_move_iterator(space_rows.begin()),
                std::make_move_iterator(space_rows.end()));
    if (rows.empty()) {
      continue;
    }
    // Saved-row choice (a), made separately from live tabs: profile is a
    // primitive fact of the row's owning BookmarkModel domain. `space_id ->
    // profile` is WorkspaceState's separate binding, and the global space push
    // is not atomic with this per-window BookmarkModel push. Reconstructing a
    // row key through that projection can reinterpret OLD saved rows under a
    // NEW profile during rebind. Rule 19 only forbids conclusions derivable
    // from values crossing the same boundary; these values do not. Push the
    // primitive owner fact here and make it Rust's sole path to row profile.
    const std::string owning_profile_key = ProfileRuntimeKey(space_profile);
    CHECK(!owning_profile_key.empty())
        << "saved projection requires an initialized profile runtime key";
    CHECK_EQ(owning_profile_key, space.profile_key.value())
        << "saved projection profile must match its BookmarkModel owner";
    //
    // No host model is read here anymore. Whether a row's bound tab is LIVE,
    // and whether it is the tab this window DISPLAYS, are both derived in Rust
    // from the pushed tab list and the pushed active id -- the same two facts
    // that already cross the wire for every other purpose. Deriving them here
    // meant this function had to re-run whenever a TabStripModel changed AND
    // SyncTabsToGpui had to re-run whenever a BookmarkModel changed. Neither
    // obligation was expressible at a call site, so both were violated.
    uint32_t favorite_count = 0;
    for (const TangentSavedTabBridge::Row& row : rows) {
      GpuiSavedTabInfo info;
      info.profile_key = owning_profile_key;
      info.id = UuidBytesFromString(row.saved_id.AsLowercaseString());
      info.space_id = UuidBytesFromString(space.id.value());
      info.title = base::UTF16ToUTF8(row.title);
      // Folder projection: the space walk emits folder rows depth-first
      // (a folder immediately precedes its subtree), so the flat order plus
      // `depth` is the whole tree on the wire.
      info.is_folder = row.is_folder;
      info.depth = static_cast<uint8_t>(std::clamp(row.depth, 0, 255));
      info.icon = row.icon;
      if (row.is_folder) {
        // Folder rows carry no URL, favicon, favorite bit, or
        // materialization binding.
        saved.push_back(std::move(info));
        continue;
      }
      info.url = row.url.spec();
      // Same hi-res preference as the Today tabs: the controller's cached
      // per-host icon (no live WebContents for a saved row, so only the
      // FaviconService stage runs on a cache miss).
      if (favicon_controller_) {
        info.favicon_png = favicon_controller_->HiResFaviconPngFor(
            space_profile, row.url, /*contents=*/nullptr,
            space.theme_appearance == 0);
      }
      // Favorite rule: membership in the Favorites folder — nothing else.
      // THE favorites order: one ordinal per favorite, assigned by the
      // single Favorites folder walk. GPUI renders favorites from these
      // rows sorted by this ordinal alone — there is no live-pinned list.
      info.is_favorite = row.is_favorite;
      if (info.is_favorite) {
        info.favorite_index = favorite_count++;
        if (row.tab_id.is_valid()) {
          const workspace::ProfileScopedAnchor anchor{
              workspace::ProfileKey(owning_profile_key),
              workspace::TabId(row.tab_id.AsLowercaseString())};
          const workspace::PeekRecord* peek =
              TangentWorkspaceService::GetInstance()->state().FindPeek(anchor);
          if (peek) {
            // Pushed row fact: Rust receives this on every copy of the anchor
            // tile and never joins a separate Peek list against favorites.
            info.has_peek = true;
            Browser* peek_host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
                peek->peek_host_incarnation);
            content::WebContents* peek_contents =
                peek_host ? TangentTabId::FindInModel(
                                peek_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(
                                    peek->peek_tab_id.value()))
                          : nullptr;
            if (peek_contents && peek_contents->IsBeingDestroyed()) {
              peek_contents = nullptr;
            }
            info.peek_is_loading =
                peek->phase == workspace::PeekPhase::kOpening ||
                (peek_contents && peek_contents->IsLoading());
            if (peek_contents) {
              content::NavigationEntry* entry =
                  peek_contents->GetController().GetLastCommittedEntry();
              if (entry && entry->GetFavicon().valid) {
                info.peek_favicon_png = FaviconPngForAppearance(
                    entry->GetFavicon().image,
                    /*dark_background=*/space.theme_appearance == 0);
              }
            }
          }
        }
      }
      // THE fact this row contributes about live state: which durable tab
      // identity it binds, if any. Resolving that identity against a host
      // model -- the old is_loaded/is_active -- is Rust's job now.
      if (row.tab_id.is_valid()) {
        info.tab_id = UuidBytesFromString(row.tab_id.AsLowercaseString());
      }
      saved.push_back(std::move(info));
    }
  }
  SetSavedTabsGpuiMac(gpui_handle_, saved);
}

void TangentBrowserView::HandleSavedTabActivated(
    workspace::SavedTarget target) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || ActiveSpaceIdString() != target.space_id.value()) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id = base::Uuid::ParseLowercase(target.space_id.value());
  std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (!row || !row->tab_id.is_valid()) {
    return;
  }
  if (row->is_favorite) {
    // Favorites are per-profile shared live instances backed by the
    // profile's FAVORITES host — never by
    // the committed space's host, so cross-space activation cannot leak any
    // space host's active tab.
    MaterializeOrActivateFavorite(*row, resolved.profile);
    return;
  }
  const base::Uuid tab_id = row->tab_id;
  // The row's own space host, named by the command target. The
  // ActiveSpaceIdString() comparison above only authorizes the command; it
  // is never where the tab is looked up or born.
  Browser* host = service->SpaceHostBrowser(target.space_id.value());
  if (host && TangentTabId::FindInModel(host->tab_strip_model(), tab_id)) {
    HandleTabSelected(workspace::TabTarget{target.profile_key,
                                           workspace::TabId(
                                               tab_id.AsLowercaseString())});
    return;
  }
  // The saved row (already resolved above for the durable tab id) is the sole
  // URL authority for materialization.
  const GURL url = row->url;
  if (!url.is_valid()) {
    return;
  }
  // Materialization writes the saved GUID into the explicit space entry before
  // mounting, so it can never flash in Today or be attributed by a shell
  // Browser's active space. It goes straight to the target's host: the
  // address-bar router (OpenGpuiUrl) re-derived the space from the window
  // and dropped the birth whenever the transplant disagreed with the
  // displayed tab.
  if (!host) {
    LOG(ERROR) << "Cannot materialize saved row: its space has no host "
               << target.space_id.value();
    return;
  }
  MaterializeGpuiUrlInSpace(host, target.space_id.value(), url, guid);
}

void TangentBrowserView::MaterializeOrActivateFavorite(
    const TangentSavedTabBridge::Row& row,
    Profile* profile) {
  const base::Uuid tab_id = row.tab_id;
  const TangentWorkspaceService::ResolvedTabTarget live =
      FindProfileLiveTab(profile, tab_id);
  if (live) {
    if (live.is_favorite) {
      HandleTabSelected(TabTargetForContents(live.contents));
      return;
    }
    const base::Uuid source_space = base::Uuid::ParseLowercase(
        live.space_id ? live.space_id->value() : std::string());
    if (!source_space.is_valid()) {
      return;
    }
    TangentWorkspaceService::GetInstance()->SetFavorite(
        SavedTargetForRow(profile, source_space, row),
        tab_id.AsLowercaseString(), /*favorite=*/true,
        base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> view,
               workspace::TabTarget resolved_tab,
               workspace::FavoriteMutationOutcome outcome) {
              if (view &&
                  outcome == workspace::FavoriteMutationOutcome::kCommitted) {
                view->HandleTabSelected(std::move(resolved_tab));
                view->SyncTabsToAllWindows();
                view->SyncSavedTabsToAllWindows();
              }
            },
            weak_factory_.GetWeakPtr(), TabTargetForContents(live.contents)));
    return;
  }
  TangentPresenterManager* hosts = TangentPresenterManager::GetInstance();
  // Lazy per-profile favorites host, created with kFavoritesHost identity in
  // CreateParams on the profile's first favorite materialization.
  Browser* favorites_host = hosts->GetOrCreateFavoritesBrowser(profile);
  if (!favorites_host) {
    LOG(ERROR) << "Tangent: cannot create favorites host for favorite "
               << row.saved_id;
    return;
  }
  TabStripModel* favorites_model = favorites_host->tab_strip_model();
  // Row-scoped resolution (Phase 4.3): a favorite materialization resolves
  // ONLY in the favorites host. Pre-user space-host adoption and duplicate
  // reaping were deleted outright; no migration path remains.
  content::WebContents* instance =
      TangentTabId::FindInModel(favorites_model, tab_id);
  if (!instance) {
    // Not live anywhere: materialize into the FAVORITES host from the row's
    // durable identity + URL (the row is the sole URL authority). Mirrors
    // MaterializeGpuiUrlInSpace's restored-tab path, minus space
    // attribution.
    if (!row.url.is_valid()) {
      return;
    }
    VLOG(1) << "Tangent: materializing favorite " << tab_id
            << " fresh in the FAVORITES host (not live anywhere)";
    sessions::SerializedNavigationEntry navigation;
    navigation.set_index(0);
    navigation.set_virtual_url(row.url);
    navigation.set_transition_type(ui::PAGE_TRANSITION_AUTO_BOOKMARK);
    navigation.set_is_restored(true);
    std::vector<sessions::SerializedNavigationEntry> navigations;
    navigations.push_back(std::move(navigation));
    std::map<std::string, std::string> extra_data;
    extra_data.emplace(std::string(TangentTabId::kExtraDataKey),
                       tab_id.AsLowercaseString());
    instance = chrome::AddRestoredTab(
        favorites_host, navigations, favorites_model->count(),
        /*selected_navigation=*/0, /*extension_app_id=*/std::string(),
        /*group=*/std::nullopt, /*select=*/true,
        /*pin=*/false, base::TimeTicks(), base::Time(),
        /*session_storage_namespace=*/nullptr,
        sessions::SerializedUserAgentOverride(), extra_data,
        /*from_session_restore=*/false,
        /*is_active_browser=*/std::nullopt);
    const base::Uuid* restored_id =
        instance ? TangentTabId::Get(instance) : nullptr;
    if (!restored_id || *restored_id != tab_id) {
      if (instance) {
        favorites_model->CloseWebContentsAt(
            favorites_model->GetIndexOfWebContents(instance),
            TabCloseTypes::CLOSE_NONE);
      }
      LOG(ERROR) << "Tangent: failed to restore favorite stable identity";
      return;
    }
  }
  // Present the shared instance through the workspace SelectTab op: checked
  // native attach from the favorites host, displayed-tab commit, NO
  // ActivateTabAt on any space host — a focused viewport's favorite display
  // activates in the FAVORITES host instead.
  HandleTabSelected(TabTargetForContents(instance));
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

void TangentBrowserView::HandleSavedTabUnloaded(
    workspace::SavedTarget target) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id = base::Uuid::ParseLowercase(target.space_id.value());
  std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (!row || !row->tab_id.is_valid()) {
    return;
  }
  const base::Uuid tab_id = row->tab_id;
  if (row->is_favorite) {
    // A favorite's live instance lives in the profile's FAVORITES host
    //; unload closes it there. The
    // displayed-tab record (if this or another viewport presents it)
    // resolves to nothing after the removal and the deferred refresh falls
    // back per the resolution chain. Favorite resolution is favorites-host
    // only; there is no space-host fallback.
    Browser* favorites_host =
        TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
            resolved.profile);
    TabStripModel* favorites_model =
        favorites_host ? favorites_host->tab_strip_model() : nullptr;
    content::WebContents* instance =
        favorites_model ? TangentTabId::FindInModel(favorites_model, tab_id)
                        : nullptr;
    const int index = favorites_model
                          ? favorites_model->GetIndexOfWebContents(instance)
                          : TabStripModel::kNoTab;
    if (instance && index != TabStripModel::kNoTab) {
      favorites_model->CloseWebContentsAt(
          index, TabCloseTypes::CLOSE_USER_GESTURE |
                     TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
    }
    return;
  }
  Browser* host = nullptr;
  const auto hosts = service->LiveSpaceHosts();
  for (const auto& [host_space_id, candidate] : hosts) {
    if (host_space_id == target.space_id.value()) {
      host = candidate;
      break;
    }
  }
  content::WebContents* contents =
      host ? TangentTabId::FindInModel(host->tab_strip_model(), tab_id) : nullptr;
  if (!host || !contents ||
      host->tab_strip_model()->GetIndexOfWebContents(contents) ==
          TabStripModel::kNoTab) {
    return;
  }
  // The unload is the TabStripModel removal itself: the row persists in its
  // folder either way, and "unloaded" is just the absence of a live tab with
  // its identity, so there is no unload state to record. A canceled
  // beforeunload leaves the tab, and therefore the projection, as it was.
  // (A write-only pending-unload map stood here; nothing ever read it.)
  HandleTabClosed(workspace::TabTarget{
      target.profile_key, workspace::TabId(tab_id.AsLowercaseString())});
}

void TangentBrowserView::HandleSavedTabFavoriteChanged(
    workspace::SavedTarget target,
    bool favorite) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id = base::Uuid::ParseLowercase(target.space_id.value());
  // Thin UI adapter: resolve the durable tab binding, then enqueue the one
  // coordinator transaction. All host movement, durable commit, display
  // re-record, publication, and failure snap-back live behind that op.
  const std::optional<TangentSavedTabBridge::Row> row =
      resolved.bridge->RowForSavedId(space_id, guid);
  if (!row || row->is_folder || !row->tab_id.is_valid()) {
    return;
  }
  TangentWorkspaceService::GetInstance()->SetFavorite(
      std::move(target), row->tab_id.AsLowercaseString(), favorite);
}

void TangentBrowserView::HandleSavedFolderCreate(
    workspace::ProfileKey profile_key,
    const std::string& space_id) {
  // The space menu can target any space in the rail, not just the displayed
  // one — resolve the space's own (loaded) profile, as the saved sync does.
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(space_id);
  if (!space || space->profile_key != profile_key) {
    return;
  }
  Profile* profile =
      FindLoadedSpaceProfile(LoadedSpaceProfiles(browser()->GetProfile()),
                             space->profile_key.value());
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  if (!bridge || !bridge->ready() || !space_uuid.is_valid()) {
    return;
  }
  const std::optional<base::Uuid> folder_id =
      bridge->CreateFolder(space_uuid, space->name, u"New Folder");
  if (!folder_id) {
    return;
  }
  // Push the new folder row to every window FIRST so the rename editor's
  // seed (the row title) exists in this window's projection, then open the
  // inline rename for it — only when the folder is in THIS window's
  // displayed space (the editor renders in that space's column).
  SyncSavedTabsToAllWindows();
  if (gpui_handle_ && space_id == ActiveSpaceIdString()) {
    BeginSavedFolderRenameGpuiMac(gpui_handle_, folder_id->AsLowercaseString(),
                                  ProfileRuntimeKey(profile), space_id);
  }
}

void TangentBrowserView::HandleSavedRenamed(workspace::SavedTarget target,
                                            const std::string& name,
                                            bool expect_folder) {
  // An editor belongs to the presented space that opened it. A switch cancels
  // that authority to commit; this comparison is only an authorization check.
  // Object lookup still uses the complete command target below, never ambient
  // DisplayedProfile() state.
  if (target.space_id.value() != ActiveSpaceIdString()) {
    return;
  }
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved || name.empty() ||
      resolved.node->is_folder() != expect_folder ||
      (!expect_folder && !resolved.node->is_url())) {
    return;
  }
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id =
      base::Uuid::ParseLowercase(target.space_id.value());
  if (resolved.bridge->RenameNode(space_id, guid, base::UTF8ToUTF16(name),
                                  expect_folder)) {
    SyncSavedTabsToAllWindows();
  }
}

void TangentBrowserView::HandleSavedTabMovedToFolder(
    workspace::SavedTarget target,
    const std::string& folder_id,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  const auto resolved = TangentWorkspaceService::GetInstance()->Resolve(target);
  if (!resolved) {
    return;
  }
  TangentSavedTabBridge* bridge = resolved.bridge;
  const base::Uuid guid = base::Uuid::ParseLowercase(target.saved_id.value());
  const base::Uuid space_id = base::Uuid::ParseLowercase(target.space_id.value());
  // Empty folder_id targets the space folder root; the bridge fails closed
  // on anything outside the space tree (favorites move via SetFavorite).
  std::optional<base::Uuid> folder;
  if (!folder_id.empty()) {
    const base::Uuid parsed = base::Uuid::ParseLowercase(folder_id);
    if (!parsed.is_valid()) {
      return;
    }
    folder = parsed;
  }
  const std::optional<TangentSavedTabBridge::Row> row =
      bridge->RowForSavedId(space_id, guid);
  if (row && row->is_favorite && !row->is_folder && row->tab_id.is_valid()) {
    // One durable intent crosses the UI boundary. The coordinator holds it
    // behind any profile rebind, moves the live instance with an exact receipt,
    // then moves the BookmarkModel row directly into this placement. The
    // placement stays identities until that commit resolves it.
    TangentWorkspaceService::GetInstance()->MoveFavoriteToFolder(
        std::move(target), row->tab_id.AsLowercaseString(),
        workspace::SavedRowPlacement{
            folder_id,
            before ? std::make_optional(before->value().AsLowercaseString())
                   : std::nullopt});
    return;
  }
  if (bridge->MoveRow(space_id, guid, folder, before)) {
    SyncSavedTabsToAllWindows();
  }
}

bool TangentBrowserView::MaybeUnloadPersistentTabOnClose() {
  // Cmd+W routing (see HandleBrowserCommand):
  //   saved/favorite materialization -> unload (the row survives, unbound,
  //                                     in its folder)
  //   plain tab                      -> false (HandleBrowserCommand closes
  //                                     it through the transplant-aware
  //                                     HandleTabClosed path)
  // The old pinned-favorite fallback is gone with the unloaded-favorite
  // bit: a favorite always IS a row in the profile's Favorites folder, so
  // RowForTabId (which searches that folder too) already routes it here.
  content::WebContents* active = EffectiveActiveWebContents();
  if (!active) {
    return false;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  Browser* host = service->CommittedSpaceBrowser(viewport_id_);
  TabStripModel* model = host ? host->tab_strip_model() : nullptr;
  int active_index =
      model ? model->GetIndexOfWebContents(active) : TabStripModel::kNoTab;
  if (active_index == TabStripModel::kNoTab &&
      service->DisplayedTabIsFavorite(viewport_id_)) {
    // A displayed FAVORITE lives in the profile's favorites host
    //; Cmd+W on it unloads the row like
    // any persistent tab.
    Browser* favorites_host = service->FavoritesHostBrowser(viewport_id_);
    model = favorites_host ? favorites_host->tab_strip_model() : nullptr;
    active_index =
        model ? model->GetIndexOfWebContents(active) : TabStripModel::kNoTab;
  }
  if (active_index == TabStripModel::kNoTab) {
    return false;
  }
  const base::Uuid tab_uuid = TangentTabId::GetOrCreate(active);
  Profile* profile = DisplayedProfile();
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_id = base::Uuid::ParseLowercase(ActiveSpaceIdString());
  std::optional<TangentSavedTabBridge::Row> saved =
      bridge ? bridge->RowForTabId(space_id, tab_uuid) : std::nullopt;
  if (!saved) {
    return false;
  }
  // Saved materialization: close the contents, keep the row (unloaded).
  HandleSavedTabUnloaded(SavedTargetForRow(profile, space_id, *saved));
  return true;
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
