// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_page_placements.h"

#include "testing/gmock/include/gmock/gmock.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

using testing::ElementsAre;

constexpr uintptr_t kLeft = 1;
constexpr uintptr_t kRight = 2;

// A split 1000 wide with its divider at `at`, 8 wide.
PagePlacements::Placement Split(int at) {
  return {{gfx::Rect(0, 0, at, 600), kLeft},
          {gfx::Rect(at + 8, 0, 992 - at, 600), kRight}};
}

TEST(TangentPagePlacementsTest, APageKeepsToWhatEveryPossibleScreenShowsOfIt) {
  PagePlacements pages;
  pages.Presented(pages.Report(Split(500)));
  ASSERT_TRUE(pages.settled());

  // The left page grew: what it gained still shows the right page.
  const uint64_t wider = pages.Report(Split(600));
  EXPECT_FALSE(pages.settled());
  EXPECT_THAT(pages.OwnParts(), ElementsAre(gfx::Rect(0, 0, 500, 600),
                                            gfx::Rect(608, 0, 392, 600)));
  // Back past the start: every placement between still counts.
  const uint64_t back = pages.Report(Split(400));
  EXPECT_THAT(pages.OwnParts(), ElementsAre(gfx::Rect(0, 0, 400, 600),
                                            gfx::Rect(608, 0, 392, 600)));
  pages.Presented(wider);
  EXPECT_FALSE(pages.settled());
  EXPECT_THAT(pages.OwnParts(), ElementsAre(gfx::Rect(0, 0, 400, 600),
                                            gfx::Rect(608, 0, 392, 600)));
  pages.Presented(back);
  EXPECT_TRUE(pages.settled());
  EXPECT_THAT(pages.OwnParts(), ElementsAre(gfx::Rect(0, 0, 400, 600),
                                            gfx::Rect(408, 0, 592, 600)));
}

TEST(TangentPagePlacementsTest, AnOldAnswerSettlesNothing) {
  PagePlacements pages;
  const uint64_t first = pages.Report(Split(500));
  EXPECT_EQ(pages.Report(Split(500)), first);
  EXPECT_FALSE(pages.settled());
  const uint64_t second = pages.Report(Split(600));
  pages.Presented(second);
  pages.Report(Split(700));
  pages.Presented(first);
  pages.Presented(second);
  EXPECT_FALSE(pages.settled());
}

TEST(TangentPagePlacementsTest, ANewOrSwappedPageShowsItsWholeCard) {
  PagePlacements pages;
  pages.Presented(pages.Report({{gfx::Rect(0, 0, 1000, 600), kLeft}}));
  pages.Report(Split(500));
  EXPECT_THAT(pages.OwnParts(), ElementsAre(gfx::Rect(0, 0, 500, 600),
                                            gfx::Rect(508, 0, 492, 600)));
}

}  // namespace
}  // namespace tangent
