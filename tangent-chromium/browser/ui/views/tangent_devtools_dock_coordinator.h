// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_COORDINATOR_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DEVTOOLS_DOCK_COORDINATOR_H_

#include <optional>
#include <vector>

#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/values.h"

class BrowserWindow;
class BrowserWindowInterface;
class DevToolsWindow;
class SessionID;

namespace content {
class WebContents;
}

namespace user_prefs {
class PrefRegistrySyncable;
}

namespace tangent {

// The profile's saved docked-DevTools split: a persistence projection of each
// window's split fact, which GPUI owns. Written on every user commit
// (devtools_dock_committed), read once per window as the split gateway's
// Restore entry. {"side": "right" | "bottom" | "left" | "undocked", "width":
// double, "height": double}.
inline constexpr char kDevToolsDockPref[] = "tangent.devtools_dock";
void RegisterDevToolsDockPrefs(user_prefs::PrefRegistrySyncable* registry);

class TangentBrowserView;

// The sole process-wide gateway for resolving and mutating docked DevTools
// presentation. Pure window/capability reads resolve through DisplayContext;
// endpoint writes are coalesced into one UI-task drain which always unbinds
// losing panes before binding winners.
//
// A frontend a Tangent viewport presents (loaded with tangent_split) has no
// dock state of its own: the viewport's dock side (GPUI's fact, one per
// window) is the projection it shows, and a dock change it asks for is a
// request to that window's gateway. Each drain converges every such
// frontend on its window's side: docked or undocked, and the side it shows.
class TangentDevToolsDockCoordinator {
 public:
  static TangentDevToolsDockCoordinator* GetInstance();

  // Content-aware capability decision used only after stock capability gates.
  bool CanDock(content::WebContents* inspected_contents);

  // DevToolsWindow::Create, after its stock dock check: where the frontend
  // may dock and which window it hands activation back to on close both
  // follow the viewport presenting the tab, never a hidden host. Clears
  // `can_dock` when CanDock refuses, and sets the Mac activation target to
  // the presenting Browser's session id (invalid when none presents it).
  void ResolveCreateTarget(content::WebContents* inspected_contents,
                           bool* can_dock,
                           SessionID* activation_browser_session_id);

  // DevTools' inspected BrowserWindow (keyboard forwarding, eye dropper,
  // toolbar updates), asked first by both GetInspectedBrowserWindow()s.
  // When Tangent's answer differs from the stock owner lookup, the presenting
  // viewport's window, or null for a tab only a hidden host holds; nullopt
  // when they agree (a stock Browser's tab), so the stock lookup stands.
  std::optional<BrowserWindow*> InspectedBrowserWindow(
      content::WebContents* inspected_contents);

  // Whether a Tangent viewport presents `inspected_contents`, so Tangent
  // draws the docked split: DevToolsWindow::Create then loads the frontend
  // with tangent_split (it lays out no split, divider or placeholder of its
  // own, and its device toolbar lives in the toolbox).
  bool HostsNativeSplit(content::WebContents* inspected_contents);

  // DevToolsWindow::SetIsDocked: the docked state to apply for a frontend's
  // request. Stock outside a Tangent viewport. In one, a tangent_split
  // frontend's request (after load: the side it just stored) enters the
  // window's gateway and the window's side decides; a frontend without
  // tangent_split, which cannot show Tangent's split, stays undocked.
  bool DockRequested(DevToolsWindow* window,
                     bool dock_requested,
                     bool load_completed);

  // DevToolsUIBindings::GetPreferences: a tangent_split frontend reads its
  // dock state as its presenting window's side, so a load or reload starts
  // from the fact.
  void ProjectDockSide(content::WebContents* frontend,
                       base::DictValue& preferences);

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
  void ConvergeDockStates();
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
