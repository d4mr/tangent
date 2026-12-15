// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SURFACES_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SURFACES_CONTROLLER_H_

#include <cstdint>
#include <optional>
#include <string_view>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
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
  // presentation sync (SyncTabsToGpui), on every Peek attachment change
  // (TangentPeekPresentation::OnAttachmentChanged) and on surface changes of a
  // projected tab.
  void Refresh();

  // A `surface_action` event from GPUI. The action is accepted only for a
  // surface this window projects right now: a prompt nobody can see cannot
  // be answered.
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
  enum class Pane { kLeading, kTrailing, kThird, kFourth, kPeek };
  struct Projected {
    raw_ptr<content::WebContents> contents;
    Pane pane;
  };
  // The contents whose surfaces this window shows, in pane order: one for a
  // single tab, two for a split, then the attached Peek's page.
  std::vector<Projected> ProjectedContents() const;
  // The surfaces of `projected` this window shows: all of a pane's, and of
  // the Peek's only the kinds the Peek card draws (RendersOverPeek).
  static std::vector<surfaces::Surface> ShownSurfaces(
      const Projected& projected);

  raw_ptr<TangentBrowserView> view_;
  // What the last Refresh pushed. A dead entry means GPUI may still show a
  // card for a tab that no longer exists (a discard swaps the contents, so
  // the dying one is no longer in ProjectedContents when it notifies).
  std::vector<base::WeakPtr<content::WebContents>> last_projected_contents_;
  bool refresh_pending_ = false;
  base::WeakPtrFactory<TangentSurfacesController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_SURFACES_CONTROLLER_H_
