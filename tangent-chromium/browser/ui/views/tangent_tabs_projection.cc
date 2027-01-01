// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_tabs_projection.h"

#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "tangent/browser/surfaces/tangent_download_warning.h"
#include "tangent/browser/surfaces/tangent_tab_capture.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"

namespace tangent {

using browser_view_internal::FindLoadedSpaceProfile;
using browser_view_internal::GlobalSavedProjectionSources;
using browser_view_internal::LiveFaviconPng;
using browser_view_internal::LoadedSpaceProfiles;
using browser_view_internal::ResolveTabInHost;
using browser_view_internal::SavedProjectionSources;
using browser_view_internal::TangentDisplayUrl;
using browser_view_internal::UuidBytesFromString;
using browser_view_internal::VisibleSecurityLevel;

std::string TabRowTitle(content::WebContents* contents) {
  // A user-set custom title ("Rename tab") overrides the live page title and
  // suppresses the Untitled/host fallback below.
  const std::u16string custom_title = TangentTabId::CustomTitle(contents);
  if (!custom_title.empty()) {
    return base::UTF16ToUTF8(custom_title);
  }
  const GURL url = contents->GetVisibleURL();
  if (const auto* saved_page = SavedDataPage::Find(url.spec())) {
    return std::string(saved_page->title);
  }
  const std::string shown = TangentDisplayUrl(url);
  if (shown == "tangent://settings" || shown == "tangent://settings/") {
    return "Settings";
  }
  if (shown == "tangent://extensions" || shown == "tangent://extensions/") {
    return "Extensions";
  }
  if (shown == "tangent://history" || shown == "tangent://history/") {
    return "History";
  }
  if (shown == "tangent://surfaces" || shown == "tangent://surfaces/") {
    return "Surface Gallery";
  }
  if (shown == "tangent://dev" || shown == "tangent://dev/") {
    return "UI Lab";
  }
  std::string title = base::UTF16ToUTF8(contents->GetTitle());
  // There is no "New Tab"/about:blank concept: an untitled tab shows its host
  // (mid-load), and a truly blank one shows a quiet placeholder.
  if (title.empty() || title == "about:blank") {
    const std::string host(url.host());
    return host.empty() ? "Untitled" : host;
  }
  return title;
}

TangentTabsProjection::TangentTabsProjection(TangentBrowserView& view)
    : view_(view) {}

TangentTabsProjection::~TangentTabsProjection() = default;

void TangentTabsProjection::SyncTabs() {
  if (!view_->gpui_handle_) {
    return;
  }
  if (view_->media_controller_) {
    view_->media_controller_->RefreshTabs();
  }

  // Re-run the extension projection seam: Present derives from the committed
  // authority and diffs against the last emitted projection, so this is a
  // cheap no-op when nothing changed (it also carries window-focus diffs,
  // since activation changes route through SyncTabs).
  if (!view_->viewport_id().empty()) {
    TangentExtensionApi::Present(view_->viewport_id());
  }

  // Owned surfaces follow the displayed tabs: the same coherent sync that
  // moves the presentation re-derives which prompts this window shows.
  if (view_->surfaces_controller_) {
    view_->surfaces_controller_->Refresh();
  }
  surfaces::HostHomelessDownloadWarnings();

  // Live order, selection, and pinned state come directly from each permanent
  // space host's TabStripModel. There is no reconciliation pass and no second
  // live tab vector. Unloaded spaces contribute identity only until their host
  // is prepared.
  const std::map<std::string, Profile*> space_profiles =
      LoadedSpaceProfiles(view_->browser()->GetProfile());
  std::vector<GpuiTabInfo> tabs;
  std::map<split_tabs::SplitTabId, uint32_t> split_group_ids;
  uint32_t next_split_group_id = 1;
  std::array<uint8_t, 16> active_tab_uuid{};
  std::string active_tab_profile_key;
  bool have_active = false;
  const std::optional<workspace::SpaceRecord> active_space =
      TangentWorkspaceService::GetInstance()->FindSpace(
          view_->ActiveSpaceIdString());
  const bool dark_favicon_background =
      !active_space || active_space->theme_appearance == 0;
  // What this window displays: THIS viewport's displayed tab (multi-window
  // same-space — several windows can project the same host with different
  // active rows), resolved through the committed display context; the shell
  // model's active tab only for an unregistered/headless view.
  content::WebContents* effective_active = view_->EffectiveActiveWebContents();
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
    // A live tab's profile is a primitive fact owned by its Chromium
    // TabModel/Profile and is one half of its scoped identity. WorkspaceState
    // separately owns space -> profile binding. Even though that binding agrees
    // for a space-host tab, using it to reconstruct the tab fact would infer
    // across authorities and is not total for the profile's FAVORITES host
    // (whose space_id is nil). Push the primitive profile fact and make it
    // Rust's sole path to a live tab's profile.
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
    tab.title = TabRowTitle(contents);
    tab.url = TangentDisplayUrl(contents->GetVisibleURL());
    if (tab.url == "about:blank") {
      tab.url.clear();
    }
    const auto* saved_page = SavedDataPage::Find(contents->GetVisibleURL().spec());
    const bool secant_native_page = saved_page ||
        tab.url == "tangent://settings" || tab.url == "tangent://settings/" ||
        tab.url == "tangent://extensions" ||
        tab.url == "tangent://extensions/" ||
        tab.url == "tangent://history" || tab.url == "tangent://history/" ||
        tab.url == "tangent://surfaces" || tab.url == "tangent://surfaces/" ||
        tab.url == "tangent://dev" || tab.url == "tangent://dev/";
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
      const split_tabs::SplitTabData* data = model->GetSplitData(*split);
      tab.split_stacked = data && data->visual_data()->split_layout() ==
                                      split_tabs::SplitTabLayout::kStacked;
    }
    // Secant-rendered native pages are instant; never spin a loading indicator.
    tab.is_loading =
        secant_native_page ? false : TangentContentEngine::IsLoading(contents);
    // Audio: speaker icon (audible) / slashed speaker (muted). Audibility
    // changes fire content::INVALIDATE_TYPE_AUDIO, which Browser maps to
    // NotifyTabUIChanged(kAll) -> OnTabChangedAt -> SyncTabsToAllWindows,
    // so no extra observer is needed here.
    tab.is_audible = TangentContentEngine::IsAudible(contents);
    tab.is_muted = contents->IsAudioMuted();
    // Camera, mic and screen capture. Each change fires INVALIDATE_TYPE_TAB,
    // which reaches this sync the same way audibility does.
    tab.capture_flags = surfaces::TabCaptureFlags(contents);
    // The tab's own nav state, security level and page colour: a split
    // pane's bar shows its own tab's, never the window's. The colour reads a
    // copy of the window's hold, so this projection never writes it.
    tab.can_go_back = TangentContentEngine::CanGoBack(contents);
    tab.can_go_forward = TangentContentEngine::CanGoForward(contents);
    tab.security_level = static_cast<uint8_t>(VisibleSecurityLevel(contents));
    StripColorHold hold = url_strip_color_hold_;
    tab.url_bar_color = ResolveStripColor(contents, hold);
    // Favicon bitmap (bytes over the FFI, since the interface has no
    // HTTP client to fetch favicon URLs).
    tab.favicon_png = LiveFaviconPng(view_->favicon_controller_.get(), contents,
                                     dark_favicon_background);
    // ACTIVE is per-window: the row backing what this window DISPLAYS —
    // its viewport's displayed tab, which for an unfocused window sharing
    // a space is intentionally NOT the host model's active tab. A tab
    // lives in exactly one model, so pointer equality is exact.
    if (contents == effective_active) {
      active_tab_uuid = tab.id;
      active_tab_profile_key = profile_key;
      have_active = true;
    } else if (!view_->viewport_id().empty()) {
      const std::string claimant =
          TangentWorkspaceService::GetInstance()->DisplayingViewportId(
              owning_profile_key, tab_uuid.AsLowercaseString());
      tab.in_other_window =
          !claimant.empty() && claimant != view_->viewport_id();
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
    const std::array<uint8_t, 16> space_id_bytes =
        UuidBytesFromString(space_id);
    const size_t space_start = tabs.size();
    for (int model_index = 0; model_index < space_model->count();
         ++model_index) {
      append_tab(space_model, model_index, space_id_bytes,
                 space.profile_key.value());
    }
    // Identity validity stays in C++: a host model that lists the same
    // TangentTabId twice is a corrupt authority.
    std::set<std::array<uint8_t, 16>> seen_ids;
    for (size_t i = space_start; i < tabs.size(); ++i) {
      CHECK(seen_ids.insert(tabs[i].id).second)
          << "duplicate TangentTabId in space host " << space_id;
    }
  }

  // The profile FAVORITES hosts. A favourite's live instance never sits in a
  // space host, so without this pass Rust would have no way to tell a loaded
  // favourite from an unloaded one -- which is exactly the `is_loaded` fact
  // Rust derives. Tagged with the nil space id: no space's Today list can
  // contain them.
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

  SetTabsGpuiMac(view_->gpui_handle_, tabs);
  VLOG(1) << "Tangent GPUI tabs push: " << tabs.size()
          << " space_profiles=" << space_profiles.size()
          << " active_space=" << view_->ActiveSpaceIdString();
  if (!have_active && effective_active) {
    // The displayed tab can be a saved materialization — excluded from the
    // Today push by design — so no resolved row matched. Push its uuid anyway:
    // GPUI has no Today row with that id, so the stale highlight clears and the
    // saved row alone reads active.
    active_tab_uuid =
        TangentTabId::ToBytes(TangentTabId::GetOrCreate(effective_active));
    active_tab_profile_key = ProfileRuntimeKey(
        Profile::FromBrowserContext(effective_active->GetBrowserContext()));
    have_active = true;
  }
  if (have_active) {
    WindowSetActiveTabGpuiMac(view_->gpui_handle_, active_tab_uuid.data(),
                              active_tab_profile_key);
  } else {
    // Selection is a nullable projection of the committed host, not sticky UI
    // state. Clearing here prevents a closed saved materialization from
    // leaving a phantom active row while Landing is shown.
    WindowSetActiveTabGpuiMac(view_->gpui_handle_, nullptr, std::string());
  }
  // The bar projects only a committed content surface. Landing, RemoteActive
  // and an unverified attachment show no page of this window's, so a window
  // that lost its tab to another window clears the URL, nav state and colour
  // instead of keeping the lost tab's. empty_state_ was false for RemoteActive,
  // and with no effective contents nothing was pushed at all.
  content::WebContents* active =
      view_->ProjectCommittedSurface() ==
              TangentBrowserView::CommittedSurface::kContent
          ? view_->EffectiveActiveWebContents()
          : nullptr;
  if (active && active->IsBeingDestroyed()) {
    active = nullptr;
  }
  if (view_->saved_data_controller_)
    view_->saved_data_controller_->Sync(active);
  if (view_->window_page_security_observer_) {
    view_->window_page_security_observer_->Watch(active);
  }
  if (!active) {
    WindowSetPageGpuiMac(view_->gpui_handle_, std::string(),
                         security_state::NONE);
    SetNavStateGpuiMac(view_->gpui_handle_, false, false);
    WindowSetUrlBarColorGpuiMac(view_->gpui_handle_, 0);
    WindowSetPageEngineGpuiMac(view_->gpui_handle_,
                               webkit::PageEngine::kChromium);
  } else {
    // The WINDOW bar projects the window's own page (the anchor while a Peek is
    // open) -- URL, nav state, strip colour. The Peek has its own bar
    // (SyncPeeks: url/can_go_*/strip_color_rgba; peek.md).
    // EffectivePageWebContents (attached Peek first) is the COMMAND routing
    // resolution, never this projection: projecting it here dressed the window
    // bar in the Peek's colour and URL. (IsBeingDestroyed: this fan-out can run
    // one task after a strip mutation. The transplant is observer-invalidated
    // at the source; this guard covers the half-destroyed window of any other
    // supplier.)
    WindowSetPageGpuiMac(view_->gpui_handle_,
                         TangentDisplayUrl(active->GetVisibleURL()),
                         VisibleSecurityLevel(active));
    // Nav state from the effective contents' own NavigationController: the
    // transplanted foreign tab when a cross-profile space is shown, else this
    // window's active tab. Using the controller (not
    // chrome::CanGoBack(browser()), which keys off THIS window's Browser) stays
    // correct for a transplanted tab. The null guard above keeps the original
    // SEGV protection during InitGpuiBridge (no active tab yet -> reset).
    SetNavStateGpuiMac(view_->gpui_handle_,
                       TangentContentEngine::CanGoBack(active),
                       TangentContentEngine::CanGoForward(active));
    WindowSetPageEngineGpuiMac(view_->gpui_handle_,
                               TangentContentEngine::EngineOf(active));
    // Page color for the URL strip so it reads as the top of THIS page.
    // Priority:
    //   1. The renderer's computed document background (RWHV background,
    //      delivered via frame metadata) when known and fully opaque. This is
    //      what the page ACTUALLY paints at its top, so it wins whenever the
    //      renderer has one. YouTube dark mode reports #0f0f0f here while
    //      DECLARING a near-white <meta theme-color> (theme-color is branding
    //      for the OS/tab strip, not the document's look); Wikipedia reports
    //      white while declaring no theme-color at all. Non-opaque values are
    //      skipped (renderers report clear/unset between navigation start and
    //      first paint).
    //   2. <meta name=theme-color> only as the fallback while no document
    //      background is available: the committed document's declared color
    //      is a better guess than nothing (covers theme-color-only sites
    //      before their first paint reaches the browser).
    //   3. The last confident color pushed for THIS tab (mid-load both
    //      signals can be absent; holding the previous color keeps the strip
    //      from flashing neutral on every same-tab navigation/reload).
    //   4. 0 = truly unknown (fresh tab, crashed renderer) -> GPUI falls
    //      back to the neutral viewport-top tone.
    // chrome:// (tangent://) WebUI needs no special case: WebUI renderers
    // report their document background like any page.
    WindowSetUrlBarColorGpuiMac(
        view_->gpui_handle_, ResolveStripColor(active, url_strip_color_hold_));
  }
  // Per-site zoom indicator: (re)bind the active tab's ZoomController and push
  // its current percent so the URL strip shows a pill when zoom != 100%.
  view_->SyncDisplayedLoadingToGpui();
  view_->SyncZoomToGpui();
}

// static
uint32_t TangentTabsProjection::ResolveStripColor(
    content::WebContents* contents,
    StripColorHold& hold) {
  if (!contents || contents->IsBeingDestroyed()) {
    return 0;
  }
  // The PAGE's colour: the committed document's own CSS background as the
  // renderer reports it, else its theme-color. Never the RenderWidgetHostView's
  // background — that is the HOST's default (the owning BrowserView's
  // ContentsWebView theme colour) until the renderer reports one, which for a
  // Peek is the hidden kPeek host's theme, not the page. And never before a
  // document has committed: the initial empty document has no colour of its
  // own.
  const base::Uuid tab_id = TangentTabId::GetOrCreate(contents);
  const bool same_held_tab =
      tab_id.is_valid() && tab_id == hold.tab_id && hold.packed != 0;
  // During a same-tab navigation, hold the previous page's strip color until
  // the new document completes its first visually non-empty paint (or finishes
  // loading) so transient blank/default pre-paint backgrounds never flash the
  // URL bar to black/default before the new page's real color arrives.
  if (!TangentContentEngine::IsCarrier(contents) && same_held_tab &&
      contents->IsLoading() &&
      !contents->CompletedFirstVisuallyNonEmptyPaint()) {
    return hold.packed;
  }
  std::optional<SkColor> tc;
  if (TangentContentEngine::IsCarrier(contents)) {
    tc = TangentContentEngine::CarrierStripColor(contents);
  } else if (!contents->GetLastCommittedURL().is_empty()) {
    const std::optional<SkColor> bg = contents->GetBackgroundColor();
    const std::optional<SkColor> theme = contents->GetThemeColor();
    const bool has_opaque_bg = bg && SkColorGetA(*bg) == 0xFF;
    const auto is_dark = [](SkColor c) {
      return (0.2126 * SkColorGetR(c) + 0.7152 * SkColorGetG(c) +
              0.0722 * SkColorGetB(c)) < 128.0;
    };
    const auto is_achromatic = [](SkColor c) {
      const int r = SkColorGetR(c);
      const int g = SkColorGetG(c);
      const int b = SkColorGetB(c);
      return (std::max({r, g, b}) - std::min({r, g, b})) <= 12;
    };
    const auto is_blink_default_bg = [](SkColor c) {
      const int r = SkColorGetR(c);
      const int g = SkColorGetG(c);
      const int b = SkColorGetB(c);
      return (r == 0x12 && g == 0x12 && b == 0x12) ||
             (r == 0xFF && g == 0xFF && b == 0xFF);
    };
    if (theme && has_opaque_bg) {
      // Prefer explicit non-default document backgrounds (e.g. YouTube dark
      // #0F0F0F) over stale achromatic theme-color greys (e.g. YouTube's
      // #212121) or opposite-polarity theme-colors, while letting Blink's
      // default #121212 dark canvas (e.g. x.com) yield to theme-color (#000000)
      // and honoring chromatic branded headers.
      if (is_dark(*theme) != is_dark(*bg)) {
        tc = bg;
      } else if (!is_blink_default_bg(*bg) && is_achromatic(*theme)) {
        tc = bg;
      } else {
        tc = theme;
      }
    } else if (has_opaque_bg) {
      tc = bg;
    } else {
      tc = theme;
    }
  }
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
  if (same_held_tab) {
    return hold.packed;
  }
  return 0;
}

void TangentTabsProjection::SyncSavedTabs() {
  // Phase-4 SetFavorite barrier: a workspace snapshot publication and the
  // BookmarkModel observer may both reach this method during the serialized
  // transaction. Coalesce both until the bridge releases the barrier, when
  // its one pending invalidation pushes the completed state.
  if (TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed()) {
    return;
  }
  if (!view_->gpui_handle_) {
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
  //     FAVORITES host, which SyncTabs pushes under the nil space id;
  //     whether such a row is loaded or active is derived in Rust from that
  //     list rather than resolved here.
  //  2. the committed space's folder depth-first and FLAT, folder rows
  //     included (`is_folder` + `depth` carry the tree given the push
  //     order). These rows are never favorites — the
  //     folders are disjoint by construction.
  SavedProjectionSources::SourceMap saved_sources;
  if (!view_->browser()->GetProfile()->IsOffTheRecord()) {
    saved_sources = GlobalSavedProjectionSources().Resolve();
  }
  std::vector<GpuiSavedTabInfo> saved;
  const std::string active_space = view_->ActiveSpaceIdString();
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
    // No host model is read here. Whether a row's bound tab is LIVE, and
    // whether it is the tab this window DISPLAYS, are both derived in Rust from
    // the pushed tab list and the pushed active id -- the same two facts that
    // already cross the wire for every other purpose. Deriving them here would
    // oblige this function to re-run whenever a TabStripModel changed and
    // SyncTabs to re-run whenever a BookmarkModel changed, which no call site
    // could express.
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
      if (row.split_layout) {
        info.split_layout =
            *row.split_layout == SavedSplitLayout::kStacked ? 2 : 1;
      }
      if (row.is_folder) {
        info.folder_open = bridge->IsFolderOpen(row.saved_id);
        // Folder rows carry no URL, favicon, favorite bit, or
        // materialization binding.
        saved.push_back(std::move(info));
        continue;
      }
      info.url = row.url.spec();
      // Same hi-res preference as the Today tabs: the controller's cached
      // per-host icon. Only the active space's Favorites may fall back
      // to the site's own icon after a local cache miss.
      if (view_->favicon_controller_) {
        info.favicon_png = view_->favicon_controller_->HiResFaviconPngFor(
            space_profile, row.url, /*contents=*/nullptr,
            space.theme_appearance == 0,
            row.is_favorite && space.id.value() == active_space);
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
            Browser* peek_host =
                TangentPresenterManager::GetInstance()->ResolvePeekHost(
                    peek->peek_host_incarnation);
            content::WebContents* peek_contents =
                peek_host
                    ? TangentTabId::FindInModel(
                          peek_host->tab_strip_model(),
                          base::Uuid::ParseLowercase(peek->peek_tab_id.value()))
                    : nullptr;
            if (peek_contents && peek_contents->IsBeingDestroyed()) {
              peek_contents = nullptr;
            }
            info.peek_is_loading =
                peek->phase == workspace::PeekPhase::kOpening ||
                (peek_contents && peek_contents->ShouldShowLoadingUI());
            if (peek_contents) {
              info.peek_favicon_png =
                  LiveFaviconPng(view_->favicon_controller_.get(),
                                 peek_contents,
                                 /*dark_background=*/space.theme_appearance == 0);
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
  SetSavedTabsGpuiMac(view_->gpui_handle_, saved);
}

void TangentTabsProjection::SyncPeeks() {
  if (!view_->gpui_handle_ || view_->viewport_id().empty()) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  std::optional<GpuiPeekInfo> projected;
  content::WebContents* projected_contents = nullptr;
  for (const workspace::PeekRecord& record : service->CatalogSnapshot().peeks) {
    const std::optional<workspace::PeekPlacement> placement =
        service->state().PlacementForPeek(record.anchor);
    if (!placement || placement->viewport_id.value() != view_->viewport_id()) {
      continue;
    }
    Browser* host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
        record.peek_host_incarnation);
    content::WebContents* contents = ResolveTabInHost(host, record.peek_tab_id);
    if (!contents) {
      continue;
    }
    const std::array<uint8_t, 16> anchor_bytes = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(record.anchor.anchor_tab_id.value()));
    const std::array<uint8_t, 16> peek_bytes = TangentTabId::ToBytes(
        base::Uuid::ParseLowercase(record.peek_tab_id.value()));
    if (record.phase == workspace::PeekPhase::kLive) {
      // A Live Peek is projected only against a verified attachment: the
      // presenter must hold exactly this record's contents.
      PeekOverlayPresenter* presenter = view_->AttachedPeekPresenter();
      const PeekAttachmentTarget* attached =
          presenter ? &presenter->target() : nullptr;
      if (!attached || attached->home != host ||
          attached->contents != contents ||
          attached->generation != record.generation ||
          attached->anchor_tab_id != anchor_bytes ||
          attached->peek_tab_id != peek_bytes) {
        continue;
      }
    }
    // An OPENING Peek projects with no attachment to verify — that is the
    // point: the card, its recede, and its growth animation all start on the
    // click, and GPUI paints a placeholder over the page area until the
    // attachment lands and flips the phase.
    GpuiPeekInfo info;
    info.is_opening = record.phase == workspace::PeekPhase::kOpening;
    info.generation = record.generation;
    info.anchor_tab_id = anchor_bytes;
    info.peek_tab_id = peek_bytes;
    info.profile_key = record.anchor.profile_key.value();
    info.title = base::UTF16ToUTF8(contents->GetTitle());
    info.url = TangentDisplayUrl(contents->GetVisibleURL());
    info.security_level = VisibleSecurityLevel(contents);
    if (info.title.empty()) {
      info.title = info.url;
    }
    info.is_loading = contents->ShouldShowLoadingUI();
    info.is_audible = contents->IsCurrentlyAudible();
    info.is_muted = contents->IsAudioMuted();
    // The Peek's OWN history, so its bar is the frame's real URL bar rather
    // than a lookalike that only knows how to show a URL.
    info.can_go_back = contents->GetController().CanGoBack();
    info.can_go_forward = contents->GetController().CanGoForward();
    // The Peek bar is the Peek page's cap, exactly as the window bar is the
    // displayed page's: same derivation, its own hold.
    info.strip_color_rgba = ResolveStripColor(contents, peek_strip_color_hold_);
    // Screen -> this window's coordinates. The record stores screen space
    // because that is the only frame the input event and every viewport agree
    // on; a Peek that parks and reattaches in a different window must grow
    // from the same physical place, not the same offset.
    const std::optional<gfx::Rect> origin_in_screen =
        PeekGrowthOriginFor(contents);
    if (origin_in_screen && view_->GetWidget()) {
      const gfx::Point window_origin =
          view_->GetWidget()->GetWindowBoundsInScreen().origin();
      info.origin =
          gfx::Rect(origin_in_screen->x() - window_origin.x(),
                    origin_in_screen->y() - window_origin.y(),
                    origin_in_screen->width(), origin_in_screen->height());
      // The link's own pixels for the card's first frame, held on the ANCHOR
      // contents by the click that opened this Peek. A Peek anchors on a
      // FAVORITE, and favorites live in the profile's favorites host, never in
      // this window's own strip -- the open intent resolved the anchor the same
      // way.
      content::WebContents* anchor_contents =
          ResolveTabInHost(service->FavoritesHostBrowser(view_->viewport_id()),
                           record.anchor.anchor_tab_id);
      const std::vector<uint8_t>* png =
          anchor_contents
              ? PeekClickSnapshotFor(anchor_contents, *origin_in_screen)
              : nullptr;
      if (png) {
        info.origin_snapshot_png = *png;
      } else if (record.phase == workspace::PeekPhase::kOpening) {
        VLOG(1) << "tangent-diag: peek link snapshot absent for generation "
                << record.generation << " (anchor "
                << (anchor_contents ? "resolved" : "unresolved") << ", origin "
                << origin_in_screen->ToString() << ")";
      }
    }
    // The snapshot reaches the Peek page LAYER too: GPUI paints it only while
    // the Peek is still Opening (nothing native exists yet); from the attach
    // on, the layer's own copy fades at GPUI's reported alpha over GPUI's
    // reported plate (the presentation report carries both; the plate is GPUI's
    // derivation from this snapshot and the page colour — nothing here decides
    // a colour). Pushed unconditionally: the presenter stores per-Peek facts
    // whether or not it is attached yet, and resets them on detach.
    if (PeekOverlayPresenter* layer_presenter =
            view_->transplant_controller_
                ? view_->transplant_controller_->peek_presenter()
                : nullptr) {
      layer_presenter->SetSnapshot(info.origin_snapshot_png);
    }
    const std::optional<workspace::SpaceRecord> space =
        service->FindSpace(view_->ActiveSpaceIdString());
    const bool dark_background = !space || space->theme_appearance == 0;
    info.favicon_png = LiveFaviconPng(view_->favicon_controller_.get(),
                                      contents, dark_background);
    CHECK(!projected.has_value());
    projected = std::move(info);
    projected_contents = contents;
  }
  if (view_->peek_page_security_observer_) {
    view_->peek_page_security_observer_->Watch(projected_contents);
  }
  peek_projection_.reset();
  if (projected) {
    peek_projection_ =
        PeekProjectionReceipt{projected->generation, projected->anchor_tab_id,
                              projected->peek_tab_id, projected->profile_key};
  }
  SetPeekGpuiMac(view_->gpui_handle_, projected);
}

}  // namespace tangent
