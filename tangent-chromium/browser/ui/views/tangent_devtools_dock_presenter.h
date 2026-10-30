// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_

#include <array>
#include <memory>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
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
struct GpuiPaneLayout;

// Evidence returned by the per-pane native presentation effect. Success is
// deliberately stronger than SetWebContents returning: it proves the expected
// frontend identity, Views binding, live native parent/window and pane
// identity, and that the toolbox is bound beneath the page it surrounds (the
// DevTools rect never overlaps the page; the toolbox always does). A pane
// with no docked frontend (undocked) proves its DevTools view empty.
struct DevToolsDockAttachmentReceipt {
  bool verified() const {
    return frontend_identity && web_view_binding && native_parent_matches &&
           native_window_matches && toolbox_binding && toolbox_beneath_page &&
           pane_matches;
  }

  raw_ptr<content::WebContents> frontend = nullptr;
  bool frontend_identity = false;
  bool web_view_binding = false;
  bool native_parent_matches = false;
  bool native_window_matches = false;
  bool toolbox_binding = false;
  bool toolbox_beneath_page = false;
  bool pane_matches = false;
};

// Per-viewport endpoint owned by TangentBrowserView. It owns, for each
// transplant pane, one WebView sibling for the docked frontend (plus the
// matching modal scrim) and one beneath the page for the frontend's toolbox
// (device toolbar and page placeholder), but never decides where a frontend
// belongs. Only TangentDevToolsDockCoordinator may call its mutating methods.
class TangentDevToolsDockPresenter {
 public:
  explicit TangentDevToolsDockPresenter(TangentBrowserView* browser_view);
  TangentDevToolsDockPresenter(const TangentDevToolsDockPresenter&) = delete;
  TangentDevToolsDockPresenter& operator=(
      const TangentDevToolsDockPresenter&) = delete;
  ~TangentDevToolsDockPresenter();

  content::WebContents* BoundInspectedContents(int pane) const;
  content::WebContents* BoundFrontendContents(int pane) const;
  content::WebContents* BoundToolboxContents(int pane) const;
  DevToolsDockAttachmentReceipt VerifyPane(int pane) const;

  // Places one pane's bound frontend and its scrim at the DevTools rect of
  // GPUI's page layout (devtools_dock.rs), and its toolbox at the page rect;
  // nothing while unbound. Decides nothing.
  void LayoutPane(int pane, const GpuiPaneLayout& layout);

  // Where the page goes inside its `page` rect: where the toolbox's
  // placeholder put it (stock ApplyDevToolsContentsResizingStrategy), or the
  // whole rect while the placeholder fills the toolbox from its origin. That
  // case (no device toolbar) never waits on the frontend, so a divider drag
  // moves the page at display rate.
  gfx::Rect PageBounds(int pane, const gfx::Rect& page) const;

  bool IsManagedView(const views::View* view) const;
  void AppendAccessiblePanes(std::vector<views::View*>* panes) const;

  // The pane's frontend view (the DevTools card), or null.
  views::WebView* web_view(int pane) const;
  // The pane's toolbox view, or null.
  views::WebView* toolbox_view(int pane) const;

 private:
  friend class TangentDevToolsDockCoordinator;

  // `frontend` is null while undocked; `toolbox` is null until the frontend
  // has opened it. `page_bounds` is the page inside the toolbox.
  DevToolsDockAttachmentReceipt AttachPane(int pane,
                                           content::WebContents* inspected,
                                           content::WebContents* frontend,
                                           content::WebContents* toolbox,
                                           const gfx::Rect& page_bounds);
  void DetachPane(int pane);
  bool SetScrimVisibilityForFrontend(content::WebContents* frontend,
                                     bool visible);

  struct PaneEndpoint {
    raw_ptr<views::WebView> web_view = nullptr;
    raw_ptr<ScrimView> scrim = nullptr;
    raw_ptr<views::WebView> toolbox_view = nullptr;
    base::WeakPtr<content::WebContents> inspected;
    base::WeakPtr<content::WebContents> frontend;
    base::WeakPtr<content::WebContents> toolbox;
    gfx::Rect page_bounds;
    std::unique_ptr<views::ExternalFocusTracker> focus_tracker;
  };

  bool IsValidPane(int pane) const;
  void AttachFrontend(PaneEndpoint& endpoint, content::WebContents* frontend);

  raw_ptr<TangentBrowserView> browser_view_;
  std::array<PaneEndpoint, 2> panes_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_PRESENTER_H_
