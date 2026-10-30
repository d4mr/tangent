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
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "ui/compositor/layer.h"
#include "ui/views/controls/native/native_view_host.h"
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
  DetachPane(0);
  DetachPane(1);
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
    content::WebContents* frontend) {
  if (!IsValidPane(pane) || !browser_view_ || !inspected || !frontend) {
    return {};
  }

  PaneEndpoint& endpoint = panes_[pane];
  if (!endpoint.web_view || !endpoint.scrim ||
      !browser_view_->transplant_controller() ||
      browser_view_->transplant_controller()->pane_contents(pane) !=
          inspected ||
      !browser_view_->transplant_controller()->pane_is_attached(pane)) {
    return {};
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
  endpoint.web_view->SetVisible(true);
  // The modal scrim covers the frontend: keep it above every sibling.
  if (endpoint.scrim->parent() == browser_view_) {
    browser_view_->ReorderChildView(endpoint.scrim,
                                    browser_view_->children().size() - 1);
  }
  // Layout pushes the new DevTools bit to GPUI, whose page layout places
  // this pane.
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

DevToolsDockAttachmentReceipt TangentDevToolsDockPresenter::VerifyPane(
    int pane) const {
  DevToolsDockAttachmentReceipt receipt;
  if (!IsValidPane(pane) || !browser_view_) {
    return receipt;
  }

  const PaneEndpoint& endpoint = panes_[pane];
  content::WebContents* inspected = endpoint.inspected.get();
  content::WebContents* expected_frontend = endpoint.frontend.get();
  content::WebContents* frontend =
      endpoint.web_view ? endpoint.web_view->web_contents() : nullptr;
  receipt.frontend = frontend;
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

  NSView* frontend_view =
      frontend ? frontend->GetNativeView().GetNativeNSView() : nil;
  NSView* expected_parent =
      browser_view_->GetWidget()
          ? browser_view_->GetWidget()->GetNativeView().GetNativeNSView()
          : nil;
  if (frontend) {
    NSView* actual_parent = frontend_view ? [frontend_view superview] : nil;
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

  return receipt;
}

void TangentDevToolsDockPresenter::LayoutPane(int pane,
                                              const GpuiPaneLayout& layout) {
  if (!IsValidPane(pane)) {
    return;
  }
  PaneEndpoint& endpoint = panes_[pane];
  const bool bound = endpoint.web_view && endpoint.web_view->GetVisible() &&
                     endpoint.web_view->web_contents();
  const gfx::Rect devtools = bound ? layout.devtools : gfx::Rect();
  if (endpoint.web_view) {
    endpoint.web_view->SetBoundsRect(devtools);
  }
  if (endpoint.scrim) {
    endpoint.scrim->SetBoundsRect(devtools);
  }
}

void TangentDevToolsDockPresenter::SetPaneCornerRadii(
    int pane,
    const gfx::RoundedCornersF& corners) {
  if (!IsValidPane(pane) || !panes_[pane].web_view) {
    return;
  }
  views::WebView* web_view = panes_[pane].web_view;
  // The frontend's NSView is clipped by its NativeViewHost; the Views layer
  // alone would leave that child square (the layout's pane rule).
  web_view->holder()->SetNativeViewCornerRadii(corners);
  if (!web_view->layer()) {
    web_view->SetPaintToLayer();
  }
  ui::Layer* layer = web_view->layer();
  layer->SetRoundedCornerRadius(corners);
  layer->SetIsFastRoundedCorner(true);
  layer->SetMasksToBounds(true);
  layer->SetFillsBoundsOpaquely(false);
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

}  // namespace tangent
