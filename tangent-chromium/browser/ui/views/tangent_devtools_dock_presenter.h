// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_

#include <array>
#include <memory>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "ui/gfx/geometry/rounded_corners_f.h"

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
struct GpuiPaneLayout;

// Evidence returned by the per-pane native presentation effect. Success is
// deliberately stronger than SetWebContents returning: it proves the expected
// frontend identity, Views binding, live native parent/window and pane
// identity. (No z-order: the page and DevTools rects never overlap.)
struct DevToolsDockAttachmentReceipt {
  bool verified() const {
    return frontend_identity && web_view_binding && native_parent_matches &&
           native_window_matches && pane_matches;
  }

  raw_ptr<content::WebContents> frontend = nullptr;
  bool frontend_identity = false;
  bool web_view_binding = false;
  bool native_parent_matches = false;
  bool native_window_matches = false;
  bool pane_matches = false;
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

  // Places one pane's bound frontend and its scrim at the DevTools rect of
  // GPUI's page layout (devtools_dock.rs); nothing while unbound. The page
  // beside it is the layout's to place. Decides nothing.
  void LayoutPane(int pane, const GpuiPaneLayout& layout);
  // The DevTools card's outer corners (the layout's corner bits, as radii).
  void SetPaneCornerRadii(int pane, const gfx::RoundedCornersF& corners);

  bool IsManagedView(const views::View* view) const;
  void AppendAccessiblePanes(std::vector<views::View*>* panes) const;

  views::WebView* web_view_for_testing(int pane) const;

 private:
  friend class TangentDevToolsDockCoordinator;

  DevToolsDockAttachmentReceipt AttachPane(int pane,
                                           content::WebContents* inspected,
                                           content::WebContents* frontend);
  void DetachPane(int pane);
  bool SetScrimVisibilityForFrontend(content::WebContents* frontend,
                                     bool visible);

  struct PaneEndpoint {
    raw_ptr<views::WebView> web_view = nullptr;
    raw_ptr<ScrimView> scrim = nullptr;
    base::WeakPtr<content::WebContents> inspected;
    base::WeakPtr<content::WebContents> frontend;
    std::unique_ptr<views::ExternalFocusTracker> focus_tracker;
  };

  bool IsValidPane(int pane) const;

  raw_ptr<TangentBrowserView> browser_view_;
  std::array<PaneEndpoint, 2> panes_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_
