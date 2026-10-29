// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SURFACES_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SURFACES_CONTROLLER_H_

#include <cstdint>
#include <optional>
#include <string_view>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"

namespace content {
class WebContents;
}

namespace tangent {

class TangentBrowserView;

// The window half of owned surfaces: a pure projection of (contents this window
// displays) x (their surfaces), pushed to GPUI, plus the routing of GPUI's
// answers back to the owning tab. Holds no surface state of its own; Refresh
// can run at any time and converges. Owned by TangentBrowserView (the
// ReadingListBridge shape).
class TangentSurfacesController
    : public surfaces::TangentTabSurfaces::Observer {
 public:
  explicit TangentSurfacesController(TangentBrowserView* view);
  TangentSurfacesController(const TangentSurfacesController&) = delete;
  TangentSurfacesController& operator=(const TangentSurfacesController&) =
      delete;
  ~TangentSurfacesController() override;

  // Re-derives and pushes this window's surfaces. Called on every coherent
  // presentation sync (SyncTabsToGpui) and on surface changes of a displayed
  // tab.
  void Refresh();

  // A `surface_action` event from GPUI. The action is accepted only for a
  // surface on contents this window displays right now: a prompt nobody can
  // see cannot be answered.
  // `choices` are the chosen items' keys; non-empty exactly for "choose".
  // `credentials` are set exactly for "sign_in", and `query` exactly for
  // "find"; neither is ever logged.
  void HandleSurfaceAction(uint64_t surface_id,
                           std::string_view action,
                           std::vector<uint64_t> choices,
                           std::optional<surfaces::Credentials> credentials,
                           std::optional<surfaces::FindQuery> query);

  // surfaces::TangentTabSurfaces::Observer:
  void OnTabSurfacesChanged(content::WebContents* contents) override;

 private:
  // Displayed contents in pane order: one for a single tab, two for a split.
  std::vector<content::WebContents*> DisplayedContents() const;

  raw_ptr<TangentBrowserView> view_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_SURFACES_CONTROLLER_H_
