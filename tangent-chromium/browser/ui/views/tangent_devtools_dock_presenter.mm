// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_devtools_dock_presenter.h"

#import <AppKit/AppKit.h>

#include <algorithm>
#include <memory>

#include "base/check.h"
#include "chrome/browser/ui/views/frame/scrim_view.h"
#include "chrome/browser/ui/web_modal/browser_window_modal_dialog_delegate.h"
#include "components/web_modal/web_contents_modal_dialog_manager.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "ui/views/controls/webview/webview.h"
#include "ui/views/focus/external_focus_tracker.h"
#include "ui/views/focus/focus_manager.h"
#include "ui/views/view.h"
#include "ui/views/widget/widget.h"

namespace tangent {

TangentDevToolsDockPresenter::TangentDevToolsDockPresenter(
    TangentBrowserView* browser_view)
    : browser_view_(browser_view) {
  CHECK(browser_view_);
  for (PaneEndpoint& pane : panes_) {
    auto web_view = std::make_unique<views::WebView>();
    web_view->set_allow_accelerators(true);
    pane.web_view = browser_view_->AddChildView(std::move(web_view));
    pane.web_view->SetVisible(false);

    auto scrim = std::make_unique<ScrimView>();
    pane.scrim = browser_view_->AddChildView(std::move(scrim));
    pane.scrim->SetVisible(false);
  }
}

TangentDevToolsDockPresenter::~TangentDevToolsDockPresenter() {
  DetachAll();
  for (PaneEndpoint& pane : panes_) {
    pane.web_view = nullptr;
    pane.scrim = nullptr;
  }
  browser_view_ = nullptr;
}

bool TangentDevToolsDockPresenter::IsValidPane(int pane) const {
  return pane == 0 || pane == 1;
}

content::WebContents*
TangentDevToolsDockPresenter::BoundInspectedContents(int pane) const {
  return IsValidPane(pane) ? panes_[pane].inspected.get() : nullptr;
}

content::WebContents*
TangentDevToolsDockPresenter::BoundFrontendContents(int pane) const {
  return IsValidPane(pane) && panes_[pane].web_view
             ? panes_[pane].web_view->web_contents()
             : nullptr;
}

DevToolsDockAttachmentReceipt TangentDevToolsDockPresenter::AttachPane(
    int pane,
    content::WebContents* inspected,
    content::WebContents* frontend,
    const DevToolsContentsResizingStrategy& strategy) {
  DevToolsDockAttachmentReceipt failed;
  failed.frontend = frontend;
  failed.pane = pane;
  if (!IsValidPane(pane) || !browser_view_ || !inspected || !frontend) {
    return failed;
  }

  PaneEndpoint& endpoint = panes_[pane];
  failed.web_view = endpoint.web_view;
  if (!endpoint.web_view || !endpoint.scrim ||
      !browser_view_->transplant_controller() ||
      browser_view_->transplant_controller()->pane_contents(pane) !=
          inspected ||
      !browser_view_->transplant_controller()->pane_is_attached(pane)) {
    return failed;
  }

  const bool replacing_frontend =
      endpoint.web_view->web_contents() != frontend;
  if (replacing_frontend && endpoint.web_view->web_contents() &&
      endpoint.focus_tracker) {
    endpoint.focus_tracker->FocusLastFocusedExternalView();
  }
  if (replacing_frontend) {
    endpoint.focus_tracker.reset();
    if (views::FocusManager* focus_manager =
            browser_view_->GetFocusManager()) {
      endpoint.focus_tracker =
          std::make_unique<views::ExternalFocusTracker>(endpoint.web_view,
                                                        focus_manager);
    }
    endpoint.web_view->SetWebContents(frontend);
  }

  // Re-home modal parenting with the physical presentation. The
  // DevToolsWindow continues to own the frontend and observes Browser
  // destruction; this endpoint only updates its checked presentation effect.
  if (auto* dialog_manager =
          web_modal::WebContentsModalDialogManager::FromWebContents(
              frontend)) {
    dialog_manager->SetDelegate(
        BrowserWindowModalDialogDelegate::From(browser_view_->browser()));
  }

  endpoint.inspected = inspected->GetWeakPtr();
  endpoint.frontend = frontend->GetWeakPtr();
  endpoint.strategy.CopyFrom(strategy);
  endpoint.web_view->SetVisible(true);
  ApplyRequiredZOrder(pane);
  browser_view_->InvalidateLayout();

  DevToolsDockAttachmentReceipt receipt = VerifyPane(pane);
  receipt.frontend_identity = receipt.frontend == frontend;
  return receipt;
}

void TangentDevToolsDockPresenter::DetachPane(int pane) {
  if (!IsValidPane(pane)) {
    return;
  }
  PaneEndpoint& endpoint = panes_[pane];
  content::WebContents* frontend =
      endpoint.web_view ? endpoint.web_view->web_contents() : nullptr;
  if (frontend && browser_view_) {
    if (auto* dialog_manager =
            web_modal::WebContentsModalDialogManager::FromWebContents(
                frontend);
        dialog_manager &&
        dialog_manager->delegate() ==
            BrowserWindowModalDialogDelegate::From(browser_view_->browser())) {
      // Clear only our own presentation delegate. An undock may already have
      // installed the new stock DevTools browser delegate before this posted
      // detach drains.
      dialog_manager->SetDelegate(nullptr);
    }
  }
  if (endpoint.web_view && endpoint.web_view->web_contents() &&
      endpoint.focus_tracker) {
    endpoint.focus_tracker->FocusLastFocusedExternalView();
  }
  endpoint.focus_tracker.reset();
  endpoint.inspected.reset();
  endpoint.frontend.reset();
  endpoint.strategy.CopyFrom(DevToolsContentsResizingStrategy());
  // Invalidate the geometry cache with the binding it was derived from.
  // Transplant pane structures are swapped when a pane dies, so a stale
  // host pointer could otherwise receive bounds after a re-attach but
  // before the next layout pass (derived caches die with their source).
  endpoint.last_pane_bounds = gfx::Rect();
  endpoint.last_inspected_host = nullptr;
  if (endpoint.scrim) {
    endpoint.scrim->SetVisible(false);
  }
  if (endpoint.web_view) {
    endpoint.web_view->SetWebContents(nullptr);
    endpoint.web_view->SetVisible(false);
  }
  if (browser_view_) {
    browser_view_->InvalidateLayout();
  }
}

void TangentDevToolsDockPresenter::DetachAll() {
  DetachPane(0);
  DetachPane(1);
}

void TangentDevToolsDockPresenter::ApplyRequiredZOrder(int pane) {
  if (!IsValidPane(pane) || !browser_view_ || !panes_[pane].web_view) {
    return;
  }
  views::View* inspected_host =
      browser_view_->transplant_controller()
          ? browser_view_->transplant_controller()->pane_host_view(pane)
          : nullptr;
  if (!inspected_host || inspected_host->parent() != browser_view_ ||
      panes_[pane].web_view->parent() != browser_view_) {
    return;
  }

  const size_t devtools_index =
      browser_view_->GetIndexOf(panes_[pane].web_view).value();
  const size_t inspected_index =
      browser_view_->GetIndexOf(inspected_host).value();
  const bool devtools_is_on_top = devtools_index > inspected_index;
  if (panes_[pane].strategy.hide_inspected_contents() !=
      devtools_is_on_top) {
    // This is the same relative reordering performed by
    // DevtoolsUIController::DevtoolsWebViewController.
    browser_view_->ReorderChildView(inspected_host, devtools_index);
  }
  if (panes_[pane].scrim &&
      panes_[pane].scrim->parent() == browser_view_) {
    browser_view_->ReorderChildView(
        panes_[pane].scrim, browser_view_->children().size() - 1);
  }
}

DevToolsDockAttachmentReceipt TangentDevToolsDockPresenter::VerifyPane(
    int pane) const {
  DevToolsDockAttachmentReceipt receipt;
  receipt.pane = pane;
  if (!IsValidPane(pane) || !browser_view_) {
    return receipt;
  }

  const PaneEndpoint& endpoint = panes_[pane];
  content::WebContents* inspected = endpoint.inspected.get();
  content::WebContents* expected_frontend = endpoint.frontend.get();
  content::WebContents* frontend =
      endpoint.web_view ? endpoint.web_view->web_contents() : nullptr;
  receipt.frontend = frontend;
  receipt.web_view = endpoint.web_view;
  receipt.frontend_identity =
      expected_frontend && frontend == expected_frontend;
  receipt.web_view_binding =
      expected_frontend && endpoint.web_view &&
      endpoint.web_view->web_contents() == expected_frontend &&
      endpoint.web_view->holder() &&
      endpoint.web_view->holder()->native_view() ==
          expected_frontend->GetNativeView();
  receipt.pane_matches =
      inspected && browser_view_->transplant_controller() &&
      browser_view_->transplant_controller()->pane_contents(pane) ==
          inspected &&
      browser_view_->transplant_controller()->pane_is_attached(pane);

  if (frontend) {
    NSView* frontend_view = frontend->GetNativeView().GetNativeNSView();
    NSView* actual_parent = frontend_view ? [frontend_view superview] : nil;
    NSView* expected_parent =
        browser_view_->GetWidget()
            ? browser_view_->GetWidget()->GetNativeView().GetNativeNSView()
            : nil;
    NSWindow* expected_window =
        browser_view_->GetWidget()
            ? browser_view_->GetWidget()
                  ->GetNativeWindow()
                  .GetNativeNSWindow()
            : nil;
    receipt.native_parent_matches =
        expected_parent && actual_parent == expected_parent;
    receipt.native_window_matches =
        expected_window && frontend_view &&
        [frontend_view window] == expected_window &&
        [actual_parent window] == expected_window;
  }

  views::View* inspected_host =
      browser_view_->transplant_controller()
          ? browser_view_->transplant_controller()->pane_host_view(pane)
          : nullptr;
  if (endpoint.web_view && inspected_host &&
      endpoint.web_view->parent() == browser_view_ &&
      inspected_host->parent() == browser_view_) {
    const size_t devtools_index =
        browser_view_->GetIndexOf(endpoint.web_view).value();
    const size_t inspected_index =
        browser_view_->GetIndexOf(inspected_host).value();
    const bool views_z_order_matches =
        endpoint.strategy.hide_inspected_contents() ==
        (devtools_index > inspected_index);
    NSView* expected_parent =
        browser_view_->GetWidget()
            ? browser_view_->GetWidget()->GetNativeView().GetNativeNSView()
            : nil;
    NSView* frontend_view =
        frontend ? frontend->GetNativeView().GetNativeNSView() : nil;
    NSView* inspected_view =
        inspected ? inspected->GetNativeView().GetNativeNSView() : nil;
    const NSUInteger native_devtools_index =
        expected_parent && frontend_view
            ? [[expected_parent subviews]
                  indexOfObjectIdenticalTo:frontend_view]
            : NSNotFound;
    const NSUInteger native_inspected_index =
        expected_parent && inspected_view
            ? [[expected_parent subviews]
                  indexOfObjectIdenticalTo:inspected_view]
            : NSNotFound;
    const bool native_z_order_matches =
        native_devtools_index != NSNotFound &&
        native_inspected_index != NSNotFound &&
        endpoint.strategy.hide_inspected_contents() ==
            (native_devtools_index > native_inspected_index);
    receipt.z_order_matches =
        views_z_order_matches && native_z_order_matches;
  }
  return receipt;
}

bool TangentDevToolsDockPresenter::UpdateStrategyForBoundPane(
    content::WebContents* inspected,
    content::WebContents* frontend,
    const DevToolsContentsResizingStrategy& strategy) {
  if (!inspected || !frontend) {
    return false;
  }
  for (int pane = 0; pane < static_cast<int>(panes_.size()); ++pane) {
    PaneEndpoint& endpoint = panes_[pane];
    if (endpoint.inspected.get() != inspected ||
        endpoint.frontend.get() != frontend || !endpoint.web_view ||
        !endpoint.web_view->GetVisible()) {
      continue;
    }
    // Binding matches: this is a pure geometry change.
    if (endpoint.strategy.Equals(strategy)) {
      return true;
    }
    endpoint.strategy.CopyFrom(strategy);
    if (endpoint.last_inspected_host && !endpoint.last_pane_bounds.IsEmpty()) {
      // Re-partition this pane only. A full InvalidateLayout would re-run
      // the whole frame (island rect, transplant hosts, GPUI content-bounds
      // push) on every drag delta — that is what made resize drags crawl.
      LayoutPane(pane, endpoint.last_pane_bounds, endpoint.last_inspected_host);
    } else {
      browser_view_->InvalidateLayout();
    }
    return true;
  }
  return false;
}

void TangentDevToolsDockPresenter::LayoutPane(
    int pane,
    const gfx::Rect& pane_bounds,
    views::View* inspected_host) {
  if (!IsValidPane(pane) || !inspected_host) {
    return;
  }
  PaneEndpoint& endpoint = panes_[pane];
  // Remember the geometry so a strategy-only change can re-partition
  // without a full BrowserView relayout (UpdateStrategyForBoundPane).
  endpoint.last_pane_bounds = pane_bounds;
  endpoint.last_inspected_host = inspected_host;
  if (!endpoint.web_view || !endpoint.web_view->GetVisible() ||
      !endpoint.web_view->web_contents()) {
    inspected_host->SetBoundsRect(pane_bounds);
    if (endpoint.web_view) {
      endpoint.web_view->SetBounds(0, 0, 0, 0);
    }
    if (endpoint.scrim) {
      endpoint.scrim->SetBounds(0, 0, 0, 0);
    }
    return;
  }

  gfx::Rect devtools_bounds;
  gfx::Rect inspected_bounds;
  ApplyDevToolsContentsResizingStrategy(endpoint.strategy, pane_bounds,
                                        &devtools_bounds, &inspected_bounds);
  endpoint.web_view->SetBoundsRect(devtools_bounds);
  endpoint.scrim->SetBoundsRect(devtools_bounds);
  inspected_host->SetBoundsRect(inspected_bounds);
}

bool TangentDevToolsDockPresenter::IsManagedView(
    const views::View* view) const {
  return std::ranges::any_of(panes_, [view](const PaneEndpoint& pane) {
    return view == pane.web_view || view == pane.scrim;
  });
}

void TangentDevToolsDockPresenter::AppendAccessiblePanes(
    std::vector<views::View*>* panes) const {
  if (!panes) {
    return;
  }
  for (const PaneEndpoint& endpoint : panes_) {
    if (endpoint.web_view && endpoint.web_view->GetVisible()) {
      panes->push_back(endpoint.web_view);
    }
    if (endpoint.scrim && endpoint.scrim->GetVisible()) {
      panes->push_back(endpoint.scrim);
    }
  }
}

bool TangentDevToolsDockPresenter::SetScrimVisibilityForFrontend(
    content::WebContents* frontend,
    bool visible) {
  for (PaneEndpoint& endpoint : panes_) {
    if (endpoint.web_view &&
        endpoint.web_view->web_contents() == frontend && endpoint.scrim) {
      endpoint.scrim->SetVisible(visible);
      if (browser_view_) {
        browser_view_->InvalidateLayout();
      }
      return true;
    }
  }
  return false;
}

views::WebView* TangentDevToolsDockPresenter::web_view_for_testing(
    int pane) const {
  return IsValidPane(pane) ? panes_[pane].web_view.get() : nullptr;
}

bool TangentDevToolsDockPresenter::scrim_visible_for_testing(int pane) const {
  return IsValidPane(pane) && panes_[pane].scrim &&
         panes_[pane].scrim->GetVisible();
}

}  // namespace tangent
