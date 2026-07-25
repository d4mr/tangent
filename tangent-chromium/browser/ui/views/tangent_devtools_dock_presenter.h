// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_

#include <array>
#include <memory>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "chrome/browser/devtools/devtools_contents_resizing_strategy.h"
#include "ui/gfx/geometry/rect.h"

class ScrimView;

namespace content {
class WebContents;
}

namespace views {
class ExternalFocusTracker;
class View;
class WebView;
}

namespace tangent {

class TangentBrowserView;

// Evidence returned by the per-pane native presentation effect. Success is
// deliberately stronger than SetWebContents returning: it proves the expected
// frontend identity, Views binding, live native parent/window, pane identity,
// and the stock inspected/devtools z-order.
struct DevToolsDockAttachmentReceipt {
  bool verified() const {
    return frontend_identity && web_view_binding && native_parent_matches &&
           native_window_matches && pane_matches && z_order_matches;
  }

  raw_ptr<content::WebContents> frontend = nullptr;
  raw_ptr<views::WebView> web_view = nullptr;
  int pane = -1;
  bool frontend_identity = false;
  bool web_view_binding = false;
  bool native_parent_matches = false;
  bool native_window_matches = false;
  bool pane_matches = false;
  bool z_order_matches = false;
};

// Per-viewport endpoint owned by TangentBrowserView. It owns one WebView
// sibling (plus the matching modal scrim) for each transplant pane, but never
// decides where a frontend belongs. Only TangentDevToolsDockCoordinator may
// call its mutating methods.
class TangentDevToolsDockPresenter {
 public:
  explicit TangentDevToolsDockPresenter(TangentBrowserView* browser_view);
  TangentDevToolsDockPresenter(const TangentDevToolsDockPresenter&) = delete;
  TangentDevToolsDockPresenter& operator=(
      const TangentDevToolsDockPresenter&) = delete;
  ~TangentDevToolsDockPresenter();

  content::WebContents* BoundInspectedContents(int pane) const;
  content::WebContents* BoundFrontendContents(int pane) const;
  DevToolsDockAttachmentReceipt VerifyPane(int pane) const;

  // Applies Chromium's stock resizing helper inside one Tangent pane share.
  // The frontend fills the share while the inspected host receives the
  // complementary/overlapping stock bounds.
  void LayoutPane(int pane,
                  const gfx::Rect& pane_bounds,
                  views::View* inspected_host);

  bool IsManagedView(const views::View* view) const;
  void AppendAccessiblePanes(std::vector<views::View*>* panes) const;

  views::WebView* web_view_for_testing(int pane) const;
  bool scrim_visible_for_testing(int pane) const;

 private:
  friend class TangentDevToolsDockCoordinator;

  DevToolsDockAttachmentReceipt AttachPane(
      int pane,
      content::WebContents* inspected,
      content::WebContents* frontend,
      const DevToolsContentsResizingStrategy& strategy);
  void DetachPane(int pane);

  // GEOMETRY-only update for an ALREADY-bound pane: the resize-drag path.
  // Dock topology (which frontend is presented where) is unchanged, so this
  // deliberately skips the coordinator's detach/attach + receipt
  // verification and just re-partitions the pane it already owns. Returns
  // false when no pane holds exactly this (inspected, frontend) binding —
  // the caller must then run the full topology refresh.
  bool UpdateStrategyForBoundPane(
      content::WebContents* inspected,
      content::WebContents* frontend,
      const DevToolsContentsResizingStrategy& strategy);
  void DetachAll();
  bool SetScrimVisibilityForFrontend(content::WebContents* frontend,
                                     bool visible);

  struct PaneEndpoint {
    raw_ptr<views::WebView> web_view = nullptr;
    raw_ptr<ScrimView> scrim = nullptr;
    base::WeakPtr<content::WebContents> inspected;
    base::WeakPtr<content::WebContents> frontend;
    DevToolsContentsResizingStrategy strategy;
    std::unique_ptr<views::ExternalFocusTracker> focus_tracker;
    // Last geometry this pane was laid out with, so a strategy-only change
    // (a resize drag) can re-partition in place — see
    // UpdateStrategyForBoundPane.
    gfx::Rect last_pane_bounds;
    raw_ptr<views::View> last_inspected_host = nullptr;
  };

  bool IsValidPane(int pane) const;
  void ApplyRequiredZOrder(int pane);

  raw_ptr<TangentBrowserView> browser_view_;
  std::array<PaneEndpoint, 2> panes_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_
