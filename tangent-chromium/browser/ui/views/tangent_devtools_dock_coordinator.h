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

namespace user_prefs {
class PrefRegistrySyncable;
}

namespace tangent {

// The profile's saved docked-DevTools split: a
// persistence projection of each window's split fact, which GPUI owns.
// Written on every user commit (devtools_dock_committed), read once per
// window as the split gateway's Restore entry. {"side": "right" | "bottom" |
// "left", "width": double, "height": double}.
inline constexpr char kDevToolsDockPref[] = "tangent.devtools_dock";
void RegisterDevToolsDockPrefs(user_prefs::PrefRegistrySyncable* registry);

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

  // Whether a Tangent viewport presents `inspected_contents`, so Tangent
  // draws and owns the docked split: DevToolsWindow::Create then omits
  // `can_dock` from the frontend URL (the frontend draws no divider, dock
  // menu or placeholder of its own) and marks the window docked itself.
  bool HostsNativeSplit(content::WebContents* inspected_contents);

  // The physical Tangent viewport presenting the inspected tab, or the stock
  // owner for a non-Tangent browser. An undisplayed internal host has no
  // presentation window and resolves null.
  BrowserWindowInterface* PresentationBrowserForContents(
      content::WebContents* inspected_contents);

  // Coalesced refresh request. No presenter mutation runs on the caller's
  // stack; in particular, GPUI-originated presentation commits have fully
  // unwound before the posted drain attaches or detaches a WebView.
  void RequestRefresh(content::WebContents* changed_contents = nullptr);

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
