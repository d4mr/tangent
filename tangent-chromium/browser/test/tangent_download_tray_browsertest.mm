// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"

namespace tangent::presentation_test {
namespace {

using control_test::Find;
using control_test::Frames;

class TangentDownloadTrayTest : public TangentWorkspacePresentationTest {
 protected:
  // The controller supplies up to four finished files and every transfer.
  // Exercise the real marshaller without ever opening a file or launching
  // a download. FileIconPng uses the extension of these synthetic paths.
  void Files(int count) {
    std::vector<GpuiDownloadRowInfo> complete, active;
    for (int i = 0; i < count; ++i) {
      std::string name = "Tray-" + base::NumberToString(i) +
                         (i % 2 ? ".pdf" : ".png");
      auto state = i < 4 ? GpuiDownloadState::kComplete
                         : i == 4 ? GpuiDownloadState::kInProgress
                                  : GpuiDownloadState::kPaused;
      (i < 4 ? complete : active).push_back(
          {.filename = name,
           .path = name,
           .id = static_cast<uint32_t>(100 + i),
           .received_bytes = i < 4 ? 100 : 50,
           .total_bytes = 100,
           .state = state});
    }
    SetRecentDownloadsGpuiMac(view_->gpui_handle(), complete, 0);
    SetActiveDownloadsGpuiMac(view_->gpui_handle(), active);
    Frames(850);  // Let the separate transfer arrival finish.
  }
};

IN_PROC_BROWSER_TEST_F(TangentDownloadTrayTest, FooterAndRecentFiles) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true, GURL("data:text/html,<title>Tray</title>"));
  SelectSpace(space);
  SelectTab(tab);
  auto* page = view_->EffectiveActiveWebContents();
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  [window makeKeyWindow];
  control_test::ChromeControl controls(view_, nil);
  Frames(500);
  id plus = Find(window, @"New Space");
  ASSERT_TRUE(plus);
  NSRect other = [plus accessibilityFrame];
  const NSPoint away = NSMakePoint(NSMidX(other), NSMidY(other));
  for (bool moving : {false, true}) {
    if (moving) {
      ASSERT_TRUE(content::ExecJs(page, R"(
        window.steps = 0;
        function step() {
          document.body.style.background = 'hsl(' + (++steps % 360) + ',50%,65%)';
          requestAnimationFrame(step);
        }
        step();
      )"));
    }
    for (int count : {0, 5, 32}) {
      SCOPED_TRACE(testing::Message() << moving << "/" << count);
      Files(count);
      id button = Find(window, @"Downloads");
      ASSERT_TRUE(button);
      NSRect rect = [button accessibilityFrame];
      ASSERT_FALSE(NSIsEmptyRect(rect));
      NSPoint over = NSMakePoint(NSMidX(rect), NSMidY(rect));
      int before = moving ? content::EvalJs(page, "steps").ExtractInt() : 0;
      LOG(INFO) << "TrayTrace count=" << count << " moving=" << moving
                << " hz=" << window.screen.maximumFramesPerSecond;
      controls.Move(over, 550);
      EXPECT_EQ(Find(window, @"Recent downloads") != nil, count > 0);
      LOG(INFO) << "TrayTrace leave";
      controls.Move(away, 550);
      EXPECT_FALSE(Find(window, @"Recent downloads"));
      LOG(INFO) << "TrayTrace end";
      if (moving)
        EXPECT_GT(content::EvalJs(page, "steps").ExtractInt(), before);
    }
  }

  // A press on the same button opens the Library, even after a dwell.
  id button = Find(window, @"Downloads");
  ASSERT_TRUE(button);
  NSRect rect = [button accessibilityFrame];
  NSPoint over = NSMakePoint(NSMidX(rect), NSMidY(rect));
  controls.Move(over, 450);
  ASSERT_TRUE(Find(window, @"Recent downloads"));
  LOG(INFO) << "TrayTrace press";
  for (auto type : {NSEventTypeLeftMouseDown, NSEventTypeLeftMouseUp}) {
    [NSApp sendEvent:[NSEvent mouseEventWithType:type
                                         location:[window convertPointFromScreen:over]
                                    modifierFlags:0
                                        timestamp:NSProcessInfo.processInfo.systemUptime
                                     windowNumber:window.windowNumber
                                          context:nil
                                      eventNumber:1
                                       clickCount:1
                                         pressure:1]];
  }
  Frames(450);
  EXPECT_TRUE(Find(window, @"Back to tabs"));
  EXPECT_FALSE(Find(window, @"Recent downloads"));
  controls.Move(away);
  LOG(INFO) << "TrayTrace escape";
  controls.Key(ui::VKEY_ESCAPE);
  Frames(400);
  LOG(INFO) << "TrayTrace end";
  EXPECT_FALSE(Find(window, @"Back to tabs"));
  EXPECT_FALSE(Find(window, @"Recent downloads"));
}

}  // namespace
}  // namespace tangent::presentation_test
