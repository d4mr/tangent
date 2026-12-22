// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_TABS_PROJECTION_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_TABS_PROJECTION_H_

#include <array>
#include <cstdint>
#include <optional>
#include <string>

#include "base/memory/raw_ref.h"
#include "base/uuid.h"

namespace content {
class WebContents;
}

namespace tangent {

class TangentBrowserView;

// What a live tab's row is called: the person's own name for it, else the
// name of a Tangent page, else the page's title, else its site.
std::string TabRowTitle(content::WebContents* contents);

// A viewport's per-window projections to GPUI: its tabs and active page, its
// saved rows, and its attached Peek. Each Sync* derives from the committed
// workspace authority and the hosts' TabStripModels and pushes the result
// through the bridge; the process-wide fan-out
// (TangentBrowserView::SyncTabsToAllWindows and friends) calls them per
// window. Owned by the TangentBrowserView it serves, which it reads as a
// friend.
class TangentTabsProjection {
 public:
  struct PeekProjectionReceipt {
    uint64_t generation = 0;
    std::array<uint8_t, 16> anchor_tab_id{};
    std::array<uint8_t, 16> peek_tab_id{};
    std::string profile_key;

    friend bool operator==(const PeekProjectionReceipt&,
                           const PeekProjectionReceipt&) = default;
  };

  explicit TangentTabsProjection(TangentBrowserView& view);
  TangentTabsProjection(const TangentTabsProjection&) = delete;
  TangentTabsProjection& operator=(const TangentTabsProjection&) = delete;
  ~TangentTabsProjection();

  // Push this viewport's profile-scoped tab projection and active tab to GPUI.
  void SyncTabs();
  // Push this profile's saved rows (each space's BookmarkModel folder plus
  // the profile-wide Favorites folder) to GPUI. The sidebar filters to the
  // active space.
  void SyncSavedTabs();
  // Push only Live Peeks whose authoritative favourite claim resolves to this
  // viewport. Opening and Parked records deliberately produce null.
  void SyncPeeks();
  // The last Peek projection pushed to GPUI.
  const std::optional<PeekProjectionReceipt>& peek_projection() const {
    return peek_projection_;
  }

 private:
  // Last CONFIDENT URL-strip color pushed (packed RGBA) and the tab it was
  // sampled from. Mid-load — between navigation start and the new document's
  // first paint — neither the document background nor a theme-color is
  // available; re-pushing this instead of 0 keeps the strip from flashing
  // neutral on every same-tab navigation/reload. Keyed by the TANGENT TAB ID
  // (every WebContents Tangent shows has one; session ids are invalid on Peek
  // contents, and an invalid key matched EVERY Peek, so each Peek inherited the
  // previous Peek's colour — peek.md). Only ever read for the matching tab, so
  // no pruning is needed.
  struct StripColorHold {
    base::Uuid tab_id;
    uint32_t packed = 0;
  };
  // ONE derivation for every strip the frame paints as a page card's cap:
  // the window bar (SyncTabs) and the Peek bar (SyncPeeks). Returns
  // 0xRRGGBBAA (alpha forced 0xFF) or 0 = unknown; `hold` is the per-surface
  // "last confident colour" memory described above.
  static uint32_t ResolveStripColor(content::WebContents* contents,
                                    StripColorHold& hold);

  const raw_ref<TangentBrowserView> view_;
  StripColorHold url_strip_color_hold_;
  StripColorHold peek_strip_color_hold_;
  std::optional<PeekProjectionReceipt> peek_projection_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_TABS_PROJECTION_H_
