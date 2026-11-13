// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"

namespace tangent {

using browser_view_internal::CommittedDisplayContext;
using browser_view_internal::LiveFaviconPng;
using browser_view_internal::ResolveTabInHost;
using browser_view_internal::TangentDisplayUrl;
using browser_view_internal::VisibleSecurityLevel;

void TangentBrowserView::SetGpuiPageLayout(const GpuiPageLayout& layout) {
  if (tangent_layout_) {
    switch (tangent_layout_->SetPageLayout(layout)) {
      case TangentBrowserViewLayout::PageLayoutChange::kNone:
        return;
      // Only the panes moved (a divider drag step, a split ratio, a panel
      // docking): place them and nothing else. No full layout, Peek,
      // recede or sweep.
      case TangentBrowserViewLayout::PageLayoutChange::kPanes:
        tangent_layout_->PlacePanes();
        return;
      case TangentBrowserViewLayout::PageLayoutChange::kIsland:
        break;
    }
  }
  const gfx::Rect& bounds = layout.island;
  gpui_content_bounds_ = bounds;
  // Hide the traffic lights whenever no sidebar column exists to host them:
  // x == 0 is HTML5 fullscreen; x <= 8 covers the Cmd+S-collapsed and
  // auto-hidden sidebar, both of which reserve exactly the 8px frame edge
  // (tangent-ui WindowState::effective_sidebar_width). The report is ALWAYS
  // the flush island (sandwich compositing stage 1): the Peek recede is a
  // layer transform (TangentBrowserViewLayout::SetContentRecede), never a
  // different rect, so the threshold is exactly the frame edge again. The
  // former `+ 9` existed only for the snapped receded report (x = 17 with a
  // collapsed sidebar) and also re-introduced ledger A4's phantom
  // sidebar-resize zone — the resize-zone rule below reads the same flush
  // x, so a Peek can no longer publish an island-side handle that is not
  // there. The GPUI chrome moves the expand affordance inline into the top
  // bar's nav cluster while collapsed (top_bar.rs "sidebar-expand").
  SetTrafficLightsHiddenGpuiMac(gpui_handle_, bounds.x() <= 8);
  // Publish the sidebar-resize handle zone (12px straddling the island's
  // left edge, spanning the island's height) so the GPUI host view claims
  // presses on BOTH sides of the edge — island-side presses otherwise fall
  // through to the web view and the drag can never start. Cleared while the
  // sidebar is collapsed or auto-hidden (both reserve exactly the 8px frame
  // edge — no island-side handle to reach) and in fullscreen (x=0).
  gfx::Rect resize_zone;
  if (bounds.x() > 8) {
    resize_zone = gfx::Rect(bounds.x() - 6, bounds.y(), 12, bounds.height());
  }
  SetSidebarResizeZoneGpuiMac(gpui_handle_, resize_zone);
  UpdatePeekInputClaim();
  InvalidateLayout();
}

void TangentBrowserView::SetGpuiPeekPresentation(float recede,
                                                 SkColor scrim,
                                                 const gfx::Rect& presented,
                                                 float snapshot_alpha,
                                                 SkColor plate) {
  gpui_peek_presentation_ =
      PeekPresentationReceipt{recede, scrim, presented, snapshot_alpha, plate};
  // Apply, never interpret: GPUI owns
  // the clocks and reports per tick; each fact lands on exactly one native
  // layer effect. No relayout and no WebContents resize on this path — the
  // recede is a layer transform, the scrim a solid-colour layer, the
  // presented rect a scale-to-fill transform on the Peek page layer, the
  // snapshot alpha its snapshot layer's opacity, and the plate its
  // background colour. The layout re-applies all
  // of it whenever bounds settle (TangentBrowserViewLayout::Layout).
  if (tangent_layout_) {
    tangent_layout_->SetContentRecede(recede);
  }
  if (peek_scrim_) {
    peek_scrim_->SetScrimColor(scrim);
  }
  if (transplant_controller_) {
    if (PeekOverlayPresenter* presenter =
            transplant_controller_->peek_presenter()) {
      presenter->SetPresentation(presented, snapshot_alpha, plate);
    }
  }
}

void TangentBrowserView::SetGpuiPeekBounds(const gfx::Rect& bounds,
                                           int corner_radius) {
  if (bounds.IsEmpty()) {
    return;
  }
  gpui_peek_geometry_ = PeekGeometryReceipt{bounds, corner_radius};
  // The receipt is the live authority for where the Peek's page shows; a
  // store-only receipt froze the native view at attach-time geometry, so a
  // window resize or sidebar change moved GPUI's card and scrim hole while
  // the page stayed put.
  PeekOverlayPresenter* presenter = AttachedPeekPresenter();
  if (presenter && (presenter->bounds() != bounds ||
                    presenter->corner_radius() != corner_radius)) {
    presenter->SetBounds(presenter->target(), bounds, corner_radius);
    InvalidateLayout();
  }
  UpdatePeekInputClaim();
}

bool TangentBrowserView::PeekChromeClaimsPoint(const gfx::Point& point) const {
  const PeekOverlayPresenter* presenter = AttachedPeekPresenter();
  return presenter && gpui_content_bounds_.Contains(point) &&
         !presenter->bounds().Contains(point);
}

PeekOverlayPresenter* TangentBrowserView::AttachedPeekPresenter() const {
  PeekOverlayPresenter* presenter =
      transplant_controller_ ? transplant_controller_->peek_presenter()
                             : nullptr;
  return presenter && presenter->is_attached() ? presenter : nullptr;
}

void TangentBrowserView::UpdatePeekInputClaim() {
  if (!gpui_handle_) {
    return;
  }
  // The claim is the whole island: the scrim, the Peek bar and the margin
  // controls are GPUI paint over it. The Peek PAGE needs no hole — its
  // native layer sits above the overlay and AppKit hit-tests it first

  SetPeekInputClaimGpuiMac(gpui_handle_, AttachedPeekPresenter()
                                             ? gpui_content_bounds_
                                             : gfx::Rect());
}

void TangentBrowserView::OnPeekAttachmentChanged() {
  UpdatePeekInputClaim();
  SyncZoomToGpui();
  if (surfaces_controller_) {
    surfaces_controller_->Refresh();
  }
}

void TangentBrowserView::EnsureIslandLayerOrder() {
  // Two strata inside this view's child list, bottom to top:
  //   island content (contents_container, pane hosts, dock web views and
  //   dock scrims — their RELATIVE order is the dock presenter's business,
  //   ApplyRequiredZOrder, and is preserved untouched here)
  //   < the native Peek scrim.
  // The Peek PAGE is not a child here: it is a native layer above the GPUI
  // overlay (PeekNativeLayer, peek.md). Only the scrim moves, and only when it
  // is not already directly above the island's top (ReorderChildView is a no-op
  // then, so a settled tree costs nothing and never re-invalidates layout).
  std::optional<size_t> top;
  auto consider = [this, &top](views::View* view) {
    if (!view || view->parent() != this) {
      return;
    }
    const std::optional<size_t> index = GetIndexOf(view);
    if (index && (!top || *index > *top)) {
      top = index;
    }
  };
  consider(contents_container());
  if (transplant_controller_) {
    consider(transplant_controller_->pane_host_view(0));
    consider(transplant_controller_->pane_host_view(1));
  }
  if (devtools_dock_presenter_) {
    for (views::View* child : children()) {
      if (child != peek_scrim_.get() &&
          devtools_dock_presenter_->IsManagedView(child)) {
        consider(child);
      }
    }
  }
  if (!top || !peek_scrim_ || peek_scrim_->parent() != this) {
    return;
  }
  const std::optional<size_t> current = GetIndexOf(peek_scrim_);
  if (!current) {
    return;
  }
  // Moving a child from below the anchor shifts the anchor down by one, so
  // the target is the anchor's index itself; from above, it is anchor + 1.
  ReorderChildView(peek_scrim_, *current < *top ? *top : *top + 1);
}

content::WebContents* TangentBrowserView::EffectiveActiveWebContents() {
  const DisplayContext context = CommittedDisplayContext(
      BrowserForInterface(browser()), viewport_id_, ActiveSpaceIdString());
  if (!context.viewport_id.empty()) {
    return context.contents;
  }
  return GetActiveWebContents();
}

std::optional<TangentBrowserView::AttachedPeek>
TangentBrowserView::AttachedPeekPage() const {
  // Authority first: the Live Peek WorkspaceState places in this viewport,
  // never a page found by focus or by scanning hosts.
  const workspace::PeekRecord* record =
      TangentWorkspaceService::GetInstance()->state().LivePeekPlacedIn(
          workspace::ViewportId(viewport_id_));
  if (!record) {
    return std::nullopt;
  }
  Browser* host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
      record->peek_host_incarnation);
  content::WebContents* contents =
      host ? ResolveTabInHost(host, record->peek_tab_id) : nullptr;
  if (!contents || contents->IsBeingDestroyed()) {
    return std::nullopt;
  }
  // Checked effect: the native presenter shows exactly this Peek. While it
  // does not (attach in flight or failed) the user sees the anchor, and page
  // commands stay with the anchor.
  PeekOverlayPresenter* presenter = AttachedPeekPresenter();
  if (!presenter) {
    return std::nullopt;
  }
  const PeekAttachmentTarget& attached = presenter->target();
  if (attached.generation != record->generation || attached.home != host ||
      attached.contents != contents ||
      TangentTabId::FromBytes(attached.anchor_tab_id).AsLowercaseString() !=
          record->anchor.anchor_tab_id.value() ||
      TangentTabId::FromBytes(attached.peek_tab_id).AsLowercaseString() !=
          record->peek_tab_id.value()) {
    return std::nullopt;
  }
  return AttachedPeek{record->target(), host, contents};
}

// static
TangentBrowserView* TangentBrowserView::ForBrowser(
    const BrowserWindowInterface* browser) {
  return browser ? views::AsViewClass<TangentBrowserView>(
                       BrowserView::GetBrowserViewForBrowser(browser))
                 : nullptr;
}

// static
TangentBrowserView* TangentBrowserView::ShowingPeekHost(Browser* peek_host) {
  const std::optional<TangentPresenterManager::PeekHostBinding> binding =
      TangentPresenterManager::GetInstance()->PeekHostFor(peek_host);
  if (!binding) {
    return nullptr;
  }
  const workspace::WorkspaceState& state =
      TangentWorkspaceService::GetInstance()->state();
  const workspace::PeekRecord* record = state.FindPeek(binding->anchor);
  const std::optional<workspace::PeekPlacement> placement =
      record && record->generation == binding->generation
          ? state.PlacementForPeek(record->anchor)
          : std::nullopt;
  Browser* viewport =
      placement ? DisplayContextRegistry::GetInstance()->ViewportBrowserById(
                      placement->viewport_id.value())
                : nullptr;
  TangentBrowserView* viewport_view = ForBrowser(viewport);
  const std::optional<AttachedPeek> attached =
      viewport_view ? viewport_view->AttachedPeekPage() : std::nullopt;
  return attached && attached->host == peek_host ? viewport_view : nullptr;
}

content::WebContents* TangentBrowserView::EffectivePageWebContents() {
  if (const std::optional<AttachedPeek> peek = AttachedPeekPage()) {
    return peek->contents;
  }
  return EffectiveActiveWebContents();
}

Browser* TangentBrowserView::EffectiveCommandBrowser() {
  const DisplayContext context = CommittedDisplayContext(
      BrowserForInterface(browser()), viewport_id_, ActiveSpaceIdString());
  // Tab/page commands act on the Browser whose TabStripModel physically holds
  // the displayed contents: the committed space host normally, the profile's
  // FAVORITES host for a displayed favorite — the space host's active tab is
  // stale by construction while a favorite is displayed.
  if (context.contents_host && !context.contents_host->IsDeleteScheduled() &&
      !context.contents_host->capabilities()->IsAttemptingToCloseBrowser()) {
    return context.contents_host;
  }
  if (context.owner_browser && !context.owner_browser->IsDeleteScheduled() &&
      !context.owner_browser->capabilities()->IsAttemptingToCloseBrowser() &&
      !TangentWorkspaceService::GetInstance()->DisplayedTabIsFavorite(
          viewport_id_)) {
    // Landing/empty committed space: the space host still fields the
    // command. A favorite display never falls back to the space host.
    return context.owner_browser;
  }
  if (!context.viewport_id.empty()) {
    // A registered viewport with no committed/agreeing presentation fails
    // closed: tab/page commands must never fall back to the shell profile.
    return nullptr;
  }
  return BrowserForInterface(browser());
}

void TangentBrowserView::ReconcileCommittedPresentationFromHost() {
  if (!gpui_handle_ || !transplant_controller_ || viewport_id_.empty()) {
    return;
  }
  // The coordinator queue serializes this against in-flight selections; a
  // pending selection reports kSkippedPendingSelection and its own commit
  // performs the correct attachment.
  TangentWorkspaceService::GetInstance()->RefreshPresentation(
      viewport_id_, base::BindOnce(&TangentBrowserView::OnPresentationRefreshed,
                                   weak_factory_.GetWeakPtr()));
}

void TangentBrowserView::OnPresentationRefreshed(
    workspace::RefreshOutcome outcome) {
  if (browser()->IsDeleteScheduled() ||
      browser()->capabilities()->IsAttemptingToCloseBrowser() ||
      !TangentWorkspaceService::GetInstance()->state().FindViewport(
          workspace::ViewportId(viewport_id_))) {
    return;
  }
  if (outcome == workspace::RefreshOutcome::kSkippedPendingSelection) {
    return;
  }
  if (outcome == workspace::RefreshOutcome::kPresentationFailed) {
    LOG(ERROR) << "Tangent: presentation refresh failed for viewport "
               << viewport_id_;
  }
  // A refresh that changed the displayed presentation already published it;
  // one that only re-asserted the native attachment changed no logical state
  // and published nothing. Either way, re-run this viewport's projections
  // against the (possibly re-attached) committed presentation. The display
  // context needs no push: it derives commitment and attachment agreement on
  // every query (plan 3.1).
  UpdateSpaceEmptyState();
  RebindExtensionActionsToDisplayedProfile();
  SyncTabsToGpui();
  SyncPeeksToGpui();
  SyncSavedTabsToGpui();
}

void TangentBrowserView::ScheduleHostViewportPresentationReconcile() {
  if (!headless_home_browser_) {
    return;
  }
  // Defer out of the host model's mutation. Move-to-window removes then
  // inserts, so synchronously detaching here can observe a WebContents with
  // no owner between those phases; AddToNewSplit reorders tabs mid-callback.
  // One task later ownership and the final active selection are stable (and
  // bursts coalesce into harmless no-ops).
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> home_view) {
            if (!home_view || !home_view->headless_home_browser_) {
              return;
            }
            Browser* home = BrowserForInterface(home_view->browser());
            for (const DisplayContext& viewport :
                 DisplayContextRegistry::GetInstance()->All()) {
              TangentBrowserView* candidate =
                  ForBrowser(viewport.viewport_browser);
              if (!candidate || candidate == home_view.get() ||
                  !candidate->gpui_handle_ ||
                  !candidate->transplant_controller_) {
                continue;
              }
              // Refresh only viewports whose COMMITTED presentation is this
              // exact host — or, when this host is a per-profile FAVORITES
              // host, viewports whose DISPLAYED favorite instance lives in it
              // (a favorite display never routes through the committed host).
              // The service's refresh op skips viewports with a pending
              // selection (the commit attaches the right contents).
              TangentWorkspaceService* service =
                  TangentWorkspaceService::GetInstance();
              bool affects_candidate = service->CommittedSpaceBrowser(
                                           candidate->viewport_id_) == home;
              if (!affects_candidate &&
                  GetInternalBrowserRole(home->GetSessionID().id()) ==
                      InternalBrowserRole::kFavoritesHost &&
                  service->DisplayedTabIsFavorite(candidate->viewport_id_)) {
                content::WebContents* displayed =
                    service->DisplayedContents(candidate->viewport_id_);
                affects_candidate =
                    displayed && home->tab_strip_model()->GetIndexOfWebContents(
                                     displayed) != TabStripModel::kNoTab;
              }
              if (!affects_candidate) {
                continue;
              }
              candidate->ReconcileCommittedPresentationFromHost();
            }
          },
          weak_factory_.GetWeakPtr()));
}

void TangentBrowserView::OnTransplantLost() {
  // Called mid WebContents/Browser teardown: defer one task so the strip and
  // views settle first (same discipline as OnTabStripModelChanged's deferred
  // reconcile). Recovery is a plain committed-presentation refresh: the
  // backend re-derives the host's current active contents, or detaches into
  // Landing when none survives.
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<TangentBrowserView> self) {
                       if (!self) {
                         return;
                       }
                       self->ReconcileCommittedPresentationFromHost();
                       self->SyncSpaceWindowStateToGpui();
                     },
                     weak_factory_.GetWeakPtr()));
}

// ---- Internal space-host browsers (tab-model.md: non-presentable) ---------
// A hidden space-host Browser must never be ordered into the window server
// or become key: under a tiling WM (AeroSpace) every listed window is
// managed, so an "off-screen" window is tiled straight back on-screen and
// focused. Rather than chase every Chromium entry point that can show or
// activate a BrowserWindow after creation (Navigate's ScopedBrowserShower,
// Browser::ActivateContents on renderer window.focus(), AppController's
// ActivateBrowser on app reactivation, tab restore), the window object itself
// refuses. VLOG(1) records who tried, with a stack for the live trace.

void TangentBrowserView::Show() {
  if (headless_home_browser_) {
    VLOG(1) << "tangent: suppressed Show() on headless home browser\n"
            << base::debug::StackTrace();
    return;
  }
  BrowserView::Show();
}

void TangentBrowserView::ShowInactive() {
  if (headless_home_browser_) {
    VLOG(1) << "tangent: suppressed ShowInactive() on headless home browser\n"
            << base::debug::StackTrace();
    return;
  }
  BrowserView::ShowInactive();
}

void TangentBrowserView::Activate() {
  if (headless_home_browser_) {
    VLOG(1) << "tangent: suppressed Activate() on headless home browser\n"
            << base::debug::StackTrace();
    return;
  }
  BrowserView::Activate();
}

bool TangentBrowserView::CanActivate() const {
  // Belt-and-braces below the Show/Activate no-ops: WidgetDelegate
  // activatability feeds NativeWidgetMacNSWindow's canBecomeKeyWindow, so
  // even a widget-level Show could never hand this window key status.
  if (headless_home_browser_) {
    return false;
  }
  return BrowserView::CanActivate();
}

void TangentBrowserView::SyncContentFrameCapture() {
  // The captured page is a projection: the viewport's displayed contents
  // while a glass overlay is up over a content island, nothing otherwise.
  // It follows the workspace's presentation, never a tab strip: in the host
  // model the viewport shell's strip holds no tabs, so a capture re-targeted
  // only on its active-tab change would keep streaming the previous page over
  // the island after a switch (Manage Extensions under the site menu). Landing,
  // RemoteActive, an unverified attachment and draft mode own no page to
  // sample; the blur samples the empty-state frost.
  content::WebContents* target =
      overlay_glass_visible_ && !space_draft_generation_ &&
              ProjectCommittedSurface() == CommittedSurface::kContent
          ? EffectiveActiveWebContents()
          : nullptr;
  if (!target) {
    StopContentFrameCapture();
    WindowSetContentFrameGpuiMac(gpui_handle_, nullptr, gfx::RectF(),
                                 gfx::Rect());
    return;
  }
  // Geometry pushes re-run this with the same target: a running capture of
  // it is left alone, since Start() rebuilds the capturer and drops the frame

  if (content_frame_capturer_ && content_frame_capturer_->target() == target) {
    return;
  }
  if (!content_frame_capturer_) {
    // Mojo delivery may be queued while teardown begins. A weak receiver makes
    // the callback's lifetime explicit instead of relying on member destruction
    // order to justify an Unretained view pointer.
    content_frame_capturer_ = std::make_unique<TangentContentFrameCapturer>(
        base::BindRepeating(&TangentBrowserView::OnContentFrameCaptured,
                            weak_factory_.GetWeakPtr()));
  }
  content_frame_capturer_->Start(target);
}

void TangentBrowserView::StopContentFrameCapture() {
  if (content_frame_capturer_) {
    content_frame_capturer_->Stop();
  }
}

void TangentBrowserView::OnContentFrameCaptured(
    IOSurfaceRef io_surface,
    const gfx::RectF& page_in_screen,
    const gfx::Rect& content_rect) {
  // This view spans the window, so its screen origin maps screen DIPs to the
  // window's top-down points, the space GPUI paints in.
  gfx::RectF page_in_window = page_in_screen;
  page_in_window.Offset(-gfx::Vector2dF(GetBoundsInScreen().OffsetFromOrigin()));
  WindowSetContentFrameGpuiMac(gpui_handle_, io_surface, page_in_window,
                               content_rect);
}

void TangentBrowserView::OnChromeKeyboard(bool held) {
  WindowSetChromeKeyboardGpuiMac(gpui_handle_, held);
}

void TangentBrowserView::FocusDisplayedPage() {
  if (content::WebContents* active_contents = EffectiveActiveWebContents()) {
    active_contents->Focus();
  }
}

void TangentBrowserView::OnGpuiEvent(const std::string& event_json) {
  const GpuiEventRouteResult result = ParseAndRouteGpuiEvent(event_json, this);
  if (result != GpuiEventRouteResult::kDispatched) {
    VLOG(1) << "TangentBrowserView: rejected GPUI event result="
            << static_cast<int>(result) << " bytes=" << event_json.size();
  }
}

void TangentBrowserView::SyncRemoteActiveOverlay() {
  if (!gpui_handle_ || viewport_id_.empty()) {
    return;
  }
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::ViewportRecord *viewport =
      service->state().FindViewport(workspace::ViewportId(viewport_id_));
  const workspace::DisplayedTab *remote =
      service->state().RemoteActiveTab(workspace::ViewportId(viewport_id_));
  if (!remote) {
    ClearGhostMode();
    return;
  }

  const std::optional<workspace::SpaceRecord> committed_space =
      service->FindSpace(viewport->committed_space_id->value());
  if (!committed_space) {
    ClearGhostMode();
    return;
  }

  Browser *owner = remote->is_favorite
                       ? service->FavoritesHostBrowser(viewport_id_)
                       : service->CommittedSpaceBrowser(viewport_id_);
  content::WebContents *contents =
      owner ? TangentTabId::FindInModel(
                  owner->tab_strip_model(),
                  base::Uuid::ParseLowercase(remote->tab_id.value()))
            : nullptr;
  std::string title =
      contents ? base::UTF16ToUTF8(contents->GetTitle()) : std::string();
  if (title.empty()) {
    title = "This tab";
  }
  std::vector<uint8_t> favicon_png;
  if (contents && favicon_controller_) {
    favicon_png = LiveFaviconPng(
        favicon_controller_.get(), contents,
        /*dark_background=*/committed_space->theme_appearance == 0);
  }
  ghost_active_ = true;
  WindowSetRemoteActiveGpuiMac(gpui_handle_,
                               committed_space->profile_key.value(),
                               remote->tab_id.value(), title, favicon_png);
  // The ghost's bring-back button lives in the (otherwise empty) content
  // region. Its input rides the views tree, NOT AppKit interception: with
  // the tab detached there is no web-content NSView to swallow events, and
  // OnMouseEvent/OnMouseMoved forward content-region events while
  // ghost_active_. Drop contents_container out of hit-testing so moves
  // (which never bubble off children) target this view directly — that is
  // what makes the button's hover state work too.
  if (contents_container()) {
    contents_container()->SetCanProcessEventsWithinSubtree(false);
  }
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::ClearGhostMode() {
  if (!ghost_active_) {
    return;
  }
  ghost_active_ = false;
  WindowClearGhostGpuiMac(gpui_handle_);
  if (contents_container()) {
    contents_container()->SetCanProcessEventsWithinSubtree(true);
  }
  UpdateGpuiMouseIntercept();
}

void TangentBrowserView::UpdateSpaceEmptyState() {
  // Presentation commits and refreshes only report the new authority facts.
  // The dock coordinator consumes them on a posted UI task, after any GPUI
  // dispatch and workspace transaction has unwound.
  TangentDevToolsDockCoordinator::GetInstance()->RequestRefresh();
  // Every surface and draft change below re-targets (or stops) the glass
  // overlay's page capture.
  SyncContentFrameCapture();
  if (!gpui_handle_) {
    return;
  }
  // Every presentation below takes the page out of ContentsWebView; only
  // content keeps its opaque background behind the island.
  const auto clear_contents_web = [this](bool background_visible) {
    if (ContentsWebView* contents_web =
            multi_contents_view()->GetActiveContentsView()) {
      contents_web->SetBackgroundVisible(background_visible);
      contents_web->SetWebContents(nullptr);
    }
  };

  // A Space draft is an ephemeral GPUI mode, not a workspace presentation.
  // Hide (but do not detach) the committed native panes so its claims,
  // attachment receipt, and WorkspaceState remain unchanged. Mirroring
  // Landing's transparent ContentsWebView/backdrop treatment prevents the
  // previous page from painting while preserving desktop showthrough.
  const bool draft_open = space_draft_generation_.has_value();
  if (transplant_controller_) {
    for (int pane = 0; pane < 2; ++pane) {
      if (views::View* host = transplant_controller_->pane_host_view(pane)) {
        host->SetVisible(!draft_open);
      }
    }
  }
  if (draft_open) {
    clear_contents_web(/*background_visible=*/false);
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
    return;
  }

  // RemoteActive already owns an empty native island. Restore its non-Landing
  // GPUI projection after a draft without asking the workspace coordinator to
  // change or re-attach anything.
  if (ghost_active_) {
    clear_contents_web(/*background_visible=*/false);
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
    return;
  }

  // A projection of committed facts only. Landing and RemoteActive commit
  // after the presentation backend's verified detach (or as an unverified
  // presentation, projected below as content); this method never changes
  // the native attachment, which has one writer.
  const CommittedSurface surface = ProjectCommittedSurface();
  if ((surface == CommittedSurface::kLanding ||
       surface == CommittedSurface::kRemoteActive) &&
      transplant_controller_ && transplant_controller_->has_transplant()) {
    // The committed Landing/RemoteActive was verified detached; native panes
    // here mean another writer attached them. Loud, never repaired here.
    LOG(DFATAL) << "tangent: native panes attached under a committed "
                   "pane-less surface viewport="
                << viewport_id_;
  }
  if (surface == CommittedSurface::kLanding) {
    empty_state_ = true;
    clear_contents_web(/*background_visible=*/false);
    {
      base::Time::Exploded exploded;
      base::Time::Now().LocalExplode(&exploded);
      SetLocalHourGpuiMac(gpui_handle_, static_cast<uint8_t>(exploded.hour));
    }
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
    return;
  }

  // RemoteActive owns no native pane. Its GPUI overlay sits on the same
  // transparent island as Landing, but it is not the Landing presentation.
  if (surface == CommittedSurface::kRemoteActive) {
    empty_state_ = false;
    clear_contents_web(/*background_visible=*/false);
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
    return;
  }

  // Content and an unverified content effect keep the opaque safety layer
  // behind the island. The latter is a degraded receipt failure that the
  // serialized refresh path will resolve or fail closed; it is never derived
  // from some other viewport's host occupancy.
  clear_contents_web(/*background_visible=*/true);
  WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
  empty_state_ = false;
}

TangentBrowserView::CommittedSurface
TangentBrowserView::ProjectCommittedSurfaceForTesting() const {
  CHECK_IS_TEST();
  return ProjectCommittedSurface();
}

TangentBrowserView::CommittedSurface
TangentBrowserView::ProjectCommittedSurface() const {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const workspace::ViewportRecord* viewport =
      service->state().FindViewport(workspace::ViewportId(viewport_id_));
  if (viewport && viewport->native_presentation_verification ==
                      workspace::NativePresentationVerification::kUnverified) {
    return CommittedSurface::kAttachmentUnverified;
  }
  if (!viewport || !viewport->committed_space_id) {
    return CommittedSurface::kLanding;
  }
  if (!viewport->displayed) {
    return service->state().RemoteActiveTab(viewport->id)
               ? CommittedSurface::kRemoteActive
               : CommittedSurface::kLanding;
  }
  if (!transplant_controller_) {
    return CommittedSurface::kAttachmentUnverified;
  }
  if (std::holds_alternative<workspace::DisplayedTab>(*viewport->displayed)) {
    content::WebContents* expected = service->DisplayedContents(viewport_id_);
    return expected && transplant_controller_->pane_count() == 1 &&
                   transplant_controller_->pane_contents(0) == expected &&
                   transplant_controller_->pane_is_attached(0)
               ? CommittedSurface::kContent
               : CommittedSurface::kAttachmentUnverified;
  }
  const std::optional<std::array<content::WebContents*, 2>> expected =
      service->DisplayedSplitContents(viewport_id_);
  if (!expected) {
    return CommittedSurface::kAttachmentUnverified;
  }
  return transplant_controller_->pane_count() == 2 &&
                 transplant_controller_->pane_contents(0) == (*expected)[0] &&
                 transplant_controller_->pane_contents(1) == (*expected)[1] &&
                 transplant_controller_->pane_is_attached(0) &&
                 transplant_controller_->pane_is_attached(1)
             ? CommittedSurface::kContent
             : CommittedSurface::kAttachmentUnverified;
}

void TangentBrowserView::SyncPeeksToGpui() {
  if (!gpui_handle_ || viewport_id_.empty()) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  std::optional<GpuiPeekInfo> projected;
  content::WebContents* projected_contents = nullptr;
  for (const workspace::PeekRecord& record :
       service->CatalogSnapshot().peeks) {
    const std::optional<workspace::PeekPlacement> placement =
        service->state().PlacementForPeek(record.anchor);
    if (!placement || placement->viewport_id.value() != viewport_id_) {
      continue;
    }
    Browser* host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
        record.peek_host_incarnation);
    content::WebContents* contents =
        ResolveTabInHost(host, record.peek_tab_id);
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
      PeekOverlayPresenter* presenter = AttachedPeekPresenter();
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
    // point: the card, its recede, and its growth
    // animation all start on the click, and GPUI paints a placeholder over
    // the page area until the attachment lands and flips the phase.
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
    info.is_loading = contents->IsLoading();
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
    if (origin_in_screen && GetWidget()) {
      const gfx::Point window_origin =
          GetWidget()->GetWindowBoundsInScreen().origin();
      info.origin = gfx::Rect(origin_in_screen->x() - window_origin.x(),
                              origin_in_screen->y() - window_origin.y(),
                              origin_in_screen->width(),
                              origin_in_screen->height());
      // The link's own pixels for the card's first frame,
      // held on the ANCHOR contents by the click that opened this Peek. A
      // Peek anchors on a FAVORITE, and favorites live in the profile's
      // favorites host (favorites-host spec), never in this window's own
      // strip -- the open intent resolved the anchor the same way.
      content::WebContents* anchor_contents = ResolveTabInHost(
          service->FavoritesHostBrowser(viewport_id_),
          record.anchor.anchor_tab_id);
      const std::vector<uint8_t>* png =
          anchor_contents ? PeekClickSnapshotFor(anchor_contents,
                                                 *origin_in_screen)
                          : nullptr;
      if (png) {
        info.origin_snapshot_png = *png;
      } else if (record.phase == workspace::PeekPhase::kOpening) {
        VLOG(1) << "tangent-diag: peek link snapshot absent for generation "
                << record.generation << " (anchor "
                << (anchor_contents ? "resolved" : "unresolved")
                << ", origin " << origin_in_screen->ToString() << ")";
      }
    }
    // The snapshot reaches the Peek page LAYER too: GPUI
    // paints it only while the Peek is still Opening (nothing native exists
    // yet); from the attach on, the layer's own copy fades at GPUI's
    // reported alpha over GPUI's reported plate.
    // Pushed unconditionally: the presenter stores per-Peek facts whether or
    // not it is attached yet, and resets them on detach.
    if (PeekOverlayPresenter* layer_presenter =
            transplant_controller_ ? transplant_controller_->peek_presenter()
                                   : nullptr) {
      layer_presenter->SetSnapshot(info.origin_snapshot_png);
    }
    const std::optional<workspace::SpaceRecord> space =
        service->FindSpace(ActiveSpaceIdString());
    const bool dark_background = !space || space->theme_appearance == 0;
    info.favicon_png =
        LiveFaviconPng(favicon_controller_.get(), contents, dark_background);
    CHECK(!projected.has_value());
    projected = std::move(info);
    projected_contents = contents;
  }
  if (peek_page_security_observer_) {
    peek_page_security_observer_->Watch(projected_contents);
  }
  gpui_peek_projection_.reset();
  if (projected) {
    gpui_peek_projection_ = PeekProjectionReceipt{
        projected->generation, projected->anchor_tab_id,
        projected->peek_tab_id, projected->profile_key};
  }
  SetPeekGpuiMac(gpui_handle_, projected);
}

void TangentBrowserView::StartFrameClock() {
  const int64_t display_id =
      GetWidget() ? display::Screen::Get()
                        ->GetDisplayNearestWindow(GetWidget()->GetNativeWindow())
                        .id()
                  : display::kInvalidDisplayId;
  if (display_id != display::kInvalidDisplayId &&
      display_id == display_link_display_id_ && vsync_callback_) {
    return;
  }
  vsync_callback_.reset();
  display_link_.reset();
  display_link_display_id_ = display_id;
  const char* clock_override = getenv("TANGENT_FRAME_CLOCK");
  const bool force_timer =
      clock_override && std::string_view(clock_override) == "timer";
  if (display_id != display::kInvalidDisplayId && !force_timer) {
    display_link_ = ui::DisplayLinkMac::GetForDisplay(display_id);
  }
  if (display_link_) {
    // The callback is delivered on THIS thread (VSyncCallbackMac posts from
    // the display-link thread to the registering sequence), once per vsync
    // of the window's own display, for as long as the callback object lives.
    vsync_callback_ = display_link_->RegisterCallback(base::BindRepeating(
        [](base::WeakPtr<TangentBrowserView> self, ui::VSyncParamsMac params) {
          if (self) {
            self->OnVSync(params);
          }
        },
        weak_factory_.GetWeakPtr()));
  }
  if (vsync_callback_) {
    frame_timer_.Stop();
    VLOG(1) << "TangentBrowserView: frame clock = display link, display "
            << display_id << " interval "
            << display_link_->GetRefreshInterval().InMicroseconds() << "us";
  } else if (!frame_timer_.IsRunning()) {
    LOG(WARNING) << "TangentBrowserView: no display link for display "
                 << display_id << "; frame clock = 120Hz timer";
    frame_timer_.Start(FROM_HERE, base::Hertz(120), this,
                       &TangentBrowserView::OnFrameTick);
  }
}

void TangentBrowserView::OnVSync(ui::VSyncParamsMac params) {
  const base::TimeTicks now = base::TimeTicks::Now();
  base::TimeDelta interval = params.callback_times_valid
                                 ? params.callback_interval
                                 : (display_link_ ? display_link_->GetRefreshInterval()
                                                  : base::Hertz(120));
  if (interval <= base::TimeDelta()) {
    interval = base::Hertz(120);
  }
  // One frame per backlog (see last_vsync_frame_).
  if (!last_vsync_frame_.is_null() && now - last_vsync_frame_ < interval / 2) {
    return;
  }
  last_vsync_frame_ = now;
  OnFrameTick();
}

void TangentBrowserView::OnFrameTick() {
  // Follow the window's display: re-resolve it about once a second (cheap;
  // a display change mid-animation costs at most that long of the old
  // cadence) and re-arm the clock when it moved.
  if (++ticks_since_display_check_ >= 120) {
    ticks_since_display_check_ = 0;
    StartFrameClock();
  }
  if (gpui_handle_) {
    // HTML5 fullscreen: drive GPUI's chrome-hide off the EFFECTIVE active
    // tab's fullscreen state (own tab, or the transplanted foreign tab).
    // Polling here (a cheap bool) avoids intercepting the Browser fullscreen
    // delegate / FullscreenController state machine.
    content::WebContents* active = EffectivePageWebContents();
    bool fs = active && active->IsFullscreen();
    if (fs != last_fullscreen_) {
      last_fullscreen_ = fs;
      WindowSetFullscreenGpuiMac(gpui_handle_, fs);
    }
    // DidStart/DidStop on the displayed-contents observer preserves fast load
    // edges. Keep a cheap sample as a lifecycle-safe fallback, but project the
    // scalar directly instead of reserializing every space-host tab row.
    content::WebContents* loading_contents =
        displayed_loading_observer_
            ? displayed_loading_observer_->web_contents()
            : nullptr;
    bool loading = loading_contents && loading_contents->IsLoading();
    if (loading != last_loading_) {
      OnDisplayedLoadingChanged(loading, false);
    }
    if (!FrameTickGpuiMac(gpui_handle_)) {
      // The GPUI window is dead (a draw panicked and gpui dropped it).
      // Stop burning ticks on it; the log carries the Rust backtrace.
      LOG(ERROR) << "TangentBrowserView: GPUI window reported dead; "
                    "stopping frame clock";
      frame_timer_.Stop();
      vsync_callback_.reset();
      display_link_.reset();
    }
    // ONE commit per tick: everything this tick wrote into
    // Core Animation's implicit transaction — the Peek page layer's geometry
    // and plate, the island recede transform (from GPUI's presentation
    // report during the render above) AND the overlay's Metal drawable (its
    // CAMetalLayer presents with the transaction) — goes to the render
    // server now, together, instead of whenever the run loop next idles.
    FlushCoreAnimationGpuiMac();
  }
}

}  // namespace tangent
