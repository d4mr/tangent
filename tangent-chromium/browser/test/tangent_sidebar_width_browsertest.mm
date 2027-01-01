// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The width somebody drags the sidebar to stays: in windows opened later and
// after a restart (browser/ui/sidebar_width.h).

#include "base/strings/stringprintf.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "content/public/test/browser_test_utils.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/sidebar_width.h"
#include "tangent/browser/ui/views/tangent_browser_view_layout.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "ui/compositor/compositor.h"

namespace tangent::presentation_test {
namespace {
using control_test::Frames;

constexpr int kDefault = 200, kDragged = 290, kNarrowest = 160;

class TangentSidebarWidthTest : public TangentWorkspacePresentationTest {
 protected:
  // Where the page begins, which is where the sidebar ends.
  static int PageLeft(TangentBrowserView* view) {
    Frames(400);
    return view->GetGpuiContentBounds().x();
  }

  // The mouse at `x`, as the window's chrome gets it.
  static void Mouse(TangentBrowserView* view, NSEventType type, int x) {
    NSWindow* window =
        view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    NSView* host = static_cast<NSView*>(
        gpui_bridge_internal::HostViewFor(view->gpui_handle()));
    ASSERT_TRUE(host);
    NSEvent* event = [NSEvent
        mouseEventWithType:type
                  location:NSMakePoint(
                               x, NSHeight(window.contentView.bounds) - 500)
             modifierFlags:0
                 timestamp:NSProcessInfo.processInfo.systemUptime
              windowNumber:window.windowNumber
                   context:nil
               eventNumber:1
                clickCount:type == NSEventTypeMouseMoved ? 0 : 1
                  pressure:1];
    switch (type) {
      case NSEventTypeLeftMouseDown:
        return [host mouseDown:event];
      case NSEventTypeLeftMouseDragged:
        return [host mouseDragged:event];
      case NSEventTypeLeftMouseUp:
        return [host mouseUp:event];
      default:
        return [host mouseMoved:event];
    }
  }

  static void PressEdge(TangentBrowserView* view, int at) {
    [view->GetWidget()->GetNativeWindow().GetNativeNSWindow() makeKeyWindow];
    Mouse(view, NSEventTypeMouseMoved, at);
    Mouse(view, NSEventTypeLeftMouseDown, at);
    Frames(60);
  }

  // Presses the sidebar's edge and lets go of it at `to`, as a mouse does.
  static void DragEdge(TangentBrowserView* view, int from, int to) {
    PressEdge(view, from);
    Mouse(view, NSEventTypeLeftMouseDragged, (from + to) / 2);
    Frames(60);
    Mouse(view, NSEventTypeLeftMouseDragged, to);
    Mouse(view, NSEventTypeLeftMouseUp, to);
  }
};

IN_PROC_BROWSER_TEST_F(TangentSidebarWidthTest, PRE_ADraggedWidthStays) {
  EXPECT_FALSE(RememberedSidebarWidth());
  const int left = PageLeft(view_);
  TangentBrowserView* open = AddViewport();
  EXPECT_EQ(PageLeft(open), left);

  ASSERT_NO_FATAL_FAILURE(DragEdge(view_, kDefault, kDragged));
  EXPECT_EQ(PageLeft(view_), left + kDragged - kDefault);
  EXPECT_EQ(RememberedSidebarWidth(), kDragged);
  // A window that was open keeps its own, a new one starts with the new one.
  EXPECT_EQ(PageLeft(open), left);
  TangentBrowserView* later = AddViewport();
  EXPECT_EQ(PageLeft(later), left + kDragged - kDefault);

  // Past the narrowest, what stays is what the window shows.
  ASSERT_NO_FATAL_FAILURE(DragEdge(later, kDragged, 40));
  EXPECT_EQ(PageLeft(later), left + kNarrowest - kDefault);
  EXPECT_EQ(RememberedSidebarWidth(), kNarrowest);

  // The last drag counts, whichever window it was in.
  ASSERT_NO_FATAL_FAILURE(DragEdge(open, kDefault, kDragged));
  EXPECT_EQ(PageLeft(open), left + kDragged - kDefault);
  EXPECT_EQ(PageLeft(later), left + kNarrowest - kDefault);
  EXPECT_EQ(RememberedSidebarWidth(), kDragged);
}

IN_PROC_BROWSER_TEST_F(TangentSidebarWidthTest, ADraggedWidthStays) {
  EXPECT_EQ(RememberedSidebarWidth(), kDragged);
  const int left = PageLeft(view_);
  // The edge is where the pointer finds it, too.
  ASSERT_NO_FATAL_FAILURE(DragEdge(view_, kDragged, kDefault));
  EXPECT_EQ(PageLeft(view_), left - kDragged + kDefault);
  EXPECT_EQ(RememberedSidebarWidth(), kDefault);
}

// While the button is down the page is laid out again and again, however the
// edge moves. A page put back where the screen shows it changes nothing, so
// the compositor draws no frame and says nothing about one. Waiting for that
// left the page standing until the button came up.
IN_PROC_BROWSER_TEST_F(TangentSidebarWidthTest, ThePageFollowsTheWholeDrag) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true, GURL("data:text/html,<p>Page</p>"));
  SelectSpace(space);
  SelectTab(tab);
  auto* page = view_->transplant_controller()->pane_contents(0);
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  // Only a window that is on screen draws frames.
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  Frames(400);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return view_->GetTangentLayout()->pages_settled(); }));
  const auto follows = [&]() -> testing::AssertionResult {
    const auto at_its_place = [&] {
      return view_->transplant_controller()->pane_host_view(0)->bounds().x() ==
             view_->GetGpuiContentBounds().x();
    };
    if (control_test::ComesTrue(at_its_place, /*seconds=*/2)) {
      return testing::AssertionSuccess();
    }
    return testing::AssertionFailure() << base::StringPrintf(
               "page at %d, sidebar ends at %d, pages settled: %d, drawn: %d",
               view_->transplant_controller()->pane_host_view(0)->bounds().x(),
               view_->GetGpuiContentBounds().x(),
               view_->GetTangentLayout()->pages_settled(),
               view_->GetWidget()->GetCompositor()->IsVisible());
  };
  // Taken hold of beside the edge, it doesn't jump to the pointer.
  const int before = view_->GetGpuiContentBounds().x();
  ASSERT_NO_FATAL_FAILURE(PressEdge(view_, kDefault + 4));
  Mouse(view_, NSEventTypeLeftMouseDragged, kDefault + 5);
  EXPECT_EQ(view_->GetGpuiContentBounds().x(), before + 1);
  for (int turn = 0; turn < 6; ++turn) {
    SCOPED_TRACE(turn);
    const int at = kDefault + 60 + 10 * turn;
    Mouse(view_, NSEventTypeLeftMouseDragged, at);
    ASSERT_TRUE(follows());
    Frames(100);
    // There and back before the page's next turn.
    Mouse(view_, NSEventTypeLeftMouseDragged, at + 8);
    Mouse(view_, NSEventTypeLeftMouseDragged, at);
    Frames(100);
    Mouse(view_, NSEventTypeLeftMouseDragged, at - 40);
    ASSERT_TRUE(follows()) << "the page gave up";
  }
  Mouse(view_, NSEventTypeLeftMouseUp, kDefault + 70);
  Frames(200);
  EXPECT_TRUE(follows());
  ExpectSystemInvariants();
}

// Scripts are told of a window that the page fills. Discord takes a window
// 160 points wider than its page for open developer tools and hides the login
// token, and a sidebar is wider than that.
IN_PROC_BROWSER_TEST_F(TangentSidebarWidthTest, PagesDontSeeTheSidebar) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const GURL url("data:text/html,<p>Page</p>");
  const auto left = AddTab(host, true, url);
  const auto right = AddTab(host, false, url);
  SelectSpace(space);
  SelectTab(left);
  const auto fills = [&](size_t pane) {
    auto* page = view_->transplant_controller()->pane_contents(pane);
    ASSERT_TRUE(page);
    ASSERT_TRUE(content::WaitForLoadStop(page));
    std::string told, shown;
    const base::test::ScopedRunLoopTimeout soon(FROM_HERE, base::Seconds(5));
    ASSERT_TRUE(base::test::RunUntil([&] {
      const gfx::Rect at = page->GetContainerBounds();
      shown = base::StringPrintf("%d,%d %dx%d of %dx%d", at.x(), at.y(),
                                 at.width(), at.height(), at.width(),
                                 at.height());
      told = content::EvalJs(page,
                             "`${screenX},${screenY} ${outerWidth}x"
                             "${outerHeight} of ${innerWidth}x${innerHeight}`")
                 .ExtractString();
      return told == shown;
    })) << "told " << told << ", shown " << shown;
  };
  {
    SCOPED_TRACE("one page");
    ASSERT_NO_FATAL_FAILURE(fills(0));
  }
  {
    SCOPED_TRACE("wider sidebar");
    ASSERT_NO_FATAL_FAILURE(DragEdge(view_, kDefault, kDragged));
    ASSERT_NO_FATAL_FAILURE(fills(0));
  }
  {
    SCOPED_TRACE("split");
    base::test::TestFuture<TabSelectionOutcome> paired;
    service_->CreateSplit(view_->viewport_id(), TabTarget(right),
                          paired.GetCallback(), workspace::SplitSide::kRight);
    ASSERT_EQ(paired.Get(), TabSelectionOutcome::kSelected);
    ASSERT_NO_FATAL_FAILURE(fills(0));
    ASSERT_NO_FATAL_FAILURE(fills(1));
  }
  {
    SCOPED_TRACE("moved window");
    gfx::Rect moved = view_->GetWidget()->GetWindowBoundsInScreen();
    moved.Inset(20);
    view_->GetWidget()->SetBounds(moved);
    ASSERT_NO_FATAL_FAILURE(fills(0));
    ASSERT_NO_FATAL_FAILURE(fills(1));
  }
  ExpectSystemInvariants();
}

}  // namespace
}  // namespace tangent::presentation_test
