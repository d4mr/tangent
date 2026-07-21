// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_content_transplant.h"

#import <AppKit/AppKit.h>

#include <memory>
#include <utility>

#include "base/functional/bind.h"
#include "base/logging.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/views/frame/contents_web_view.h"
#include "chrome/browser/ui/web_modal/browser_window_modal_dialog_delegate.h"
#include "components/web_modal/web_contents_modal_dialog_manager.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/visibility.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/referrer.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/base/page_transition_types.h"
#include "ui/views/controls/native/native_view_host.h"

namespace tangent {

namespace {

// Diagnostic-only uuid rendering; never stamps an identity (GetOrCreate is
// forbidden here — a fresh discard-replacement contents must reach the
// migration seam in TangentBrowserView::OnTabStripModelChanged unstamped).
std::string TabUuidForLog(content::WebContents* contents) {
  const base::Uuid* uuid = TangentTabId::Get(contents);
  return uuid ? uuid->AsLowercaseString() : std::string("none");
}

// A command can move a transplanted tab to another Browser before the visible
// host releases its native view. Never assume the Browser recorded at Attach
// time still owns it; resolve current TabStripModel ownership at Detach time.
Browser* FindOwningBrowser(content::WebContents* contents) {
  if (!contents) {
    return nullptr;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->IsDeleteScheduled()) {
      continue;
    }
    Browser* candidate = window->GetBrowserForMigrationOnly();
    if (!candidate || candidate->IsAttemptingToCloseBrowser()) {
      continue;
    }
    if (candidate->tab_strip_model()->GetIndexOfWebContents(contents) !=
        TabStripModel::kNoTab) {
      return candidate;
    }
  }
  return nullptr;
}

}  // namespace

TransplantController::TransplantController(TangentBrowserView* host_view)
    : host_view_(host_view) {
  // The NativeViewHost lives at the front of the host view's child list so its
  // hosted content NSView is the topmost content subview (covers this window's
  // own ContentsWebView). The layout (TangentBrowserViewLayout) positions it at
  // the GPUI island rect and whitelists it from the zeroing sweep.
  auto host = std::make_unique<views::NativeViewHost>();
  transplant_host_ = host_view_->AddChildView(std::move(host));
}

TransplantController::~TransplantController() {
  home_close_subscription_ = {};
  // The host view still owns transplant_host_ at this point (members are
  // destroyed before the BrowserView base tears down child views). Detach the
  // NSView so it does not dangle; do NOT re-bind to a possibly-closing home.
  if (transplanted_contents_) {
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        transplanted_contents_, /*transplanted=*/false);
    // Teardown hide (plan 1.2): the closing viewport's own claim is still
    // recorded here (Detach precedes UnregisterViewport) and by claim
    // exclusivity it is the only possible claimant — so the hide is
    // deliberately UNCONDITIONAL, the sole exception to the claims-aware
    // rule. Without it a viewport close mid-display leaves a parentless
    // VISIBLE contents with no AppKit callback to ever correct it.
    if (!transplanted_contents_->IsBeingDestroyed()) {
      transplanted_contents_->UpdateWebContentsVisibility(
          content::Visibility::HIDDEN);
    }
  }
  if (transplant_host_ && transplant_host_->native_view()) {
    transplant_host_->Detach();
  }
  transplant_host_ = nullptr;
  transplanted_contents_ = nullptr;
  home_browser_ = {};
}

views::View* TransplantController::content_host_view() const {
  return transplant_host_;
}

Browser* TransplantController::home_browser() const {
  BrowserWindowInterface* window = home_browser_.get();
  if (!window || window->IsDeleteScheduled()) {
    return nullptr;
  }
  Browser* browser = window->GetBrowserForMigrationOnly();
  return browser && !browser->IsAttemptingToCloseBrowser() ? browser : nullptr;
}

void TransplantController::Attach(content::WebContents* contents,
                                  Browser* home_browser,
                                  bool focus) {
  if (!contents || !home_browser || !transplant_host_) {
    return;
  }
  if (transplanted_contents_ == contents) {
    // Already recorded — but the NSView may have been re-claimed by the
    // home's hidden BrowserView since (host activation change). Re-assert
    // instead of blindly no-opping.
    ReassertAttached();
    if (focus) {
      contents->Focus();
    }
    return;
  }
  // Restore any previous transplant to its own home first.
  Detach();

  // 1. Post-seam invariant: an internal home's
  //    BrowserView never binds contents (ShouldBindActiveContentsToBrowserView
  //    suppresses every bind path), so there is nothing to free here. The
  //    DCHECK turns the old assumption into a checked invariant. A
  //    NON-internal home (move-to-window interplay) may legitimately hold a
  //    binding; free it for clean ViewsHostable bookkeeping.
  BrowserView* home_view = BrowserView::GetBrowserViewForBrowser(home_browser);
  if (IsInternalBrowser(home_browser)) {
    DCHECK(!home_view || !home_view->contents_web_view() ||
           !home_view->contents_web_view()->web_contents())
        << "internal home BrowserView holds a contents binding — the "
           "steal-prevention seam is being bypassed";
  } else if (home_view && home_view->contents_web_view()) {
    home_view->contents_web_view()->SetWebContents(nullptr);
  }

  // 2. Reparent the WebContentsViewCocoa NSView into this visible window via
  //    the NativeViewHost/ViewsHostable path (SetParentNSView +
  //    MigrateNSViewBridge + accessibility re-point all happen inside
  //    NativeViewHostMac::AttachNativeView).
  transplant_host_->Attach(contents->GetNativeView());
  // 2b. Assert VISIBLE explicitly.
  //     Findings, pinned: on macOS WebContents visibility is driven by the
  //     APPKIT HIERARCHY, not by TabStripModel activation —
  //     WebContentsViewCocoa's -viewDidMoveToWindow / occlusion callbacks
  //     call updateWebContentsVisibility, which reports kVisible for a view
  //     parented in an on-screen window (content/app_shim_remote_cocoa/
  //     web_contents_view_cocoa.mm). A model-INACTIVE tab attached to a
  //     visible island therefore renders, ticks rAF, keeps audio, and is
  //     discard-protected exactly like an active one. Assert it explicitly
  //     because the occlusion checker's kOccluded path is
  //     coalesced/asynchronous (1s delay), so relying on the notification
  //     is timing dependent. (Historical note: this comment once described
  //     a second reason — the hidden BrowserView "steal" re-hiding the
  //     contents. The steal is now prevented at the source
  //, and
  //     characterization showed the re-hide claim was wrong anyway: a
  //     never-displayed bound contents stayed VISIBLE.)
  contents->UpdateWebContentsVisibility(content::Visibility::VISIBLE);
  // 2c. Displayed ⇒ loaded. A discarded tab (TabLifecycleUnit::FinishDiscard)
  //     arrives as a freshly swapped WebContents with no renderer process and
  //     needs_reload deliberately false; Chromium's reload-on-activation runs
  //     ONLY through TabLifecycleUnit::SetFocused, which is driven by the
  //     focused browser window's active tab — and a hidden space host is
  //     never the focused browser, so no Chromium path ever reloads it here.
  //     Without this, attaching a discarded tab presents a permanently blank
  //     (grey) island. The renderer-liveness check makes this a no-op for
  //     anything already loaded (WasDiscarded can linger across the reload).
  if (contents->WasDiscarded() &&
      !contents->GetPrimaryMainFrame()->IsRenderFrameLive()) {
    VLOG(1) << "tangent-diag: attach loading discarded contents=" << contents;
    contents->GetController().SetNeedsReload();
    contents->GetController().LoadIfNecessary();
  }
  VLOG(1) << "tangent-diag: attach contents=" << contents
          << " uuid=" << TabUuidForLog(contents)
          << " vis=" << static_cast<int>(contents->GetVisibility())
          << " focus=" << focus;
  transplanted_contents_ = contents;
  home_browser_ = home_browser->GetWeakPtr();
  // Both pointers are now held across time into a Browser we do not own:
  // observe the contents (WebContentsDestroyed clears the transplant before
  // anything can deref a freed WebContents) and the home Browser's close
  // (backstop for home_browser_; tabs die before the Browser does, so the
  // contents observer normally fires first).
  Observe(contents);
  home_close_subscription_ = home_browser->RegisterBrowserDidClose(
      base::BindRepeating(&TransplantController::OnHomeBrowserDidClose,
                          weak_factory_.GetWeakPtr()));

  // 3. Rewire JS dialogs (alert/confirm/prompt) so they SHOW, and show at the
  //    visible island, for this transplanted tab. Two independent Chromium
  //    gates otherwise misfire because the foreign contents is not in the
  //    visible window's tab strip:
  //      a) Anchoring: point the contents' WebContentsModalDialogManager at the
  //         VISIBLE browser's delegate. Its GetWebContentsModalDialogHostFor()
  //         finds no matching ContentsContainerView (the foreign contents isn't
  //         in the visible multi_contents_view) and falls back to the active
  //         contents container's host, which the layout positions at the
  //         visible island rect -- instead of the hidden home window's
  //         offscreen host.
  //      b) Foremost gate: register the contents so TabModalDialogManager's
  //         IsWebContentsForemost() reports it as foremost rather than
  //         suppressing the dialog as a background alert.
  //    Both are undone in Detach(). (beforeunload is app-modal and already
  //    parents to this now-visible NSWindow via GetTopLevelNativeWindow(), so
  //    it needs no rewire.)
  if (auto* modal_manager =
          web_modal::WebContentsModalDialogManager::FromWebContents(contents)) {
    modal_manager->SetDelegate(
        BrowserWindowModalDialogDelegate::From(host_view_->browser()));
  }
  JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
      contents, /*transplanted=*/true);

  // 4. First responder in the now-visible NSWindow — only when the caller is
  //    a user-initiated attach. The workspace presentation backend attaches
  //    without focus and focuses after logical commit.
  if (focus) {
    contents->Focus();
  }

  // 5. Size to the island rect (the layout keeps it synced from here on).
  host_view_->InvalidateLayout();
}

bool TransplantController::ReplaceAttached(content::WebContents* new_contents,
                                           Browser* new_home) {
  if (!new_contents || !new_home || !transplant_host_) {
    return false;
  }
  if (transplanted_contents_ == new_contents) {
    // Cheap no-op unless the host's hidden BrowserView re-claimed the NSView
    // on a host activation change — then re-parent it back to the island.
    ReassertAttached();
    return transplanted_contents_ == new_contents;
  }

  // Remember the previous attachment so a failed attach can restore it
  // (strong guarantee — the coordinator commits only after this succeeds).
  content::WebContents* old_contents = transplanted_contents_;
  Browser* old_home = home_browser();
  Detach();

  if (!new_contents->GetNativeView()) {
    // Restore the previous presentation before reporting failure. The old
    // contents was attached moments ago; if it died in between, there is
    // nothing to restore and the viewport legitimately shows Landing.
    if (old_contents && old_home &&
        old_home->tab_strip_model()->GetIndexOfWebContents(old_contents) !=
            TabStripModel::kNoTab) {
      Attach(old_contents, old_home, /*focus=*/false);
    }
    return false;
  }
  Attach(new_contents, new_home, /*focus=*/false);
  if (transplanted_contents_ != new_contents) {
    if (old_contents && old_home &&
        old_home->tab_strip_model()->GetIndexOfWebContents(old_contents) !=
            TabStripModel::kNoTab) {
      Attach(old_contents, old_home, /*focus=*/false);
    }
    return false;
  }
  return true;
}

void TransplantController::Detach() {
  if (!transplanted_contents_) {
    return;
  }
  content::WebContents* contents = transplanted_contents_;
  Browser* owner = FindOwningBrowser(contents);
  VLOG(1) << "tangent-diag: detach contents=" << contents
          << " uuid=" << TabUuidForLog(contents)
          << " vis=" << static_cast<int>(contents->GetVisibility())
          << " owner_active="
          << (owner && owner->tab_strip_model()->GetActiveWebContents() ==
                           contents);
  transplanted_contents_ = nullptr;
  home_browser_ = {};
  Observe(nullptr);
  home_close_subscription_ = {};

  // Detach from the visible window. ViewsHostableDetach parks the NSView
  // PARENTLESS ([ns_view removeFromSuperview]; the contentView-restore path
  // in NativeViewHostMac never applies to a WebContents NSView, which is a
  // subview, not a contentView). Parentless + HIDDEN is the stock
  // background-tab steady state.
  if (transplant_host_ && transplant_host_->native_view()) {
    transplant_host_->Detach();
  }
  // Re-bind ONLY into a NON-internal owner whose active tab this still is
  // (the move-tab-to-visible-window case: that Browser's normal
  // tab-selection path owns its ContentsWebView binding). Internal owners
  // never bind (steal-prevention seam) — they fall through to the explicit
  // HIDDEN branch regardless of model-active state.
  if (owner && !IsInternalBrowser(owner) &&
      owner->tab_strip_model()->GetActiveWebContents() == contents) {
    BrowserView* owner_view = BrowserView::GetBrowserViewForBrowser(owner);
    if (owner_view && owner_view->contents_web_view()) {
      owner_view->contents_web_view()->SetWebContents(contents);
    }
  } else if (!contents->IsBeingDestroyed()) {
    // Model-INACTIVE contents returning to the hidden home (the ordinary
    // multi-window same-space detach): no Chromium view path hides it —
    // ViewsHostableDetach parks the NSView in the never-shown home NSWindow
    // and the occlusion machinery's kOccluded downgrade is coalesced and
    // asynchronous. Hide explicitly so an undisplayed tab never keeps
    // rendering/rAF/discard-protection as if it were still on screen.
    contents->UpdateWebContentsVisibility(content::Visibility::HIDDEN);
  }

  // Undo the JS-dialog transplant wiring (symmetric with Attach step 3): stop
  // treating the contents as foremost and restore its modal-dialog delegate to
  // the Browser that owns the tab now (which may differ from its original
  // headless home after a move-to-window command).
  JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
      contents, /*transplanted=*/false);
  if (owner) {
    if (auto* modal_manager =
            web_modal::WebContentsModalDialogManager::FromWebContents(
                contents)) {
      modal_manager->SetDelegate(BrowserWindowModalDialogDelegate::From(owner));
    }
  }
}

void TransplantController::ReassertAttached() {
  if (!transplanted_contents_ || !transplant_host_ || !host_view_ ||
      !host_view_->GetWidget()) {
    return;
  }
  NSView* contents_view =
      transplanted_contents_->GetNativeView().GetNativeNSView();
  NSWindow* island_window =
      host_view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  if (!contents_view || !island_window) {
    return;
  }
  if ([contents_view window] == island_window) {
    // Still parented at the island — the cheap no-op for the NSView. The
    // VISIBILITY may still be wrong: a coalesced occlusion downgrade (display
    // sleep, fully covered window — the checker is asynchronous) or an
    // explicit HIDDEN that landed after the last VISIBLE assert leaves the
    // render widget hidden and its surface evicted while the NSView is
    // correctly parented. Every Attach/ReplaceAttached of the same contents
    // funnels through this early-return, so without re-asserting here the
    // contents can NEVER be re-shown (grey island; reload runs but a hidden
    // widget submits no frames). Re-assert only when the island window is
    // actually on screen and unoccluded, so this never fights genuine
    // occlusion bookkeeping.
    if (transplanted_contents_->GetVisibility() !=
            content::Visibility::VISIBLE &&
        [island_window isVisible] &&
        ([island_window occlusionState] & NSWindowOcclusionStateVisible)) {
      VLOG(1) << "tangent-diag: reassert(no-op parent) re-showing contents="
              << transplanted_contents_ << " uuid="
              << TabUuidForLog(transplanted_contents_) << " stuck_vis="
              << static_cast<int>(transplanted_contents_->GetVisibility());
      transplanted_contents_->UpdateWebContentsVisibility(
          content::Visibility::VISIBLE);
    }
    return;
  }
  // Post-seam invariant: native view attachment has
  // ONE writer — this controller. The hidden-BrowserView steal this branch
  // used to repair is prevented at the source
  // (ShouldBindActiveContentsToBrowserView), so a foreign parent here is an
  // authority violation to be fixed at its source, never repaired
  //. LOG(DFATAL): fails DCHECK-enabled builds, loud in
  // release logs.
  LOG(DFATAL) << "tangent: displayed contents NSView reparented away from "
                 "the island — steal-prevention invariant violated. contents="
              << transplanted_contents_
              << " uuid=" << TabUuidForLog(transplanted_contents_)
              << " foreign_window=" << (__bridge void*)[contents_view window]
              << " vis="
              << static_cast<int>(transplanted_contents_->GetVisibility());
}

void TransplantController::WebContentsDestroyed() {
  // The transplanted contents is being destroyed OUTSIDE our own
  // Detach-first close paths (home browser window closed, renderer-initiated
  // window.close(), profile teardown). The WebContentsView (and its NSView)
  // still exists at this notification, so free the NativeViewHost cleanly —
  // but never re-bind into the home ContentsWebView (the home may be dying
  // too, and re-binding a doomed contents helps nobody).
  content::WebContents* contents = transplanted_contents_;
  VLOG(1) << "tangent-diag: transplanted contents destroyed under island, "
             "contents="
          << contents << " uuid=" << TabUuidForLog(contents)
          << " (discard swap or external teardown; OnTransplantLost refresh "
             "follows)";
  transplanted_contents_ = nullptr;
  home_browser_ = {};
  Observe(nullptr);
  home_close_subscription_ = {};
  if (contents) {
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        contents, /*transplanted=*/false);
  }
  if (transplant_host_ && transplant_host_->native_view()) {
    transplant_host_->Detach();
  }
  // The host window is now display-less for its foreign space; let it
  // re-orchestrate (re-transplant a surviving home tab or fall into the
  // space's empty state). Deferred inside — we are mid WebContents teardown.
  if (host_view_) {
    host_view_->OnTransplantLost();
  }
}

void TransplantController::OnHomeBrowserDidClose(
    BrowserWindowInterface* browser) {
  // Tabs are destroyed before the Browser finishes closing, so
  // WebContentsDestroyed normally already cleared everything and this is a
  // no-op. It exists so `home_browser_` STRUCTURALLY cannot dangle (e.g. a
  // contents moved out of the home strip by some future path, leaving the
  // home to close with the transplant still recorded).
  // The subscription is bound to exactly the current home and is replaced on
  // every Attach, so the callback itself is the identity proof. The weak
  // Browser pointer may already be invalid by this notification.
  home_browser_ = {};
  home_close_subscription_ = {};
  if (transplanted_contents_) {
    // The contents may outlive its Browser only if something re-parented it;
    // the island NSView is no longer backed by a live home. Drop the
    // transplant without re-binding.
    content::WebContents* contents = transplanted_contents_;
    transplanted_contents_ = nullptr;
    Observe(nullptr);
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        contents, /*transplanted=*/false);
    if (transplant_host_ && transplant_host_->native_view()) {
      transplant_host_->Detach();
    }
    if (host_view_) {
      host_view_->OnTransplantLost();
    }
  }
}

void TransplantController::LoadInCurrent(const GURL& url) {
  if (!transplanted_contents_ || !url.is_valid()) {
    return;
  }
  transplanted_contents_->GetController().LoadURL(
      url, content::Referrer(), ui::PAGE_TRANSITION_TYPED, std::string());
}

}  // namespace tangent
