// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_page_placements.h"

#include <algorithm>
#include <utility>

namespace tangent {

PagePlacements::PagePlacements() = default;
PagePlacements::~PagePlacements() = default;

uint64_t PagePlacements::Report(Placement placement) {
  if (entries_.empty() || entries_.back().placement != placement) {
    entries_.push_back({++last_number_, std::move(placement)});
  }
  return entries_.back().number;
}

void PagePlacements::Presented(uint64_t number) {
  const auto first = std::ranges::find_if(
      entries_, [&](const Entry& entry) { return entry.number >= number; });
  // An answer about a placement already passed says nothing new.
  if (first == entries_.end() || first->number != number) {
    return;
  }
  entries_.erase(entries_.begin(), first);
  confirmed_ = true;
}

std::vector<gfx::Rect> PagePlacements::OwnParts() const {
  std::vector<gfx::Rect> parts;
  if (entries_.empty()) {
    return parts;
  }
  for (const Card& card : entries_.back().placement) {
    gfx::Rect own = card.rect;
    for (const Entry& entry : entries_) {
      const auto older = std::ranges::find(entry.placement, card.page, &Card::page);
      if (!card.page || older == entry.placement.end() ||
          !older->rect.Intersects(card.rect)) {
        continue;
      }
      own.Intersect(older->rect);
    }
    parts.push_back(own);
  }
  return parts;
}

}  // namespace tangent
