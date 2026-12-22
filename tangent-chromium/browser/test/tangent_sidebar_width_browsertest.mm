// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The width somebody drags the sidebar to stays: in windows opened later and
// after a restart (browser/ui/sidebar_width.h).

#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/sidebar_width.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"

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

  // Presses the sidebar's edge and lets go of it at `to`, as a mouse does.
  static void DragEdge(TangentBrowserView* view, int from, int to) {
    NSWindow* window =
        view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    [window makeKeyWindow];
    NSView* host = static_cast<NSView*>(
        gpui_bridge_internal::HostViewFor(view->gpui_handle()));
    ASSERT_TRUE(host);
    auto mouse = [&](NSEventType type, int x) {
      return [NSEvent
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
    };
    [host mouseMoved:mouse(NSEventTypeMouseMoved, from)];
    [host mouseDown:mouse(NSEventTypeLeftMouseDown, from)];
    Frames(60);
    [host mouseDragged:mouse(NSEventTypeLeftMouseDragged, (from + to) / 2)];
    Frames(60);
    [host mouseDragged:mouse(NSEventTypeLeftMouseDragged, to)];
    [host mouseUp:mouse(NSEventTypeLeftMouseUp, to)];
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

}  // namespace
}  // namespace tangent::presentation_test
