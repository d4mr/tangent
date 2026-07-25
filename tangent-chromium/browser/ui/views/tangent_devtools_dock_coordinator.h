// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_COORDINATOR_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_COORDINATOR_H_

#include <vector>

#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"

class BrowserWindowInterface;

namespace content {
class WebContents;
}

namespace tangent {

class TangentBrowserView;

// The sole process-wide gateway for resolving and mutating docked DevTools
// presentation. Pure window/capability reads resolve through DisplayContext;
// endpoint writes are coalesced into one UI-task drain which always unbinds
// losing panes before binding winners.
class TangentDevToolsDockCoordinator {
 public:
  static TangentDevToolsDockCoordinator* GetInstance();

  // Content-aware capability decision used only after stock capability gates.
  bool CanDock(content::WebContents* inspected_contents);

  // The physical Tangent viewport presenting the inspected tab, or the stock
  // owner for a non-Tangent browser. An undisplayed internal host has no
  // presentation window and resolves null.
  BrowserWindowInterface* PresentationBrowserForContents(
      content::WebContents* inspected_contents);

  // Coalesced refresh request. No presenter mutation runs on the caller's
  // stack; in particular, GPUI-originated presentation commits have fully
  // unwound before the posted drain attaches or detaches a WebView.
  void RequestRefresh(content::WebContents* changed_contents = nullptr);

  // Resize-drag path: DevTools reports new inspected-page bounds many times
  // per second while the divider is dragged. Dock TOPOLOGY cannot change on
  // those calls, so this updates the already-bound pane's geometry in place
  // and falls back to the full serialized refresh only when the binding is
  // not what the geometry update expects.
  void RequestGeometryUpdate(content::WebContents* inspected_contents);

  // Synchronous teardown gateway. Called before the viewport transplant and
  // child tree are retired.
  void DetachViewport(TangentBrowserView* viewport);

  // Focus only the physical viewport (or a non-Tangent stock owner). Chromium
  // model activation remains on the inspected tab's owner and is performed by
  // the stock caller.
  bool ActivatePresentingViewport(content::WebContents* inspected_contents);

  // Modal scrim routing for frontend WebContents hosted by an endpoint.
  bool SetScrimVisibility(content::WebContents* frontend, bool visible);

 private:
  friend class base::NoDestructor<TangentDevToolsDockCoordinator>;

  TangentDevToolsDockCoordinator();
  ~TangentDevToolsDockCoordinator();

  void RunRefresh();
  void RefreshAllEndpoints();
  void RefreshStockEndpoints(
      std::vector<base::WeakPtr<content::WebContents>> changed_contents);

  // Bounded/coalesced serializer: at most one posted drain and one follow-up
  // dirty bit, never an event-count-sized queue.
  std::vector<base::WeakPtr<content::WebContents>> changed_contents_;
  bool refresh_posted_ = false;
  bool refreshing_ = false;
  bool refresh_again_ = false;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_COORDINATOR_H_
