// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"

#import <AppKit/AppKit.h>

#include <algorithm>
#include <cmath>
#include <memory>
#include <utility>

#include "base/check_is_test.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/picture_in_picture/picture_in_picture_window_manager.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/exclusive_access/exclusive_access_manager.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/desktop_browser_window_capabilities.h"
#include "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/views/frame/contents_web_view.h"
#include "chrome/browser/ui/web_modal/browser_window_modal_dialog_delegate.h"
#include "components/tabs/public/tab_interface.h"
#include "components/viz/common/frame_timing_details.h"
#include "components/web_modal/web_contents_modal_dialog_manager.h"
#include "content/public/browser/media_session.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/visibility.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/common/referrer.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/tabs/tab_targets.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_native_view_host.h"
#include "tangent/browser/ui/views/tangent_peek_layer_view.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_stock_surfaces.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "ui/base/page_transition_types.h"
#include "ui/compositor/compositor.h"
#include "ui/compositor/layer.h"
#include "ui/gfx/presentation_feedback.h"
#include "ui/views/controls/native/native_view_host.h"
#include "ui/views/widget/widget.h"

namespace tangent {

namespace {

// Native attachment precedes commit. Recheck after the transaction so a
// rollback, split rebuild or transfer to another viewport cannot pop out a
// player that is still presented.
void ScheduleAutoPip(content::WebContents* contents, bool attached) {
  if (!attached && !contents->IsCurrentlyAudible()) {
    return;
  }
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce([](base::WeakPtr<content::WebContents> page,
                                  bool attached) {
        if (!page || page->IsBeingDestroyed() ||
            !!PresentationTarget::ForPage(page.get()).window() != attached) {
          return;
        }
        auto* pip = PictureInPictureWindowManager::GetInstance();
        if (attached && pip->GetWebContents() == page.get()) {
          pip->ExitPictureInPicture();
        } else if (!attached && !pip->GetWebContents() &&
                   page->IsCurrentlyAudible()) {
          content::MediaSession::Get(page.get())->EnterPictureInPicture();
        }
      }, contents->GetWeakPtr(), attached));
}

// Diagnostic-only uuid rendering; never stamps an identity (GetOrCreate is
// forbidden here — a fresh discard-replacement contents must reach the
// migration seam in TangentBrowserView::OnTabStripModelChanged unstamped).
std::string TabUuidForLog(content::WebContents *contents) {
  const base::Uuid *uuid = TangentTabId::Get(contents);
  return uuid ? uuid->AsLowercaseString() : std::string("none");
}

// The one reload gateway for a discarded contents a viewport shows. Covers
// both discard shapes: a replacement contents (FinishDiscard) and the same
// contents discarded in place (kWebContentsDiscard), whose pane attachment
// never changes and so reaches only ReassertAttached. Idempotent: a reload
// already pending is left alone, because the frame stays non-live until it
// commits and this runs on every reassert.
void ReloadIfDiscarded(content::WebContents *contents) {
  // A WebKit carrier's page is in WebKit; it never loads here.
  if (TangentContentEngine::IsCarrier(contents)) {
    return;
  }
  if (!contents->WasDiscarded() ||
      contents->GetPrimaryMainFrame()->IsRenderFrameLive() ||
      contents->GetController().GetPendingEntry()) {
    return;
  }
  VLOG(1) << "tangent-diag: loading discarded contents=" << contents;
  contents->GetController().SetNeedsReload();
  contents->GetController().LoadIfNecessary();
}

// `host` is the views::NativeViewHost that will carry the contents' NSView, or
// null for the Peek's BARE attachment (PeekNativeLayer hosts the NSView itself,
// peek.md): everything else — the home unbinding, visibility, the window's
// dialog routing — is the same contract either way.
bool AttachNativeContents(views::NativeViewHost *host,
                          content::WebContents *contents, Browser *home_browser,
                          BrowserWindowInterface *visible_browser) {
  if (!contents || !home_browser || !visible_browser ||
      !contents->GetNativeView()) {
    return false;
  }

  BrowserView *home_view = BrowserView::GetBrowserViewForBrowser(home_browser);
  if (IsInternalBrowser(home_browser)) {
    DCHECK(!home_view || !home_view->GetActiveContentsWebView() ||
           !home_view->GetActiveContentsWebView()->web_contents())
        << "internal home BrowserView holds a contents binding — the "
           "steal-prevention seam is being bypassed";
  } else if (home_view && home_view->GetActiveContentsWebView() &&
             home_view->GetActiveContentsWebView()->web_contents() ==
                 contents) {
    home_view->GetActiveContentsWebView()->SetWebContents(nullptr);
  }

  if (host) {
    // The contents' own view, or its WebKit surface for a carrier.
    host->Attach(TangentContentEngine::PresentedNativeView(contents));
  }
  if (!TangentContentEngine::IsCarrier(contents)) {
    contents->UpdateWebContentsVisibility(content::Visibility::VISIBLE);
    ReloadIfDiscarded(contents);
  }
  if (auto *modal_manager =
          web_modal::WebContentsModalDialogManager::FromWebContents(contents)) {
    modal_manager->SetDelegate(
        BrowserWindowModalDialogDelegate::From(visible_browser));
  }
  JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
      contents, /*transplanted=*/true);
  return true;
}

// Chromium observes the physical strip. A viewport can lose its page
// without that strip changing at all. Retire its fullscreen request before
// another page can inherit the window, including during an AppKit transition.
void ReleasePageFullscreen(BrowserWindowInterface *window,
                           content::WebContents *page) {
  auto *manager = window ? ExclusiveAccessManager::From(window) : nullptr;
  if (manager && page &&
      manager->fullscreen_controller()->exclusive_access_tab() == page) {
    manager->fullscreen_controller()->OnTabClosing(page);
  }
}

// `visible_browser` is the window that showed the contents. The owner gets its
// active contents back only when it is another window: an owner that IS the
// showing window (a sealed Incognito viewport is its own space host) would
// rebind it into the island through its stock contents view, a presentation
// the transplant neither made nor reads back.
void DetachNativeContents(views::NativeViewHost *host,
                          content::WebContents *contents,
                          BrowserWindowInterface *visible_browser) {
  if (!contents) {
    return;
  }
  ReleasePageFullscreen(visible_browser, contents);
  Browser *owner = TransplantController::OwningBrowserOf(contents);
  const bool rebind_to_owner =
      owner && !IsInternalBrowser(owner) && owner != visible_browser &&
      owner->tab_strip_model()->GetActiveWebContents() == contents;
  if (!rebind_to_owner && !contents->IsBeingDestroyed()) {
    // Hide before detaching the NSView from the parent ui::Compositor so
    // BrowserCompositorMac transitions directly to HasNoCompositor instead of
    // transiently allocating and destroying a standalone RecyclableCompositor.
    contents->UpdateWebContentsVisibility(content::Visibility::HIDDEN);
  }
  if (host && host->native_view()) {
    host->Detach();
  }
  if (rebind_to_owner) {
    BrowserView *owner_view = BrowserView::GetBrowserViewForBrowser(owner);
    if (owner_view && owner_view->GetActiveContentsWebView()) {
      owner_view->GetActiveContentsWebView()->SetWebContents(contents);
    }
  }
  JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
      contents, /*transplanted=*/false);
  if (owner) {
    if (auto *modal_manager =
            web_modal::WebContentsModalDialogManager::FromWebContents(
                contents)) {
      modal_manager->SetDelegate(BrowserWindowModalDialogDelegate::From(owner));
    }
  }
}

// Whether a read-back receipt shows exactly the requested panes, in slot
// order: `second` is null for a Single.
bool Shows(const AttachmentReceipt &receipt, content::WebContents *first,
           content::WebContents *second = nullptr) {
  return receipt.verified && receipt.pane_count == (second ? 2u : 1u) &&
         receipt.panes[0] == first && receipt.panes[1] == second;
}

} // namespace

class PeekOverlayPresenter::ContentsObserver
    : public content::WebContentsObserver {
public:
  explicit ContentsObserver(PeekOverlayPresenter *presenter)
      : presenter_(presenter) {}

  using content::WebContentsObserver::Observe;

  void WebContentsDestroyed() override {
    content::WebContents *contents = web_contents();
    Observe(nullptr);
    presenter_->OnContentsDestroyed(contents);
  }

  void AboutToBeDiscarded(content::WebContents *new_contents) override {
    presenter_->OnContentsAboutToBeDiscarded(web_contents(), new_contents);
  }

  // The page surface is shown only once there is something to show: the first
  // visually-non-empty paint, or — for a document that never reports one (a
  // blank page, a download) — the load completing. Never hidden again on later
  // in-Peek navigations: Chromium keeps the old frame up until the new one
  // paints, which is the same rule.
  void DidFirstVisuallyNonEmptyPaint() override {
    presenter_->OnContentsPainted(web_contents());
  }
  void DocumentOnLoadCompletedInPrimaryMainFrame() override {
    presenter_->OnContentsPainted(web_contents());
  }

private:
  raw_ptr<PeekOverlayPresenter> presenter_;
};

PeekOverlayPresenter::PeekOverlayPresenter(TangentBrowserView *host_view)
    : tangent_view_(host_view),
      layer_(std::make_unique<PeekNativeLayer>()),
      stock_infobars_(std::make_unique<PeekStockInfoBars>(host_view)),
      observer_(std::make_unique<ContentsObserver>(this)) {}

PeekOverlayPresenter::~PeekOverlayPresenter() {
  if (observer_) {
    observer_->Observe(nullptr);
  }
  // Teardown is the only unconditional park: this viewport is disappearing,
  // so its exact attachment cannot remain visible. Logical Peek lifetime is
  // owned by WorkspaceState/coordinator and is not changed here.
  DetachWithoutReceipt();
  stock_infobars_.reset();
  layer_.reset();
  tangent_view_ = nullptr;
}

bool PeekOverlayPresenter::Matches(const PeekAttachmentTarget &target) const {
  return target_.generation != 0 && target.generation == target_.generation &&
         target.anchor_tab_id == target_.anchor_tab_id &&
         target.peek_tab_id == target_.peek_tab_id &&
         target.contents == target_.contents && target.home == target_.home;
}

int PeekOverlayPresenter::SuperviewHeight() const {
  // The widget's root view IS the content NSView in views' own DIP; its
  // height is the flip constant for every frame handed to the layer (the
  // NSView's bounds can be stale inside a setFrameSize update).
  if (!tangent_view_ || !tangent_view_->GetWidget() ||
      !tangent_view_->GetWidget()->GetRootView()) {
    return 0;
  }
  return tangent_view_->GetWidget()->GetRootView()->height();
}

PeekAttachmentReceipt PeekOverlayPresenter::VerifyAttached() const {
  PeekAttachmentReceipt receipt;
  receipt.target = target_;
  receipt.bounds = bounds_;
  receipt.corner_radius = corner_radius_;
  receipt.attached = attached_;
  if (!attached_ || !target_.contents || !layer_ || !tangent_view_ ||
      !tangent_view_->GetWidget()) {
    return receipt;
  }
  const gfx::NativeView native_view = target_.contents->GetNativeView();
  NSView *contents_view = native_view.GetNativeNSView();
  NSWindow *expected_window =
      tangent_view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  // Parentage is the layer's: the page NSView is hosted by the layer view, the
  // layer view is in this widget's window, and it is the FRONTMOST content
  // subview — above the GPUI overlay, which is the whole point of the layer. A
  // layer that slipped below the overlay is an unverified attachment, loudly,
  // never a silently covered page.
  receipt.parent_verified =
      native_view && contents_view && expected_window &&
      layer_->page_view() == native_view && layer_->PageViewIsHosted() &&
      [contents_view window] == expected_window && layer_->IsFrontmost();
  receipt.visibility_verified =
      target_.contents->GetVisibility() == content::Visibility::VISIBLE;
  if (receipt.parent_verified) {
    // Rule 8: bounds_ is the claim; the layer view's frame is the effect,
    // read back in widget top-down DIP. The melt is a transform on the layer
    // and never moves the frame, so this holds at every point of the motion.
    receipt.frame_verified =
        layer_->FrameInWidget(SuperviewHeight()) == bounds_;
  }
  return receipt;
}

PeekAttachmentReceipt
PeekOverlayPresenter::Attach(const PeekAttachmentTarget &target,
                             const gfx::Rect &bounds, int corner_radius) {
  if (!target.generation || !target.contents || !target.home || !layer_ ||
      !tangent_view_ || !tangent_view_->GetWidget() || bounds.IsEmpty()) {
    return {};
  }
  const InternalBrowserInfo *info =
      GetInternalBrowserInfo(target.home->GetSessionID().id());
  const base::Uuid *peek_id = TangentTabId::Get(target.contents);
  if (!info || info->role != InternalBrowserRole::kPeek ||
      info->peek_generation != target.generation ||
      info->peek_anchor_tab_id !=
          TangentTabId::FromBytes(target.anchor_tab_id).AsLowercaseString() ||
      !peek_id || TangentTabId::ToBytes(*peek_id) != target.peek_tab_id ||
      target.home->tab_strip_model()->count() != 1 ||
      target.home->tab_strip_model()->GetWebContentsAt(0) != target.contents) {
    return VerifyAttached();
  }

  if (target_.contents) {
    if (!Matches(target)) {
      return VerifyAttached();
    }
  } else {
    if (!target.contents->GetNativeView()) {
      return VerifyAttached();
    }
    target_ = target;
    observer_->Observe(target.contents);
  }
  bounds_ = bounds;
  corner_radius_ = std::max(0, corner_radius);
  if (!attached_) {
    // The page is unbound from its home (and the window's dialog routing
    // follows it) exactly as for a views-hosted attach — but it is hosted BARE:
    // no NativeViewHost, so the WebContents' RenderWidgetHostView never gets a
    // parent ui::Layer and keeps drawing through its own CALayer, which the
    // layer view carries above the GPUI overlay. The layer is inserted first so
    // the page NSView moves into a window in one step.
    if (!layer_->Insert(tangent_view_->GetWidget()->GetNativeView())) {
      return VerifyAttached();
    }
    if (!AttachNativeContents(/*host=*/nullptr, target_.contents,
                              target_.home, tangent_view_->browser())) {
      layer_->Remove();
      return VerifyAttached();
    }
    layer_->SetPageView(target_.contents->GetNativeView());
    attached_ = true;
    // A page that painted before this attach (a warm page, a reattach) is shown
    // at once; a cold one stays behind the plate until the observer reports its
    // first paint.
    page_painted_ = target_.contents->CompletedFirstVisuallyNonEmptyPaint();
    layer_->SetPageVisible(page_painted_);
  }
  ApplyLayout();
  target_.contents->UpdateWebContentsVisibility(content::Visibility::VISIBLE);
  tangent_view_->peek_presentation().OnAttachmentChanged();
  tangent_view_->InvalidateLayout();
  return VerifyAttached();
}

void PeekOverlayPresenter::DetachWithoutReceipt() {
  content::WebContents *contents = target_.contents;
  if (observer_) {
    observer_->Observe(nullptr);
  }
  // Its infobars leave with it.
  if (stock_infobars_) {
    stock_infobars_->Present(nullptr, {});
  }
  // The page leaves the layer first (so its NSView leaves the window through
  // the layer's removal exactly once), then its home gets it back; then the
  // layer itself leaves the content view. Plate colour and snapshot are
  // per-Peek facts and reset with the attachment; the reported presented
  // rect is kept (GPUI's fact about the next frame — the next attach applies
  // whatever was last reported).
  if (layer_) {
    layer_->ClearPageView();
  }
  DetachNativeContents(/*host=*/nullptr, contents,
                       tangent_view_ ? tangent_view_->browser() : nullptr);
  target_ = {};
  bounds_ = {};
  corner_radius_ = 0;
  attached_ = false;
  plate_color_ = SK_ColorBLACK;
  snapshot_png_.clear();
  page_painted_ = false;
  if (layer_) {
    layer_->Remove();
    layer_->SetPlateColor(plate_color_);
    layer_->SetSnapshot(snapshot_png_);
    layer_->SetPageVisible(false);
  }
  if (tangent_view_) {
    tangent_view_->peek_presentation().OnAttachmentChanged();
  }
}

PeekAttachmentReceipt
PeekOverlayPresenter::Park(const PeekAttachmentTarget &target) {
  if (!Matches(target) || !attached_) {
    return VerifyAttached();
  }
  content::WebContents *contents = target_.contents;
  DetachWithoutReceipt();

  PeekAttachmentReceipt receipt;
  receipt.target = target;
  receipt.attached = false;
  if (!contents || contents->IsBeingDestroyed()) {
    return receipt;
  }
  NSView *contents_view = contents->GetNativeView().GetNativeNSView();
  receipt.parent_verified = !contents_view || [contents_view window] == nil;
  receipt.visibility_verified =
      contents->GetVisibility() == content::Visibility::HIDDEN;
  if (tangent_view_) {
    tangent_view_->InvalidateLayout();
  }
  return receipt;
}

PeekAttachmentReceipt
PeekOverlayPresenter::SetBounds(const PeekAttachmentTarget &target,
                                const gfx::Rect &bounds, int corner_radius) {
  if (!Matches(target) || bounds.IsEmpty()) {
    return VerifyAttached();
  }
  bounds_ = bounds;
  corner_radius_ = std::max(0, corner_radius);
  ApplyLayout();
  return VerifyAttached();
}

void PeekOverlayPresenter::OnContentsPainted(content::WebContents *contents) {
  if (target_.contents != contents || page_painted_) {
    return;
  }
  page_painted_ = true;
  if (layer_ && attached_) {
    layer_->SetPageVisible(true);
  }
}

void PeekOverlayPresenter::OnContentsDestroyed(content::WebContents *contents) {
  if (target_.contents != contents) {
    return;
  }
  if (stock_infobars_) {
    stock_infobars_->Present(nullptr, {});
  }
  if (layer_) {
    layer_->ClearPageView();
    layer_->Remove();
  }
  target_ = {};
  bounds_ = {};
  corner_radius_ = 0;
  attached_ = false;
  plate_color_ = SK_ColorBLACK;
  snapshot_png_.clear();
  page_painted_ = false;
  if (layer_) {
    layer_->SetPageVisible(false);
  }
  if (tangent_view_) {
    tangent_view_->peek_presentation().OnAttachmentChanged();
    tangent_view_->InvalidateLayout();
  }
}

void PeekOverlayPresenter::OnContentsAboutToBeDiscarded(
    content::WebContents *old_contents, content::WebContents *new_contents) {
  // An in-place discard keeps this contents and its attachment.
  if (!new_contents || new_contents == old_contents ||
      target_.contents != old_contents) {
    return;
  }
  observer_->Observe(new_contents);
  target_.contents = new_contents;
  if (!attached_) {
    return;
  }
  // The dying page leaves the layer now. The replacement is attached one task
  // later: Chromium copies its navigation history and marks it discarded
  // only after this hook, so a reload here would load nothing.
  if (stock_infobars_) {
    stock_infobars_->Present(nullptr, {});
  }
  layer_->ClearPageView();
  page_painted_ = false;
  layer_->SetPageVisible(false);
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&PeekOverlayPresenter::FinishDiscardRebind,
                                weak_factory_.GetWeakPtr(), target_.generation,
                                new_contents->GetWeakPtr()));
}

void PeekOverlayPresenter::FinishDiscardRebind(
    uint64_t generation, base::WeakPtr<content::WebContents> contents) {
  if (!contents || !attached_ || !layer_ || !tangent_view_ ||
      target_.generation != generation || target_.contents != contents.get()) {
    return;
  }
  if (!AttachNativeContents(/*host=*/nullptr, contents.get(), target_.home,
                            tangent_view_->browser())) {
    // Fail closed to parked: the logical Peek survives, and the next placement
    // attaches it again.
    LOG(ERROR) << "tangent: discarded Peek replacement could not attach";
    DetachWithoutReceipt();
    return;
  }
  layer_->SetPageView(contents->GetNativeView());
  page_painted_ = contents->CompletedFirstVisuallyNonEmptyPaint();
  ApplyLayout();
  tangent_view_->peek_presentation().OnAttachmentChanged();
  tangent_view_->InvalidateLayout();
}

void PeekOverlayPresenter::SetPresentation(const gfx::Rect &presented,
                                           float snapshot_alpha,
                                           SkColor plate) {
  presented_ = presented;
  snapshot_alpha_ = snapshot_alpha;
  plate_color_ = SkColorSetA(plate, 0xFF);
  if (layer_ && attached_) {
    layer_->SetPlateColor(plate_color_);
    layer_->SetPresentation(presented_, snapshot_alpha_);
  }
}

void PeekOverlayPresenter::SetSnapshot(const std::vector<uint8_t> &png) {
  if (snapshot_png_ == png) {
    return;
  }
  snapshot_png_ = png;
  if (layer_) {
    layer_->SetSnapshot(snapshot_png_);
  }
}

// Re-pin every layer fact to the presenter's: frame (the settled page rect,
// flipped into the content view), bottom corners, plate, snapshot, and the
// last reported presentation. The attach calls it, SetBounds calls it, and
// the layout calls it once bounds settle (a window resize moves the island,
// and with it the page; the content view's height — the flip constant —
// changes too).
void PeekOverlayPresenter::ApplyLayout() {
  if (!layer_ || !attached_) {
    return;
  }
  layer_->SetCornerRadius(corner_radius_);
  layer_->SetPlateColor(plate_color_);
  layer_->SetSnapshot(snapshot_png_);
  layer_->SetPageVisible(page_painted_);
  layer_->SetFrame(bounds_, SuperviewHeight());
  layer_->SetPresentation(presented_, snapshot_alpha_);
  // The Peek tab's unowned infobars show over the top of its settled page.
  stock_infobars_->Present(target_.contents, bounds_);
}

// Per-pane destruction watch: each attached contents is observed so the pane
// is invalidated the instant the contents dies outside our own Detach-first
// close paths.
class TransplantController::PaneObserver : public content::WebContentsObserver {
public:
  explicit PaneObserver(TransplantController *controller)
      : controller_(controller) {}

  using content::WebContentsObserver::Observe;

  void WebContentsDestroyed() override {
    content::WebContents *contents = web_contents();
    Observe(nullptr);
    controller_->OnPaneContentsDestroyed(contents);
  }

  void AboutToBeDiscarded(content::WebContents *new_contents) override {
    controller_->OnPaneContentsReplacedByCarrier(web_contents(), new_contents);
  }

  // A press or a key in the page focuses its widget; a scroll never does,
  // so scrolling the other pane never makes it active.
  void OnWebContentsFocused(
      content::RenderWidgetHost * /*render_widget_host*/) override {
    controller_->OnPaneContentsFocused(web_contents());
  }

  void PrimaryPageChanged(content::Page & /*page*/) override {
    controller_->OnPaneNavigationChanged(web_contents());
  }

  void NavigationEntryCommitted(
      const content::LoadCommittedDetails & /*load_details*/) override {
    controller_->OnPaneNavigationChanged(web_contents());
  }

  void DidFirstVisuallyNonEmptyPaint() override {
    controller_->OnPanePainted(web_contents());
  }

  void DocumentOnLoadCompletedInPrimaryMainFrame() override {
    controller_->OnPanePainted(web_contents());
  }

  void DidStopLoading() override {
    controller_->OnPanePainted(web_contents());
  }

private:
  raw_ptr<TransplantController> controller_;
};

void TransplantController::OnPaneContentsFocused(
    content::WebContents *contents) {
  // Only the inactive pane of a split: the active pane's focus is the
  // presentation's own (the backend focuses it after every commit).
  if (!contents || !is_split() ||
      transplanted_contents() == contents || !HasAttachedPane(contents)) {
    return;
  }
  host_view_->OnInactivePaneFocused(contents);
}

void TransplantController::OnPaneNavigationChanged(
    content::WebContents *contents) {
  if (!contents || !host_view_) {
    return;
  }
  host_view_->UpdateSpaceEmptyState();
}

bool TransplantController::ShouldHideCompositorForTransition() const {
  return awaiting_compositor_commit_ || HasUnpaintedPane();
}

bool TransplantController::HasUnpaintedPane() const {
  for (const Pane &pane : panes_) {
    if (pane.contents && pane.awaiting_first_paint) {
      return true;
    }
  }
  return false;
}

void TransplantController::OnPanePainted(content::WebContents *contents) {
  if (!contents) {
    return;
  }
  bool changed = false;
  for (Pane &pane : panes_) {
    if (pane.contents == contents && pane.awaiting_first_paint) {
      pane.awaiting_first_paint = false;
      changed = true;
    }
  }
  if (!changed || HasUnpaintedPane()) {
    return;
  }
  paint_failsafe_timer_.Stop();
  if (awaiting_compositor_commit_) {
    RequestCompositorReveal();
  } else if (host_view_) {
    host_view_->SyncIslandCompositorVisibility();
  }
}

void TransplantController::BeginTransitionReveal() {
  awaiting_compositor_commit_ = true;
  ++reveal_generation_;
  paint_failsafe_timer_.Stop();
  compositor_failsafe_timer_.Stop();
  if (host_view_) {
    host_view_->SyncIslandCompositorVisibility();
    host_view_->InvalidateLayout();
    if (views::Widget *widget = host_view_->GetWidget()) {
      widget->LayoutRootViewIfNecessary();
    }
  }
  if (HasUnpaintedPane()) {
    // Safety net: if a cold page never reports first paint or load completion
    // (e.g. a stalled stream or download), reveal the compositor anyway.
    paint_failsafe_timer_.Start(
        FROM_HERE, base::Milliseconds(1500), this,
        &TransplantController::OnPaintFailsafeTimeout);
    return;
  }
  RequestCompositorReveal();
}

void TransplantController::OnPaintFailsafeTimeout() {
  for (Pane &pane : panes_) {
    pane.awaiting_first_paint = false;
  }
  if (awaiting_compositor_commit_) {
    RequestCompositorReveal();
  } else if (host_view_) {
    host_view_->SyncIslandCompositorVisibility();
  }
}

void TransplantController::RequestCompositorReveal() {
  const uint64_t expected_generation = reveal_generation_;
  views::Widget *widget = host_view_ ? host_view_->GetWidget() : nullptr;
  ui::Compositor *compositor = widget ? widget->GetCompositor() : nullptr;
  if (!compositor || !widget->IsVisible()) {
    FinishCompositorReveal(expected_generation);
    return;
  }
  compositor_failsafe_timer_.Start(
      FROM_HERE, base::Milliseconds(100),
      base::BindOnce(&TransplantController::FinishCompositorReveal,
                     weak_factory_.GetWeakPtr(), expected_generation));
  compositor->ScheduleDraw();
  compositor->RequestPresentationTimeForNextFrame(base::BindOnce(
      [](base::WeakPtr<TransplantController> self, uint64_t generation,
         const gfx::PresentationFeedback &) {
        if (self) {
          self->FinishCompositorReveal(generation);
        }
      },
      weak_factory_.GetWeakPtr(), expected_generation));
}

void TransplantController::FinishCompositorReveal(
    uint64_t expected_generation) {
  if (reveal_generation_ != expected_generation) {
    return;
  }
  compositor_failsafe_timer_.Stop();
  awaiting_compositor_commit_ = false;
  if (host_view_) {
    host_view_->SyncIslandCompositorVisibility();
  }
}

TransplantController::TransplantController(TangentBrowserView *host_view)
    : host_view_(host_view) {
  // The NativeViewHosts live at the front of the host view's child list so
  // their hosted content NSViews are the topmost content subviews (cover this
  // window's own ContentsWebView). The layout (TangentBrowserViewLayout)
  // positions them at the GPUI island rect and whitelists them from the
  // zeroing sweep. Pane 1's host is created lazily on the first split attach.
  // TangentNativeViewHost: the panes carry the island recede as a layer
  // transform; their NSView geometry must stay the untransformed bounds.
  auto host = std::make_unique<TangentNativeViewHost>();
  panes_[0].host = host_view_->AddChildView(std::move(host));
  panes_[0].stock = std::make_unique<PaneStockSurfaces>(host_view_);
  panes_[0].observer = std::make_unique<PaneObserver>(this);
  peek_ = std::make_unique<PeekOverlayPresenter>(host_view_);

  // A WebKit pane bypasses Chromium's RenderWidgetHost, so OnWebContentsFocused
  // never fires for it; subscribe to WebKit surface clicks/focus directly so
  // clicking into an inactive WebKit split pane activates it.
  webkit_focus_subscription_ = TangentContentEngine::AddSurfaceFocusedCallback(
      base::BindRepeating(&TransplantController::OnPaneContentsFocused,
                          base::Unretained(this)));
}

TransplantController::~TransplantController() {
  // The host view still owns the pane hosts at this point (members are
  // destroyed before the BrowserView base tears down child views). Detach the
  // NSViews so they do not dangle; do NOT re-bind to a possibly-closing home.
  for (Pane &pane : panes_) {
    if (pane.stock) {
      pane.stock->Present(nullptr);
    }
    if (pane.contents) {
      JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
          pane.contents, /*transplanted=*/false);
      // Teardown hide: the closing viewport's own claim is still recorded here
      // (Detach precedes UnregisterViewport) and by claim exclusivity it is the
      // only possible claimant — so the hide is deliberately UNCONDITIONAL, the
      // sole exception to the claims-aware rule. Without it a viewport close
      // mid-display leaves a parentless VISIBLE contents with no AppKit
      // callback to ever correct it. A split holds TWO such claims, so both
      // panes hide.
      if (!pane.contents->IsBeingDestroyed()) {
        pane.contents->UpdateWebContentsVisibility(content::Visibility::HIDDEN);
      }
    }
    if (pane.host && pane.host->native_view()) {
      pane.host->Detach();
    }
    pane.host = nullptr;
    pane.contents = nullptr;
  }
}

views::View *TransplantController::pane_host_view(int pane) const {
  return pane >= 0 && pane < kMaxPanes ? panes_[pane].host.get() : nullptr;
}

PaneStockSurfaces *TransplantController::stock_surfaces(int pane) const {
  return pane >= 0 && pane < kMaxPanes ? panes_[pane].stock.get() : nullptr;
}

views::View *
TransplantController::StockAnchorFor(content::WebContents *contents) const {
  for (int i = 0; i < kMaxPanes; ++i) {
    if (contents && panes_[i].contents == contents && panes_[i].stock &&
        pane_is_attached(i)) {
      return panes_[i].stock->anchor();
    }
  }
  return nullptr;
}

web_modal::WebContentsModalDialogHost *
TransplantController::StockDialogHostFor(content::WebContents *contents) const {
  views::View *const anchor = StockAnchorFor(contents);
  for (const Pane &pane : panes_) {
    if (anchor && pane.stock && pane.stock->anchor() == anchor) {
      return pane.stock->dialog_host();
    }
  }
  return nullptr;
}

bool TransplantController::OwnsStockSurfaceView(
    const views::View *view) const {
  return std::ranges::any_of(panes_, [view](const Pane &pane) {
    return pane.stock && pane.stock->Owns(view);
  });
}

content::WebContents *TransplantController::transplanted_contents() const {
  // The ACTIVE pane: a Single always occupies pane 0 with active_pane_ == 0;
  // a Split's active pane is set by ReplaceAttachedSplit. Existing callers'
  // semantics — commands/dialogs/focus target the active pane.
  return pane_contents(active_pane_);
}

content::WebContents *TransplantController::pane_contents(int pane) const {
  return pane >= 0 && pane < kMaxPanes ? panes_[pane].contents.get() : nullptr;
}

bool TransplantController::pane_is_attached(int pane) const {
  if ((pane < 0 || pane >= kMaxPanes) || !host_view_ || !host_view_->GetWidget() ||
      !panes_[pane].contents) {
    return false;
  }
  NSWindow *island_window =
      host_view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const gfx::NativeView native_view =
      TangentContentEngine::PresentedNativeView(panes_[pane].contents);
  NSView *contents_view = native_view.GetNativeNSView();
  return panes_[pane].host && panes_[pane].host->native_view() == native_view &&
         island_window && contents_view &&
         [contents_view window] == island_window;
}

// static
Browser *TransplantController::OwningBrowserOf(content::WebContents *contents) {
  // The tab's own Chromium ownership relationship: TabInterface ->
  // BrowserWindowInterface, re-derived fresh at every use. Null mid
  // detach/insert (no owner) and while the owner is closing — callers fail
  // closed for that interval. Never a BrowserList scan, never a cached copy,
  // which would go stale.
  tabs::TabInterface *tab =
      contents ? tabs::TabInterface::MaybeGetFromContents(contents) : nullptr;
  BrowserWindowInterface *window =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  if (!window || window->IsDeleteScheduled()) {
    return nullptr;
  }
  Browser *browser = tangent::BrowserForInterface(window);
  return browser && !tangent::IsCloseCommitted(browser) ? browser : nullptr;
}

size_t TransplantController::pane_count() const {
  return std::ranges::count_if(panes_, [](const Pane& pane) {
    return pane.contents != nullptr;
  });
}

bool TransplantController::MatchesPanes(
    const std::vector<content::WebContents*>& expected) const {
  if (expected.size() != pane_count()) {
    return false;
  }
  for (size_t i = 0; i < expected.size(); ++i) {
    if (pane_contents(i) != expected[i] || !pane_is_attached(i)) {
      return false;
    }
  }
  return true;
}

bool TransplantController::HasAttachedPane(content::WebContents* contents) const {
  for (int i = 0; i < kMaxPanes; ++i) {
    if (pane_contents(i) == contents && pane_is_attached(i)) {
      return true;
    }
  }
  return false;
}

void TransplantController::EnsurePaneHost(int index) {
  Pane& pane = panes_[index];
  if (pane.host || !host_view_) {
    return;
  }
  pane.host = host_view_->AddChildView(std::make_unique<TangentNativeViewHost>());
  pane.stock = std::make_unique<PaneStockSurfaces>(host_view_);
  pane.observer = std::make_unique<PaneObserver>(this);
}

bool TransplantController::AttachPane(int pane_index,
                                      content::WebContents *contents,
                                      Browser *home_browser) {
  Pane &pane = panes_[pane_index];
  if (!contents || !home_browser || !pane.host || pane.contents) {
    return false;
  }
  if (!contents->GetNativeView()) {
    return false;
  }

  // Capture paint readiness BEFORE AttachNativeContents triggers
  // ReloadIfDiscarded: a discarded/cold Chromium tab has no live renderer or
  // compositor frame yet, so keeping the compositor hidden until its first
  // paint stops the outgoing tab's stale pixels from lingering during Viz's
  // surface-sync deadline.
  const bool needs_first_paint =
      !TangentContentEngine::IsCarrier(contents) &&
      (!contents->GetPrimaryMainFrame()->IsRenderFrameLive() ||
       !contents->CompletedFirstVisuallyNonEmptyPaint());

  // One checked primitive owns home unbinding, NSView migration, explicit
  // visibility, discarded-tab loading, and modal-dialog rewiring for both
  // ordinary panes and Peek overlays.
  if (!AttachNativeContents(pane.host, contents, home_browser,
                            host_view_->browser())) {
    return false;
  }
  VLOG(1) << "tangent-diag: attach pane=" << pane_index
          << " contents=" << contents << " uuid=" << TabUuidForLog(contents)
          << " vis=" << static_cast<int>(contents->GetVisibility());
  pane.contents = contents;
  pane.awaiting_first_paint = needs_first_paint;
  // Held across time into a Browser we do not own: observe the contents (the
  // pane invalidates before anything can deref a freed WebContents). The owning
  // Browser is never cached — derived fresh via OwningBrowserOf at every use.
  pane.observer->Observe(contents);
  ScheduleAutoPip(contents, /*attached=*/true);
  // The tab's unowned infobars show where the tab does. Every pane that held
  // it has released it (claims are exclusive; a transfer detaches first).
  pane.stock->Present(contents);
  // A surface carries its own scrim layer, and may have missed the Peek's
  // last report while it was out of the window.
  if (const auto &peek = host_view_->peek_presentation().presentation()) {
    TangentContentEngine::ApplyScrim(contents, peek->scrim);
  }

  return true;
}

bool TransplantController::SyncPaneNativeView(content::WebContents *contents) {
  for (Pane &pane : panes_) {
    if (!contents || pane.contents != contents || !pane.host) {
      continue;
    }
    const gfx::NativeView wanted =
        TangentContentEngine::PresentedNativeView(contents);
    if (!wanted) {
      return false;
    }
    if (pane.host->native_view() != wanted) {
      if (pane.host->native_view()) {
        pane.host->Detach();
      }
      pane.host->Attach(wanted);
    }
    // Placed now, not on the next layout: the outgoing view has already left,
    // so a deferred frame would show the island empty.
    host_view_->InvalidateLayout();
    if (views::Widget *widget = host_view_->GetWidget()) {
      widget->LayoutRootViewIfNecessary();
    }
    return ReadAttached().verified;
  }
  return false;
}

void TransplantController::OnPaneContentsReplacedByCarrier(
    content::WebContents *old_contents, content::WebContents *carrier) {
  // Any other replacement is an ordinary discard: its destruction path runs.
  if (!carrier || carrier == old_contents ||
      !TangentContentEngine::IsCarrier(carrier)) {
    return;
  }
  for (Pane &pane : panes_) {
    if (pane.contents != old_contents) {
      continue;
    }
    // The NativeViewHost already holds the surface and stays as it is. The
    // carrier's tab helpers arrive during the model swap, so what needs them
    // waits for CompleteCarrierAttach.
    pane.stock->Present(nullptr);
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        old_contents, /*transplanted=*/false);
    pane.contents = carrier;
    pane.observer->Observe(carrier);
    return;
  }
}

bool TransplantController::CompleteCarrierAttach(
    content::WebContents *carrier) {
  for (Pane &pane : panes_) {
    if (!carrier || pane.contents != carrier) {
      continue;
    }
    if (auto *modal_manager =
            web_modal::WebContentsModalDialogManager::FromWebContents(
                carrier)) {
      modal_manager->SetDelegate(
          BrowserWindowModalDialogDelegate::From(host_view_->browser()));
    }
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        carrier, /*transplanted=*/true);
    pane.stock->Present(carrier);
    host_view_->InvalidateLayout();
    return ReadAttached().verified;
  }
  return false;
}

void TransplantController::DetachPane(int pane_index) {
  Pane &pane = panes_[pane_index];
  if (!pane.contents) {
    return;
  }
  content::WebContents *contents = pane.contents;
  Browser *owner = OwningBrowserOf(contents);
  VLOG(1) << "tangent-diag: detach pane=" << pane_index
          << " contents=" << contents << " uuid=" << TabUuidForLog(contents)
          << " vis=" << static_cast<int>(contents->GetVisibility())
          << " owner_active="
          << (owner &&
              owner->tab_strip_model()->GetActiveWebContents() == contents);
  pane.contents = nullptr;
  pane.awaiting_first_paint = false;
  pane.observer->Observe(nullptr);
  pane.stock->Present(nullptr);

  // The same primitive used by Peek parks the NSView parentless, rebinds only
  // a visible non-internal active owner, otherwise hides, and restores dialog
  // ownership to the tab's freshly derived current Browser.
  // Judge after visibility callbacks and the workspace commit, including
  // when the same native window now displays another host.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&surfaces::SurfaceAudit::CheckPageWidgets));
  ScheduleAutoPip(contents, /*attached=*/false);
  DetachNativeContents(pane.host, contents,
                       host_view_ ? host_view_->browser() : nullptr);
}

TransplantController::SavedPresentation
TransplantController::CapturePresentation() const {
  SavedPresentation saved;
  saved.ratio = split_ratio_;
  saved.active_pane = active_pane_;
  for (const Pane& pane : panes_) {
    if (pane.contents) {
      saved.panes.push_back({pane.contents, OwningBrowserOf(pane.contents)});
    }
  }
  return saved;
}

bool TransplantController::RestorePresentation(const SavedPresentation &saved) {
  if (saved.panes.empty()) {
    return Detach();
  }
  std::vector<content::WebContents*> expected;
  for (const TransplantPane& pane : saved.panes) {
    if (!pane.contents || !pane.home ||
        pane.home->tab_strip_model()->GetIndexOfWebContents(pane.contents) == TabStripModel::kNoTab ||
        !AttachPane(expected.size(), pane.contents, pane.home)) {
      Detach();
      return false;
    }
    expected.push_back(pane.contents);
  }
  active_pane_ = saved.active_pane;
  split_ratio_ = saved.ratio;
  return ReadAttached().verified && MatchesPanes(expected);
}

bool TransplantController::ReplaceAttached(content::WebContents *new_contents,
                                           Browser *new_home,
                                           bool *previous_restored) {
  bool unreported = true;
  bool &restored_out = previous_restored ? *previous_restored : unreported;
  restored_out = true;
  if (!new_contents || !new_home || !panes_[0].host) {
    return false;
  }
  if (!is_split() && panes_[0].contents == new_contents) {
    // Cheap no-op only after the retained native attachment is verified.
    if (!Shows(ReassertAttached(), new_contents)) {
      restored_out = false;
      return false;
    }
    return true;
  }

  // Remember the previous presentation (Single OR Split — the split dissolve
  // path replaces through here) so a failed attach can restore it whole
  // (strong guarantee — the coordinator commits only after this succeeds).
  const SavedPresentation previous = CapturePresentation();
  const bool detached = Detach();
  const bool has_native_view = detached && new_contents->GetNativeView();
  if (!has_native_view || !AttachPane(0, new_contents, new_home)) {
    LOG(ERROR) << "tangent-diag: replace contents=" << new_contents << " "
               << (!detached         ? "could not detach the previous one"
                   : !has_native_view ? "has no native view"
                                      : "could not attach");
    restored_out = RestorePresentation(previous);
    return false;
  }
  active_pane_ = 0;
  // Success is what AppKit shows, not what the attach call returned.
  if (!Shows(ReadAttached(), new_contents)) {
    LOG(ERROR) << "tangent-diag: replace attached contents=" << new_contents
               << " but the island does not show it; restoring";
    Detach();
    restored_out = RestorePresentation(previous);
    return false;
  }
  if (HasUnpaintedPane()) {
    BeginTransitionReveal();
  } else if (host_view_) {
    host_view_->SyncIslandCompositorVisibility();
    host_view_->InvalidateLayout();
    if (views::Widget *widget = host_view_->GetWidget()) {
      widget->LayoutRootViewIfNecessary();
    }
  }
  return true;
}

bool TransplantController::ReplaceAttachedSplit(
    const std::vector<TransplantPane> &request, int active_pane,
    double split_ratio, bool *previous_restored) {
  bool unreported = true;
  bool &restored_out = previous_restored ? *previous_restored : unreported;
  restored_out = true;
  if (!panes_[0].host || request.size() < 2 || request.size() > kMaxPanes ||
      static_cast<size_t>(active_pane) >= request.size()) {
    return false;
  }
  std::vector<content::WebContents*> expected;
  bool same = request.size() == pane_count();
  for (const auto& pane : request) {
    if (!pane.contents || !pane.home || !pane.contents->GetNativeView() ||
        std::ranges::contains(expected, pane.contents.get())) {
      return false;
    }
    same &= pane_contents(expected.size()) == pane.contents;
    expected.push_back(pane.contents);
  }
  if (same) {
    // The currently attached split. Adopt the (possibly moved) active pane
    // and ratio — the active-flip path deliberately needs no native
    // re-attach — and re-assert the NSViews/visibility like every other
    // same-contents funnel.
    if (active_pane_ != active_pane) {
      ReleasePageFullscreen(host_view_->browser(), transplanted_contents());
    }
    active_pane_ = active_pane;
    split_ratio_ = split_ratio;
    if (!ReassertAttached().verified || !MatchesPanes(expected)) {
      restored_out = false;
      return false;
    }
    host_view_->InvalidateLayout();
    return true;
  }

  const SavedPresentation previous = CapturePresentation();
  bool attached = Detach();
  for (size_t i = 0; attached && i < request.size(); ++i) {
    EnsurePaneHost(i);
    attached = AttachPane(i, request[i].contents, request[i].home);
  }
  if (!attached || !ReadAttached().verified || !MatchesPanes(expected)) {
    Detach();
    restored_out = RestorePresentation(previous);
    return false;
  }
  active_pane_ = active_pane;
  split_ratio_ = split_ratio;
  if (HasUnpaintedPane()) {
    BeginTransitionReveal();
  } else if (host_view_) {
    host_view_->SyncIslandCompositorVisibility();
    host_view_->InvalidateLayout();
    if (views::Widget *widget = host_view_->GetWidget()) {
      widget->LayoutRootViewIfNecessary();
    }
  }
  return true;
}

bool TransplantController::Detach() {
  std::vector<content::WebContents*> detached;
  for (const auto& pane : panes_) {
    if (pane.contents) {
      detached.push_back(pane.contents);
    }
  }
  paint_failsafe_timer_.Stop();
  compositor_failsafe_timer_.Stop();
  awaiting_compositor_commit_ = false;
  ++reveal_generation_;
  for (int i = kMaxPanes - 1; i >= 0; --i) {
    DetachPane(i);
  }
  active_pane_ = 0;

  // The detach receipt is read back, never inferred from cleared pointers.
  NSWindow *island_window =
      host_view_ && host_view_->GetWidget()
          ? host_view_->GetWidget()->GetNativeWindow().GetNativeNSWindow()
          : nil;
  for (const Pane &pane : panes_) {
    if (pane.contents || (pane.host && pane.host->native_view())) {
      return false;
    }
  }
  for (content::WebContents *contents : detached) {
    NSView *view =
        contents ? contents->GetNativeView().GetNativeNSView() : nil;
    if (view && island_window && [view window] == island_window) {
      LOG(ERROR) << "tangent-diag: detached contents=" << contents
                 << " is still parented in the island";
      return false;
    }
  }
  if (host_view_) {
    host_view_->SyncIslandCompositorVisibility();
  }
  return true;
}

AttachmentReceipt TransplantController::ReadAttached() const {
  AttachmentReceipt receipt;
  receipt.active_pane = active_pane_;
  NSWindow *island_window =
      host_view_ && host_view_->GetWidget()
          ? host_view_->GetWidget()->GetNativeWindow().GetNativeNSWindow()
          : nil;
  bool verified = island_window != nil;
  for (size_t i = 0; i < panes_.size(); ++i) {
    const Pane &pane = panes_[i];
    receipt.panes[i] = pane.contents;
    if (!pane.contents) {
      continue;
    }
    ++receipt.pane_count;
    const gfx::NativeView native_view =
        TangentContentEngine::PresentedNativeView(pane.contents);
    NSView *contents_view = native_view.GetNativeNSView();
    if (!island_window || !contents_view || !pane.host ||
        pane.host->native_view() != native_view ||
        [contents_view window] != island_window) {
      verified = false;
    }
  }
  receipt.verified = verified && receipt.pane_count > 0 &&
                     !std::exchange(fail_next_read_back_for_testing_, false);
  return receipt;
}

void TransplantController::FailNextAttachmentReadBackForTesting() {
  CHECK_IS_TEST();
  fail_next_read_back_for_testing_ = true;
}

AttachmentReceipt TransplantController::ReassertAttached() {
  const AttachmentReceipt receipt = ReadAttached();
  if (!host_view_ || !host_view_->GetWidget()) {
    return receipt;
  }
  NSWindow *island_window =
      host_view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  if (!island_window) {
    return receipt;
  }
  for (Pane &pane : panes_) {
    if (!pane.contents) {
      continue;
    }
    const gfx::NativeView native_view =
        TangentContentEngine::PresentedNativeView(pane.contents);
    NSView *contents_view = native_view.GetNativeNSView();
    if (!contents_view || !pane.host ||
        pane.host->native_view() != native_view) {
      continue;
    }
    if ([contents_view window] == island_window) {
      // Still parented at the island — the cheap no-op for the NSView. The
      // VISIBILITY may still be wrong: a coalesced occlusion downgrade
      // (display sleep, fully covered window — the checker is asynchronous)
      // or an explicit HIDDEN that landed after the last VISIBLE assert
      // leaves the render widget hidden and its surface evicted while the
      // NSView is correctly parented. Every Attach/ReplaceAttached of the
      // same contents funnels through this early-return, so without
      // re-asserting here the contents can NEVER be re-shown (grey island;
      // reload runs but a hidden widget submits no frames). Re-assert only
      // when the island window is actually on screen and unoccluded, so this
      // never fights genuine occlusion bookkeeping.
      if (pane.contents->GetVisibility() != content::Visibility::VISIBLE &&
          [island_window isVisible] &&
          ([island_window occlusionState] & NSWindowOcclusionStateVisible)) {
        VLOG(1) << "tangent-diag: reassert(no-op parent) re-showing contents="
                << pane.contents << " uuid=" << TabUuidForLog(pane.contents)
                << " stuck_vis="
                << static_cast<int>(pane.contents->GetVisibility());
        pane.contents->UpdateWebContentsVisibility(
            content::Visibility::VISIBLE);
      }
      // An in-place discard leaves this attachment exactly as it was, so this
      // early-return is the only path that can bring the page back.
      ReloadIfDiscarded(pane.contents);
      continue;
    }
    // Post-seam invariant: native view attachment has ONE writer — this
    // controller. The hidden-BrowserView steal is prevented at the source
    // (ShouldBindActiveContentsToBrowserView), so a foreign parent here is an
    // authority violation to be fixed at its source, never repaired.
    // LOG(DFATAL): fails DCHECK-enabled builds, loud in release logs.
    LOG(DFATAL) << "tangent: displayed contents NSView reparented away from "
                   "the island — steal-prevention invariant violated. contents="
                << pane.contents << " uuid=" << TabUuidForLog(pane.contents)
                << " foreign_window=" << (__bridge void *)[contents_view window]
                << " vis=" << static_cast<int>(pane.contents->GetVisibility());
  }
  return receipt;
}

void TransplantController::OnPaneContentsDestroyed(
    content::WebContents *contents) {
  // A pane's contents is being destroyed OUTSIDE our own Detach-first close
  // paths (home browser window closed, renderer-initiated window.close(),
  // profile teardown, discard swap). The WebContentsView (and its NSView)
  // still exists at this notification, so free the NativeViewHost cleanly —
  // but never re-bind into the home ContentsWebView (the home may be dying
  // too, and re-binding a doomed contents helps nobody).
  int index = -1;
  for (int i = 0; i < kMaxPanes; ++i) {
    if (panes_[i].contents == contents) {
      index = i;
      break;
    }
  }
  if (index < 0) {
    return;
  }
  Pane &pane = panes_[index];
  VLOG(1) << "tangent-diag: transplanted contents destroyed under island, "
             "pane="
          << index << " contents=" << contents
          << " uuid=" << TabUuidForLog(contents)
          << " (discard swap or external teardown; OnTransplantLost refresh "
             "follows)";
  pane.contents = nullptr;
  pane.awaiting_first_paint = false;
  pane.observer->Observe(nullptr);
  if (pane.stock) {
    pane.stock->Present(nullptr);
  }
  if (contents) {
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        contents, /*transplanted=*/false);
  }
  if (pane.host && pane.host->native_view()) {
    pane.host->Detach();
  }
  // Compact the surviving hosts in visual order before deferred refresh.
  for (int i = index; i + 1 < kMaxPanes && panes_[i + 1].contents; ++i) {
    std::swap(panes_[i], panes_[i + 1]);
  }
  if (active_pane_ > index) {
    --active_pane_;
  } else if (active_pane_ == index) {
    active_pane_ = 0;
  }
  // The host window lost (part of) its display; let it re-orchestrate
  // (re-resolve the committed presentation or fall into the space's empty
  // state). Deferred inside — we are mid WebContents teardown.
  if (!HasUnpaintedPane()) {
    paint_failsafe_timer_.Stop();
    if (!has_transplant()) {
      compositor_failsafe_timer_.Stop();
      awaiting_compositor_commit_ = false;
      ++reveal_generation_;
    } else if (awaiting_compositor_commit_) {
      RequestCompositorReveal();
    }
  }
  if (host_view_) {
    host_view_->SyncIslandCompositorVisibility();
    host_view_->InvalidateLayout();
    host_view_->OnTransplantLost();
  }
}

void TransplantController::LoadInCurrent(const GURL &url) {
  content::WebContents *contents = transplanted_contents();
  if (!contents || !url.is_valid()) {
    return;
  }
  if (TangentContentEngine::RouteLoad(contents, url)) {
    return;
  }
  contents->GetController().LoadURL(url, content::Referrer(),
                                    ui::PAGE_TRANSITION_TYPED, std::string());
}

} // namespace tangent
