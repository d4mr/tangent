// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/tabs/tab_targets.h"

#include "base/check_is_test.h"
#include "base/command_line.h"
#include "base/task/single_thread_task_runner.h"
#include "base/time/time.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/exclusive_access/exclusive_access_manager.h"
#include "components/viz/common/frame_sinks/copy_output_result.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/common/content_switches.h"
#include "content/public/common/url_constants.h"
#include "tangent/browser/tabs/fullscreen_routing.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"
#include "tangent/browser/ui/views/tangent_extensions_controller.h"
#include "tangent/browser/ui/views/tangent_frame_clock.h"
#include "tangent/browser/ui/views/tangent_frame_monitor.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/views/controls/webview/webview.h"

namespace tangent {

using browser_view_internal::CommittedDisplayContext;
using browser_view_internal::LiveFaviconPng;
using browser_view_internal::ResolveTabInHost;
using browser_view_internal::TabTargetForContents;
using browser_view_internal::TangentDisplayUrl;
using browser_view_internal::VisibleSecurityLevel;

// static
bool TangentBrowserView::IsSecantOwnedPage(content::WebContents* contents) {
  if (!contents) {
    return false;
  }
  const GURL& url = contents->GetVisibleURL();
  if (SavedDataPage::Find(url.spec()) ||
      url.spec() == "about:blank#tangent-settings" ||
      url.spec() == "about:blank#tangent-extensions" ||
      url.spec() == "about:blank#tangent-surfaces" ||
      url.spec() == "about:blank#tangent-dev") {
    return true;
  }
  return url.SchemeIs(content::kChromeUIScheme) &&
         (url.host() == "settings" || url.host() == "extensions") &&
         (url.path().empty() || url.path() == "/") &&
         !url.has_query() && !url.has_ref();
}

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
  gpui_corner_radius_ = layout.corner_radius;
  // Occlude the native traffic lights behind the sliding island's left edge as
  // the sidebar collapses or expands, hiding them once completely covered: x ==
  // 0 is HTML5 fullscreen; x <= 8 covers the Cmd+S-collapsed and auto-hidden
  // sidebar, both of which reserve exactly the 8px frame edge (tangent-ui
  // WindowState::effective_sidebar_width). The report is ALWAYS the flush
  // island: the Peek recede is a layer transform
  // (TangentBrowserViewLayout::SetContentRecede), never a different rect, so
  // the threshold is exactly the frame edge. The resize-zone rule below reads
  // the same flush x, so a Peek never publishes an island-side handle that is
  // not there. The GPUI chrome moves the expand affordance inline into the top
  // bar's nav cluster while collapsed (top_bar.rs "sidebar-expand").
  SetTrafficLightsClipGpuiMac(gpui_handle_, bounds.x());
  // During an active sidebar drag, clip the compositor layer at the live
  // divider x (120fps, zero stale-anchor double-shift) and schedule a single
  // backpressured, paced live reflow (~60Hz max) off the drag tick.
  if (sidebar_resizing_) {
    SetIslandClipGpuiMac(gpui_handle_, bounds, layout.corner_radius);
    MaybeScheduleLiveSidebarResize();
    return;
  }
  SetIslandClipGpuiMac(gpui_handle_, bounds, layout.corner_radius);
  gfx::Rect resize_zone;
  if (bounds.x() > 8) {
    resize_zone = gfx::Rect(bounds.x() - 6, bounds.y(), 12, bounds.height());
  }
  SetSidebarResizeZoneGpuiMac(gpui_handle_, resize_zone);
  peek_presentation_->UpdateInputClaim();
  InvalidateLayout();
}

PeekOverlayPresenter* TangentBrowserView::AttachedPeekPresenter() const {
  PeekOverlayPresenter* presenter =
      transplant_controller_ ? transplant_controller_->peek_presenter()
                             : nullptr;
  return presenter && presenter->is_attached() ? presenter : nullptr;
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
    for (int i = 0; i < TransplantController::kMaxPanes; ++i) {
      consider(transplant_controller_->pane_host_view(i));
    }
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
      BrowserForInterface(browser()), viewport_id(), ActiveSpaceIdString());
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
          workspace::ViewportId(viewport_id()));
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

content::WebContents* FullscreenPageForWindow(BrowserWindowInterface* window,
                                              content::WebContents* stock) {
  if (IsInternalBrowser(window)) {
    return nullptr;
  }
  auto* view = TangentBrowserView::ForBrowser(window);
  return view && !view->viewport_id().empty() ? view->EffectivePageWebContents()
                                               : stock;
}

namespace {

BrowserWindowInterface* FullscreenPresenter(BrowserWindowInterface* owner,
                                            const content::WebContents* page) {
  if (!page || !IsInternalBrowser(owner)) {
    return nullptr;
  }
  // Resolve the exact page even when two windows share a space. Chromium
  // separately checks the window's eligible page before allowing entry.
  auto target = PresentationTarget::ForPage(const_cast<content::WebContents*>(page));
  BrowserWindowInterface* window = target.window();
  if (!window && GetInternalBrowserRole(owner->GetSessionID().id()) ==
                     InternalBrowserRole::kPeek) {
    auto* view = TangentBrowserView::ShowingPeekHost(BrowserForInterface(owner));
    if (view && view->EffectivePageWebContents() == page) {
      window = view->browser();
    }
  }
  return window;
}

}  // namespace

bool IsFullscreenForPage(BrowserWindowInterface* owner,
                         const content::WebContents* page,
                         BrowserWindow& stock) {
  auto* presenter = FullscreenPresenter(owner, page);
  auto* window = presenter ? presenter->GetWindow() : nullptr;
  return window ? window->IsFullscreen() : stock.IsFullscreen();
}

ExclusiveAccessManager* FullscreenAccessForPage(
    BrowserWindowInterface* owner,
    const content::WebContents* page,
    ExclusiveAccessManager* stock) {
  auto* window = FullscreenPresenter(owner, page);
  auto* manager = window ? ExclusiveAccessManager::From(window) : nullptr;
  return manager ? manager : stock;
}

Browser* TangentBrowserView::EffectiveCommandBrowser() {
  const DisplayContext context = CommittedDisplayContext(
      BrowserForInterface(browser()), viewport_id(), ActiveSpaceIdString());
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
          viewport_id())) {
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
  if (!gpui_handle_ || !transplant_controller_ || viewport_id().empty()) {
    return;
  }
  const uint64_t projection_generation_before =
      displayed_projection_generation_;
  // The coordinator queue serializes this against in-flight selections; a
  // pending selection reports kSkippedPendingSelection and its own commit
  // performs the correct attachment.
  TangentWorkspaceService::GetInstance()->RefreshPresentation(
      viewport_id(), base::BindOnce(&TangentBrowserView::OnPresentationRefreshed,
                                   weak_factory_.GetWeakPtr(),
                                   projection_generation_before));
}

void TangentBrowserView::OnPresentationRefreshed(
    uint64_t projection_generation_before,
    workspace::RefreshOutcome outcome) {
  if (browser()->IsDeleteScheduled() ||
      browser()->capabilities()->IsAttemptingToCloseBrowser() ||
      !TangentWorkspaceService::GetInstance()->state().FindViewport(
          workspace::ViewportId(viewport_id()))) {
    return;
  }
  if (outcome == workspace::RefreshOutcome::kSkippedPendingSelection) {
    return;
  }
  if (outcome == workspace::RefreshOutcome::kPresentationFailed) {
    LOG(ERROR) << "Tangent: presentation refresh failed for viewport "
               << viewport_id();
  }
  // A refresh that changed the displayed presentation already published and
  // projected this viewport synchronously in ProjectionSink::Publish; skip
  // duplicating those projections and only refresh Peeks. One that only
  // re-asserted the native attachment changed no logical state and published
  // nothing, so re-run the full projection pass against the attachment.
  if (displayed_projection_generation_ == projection_generation_before) {
    UpdateSpaceEmptyState();
    RebindExtensionActionsToDisplayedProfile();
    tabs_projection_->SyncTabs();
  } else if (outcome == workspace::RefreshOutcome::kRefreshed &&
             !headless_home_browser_ && !gpui_wants_keys_) {
    // A refresh that replaced the displayed tab (e.g. closing the active tab
    // revealed its neighbor) can leave AppKit's first responder orphaned on
    // the window. Reconnect only when no other responder or Views control owns
    // the keyboard, so a refresh never steals focus.
    views::Widget* widget = GetWidget();
    auto* focus = GetFocusManager();
    auto* target = focus ? focus->GetFocusedView() : nullptr;
    if (widget && widget->IsActive() &&
        (!target || target == page_pane_.get())) {
      RestoreDisplayedPageFocus();
    }
  }
  tabs_projection_->SyncPeeks();
}

bool TangentBrowserView::HostsSpaceTabs() const {
  return headless_home_browser_ || IsEphemeralViewportBrowser(browser());
}

void TangentBrowserView::ScheduleHostViewportPresentationReconcile() {
  if (!HostsSpaceTabs() || browser()->tab_strip_model()->closing_all() ||
      IsCloseCommitted(browser()) || browser_shutdown::HasShutdownStarted()) {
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
            if (!home_view || !home_view->HostsSpaceTabs() ||
                home_view->browser()->tab_strip_model()->closing_all() ||
                IsCloseCommitted(home_view->browser()) ||
                browser_shutdown::HasShutdownStarted()) {
              return;
            }
            Browser* home = BrowserForInterface(home_view->browser());
            for (const DisplayContext& viewport :
                 DisplayContextRegistry::GetInstance()->All()) {
              TangentBrowserView* candidate =
                  ForBrowser(viewport.viewport_browser);
              // An Incognito window finds itself here; a hidden host has no
              // chrome and never does.
              if (!candidate || !candidate->gpui_handle_ ||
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
                                           candidate->viewport_id()) == home;
              if (!affects_candidate &&
                  GetInternalBrowserRole(home->GetSessionID().id()) ==
                      InternalBrowserRole::kFavoritesHost &&
                  service->DisplayedTabIsFavorite(candidate->viewport_id())) {
                content::WebContents* displayed =
                    service->DisplayedContents(candidate->viewport_id());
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

void TangentBrowserView::OnInactivePaneFocused(
    content::WebContents* contents) {
  if (!contents) {
    return;
  }
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> self,
             base::WeakPtr<content::WebContents> contents) {
            if (!self || !contents || contents->IsBeingDestroyed()) {
              return;
            }
            // Still the inactive pane of the split this viewport shows:
            // nothing selected it in between.
            TransplantController* transplant = self->transplant_controller();
            if (!transplant || !transplant->is_split()) {
              return;
            }
            if (transplant->transplanted_contents() == contents.get() ||
                !transplant->HasAttachedPane(contents.get())) {
              return;
            }
            self->HandleTabSelected(TabTargetForContents(contents.get()));
          },
          weak_factory_.GetWeakPtr(), contents->GetWeakPtr()));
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
  PresentInitialFrameOnShow();
}

void TangentBrowserView::ShowInactive() {
  if (headless_home_browser_) {
    VLOG(1) << "tangent: suppressed ShowInactive() on headless home browser\n"
            << base::debug::StackTrace();
    return;
  }
  BrowserView::ShowInactive();
  PresentInitialFrameOnShow();
}

void TangentBrowserView::Activate() {
  if (headless_home_browser_) {
    VLOG(1) << "tangent: suppressed Activate() on headless home browser\n"
            << base::debug::StackTrace();
    return;
  }
  BrowserView::Activate();
}

void TangentBrowserView::Close() {
  if (gpui_handle_ && GetWidget() && GetWidget()->IsVisible() &&
      (browser_shutdown::IsTryingToQuit() ||
       browser_shutdown::HasShutdownStarted() ||
       IsCloseCommitted(browser()))) {
    // Once quit or close is committed (all beforeunload checks have already
    // passed), hide the visible viewport immediately so CloseAllTabs draining
    // across hosts never visibly flickers tabs unloading one by one.
    GetWidget()->Hide();
  }
  BrowserView::Close();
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

TangentBrowserView::CapturedSurface::CapturedSurface() = default;
TangentBrowserView::CapturedSurface::CapturedSurface(CapturedSurface&&) =
    default;
TangentBrowserView::CapturedSurface&
TangentBrowserView::CapturedSurface::operator=(CapturedSurface&&) = default;
TangentBrowserView::CapturedSurface::~CapturedSurface() = default;

std::vector<content::WebContents*> TangentBrowserView::GlassCaptureTargets() {
  // The captured pages are a projection: every web surface the viewport's
  // island displays while a glass overlay is up over it, nothing otherwise.
  // It follows the workspace's presentation, never a tab strip: in the host
  // model the viewport shell's strip holds no tabs, so a capture re-targeted
  // only on its active-tab change would keep streaming the previous page over
  // the island after a switch (Manage Extensions under the site menu). Landing,
  // RemoteActive, an unverified attachment and draft mode own no page to
  // sample; the blur samples the empty-state frost.
  std::vector<content::WebContents*> targets;
  if (!overlay_glass_visible_ || space_draft_generation_ ||
      ProjectCommittedSurface() != CommittedSurface::kContent) {
    return targets;
  }
  const auto add = [&targets](content::WebContents* contents) {
    if (contents &&
        std::find(targets.begin(), targets.end(), contents) == targets.end()) {
      targets.push_back(contents);
    }
  };
  // Every card in the island, not only the displayed page: AppKit's glass
  // cannot sample any of them (remote CAContexts), so a surface left out —
  // a docked DevTools, a split's other page — showed sharp through the glass.
  TransplantController* transplant = transplant_controller();
  TangentDevToolsDockPresenter* devtools = devtools_dock_presenter();
  for (int pane = 0; transplant && pane < TransplantController::kMaxPanes; ++pane) {
    views::View* host = transplant->pane_host_view(pane);
    if (!host || !transplant->pane_is_attached(pane)) {
      continue;
    }
    // The toolbox lies beneath the page and shows only where DevTools' device
    // toolbar has placed the page inside it.
    views::WebView* toolbox = devtools ? devtools->toolbox_view(pane) : nullptr;
    if (toolbox && toolbox->GetVisible() &&
        toolbox->bounds() != host->bounds()) {
      add(devtools->BoundToolboxContents(pane));
    }
    if (!IsSecantOwnedPage(transplant->pane_contents(pane))) {
      add(transplant->pane_contents(pane));
    }
    if (devtools) {
      add(devtools->BoundFrontendContents(pane));
    }
  }
  if (targets.empty() &&
      !IsSecantOwnedPage(EffectiveActiveWebContents())) {
    add(EffectiveActiveWebContents());
  }
  return targets;
}

void TangentBrowserView::SyncContentFrameCapture() {
  const std::vector<content::WebContents*> targets = GlassCaptureTargets();
  // Geometry pushes and layouts re-run this with the same targets: a running
  // capture of a surface still wanted is left alone, since Start() rebuilds the
  // capturer and drops the frame (a flicker). The rest stop only after the list
  // is rebuilt: a stopping capturer reports its null frame synchronously, and
  // that report must find a settled list.
  std::vector<CapturedSurface> previous = std::move(captured_surfaces_);
  captured_surfaces_.clear();
  bool changed = false;
  for (content::WebContents* target : targets) {
    const uintptr_t source_id = reinterpret_cast<uintptr_t>(target);
    const bool is_webkit = TangentContentEngine::IsCarrier(target);
    auto running = std::find_if(
        previous.begin(), previous.end(),
        [target, source_id, is_webkit](const CapturedSurface& s) {
          if (is_webkit) {
            return s.is_webkit && s.source == source_id;
          }
          return s.capturer && s.capturer->target() == target;
        });
    if (running != previous.end()) {
      captured_surfaces_.push_back(std::move(*running));
      running->is_webkit = false;
      continue;
    }
    CapturedSurface surface;
    surface.source = source_id;
    surface.is_webkit = is_webkit;
    if (is_webkit) {
      // Snapshot the live WKWebView into an IOSurface-backed pixel buffer so
      // Secant's Metal blur frosts WebKit pages just like Chromium pages.
      // Apple's WKWebView automatically blanks DRM/FairPlay protected video.
      if (TangentContentEngine* engine =
              TangentContentEngine::ForCarrier(target);
          engine && engine->surface()) {
        gfx::RectF pane_in_screen(GetBoundsInScreen());
        if (TransplantController* transplant = transplant_controller()) {
          for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
            if (transplant->pane_contents(pane) == target &&
                transplant->pane_host_view(pane)) {
              pane_in_screen =
                  gfx::RectF(transplant->pane_host_view(pane)->GetBoundsInScreen());
              break;
            }
          }
        }
        engine->surface()->CaptureSnapshot(base::BindOnce(
            [](base::WeakPtr<TangentBrowserView> self, uintptr_t source,
               gfx::RectF rect_in_screen,
               base::apple::ScopedCFTypeRef<IOSurfaceRef> io_surface,
               const gfx::Rect& content_rect) {
              if (!self) {
                return;
              }
              self->OnContentFrameCaptured(source, io_surface.get(),
                                           rect_in_screen, content_rect);
            },
            weak_factory_.GetWeakPtr(), source_id, pane_in_screen));
      }
      captured_surfaces_.push_back(std::move(surface));
      changed = true;
      continue;
    }
    // Mojo delivery may be queued while teardown begins. A weak receiver
    // makes the callback's lifetime explicit instead of relying on member
    // destruction order to justify an Unretained view pointer.
    surface.capturer = std::make_unique<TangentContentFrameCapturer>(
        base::BindRepeating(&TangentBrowserView::OnContentFrameCaptured,
                            weak_factory_.GetWeakPtr(),
                            surface.source));
    surface.capturer->Start(target);
    captured_surfaces_.push_back(std::move(surface));
    changed = true;
  }
  for (const CapturedSurface& stale : previous) {
    changed = changed || stale.capturer || stale.is_webkit;
  }
  previous.clear();
  if (changed) {
    PushGlassFrame();
  }
}

void TangentBrowserView::OnContentFrameCaptured(
    uintptr_t source,
    IOSurfaceRef io_surface,
    const gfx::RectF& page_in_screen,
    const gfx::Rect& content_rect) {
  auto surface = std::find_if(
      captured_surfaces_.begin(), captured_surfaces_.end(),
      [source](const CapturedSurface& s) { return s.source == source; });
  if (surface == captured_surfaces_.end()) {
    return;
  }
  if (!io_surface) {
    surface->frame.reset();
  } else {
    // This view spans the window, so its screen origin maps screen DIPs to
    // the window's top-down points, the space GPUI paints in.
    surface->frame.reset(io_surface, base::scoped_policy::RETAIN);
    surface->rect_in_window = page_in_screen;
    surface->rect_in_window.Offset(
        -gfx::Vector2dF(GetBoundsInScreen().OffsetFromOrigin()));
    surface->content_rect = content_rect;
  }
  PushGlassFrame();
}

void TangentBrowserView::PushGlassFrame() {
  if (captured_surfaces_.size() > 1) {
    // Several surfaces: one composite per task turn, however many capturers
    // delivered in it.
    if (!island_frame_compose_posted_) {
      island_frame_compose_posted_ = true;
      base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE, base::BindOnce(&TangentBrowserView::ComposeIslandFrame,
                                    weak_factory_.GetWeakPtr()));
    }
    return;
  }
  // One surface (or none): its frame as viz delivered it, zero-copy; null
  // once the stream ended or nothing is captured.
  const CapturedSurface* surface =
      captured_surfaces_.empty() ? nullptr : &captured_surfaces_.front();
  if (surface && surface->frame) {
    WindowSetContentFrameGpuiMac(gpui_handle_, surface->frame.get(),
                                 surface->rect_in_window,
                                 surface->content_rect);
  } else {
    WindowSetContentFrameGpuiMac(gpui_handle_, nullptr, gfx::RectF(),
                                 gfx::Rect());
  }
}

void TangentBrowserView::ComposeIslandFrame() {
  island_frame_compose_posted_ = false;
  if (captured_surfaces_.size() <= 1) {
    // The surfaces changed since this was queued; the single path pushed.
    return;
  }
  std::vector<GpuiIslandFrameSource> sources;
  for (const CapturedSurface& surface : captured_surfaces_) {
    if (surface.frame) {
      sources.push_back(
          {surface.frame.get(), surface.rect_in_window, surface.content_rect});
    }
  }
  // Before any first frame, GPUI keeps what it shows rather than flash the
  // sharp pages.
  if (!sources.empty()) {
    WindowSetIslandFrameGpuiMac(gpui_handle_, sources);
  }
}

void TangentBrowserView::OnChromeKeyboard(bool held) {
  SetSecantTextInputFocused(held);
  // Preserve Secant's focused control across temporary window deactivation.
  if (held || (GetWidget() && GetWidget()->IsActive()))
    WindowSetChromeKeyboardGpuiMac(gpui_handle_, held);
}

void TangentBrowserView::FocusDisplayedPage() {
  // A chrome keyboard claim can end after the popup's first placement.
  if (extensions_ && extensions_->FocusPopup()) {
    return;
  }
  content::WebContents* page = EffectivePageWebContents();
  if (DisplaysDrawnPage()) {
    FocusDrawnPage();
    return;
  }
  SetDrawnPageKeyboard(false);
  if (!page || page->IsBeingDestroyed()) {
    return;
  }
  if (views::Widget* widget = GetWidget()) {
    FocusPresentedPageMac(widget, page);
  } else {
    TangentContentEngine::FocusPresentedSurface(page);
  }
}

bool TangentBrowserView::DisplaysDrawnPage() {
  content::WebContents* const page = EffectivePageWebContents();
  return page && !page->IsBeingDestroyed() && IsSecantOwnedPage(page);
}

void TangentBrowserView::FocusDrawnPage() {
  if (!page_pane_ || !GetWidget()) {
    return;
  }
  if (!page_pane_->HasFocus()) {
    // Its OnFocus comes back here.
    page_pane_->RequestFocus();
    return;
  }
  // The renderer of the page shown before can still be first responder, and
  // keys reach views only while the window's content view is.
  GetWidget()->ClearNativeFocus();
  SetDrawnPageKeyboard(true);
}

void TangentBrowserView::SetDrawnPageKeyboard(bool held) {
  if (!page_pane_ || (!held && !page_pane_->holds_drawn_page())) {
    return;
  }
  const bool lend = held && chrome_pane_;
  page_pane_->SetHoldsDrawnPage(
      held, lend ? chrome_pane_->accessible() : gfx::NativeViewAccessible());
  if (chrome_pane_) {
    chrome_pane_->SetLent(lend);
  }
  SetSecantTextInputFocused(held);
  WindowSetPageKeyboardGpuiMac(gpui_handle_, held);
}

void TangentBrowserView::OnPagePaneBlurred() {
  if (!page_pane_ || !page_pane_->holds_drawn_page()) {
    return;
  }
  // As for TangentChromePane: a window that stops being key keeps its place,
  // and only its text-input client goes.
  if (GetWidget() && GetWidget()->IsActive()) {
    SetDrawnPageKeyboard(false);
  } else {
    SetSecantTextInputFocused(false);
  }
}

void TangentBrowserView::RestoreDisplayedPageFocus() {
  views::Widget* const widget = GetWidget();
  if (!widget) {
    return;
  }
  if (DisplaysDrawnPage()) {
    if (WindowItselfHasNativeFocusMac(widget)) {
      FocusDrawnPage();
    }
    return;
  }
  SetDrawnPageKeyboard(false);
  if (content::WebContents* const page = EffectivePageWebContents()) {
    RestorePageFocusOnActivationMac(widget, page);
  }
}

void TangentBrowserView::FollowDisplayedPageKind() {
  // A tab can go from a page Tangent draws to a web page, or back, without a
  // change of tab: an address typed over Settings.
  views::Widget* const widget = GetWidget();
  auto* const focus = GetFocusManager();
  if (!page_pane_ || headless_home_browser_ || gpui_wants_keys_ || !widget ||
      !focus || !widget->IsActive() ||
      page_pane_->holds_drawn_page() == DisplaysDrawnPage()) {
    return;
  }
  views::View* const target = focus->GetFocusedView();
  if (!target || target == page_pane_.get()) {
    RestoreDisplayedPageFocus();
  }
}

void TangentBrowserView::FocusPresentedPage() {
  if (headless_home_browser_ || gpui_wants_keys_) {
    return;
  }
  if (chrome_pane_ && chrome_pane_->HasFocus()) {
    return;
  }
  FocusDisplayedPage();
}

void TangentBrowserView::OnGpuiEvent(const std::string& event_json) {
  const GpuiEventRouteResult result = ParseAndRouteGpuiEvent(event_json, this);
  if (result != GpuiEventRouteResult::kDispatched) {
    VLOG(1) << "TangentBrowserView: rejected GPUI event result="
            << static_cast<int>(result) << " bytes=" << event_json.size();
  }
}

void TangentBrowserView::SyncRemoteActiveOverlay() {
  if (!gpui_handle_ || viewport_id().empty()) {
    return;
  }
  TangentWorkspaceService *service = TangentWorkspaceService::GetInstance();
  const workspace::ViewportRecord *viewport =
      service->state().FindViewport(workspace::ViewportId(viewport_id()));
  const workspace::DisplayedTab *remote =
      service->state().RemoteActiveTab(workspace::ViewportId(viewport_id()));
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
                       ? service->FavoritesHostBrowser(viewport_id())
                       : service->CommittedSpaceBrowser(viewport_id());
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
  const std::string profile_key = committed_space->profile_key.value();
  const std::string tab_id = remote->tab_id.value();
  const bool is_favorite = remote->is_favorite;
  WindowSetRemoteActiveGpuiMac(gpui_handle_, profile_key, tab_id, title,
                               favicon_png);
  const std::string snapshot_key = profile_key + ":" + tab_id;
  if (remote_snapshot_key_ != snapshot_key) {
    remote_snapshot_key_ = snapshot_key;
    const uint64_t serial = ++remote_snapshot_serial_;
    RequestRemoteActiveSnapshot(profile_key, tab_id, is_favorite, serial,
                                /*attempt=*/0);
  }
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

void TangentBrowserView::CaptureSwitcherTabPreviews() {
  if (!gpui_handle_ || viewport_id().empty()) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const workspace::ViewportRecord* viewport =
      service->state().FindViewport(workspace::ViewportId(viewport_id()));
  if (!viewport || !viewport->committed_space_id) {
    return;
  }
  const std::optional<workspace::SpaceRecord> space =
      service->FindSpace(viewport->committed_space_id->value());
  Browser* owner = service->CommittedSpaceBrowser(viewport_id());
  if (!space || !owner) {
    return;
  }
  const std::string profile_key = space->profile_key.value();
  const uint64_t serial = ++switcher_preview_serial_;
  TabStripModel* model = owner->tab_strip_model();
  for (int i = 0; i < model->count(); ++i) {
    content::WebContents* contents = model->GetWebContentsAt(i);
    const base::Uuid* tab_id = contents ? TangentTabId::Get(contents) : nullptr;
    if (!tab_id) {
      continue;
    }
    CaptureSwitcherTabPreview(profile_key, tab_id->AsLowercaseString(), serial,
                              /*attempt=*/0);
  }
}

void TangentBrowserView::CaptureSwitcherTabPreview(
    const std::string& profile_key,
    const std::string& tab_id,
    uint64_t serial,
    int attempt) {
  if (!gpui_handle_ || serial != switcher_preview_serial_ ||
      viewport_id().empty()) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  Browser* owner = service->CommittedSpaceBrowser(viewport_id());
  content::WebContents* contents =
      owner ? TangentTabId::FindInModel(owner->tab_strip_model(),
                                        base::Uuid::ParseLowercase(tab_id))
            : nullptr;
  if (!contents || contents->IsBeingDestroyed()) {
    return;
  }
  auto retry = [this, profile_key, tab_id, serial, attempt]() {
    if (attempt >= 2) {
      return;
    }
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE,
        base::BindOnce(&TangentBrowserView::CaptureSwitcherTabPreview,
                       weak_factory_.GetWeakPtr(), profile_key, tab_id, serial,
                       attempt + 1),
        base::Milliseconds(160));
  };
  if (TangentContentEngine::IsCarrier(contents)) {
    TangentContentEngine* engine = TangentContentEngine::ForCarrier(contents);
    if (!engine || !engine->surface()) {
      retry();
      return;
    }
    engine->surface()->CaptureSnapshot(base::BindOnce(
        [](base::WeakPtr<TangentBrowserView> self, std::string profile_key,
           std::string tab_id, uint64_t serial, int attempt,
           base::apple::ScopedCFTypeRef<IOSurfaceRef> io_surface,
           const gfx::Rect&) {
          if (!self || !self->gpui_handle_ ||
              serial != self->switcher_preview_serial_) {
            return;
          }
          std::vector<uint8_t> png =
              EncodeIOSurfaceToPngMac(io_surface.get(), /*max_edge=*/960);
          if (png.empty()) {
            if (attempt < 2) {
              base::SingleThreadTaskRunner::GetCurrentDefault()
                  ->PostDelayedTask(
                      FROM_HERE,
                      base::BindOnce(
                          &TangentBrowserView::CaptureSwitcherTabPreview, self,
                          std::move(profile_key), std::move(tab_id), serial,
                          attempt + 1),
                      base::Milliseconds(160));
            }
            return;
          }
          WindowSetTabPreviewGpuiMac(self->gpui_handle_, profile_key, tab_id,
                                     png);
        },
        weak_factory_.GetWeakPtr(), profile_key, tab_id, serial, attempt));
    return;
  }
  content::RenderWidgetHostView* rwhv = contents->GetRenderWidgetHostView();
  if (!rwhv || !rwhv->IsSurfaceAvailableForCopy()) {
    retry();
    return;
  }
  const gfx::Size view_size = rwhv->GetViewBounds().size();
  gfx::Size output_size;
  if (!view_size.IsEmpty()) {
    const int longest = std::max(view_size.width(), view_size.height());
    constexpr int kMaxEdge = 960;
    if (longest > kMaxEdge) {
      const double scale = static_cast<double>(kMaxEdge) / longest;
      output_size = gfx::Size(
          std::max(1, static_cast<int>(std::lround(view_size.width() * scale))),
          std::max(1,
                   static_cast<int>(std::lround(view_size.height() * scale))));
    } else {
      output_size = view_size;
    }
  }
  rwhv->CopyFromSurface(
      gfx::Rect(), output_size, base::Milliseconds(250),
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> self, std::string profile_key,
             std::string tab_id, uint64_t serial, int attempt,
             const content::CopyFromSurfaceResult& result) {
            if (!self || !self->gpui_handle_ ||
                serial != self->switcher_preview_serial_) {
              return;
            }
            if (!result.has_value() || result->bitmap.drawsNothing()) {
              if (attempt < 2) {
                base::SingleThreadTaskRunner::GetCurrentDefault()
                    ->PostDelayedTask(
                        FROM_HERE,
                        base::BindOnce(
                            &TangentBrowserView::CaptureSwitcherTabPreview,
                            self, std::move(profile_key), std::move(tab_id),
                            serial, attempt + 1),
                        base::Milliseconds(160));
              }
              return;
            }
            std::optional<std::vector<uint8_t>> png =
                gfx::PNGCodec::FastEncodeBGRASkBitmap(
                    result->bitmap, /*discard_transparency=*/true);
            if (!png || png->empty()) {
              return;
            }
            WindowSetTabPreviewGpuiMac(self->gpui_handle_, profile_key, tab_id,
                                       *png);
          },
          weak_factory_.GetWeakPtr(), profile_key, tab_id, serial, attempt));
}

void TangentBrowserView::RequestRemoteActiveSnapshot(
    const std::string& profile_key,
    const std::string& tab_id,
    bool is_favorite,
    uint64_t serial,
    int attempt) {
  if (!ghost_active_ || !gpui_handle_ || serial != remote_snapshot_serial_ ||
      viewport_id().empty()) {
    return;
  }
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  Browser* owner = is_favorite ? service->FavoritesHostBrowser(viewport_id())
                               : service->CommittedSpaceBrowser(viewport_id());
  content::WebContents* contents =
      owner ? TangentTabId::FindInModel(owner->tab_strip_model(),
                                        base::Uuid::ParseLowercase(tab_id))
            : nullptr;
  if (!contents || contents->IsBeingDestroyed()) {
    return;
  }
  auto schedule_retry = [this, profile_key, tab_id, is_favorite, serial,
                         attempt]() {
    if (attempt >= 2) {
      return;
    }
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE,
        base::BindOnce(&TangentBrowserView::RequestRemoteActiveSnapshot,
                       weak_factory_.GetWeakPtr(), profile_key, tab_id,
                       is_favorite, serial, attempt + 1),
        base::Milliseconds(160));
  };
  if (TangentContentEngine::IsCarrier(contents)) {
    TangentContentEngine* engine = TangentContentEngine::ForCarrier(contents);
    if (!engine || !engine->surface()) {
      schedule_retry();
      return;
    }
    engine->surface()->CaptureSnapshot(base::BindOnce(
        [](base::WeakPtr<TangentBrowserView> self, std::string profile_key,
           std::string tab_id, bool is_favorite, uint64_t serial, int attempt,
           base::apple::ScopedCFTypeRef<IOSurfaceRef> io_surface,
           const gfx::Rect&) {
          if (!self || !self->ghost_active_ || !self->gpui_handle_ ||
              serial != self->remote_snapshot_serial_) {
            return;
          }
          std::vector<uint8_t> png =
              EncodeIOSurfaceToPngMac(io_surface.get(), /*max_edge=*/960);
          if (png.empty()) {
            if (attempt < 2) {
              base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
                  FROM_HERE,
                  base::BindOnce(&TangentBrowserView::RequestRemoteActiveSnapshot,
                                 self, std::move(profile_key),
                                 std::move(tab_id), is_favorite, serial,
                                 attempt + 1),
                  base::Milliseconds(160));
            }
            return;
          }
          WindowSetRemoteActiveSnapshotGpuiMac(self->gpui_handle_, profile_key,
                                               tab_id, png);
        },
        weak_factory_.GetWeakPtr(), profile_key, tab_id, is_favorite, serial,
        attempt));
    return;
  }
  content::RenderWidgetHostView* rwhv = contents->GetRenderWidgetHostView();
  if (!rwhv || !rwhv->IsSurfaceAvailableForCopy()) {
    schedule_retry();
    return;
  }
  const gfx::Size view_size = rwhv->GetViewBounds().size();
  gfx::Size output_size;
  if (!view_size.IsEmpty()) {
    const int longest = std::max(view_size.width(), view_size.height());
    constexpr int kMaxEdge = 960;
    if (longest > kMaxEdge) {
      const double scale = static_cast<double>(kMaxEdge) / longest;
      output_size = gfx::Size(
          std::max(1, static_cast<int>(std::lround(view_size.width() * scale))),
          std::max(1,
                   static_cast<int>(std::lround(view_size.height() * scale))));
    } else {
      output_size = view_size;
    }
  }
  rwhv->CopyFromSurface(
      gfx::Rect(), output_size, base::Milliseconds(250),
      base::BindOnce(
          [](base::WeakPtr<TangentBrowserView> self, std::string profile_key,
             std::string tab_id, bool is_favorite, uint64_t serial, int attempt,
             const content::CopyFromSurfaceResult& result) {
            if (!self || !self->ghost_active_ || !self->gpui_handle_ ||
                serial != self->remote_snapshot_serial_) {
              return;
            }
            if (!result.has_value() || result->bitmap.drawsNothing()) {
              if (attempt < 2) {
                base::SingleThreadTaskRunner::GetCurrentDefault()
                    ->PostDelayedTask(
                        FROM_HERE,
                        base::BindOnce(
                            &TangentBrowserView::RequestRemoteActiveSnapshot,
                            self, std::move(profile_key), std::move(tab_id),
                            is_favorite, serial, attempt + 1),
                        base::Milliseconds(160));
              }
              return;
            }
            std::optional<std::vector<uint8_t>> png =
                gfx::PNGCodec::FastEncodeBGRASkBitmap(
                    result->bitmap, /*discard_transparency=*/true);
            if (!png || png->empty()) {
              return;
            }
            WindowSetRemoteActiveSnapshotGpuiMac(self->gpui_handle_,
                                                 profile_key, tab_id, *png);
          },
          weak_factory_.GetWeakPtr(), profile_key, tab_id, is_favorite, serial,
          attempt));
}

void TangentBrowserView::ClearGhostMode() {
  if (!ghost_active_) {
    return;
  }
  ghost_active_ = false;
  remote_snapshot_key_.clear();
  ++remote_snapshot_serial_;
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

  // A Space draft or pending cross-space switch is an ephemeral mode, not a
  // committed presentation. Hide (but do not detach) the committed native
  // panes so its claims, attachment receipt, and WorkspaceState remain
  // unchanged.
  const bool draft_open = space_draft_generation_.has_value();
  const std::string pending_space =
      viewport_id().empty()
          ? std::string()
          : TangentWorkspaceService::GetInstance()->PendingTargetSpaceId(
                viewport_id());
  const bool cross_space_pending =
      !pending_space.empty() && pending_space != ActiveSpaceIdString();
  bool revealed_pane = false;
  if (transplant_controller_) {
    for (int pane = 0; pane < TransplantController::kMaxPanes; ++pane) {
      if (views::View* host = transplant_controller_->pane_host_view(pane)) {
        const bool secant_owned =
            IsSecantOwnedPage(transplant_controller_->pane_contents(pane));
        const bool want_visible =
            !draft_open && !cross_space_pending && !secant_owned;
        if (want_visible && !host->GetVisible()) {
          revealed_pane = true;
        }
        host->SetVisible(want_visible);
      }
    }
  }
  SyncIslandCompositorVisibility();
  if (revealed_pane) {
    if (views::Widget* widget = GetWidget()) {
      widget->LayoutRootViewIfNecessary();
    }
  }
  if (!draft_open && !cross_space_pending) {
    FollowDisplayedPageKind();
  }
  if (draft_open) {
    clear_contents_web(/*background_visible=*/false);
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/true);
    return;
  }
  if (cross_space_pending) {
    clear_contents_web(/*background_visible=*/false);
    WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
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
                << viewport_id();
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

  // Every live transplanted page sits over the Secant underlay's opaque
  // URL-bar-colored card plate (which moves in the same Core Animation
  // transaction as the top bar), so hide ContentsWebView's flat-grey Chromium
  // fallback behind live panes; keep it only for unverified content
  // attachments where no native pane is transplanted yet.
  const bool has_transplant =
      transplant_controller_ && transplant_controller_->has_transplant();
  const bool has_island_gap =
      (transplant_controller_ && transplant_controller_->is_split()) ||
      (devtools_dock_presenter_ &&
       (devtools_dock_presenter_->BoundFrontendContents(0) ||
        devtools_dock_presenter_->BoundFrontendContents(1)));
  clear_contents_web(/*background_visible=*/!has_transplant && !has_island_gap);
  WindowSetEmptyGpuiMac(gpui_handle_, /*empty=*/false);
  empty_state_ = false;
}

void TangentBrowserView::SyncIslandCompositorVisibility() {
  if (!gpui_handle_) {
    return;
  }
  const bool draft_open = space_draft_generation_.has_value();
  const std::string pending_space =
      viewport_id().empty()
          ? std::string()
          : TangentWorkspaceService::GetInstance()->PendingTargetSpaceId(
                viewport_id());
  const bool cross_space_pending =
      !pending_space.empty() && pending_space != ActiveSpaceIdString();
  const bool transition_hidden =
      transplant_controller_ &&
      transplant_controller_->ShouldHideCompositorForTransition();
  SetIslandHiddenGpuiMac(gpui_handle_,
                         draft_open || cross_space_pending ||
                             transition_hidden);
  NoteCoreAnimationMutated();
}

void TangentBrowserView::SyncIslandGapBackground(bool has_gap) {
  if (empty_state_ || ghost_active_ || space_draft_generation_.has_value()) {
    return;
  }
  const bool has_transplant =
      transplant_controller_ && transplant_controller_->has_transplant();
  if (ContentsWebView* contents_web =
          multi_contents_view()->GetActiveContentsView()) {
    contents_web->SetBackgroundVisible(!has_transplant && !has_gap);
  }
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
      service->state().FindViewport(workspace::ViewportId(viewport_id()));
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
    content::WebContents* expected = service->DisplayedContents(viewport_id());
    return expected && transplant_controller_->pane_count() == 1 &&
                   transplant_controller_->pane_contents(0) == expected &&
                   transplant_controller_->pane_is_attached(0)
               ? CommittedSurface::kContent
               : CommittedSurface::kAttachmentUnverified;
  }
  const std::optional<std::vector<content::WebContents*>> expected =
      service->DisplayedSplitContents(viewport_id());
  if (!expected) {
    return CommittedSurface::kAttachmentUnverified;
  }
  return transplant_controller_->MatchesPanes(*expected)
             ? CommittedSurface::kContent
             : CommittedSurface::kAttachmentUnverified;
}

void TangentBrowserView::StartFrameClock() {
  if (!frame_clock_) {
    frame_clock_ = std::make_unique<TangentFrameClock>(
        base::BindRepeating(
            [](base::WeakPtr<TangentBrowserView> self) -> int64_t {
              return self && self->GetWidget()
                         ? display::Screen::Get()
                               ->GetDisplayNearestWindow(
                                   self->GetWidget()->GetNativeWindow())
                               .id()
                         : display::kInvalidDisplayId;
            },
            weak_factory_.GetWeakPtr()),
        base::BindRepeating(
            [](base::WeakPtr<TangentBrowserView> self)
                -> TangentFrameClock::TickResult {
              return self ? self->OnFrameTick()
                          : TangentFrameClock::TickResult{.alive = false};
            },
            weak_factory_.GetWeakPtr()));
    SetFrameWakeGpuiMac(gpui_handle_, &TangentFrameClock::OnFrameWake,
                        frame_clock_->frame_wake_context());
    ObserveWindowVisibilityGpuiMac(
        gpui_handle_,
        base::BindRepeating(&TangentBrowserView::OnWindowVisibilityChanged,
                            weak_factory_.GetWeakPtr()));
  }
  frame_clock_->Start();
}

void TangentBrowserView::PresentInitialFrameOnShow() {
  if (!gpui_handle_ || !frame_clock_) {
    return;
  }
  // ObserveWindowVisibilityGpuiMac runs during Widget::Init before the
  // NSWindow has been ordered front, when occlusionState is still 0. AppKit
  // delivers NSWindowDidChangeOcclusionStateNotification asynchronously on a
  // later run-loop turn, leaving the non-opaque window unpainted until after
  // startup tasks and the first CVDisplayLink callback. Marking visible here
  // (or invoking PresentInitialFrame when already visible under test flags)
  // presents the first chrome frame synchronously inside Show() through the
  // same FrameClockPolicy gateway; any later occlusion notification still
  // transitions back to kOccluded if the window is actually covered.
  if (!window_visibility_forced_for_testing_) {
    ApplyWindowVisibility(true);
  }
  frame_clock_->PresentInitialFrame();
}

void TangentBrowserView::OnWindowVisibilityChanged(bool visible) {
  if (window_visibility_forced_for_testing_) {
    return;
  }
  // Moving the chrome from the welcome panel to the browser can leave
  // the clock visible throughout. Metal still skips a drawable while the
  // new NSWindow is occluded. Wake on its actual reveal even if the clock
  // never stopped. Post as usual, outside AppKit's notification stack.
  if (visible && window_visible_ && frame_clock_) {
    TangentFrameClock::OnFrameWake(frame_clock_->frame_wake_context());
    return;
  }
  // Browser tests run in windows that real ones may cover, and declare that
  // occlusion must not background them.
  if (base::CommandLine::ForCurrentProcess()->HasSwitch(
          ::switches::kDisableBackgroundingOccludedWindowsForTesting)) {
    visible = true;
  }
  ApplyWindowVisibility(visible);
}

void TangentBrowserView::SetWindowVisibleForTesting(bool visible) {
  CHECK_IS_TEST();
  window_visibility_forced_for_testing_ = true;
  ApplyWindowVisibility(visible);
}

void TangentBrowserView::ApplyWindowVisibility(bool visible) {
  if (visible == window_visible_) {
    return;
  }
  window_visible_ = visible;
  if (frame_monitor_) {
    frame_monitor_->SetVisible(visible);
  }
  // GPUI first: a show moves any held present back before the clock's
  // immediate frame.
  WindowSetVisibleGpuiMac(gpui_handle_, visible);
  if (frame_clock_) {
    frame_clock_->SetVisible(visible);
  }
}

void TangentBrowserView::SyncDisplayedFullscreenToGpui() {
  if (!gpui_handle_) {
    return;
  }
  // HTML5 fullscreen: drive GPUI's chrome-hide off the EFFECTIVE active tab's
  // state (own tab, or the transplanted foreign tab).
  content::WebContents* active = EffectivePageWebContents();
  const bool fullscreen = TangentContentEngine::IsFullscreen(active);
  if (fullscreen == last_fullscreen_) {
    return;
  }
  last_fullscreen_ = fullscreen;
  WindowSetFullscreenGpuiMac(gpui_handle_, fullscreen);
}

FrameClockPolicy::TickReport TangentBrowserView::OnFrameTick() {
  if (!gpui_handle_) {
    return {.alive = false};
  }
  const TangentFrameTickResult result = FrameTickGpuiMac(gpui_handle_);
  if (frame_monitor_ && result.mutated_ca) {
    frame_monitor_->Submitted();
  }
  if (!result.alive) {
    // The GPUI window is dead (a draw panicked and gpui dropped it). The
    // clock stops on this report; the log carries the Rust backtrace.
    LOG(ERROR) << "TangentBrowserView: GPUI window reported dead; "
                  "stopping frame clock";
  }
  // ONE commit per tick that wrote anything: the Peek page layer's geometry and
  // plate, the island recede transform (from GPUI's presentation report during
  // the render above) AND the overlay's Metal drawable (its CAMetalLayer
  // presents with the transaction) go to the render server now, together,
  // instead of whenever the run loop next idles. A clean tick has nothing to
  // commit.
  if (result.mutated_ca || core_animation_mutated_) {
    ++core_animation_flushes_;
    FlushCoreAnimationGpuiMac();
  }
  core_animation_mutated_ = false;
  return {.alive = result.alive,
          .wants_next_vsync = result.wants_next_vsync,
          .wake_in_ms = result.wake_in_ms};
}

}  // namespace tangent
