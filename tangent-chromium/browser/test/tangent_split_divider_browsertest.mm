// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The divider and the pages reach the screen by different routes, and the
// pages arrive later (tangent_page_placements.h). Here they are held back
// altogether while a real pointer drags the divider: at no step may one page
// lie on the other's side, or any page under the divider.

#import <QuartzCore/QuartzCore.h>

#include <array>
#include <utility>

#include "base/environment.h"
#include "base/strings/strcat.h"
#include "base/timer/elapsed_timer.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_browser_view_layout.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

namespace tangent::presentation_test {
namespace {

using control_test::Find;
using control_test::Frames;

// What a pixel shows. A page's picture and its background differ, so a gap
// that is filled can be told from a page that followed.
enum class Seen { kOther, kFirst, kFirstBack, kSecond, kSecondBack };

class TangentSplitDividerTest : public TangentWorkspacePresentationTest {
 protected:
  void Open() {
    const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    auto* host = AddBoundSpace(space);
    ASSERT_TRUE(host);
    const auto page = [](const char* color) {
      return GURL(base::StrCat({"data:text/html,<title>Page</title>"
                                "<body style='background:%23", color, "'>"}));
    };
    first_ = AddTab(host, true, page("1040d0"));
    const auto second = AddTab(host, false, page("10a030"));
    SelectSpace(space);
    SelectTab(first_);
    base::test::TestFuture<TabSelectionOutcome> paired;
    service_->CreateSplit(view_->viewport_id(), TabTarget(second),
                          paired.GetCallback());
    ASSERT_EQ(paired.Get(), TabSelectionOutcome::kSelected);
    auto* transplant = view_->transplant_controller();
    for (int i : {0, 1}) {
      auto* contents = transplant->pane_contents(i);
      ASSERT_TRUE(contents);
      ASSERT_TRUE(content::WaitForLoadStop(contents));
      ASSERT_TRUE(base::test::RunUntil(
          [&] { return contents->GetBackgroundColor().has_value(); }));
    }
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    [window_ setFrame:NSMakeRect(NSMinX(window_.frame), NSMinY(window_.frame),
                                 1280, 860)
              display:YES];
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    [window_ makeKeyWindow];
    Frames(500);
    ASSERT_TRUE(base::test::RunUntil([&] { return Settled(); }));
  }

  bool Settled() { return view_->GetTangentLayout()->pages_settled(); }

  // The layer all pages are drawn in, in top-down page coordinates.
  CALayer* Pages() {
    for (NSView* view in window_.contentView.subviews) {
      if ([NSStringFromClass(view.class)
              isEqualToString:@"ViewsCompositorSuperview"]) {
        return view.layer.sublayers.firstObject;
      }
    }
    return nil;
  }

  // A picture of a window leaves out what another process draws into it, so
  // the pages' last pictures stand in for themselves, where they really are.
  void ShowPagesWhereTheyAre() {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    for (int i : {0, 1}) {
      const gfx::Rect at =
          view_->transplant_controller()->pane_host_view(i)->bounds();
      pictures_[i] = [CALayer layer];
      pictures_[i].anchorPoint = CGPointZero;
      pictures_[i].position = CGPointMake(at.x(), at.y());
      pictures_[i].bounds = CGRectMake(0, 0, at.width(), at.height());
      NSColor* color = i ? [NSColor colorWithSRGBRed:.92 green:.84 blue:.1 alpha:1]
                         : [NSColor colorWithSRGBRed:.84 green:.1 blue:.1 alpha:1];
      pictures_[i].backgroundColor = color.CGColor;
      [Pages() addSublayer:pictures_[i]];
    }
    [CATransaction commit];
  }

  static Seen What(NSBitmapImageRep* picture, int x, int y) {
    // Not getPixel, whose samples come in the picture's own order.
    NSColor* color = [picture colorAtX:x y:y];
    const int r = color.redComponent * 255;
    const int g = color.greenComponent * 255;
    const int b = color.blueComponent * 255;
    if (r > 150 && g < 110 && b < 110)
      return Seen::kFirst;
    if (r > 150 && g > 150 && b < 130)
      return Seen::kSecond;
    if (b > 150 && r < 110 && g < 120)
      return Seen::kFirstBack;
    if (g > 120 && r < 120 && b < 120)
      return Seen::kSecondBack;
    return Seen::kOther;
  }

  // Everything from edge to edge of the two cards, across the divider, at two
  // places along it: through the grip and away from it.
  struct Look {
    // Points of each page's background that fill what its page has not reached.
    int first, second;
    // Pixels of a page under the divider, and on the other page's side.
    int under, wrong;
  };
  Look LookAt(NSBitmapImageRep* picture, bool stacked) {
    const double scale = picture.pixelsWide / NSWidth(window_.frame);
    const NSRect grab = [Find(window_, @"Resize split") accessibilityFrame];
    const NSRect frame = window_.frame;
    // The accessible frame is wider than a stacked divider's 8 points.
    const double middle = stacked ? NSMaxY(frame) - NSMidY(grab)
                                  : NSMidX(grab) - NSMinX(frame);
    const int from = (middle - 4) * scale + 1, to = (middle + 4) * scale - 1;
    // The lower card's own bar is drawn with the divider.
    const int bar = stacked ? 36 * scale : 0;
    const int end = (stacked ? picture.pixelsHigh : picture.pixelsWide) -
                    20 * scale;
    int first = 0, second = 0, wrong = 0, under = 0;
    for (double across : {.5, .8}) {
      const int line = stacked
          ? (NSMinX(grab) - NSMinX(frame) + NSWidth(grab) * across) * scale
          : (NSMaxY(frame) - NSMaxY(grab) + NSHeight(grab) * across) * scale;
      const int start = stacked ? 60 * scale : (middle - 200) * scale;
      for (int at = start; at < end; ++at) {
        const Seen seen = stacked ? What(picture, line, at)
                                  : What(picture, at, line);
        const bool one = seen == Seen::kFirst || seen == Seen::kFirstBack;
        const bool two = seen == Seen::kSecond || seen == Seen::kSecondBack;
        under += at >= from && at < to && (one || two);
        wrong += (at < from && two) || (at >= to + bar && one);
        if (at >= to && at < to + bar)
          continue;
        first += seen == Seen::kFirstBack;
        second += seen == Seen::kSecondBack;
      }
    }
    return {static_cast<int>(first / scale / 2),
            static_cast<int>(second / scale / 2), under, wrong};
  }

  void Drag(bool stacked, NSString* name) {
    const std::string output =
        base::Environment::Create()->GetVar("TANGENT_SPLIT_CAPTURE").value_or("");
    control_test::ChromeControl controls(
        view_, output.empty() ? nil : base::SysUTF8ToNSString(output));
    for (int way : {1, -1}) {
      SCOPED_TRACE(testing::Message() << base::SysNSStringToUTF8(name) << way);
      const NSRect grab = [Find(window_, @"Resize split") accessibilityFrame];
      ASSERT_FALSE(NSIsEmptyRect(grab));
      const NSPoint start = NSMakePoint(NSMidX(grab), NSMidY(grab));
      const NSPoint stop = stacked ? NSMakePoint(start.x, start.y - way * 100)
                                   : NSMakePoint(start.x + way * 120, start.y);
      ShowPagesWhereTheyAre();
      view_->GetTangentLayout()->HoldPagesForTesting(true);
      controls.Drag(start, stop, 5, [&](int step) {
        SCOPED_TRACE(step);
        Frames(60);
        EXPECT_FALSE(Settled());
        const auto [first, second, under, wrong] = LookAt(
            controls.Save([name stringByAppendingFormat:@"%d-%d", way, step]),
            stacked);
        EXPECT_EQ(under, 0);
        EXPECT_EQ(wrong, 0);
        // The card that grew is filled up to the divider in its own page's
        // color, and the other shows nothing but its page.
        const int moved = step * (stacked ? 100 : 120) / 5;
        EXPECT_NEAR(way > 0 ? first : second, moved, 12);
        EXPECT_LE(way > 0 ? second : first, 1);
      });
      // Without the cards' protection the same pages do lie there, so the
      // checks above can fail.
      SetPageCardsGpuiMac(view_->gpui_handle(), {});
      Frames(60);
      const Look bare = LookAt(
          controls.Save([name stringByAppendingFormat:@"%d-bare", way]),
          stacked);
      EXPECT_GT(bare.under, 0);
      EXPECT_GT(bare.wrong, 0);
      // The pages arrive: nothing is left over them.
      for (CALayer* __strong& picture : pictures_) {
        [picture removeFromSuperlayer];
        picture = nil;
      }
      view_->GetTangentLayout()->HoldPagesForTesting(false);
      ASSERT_TRUE(base::test::RunUntil([&] { return Settled(); }));
      EXPECT_FALSE(Pages().mask);
      EXPECT_EQ(Pages().superlayer.sublayers.count, 1u);
    }
  }

  std::string first_;
  NSWindow* window_;
  std::array<CALayer*, 2> pictures_{};
};

IN_PROC_BROWSER_TEST_F(TangentSplitDividerTest, NeverLiesOverAPage) {
  ASSERT_NO_FATAL_FAILURE(Open());
  Drag(/*stacked=*/false, @"beside");
  base::DictValue stack;
  stack.Set("type", "split_set_layout");
  stack.SetByDottedPath("target.profile_key",
                        TabTarget(first_).profile_key.value());
  stack.SetByDottedPath("target.tab_id", first_);
  stack.Set("layout", "stacked");
  view_->OnGpuiEvent(EventJson(std::move(stack)));
  Frames(600);
  ASSERT_TRUE(base::test::RunUntil([&] { return Settled(); }));
  auto* transplant = view_->transplant_controller();
  ASSERT_GT(transplant->pane_host_view(1)->bounds().y(),
            transplant->pane_host_view(0)->bounds().bottom());
  Drag(/*stacked=*/true, @"stacked");
  ExpectSystemInvariants();
}

// Without holding anything back: every step of a drag settles by itself, and
// the pages end where the divider does.
IN_PROC_BROWSER_TEST_F(TangentSplitDividerTest, PagesArriveAfterEveryDrag) {
  ASSERT_NO_FATAL_FAILURE(Open());
  control_test::ChromeControl controls(view_, nil);
  int clipped = 0;
  for (int way : {1, -1, 1, -1}) {
    const NSRect grab = [Find(window_, @"Resize split") accessibilityFrame];
    const NSPoint start = NSMakePoint(NSMidX(grab), NSMidY(grab));
    controls.Drag(start, NSMakePoint(start.x + way * 140, start.y), 20,
                  [&](int) {
                    clipped += Pages().mask != nil;
                    Frames(8);
                  });
    base::ElapsedTimer waited;
    ASSERT_TRUE(base::test::RunUntil([&] { return Settled(); }));
    EXPECT_LT(waited.Elapsed(), base::Milliseconds(500));
    EXPECT_FALSE(Pages().mask);
    const NSRect now = [Find(window_, @"Resize split") accessibilityFrame];
    const gfx::Rect first =
        view_->transplant_controller()->pane_host_view(0)->bounds();
    EXPECT_NEAR(first.right() + 4, NSMidX(now) - NSMinX(window_.frame), 1);
  }
  EXPECT_GE(clipped, 60) << "of 80 steps";
}

}  // namespace
}  // namespace tangent::presentation_test
