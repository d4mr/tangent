// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PAGE_PLACEMENTS_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PAGE_PLACEMENTS_H_

#include <cstdint>
#include <vector>

#include "base/memory/raw_ptr_exclusion.h"
#include "ui/gfx/geometry/rect.h"

namespace tangent {

// Which page placements may be on screen now.
//
// Our dividers and bars reach the screen with the frame that drew them. The
// pages go through Chromium's compositor and arrive some frames later, more
// when a page is heavy. Until then a page's old picture lies where the divider
// or its neighbor already is. This keeps every placement from the last one
// known to be on screen to the newest, and answers where a page's own picture
// must be whichever of them the screen shows.
class PagePlacements {
 public:
  // One card's page: where it is, and which page.
  struct Card {
    gfx::Rect rect;
    // RAW_PTR_EXCLUSION: Only compared, never followed, and it may outlive its
    // page.
    RAW_PTR_EXCLUSION const void* page = nullptr;
    bool operator==(const Card&) const = default;
  };
  using Placement = std::vector<Card>;

  PagePlacements();
  PagePlacements(const PagePlacements&) = delete;
  PagePlacements& operator=(const PagePlacements&) = delete;
  ~PagePlacements();

  // The newest placement. Returns its number, the same one while nothing
  // changes.
  uint64_t Report(Placement placement);
  // The screen shows placement `number` or a newer one.
  void Presented(uint64_t number);

  uint64_t newest() const { return last_number_; }

  // Whether the newest placement is on screen, and no older one can be.
  bool settled() const { return entries_.size() <= 1 && confirmed_; }

  // For each card of the newest placement, the part of it that shows its own
  // page in every placement the screen may show. A page that was not there
  // before, or was somewhere else entirely, has no older picture to keep:
  // its whole card.
  std::vector<gfx::Rect> OwnParts() const;

 private:
  struct Entry {
    uint64_t number;
    Placement placement;
  };
  // Oldest first.
  std::vector<Entry> entries_;
  // The oldest entry is known to be on screen.
  bool confirmed_ = false;
  uint64_t last_number_ = 0;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PAGE_PLACEMENTS_H_
