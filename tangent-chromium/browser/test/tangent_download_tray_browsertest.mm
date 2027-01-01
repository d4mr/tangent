// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "base/files/scoped_temp_dir.h"
#include "base/test/run_until.h"
#include "base/threading/thread_restrictions.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_file_pictures.h"

namespace tangent::presentation_test {
namespace {

using control_test::Appears;
using control_test::Find;
using control_test::Frames;
using control_test::Goes;

class TangentDownloadTrayTest : public TangentWorkspacePresentationTest {
 protected:
  // The controller supplies up to four finished files and every transfer.
  // Exercise the real marshaller without ever launching a download. The PNGs take the thumbnail path, PDFs the type icon.
  void Files(int count) {
    base::ScopedAllowBlockingForTesting allow;
    base::ScopedTempDir dir;
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    std::vector<GpuiDownloadRowInfo> complete, active;
    for (int i = 0; i < count; ++i) {
      std::string name = "Tray-" + base::NumberToString(i) +
                         (i % 2 ? ".pdf" : ".png");
      auto path = dir.GetPath().AppendASCII(name);
      if (i < 4 && i % 2 == 0) {
        NSImage* image = [NSImage imageWithSize:NSMakeSize(128, 128)
                                       flipped:NO
                                drawingHandler:^BOOL(NSRect r) {
                                  [(i ? NSColor.blueColor : NSColor.redColor) setFill];
                                  NSRectFill(r);
                                  return YES;
                                }];
        auto* bitmap = [NSBitmapImageRep imageRepWithData:image.TIFFRepresentation];
        NSData* png = [bitmap representationUsingType:NSBitmapImageFileTypePNG
                                            properties:@{}];
        ASSERT_TRUE([png writeToFile:base::SysUTF8ToNSString(path.value())
                          atomically:YES]);
      }
      auto state = i < 4 ? GpuiDownloadState::kComplete
                         : i == 4 ? GpuiDownloadState::kInProgress
                                  : GpuiDownloadState::kPaused;
      (i < 4 ? complete : active).push_back(
          {.filename = name,
           .path = path.value(),
           .icon_png = RenderFilePicture(path, FilePictureUse::kRow),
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
  id plus = control_test::Await(window, @"New Space");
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
      id button = control_test::Await(window, @"Downloads");
      ASSERT_TRUE(button);
      NSRect rect = [button accessibilityFrame];
      ASSERT_FALSE(NSIsEmptyRect(rect));
      NSPoint over = NSMakePoint(NSMidX(rect), NSMidY(rect));
      int before = moving ? content::EvalJs(page, "steps").ExtractInt() : 0;
      LOG(INFO) << "TrayTrace count=" << count << " moving=" << moving
                << " hz=" << window.screen.maximumFramesPerSecond;
      controls.Move(over, 550);
      EXPECT_TRUE((count > 0 ? Appears : Goes)(window, @"Recent downloads"));
      LOG(INFO) << "TrayTrace leave";
      controls.Move(away, 550);
      EXPECT_TRUE(control_test::Goes(window, @"Recent downloads"));
      LOG(INFO) << "TrayTrace end";
      if (moving)
        EXPECT_GT(content::EvalJs(page, "steps").ExtractInt(), before);
    }
  }

  // A press on the same button opens the Library, even after a dwell.
  id button = control_test::Await(window, @"Downloads");
  ASSERT_TRUE(button);
  NSRect rect = [button accessibilityFrame];
  NSPoint over = NSMakePoint(NSMidX(rect), NSMidY(rect));
  controls.Move(over, 450);
  ASSERT_TRUE(control_test::Appears(window, @"Recent downloads"));
  ASSERT_TRUE(ForwardScrollEventGpuiMac(view_->gpui_handle(),
                                        kGpuiScrollKindUpdate, 90, 350, 0,
                                        -560, 0));
  Frames(350);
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
  EXPECT_TRUE(control_test::Appears(window, @"Back to tabs"));
  EXPECT_TRUE(control_test::Goes(window, @"Recent downloads"));
  controls.Move(away);
  LOG(INFO) << "TrayTrace escape";
  controls.Key(ui::VKEY_ESCAPE);
  Frames(400);
  LOG(INFO) << "TrayTrace end";
  EXPECT_TRUE(control_test::Goes(window, @"Back to tabs"));
  EXPECT_TRUE(control_test::Goes(window, @"Recent downloads"));
}

// The press that opens the Library is made with the pointer on the button,
// which then goes away under it: it must not come back looking hovered.
IN_PROC_BROWSER_TEST_F(TangentDownloadTrayTest, ButtonIsAtRestAfterLibrary) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true, GURL("data:text/html,<title>Tray</title>"));
  SelectSpace(space);
  SelectTab(tab);
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  [window makeKeyWindow];
  control_test::ChromeControl controls(
      view_, NSProcessInfo.processInfo.environment[@"TANGENT_TRAY_CAPTURE"]);
  Frames(500);
  auto middle = [&](NSString* label) {
    id item = control_test::Await(window, label);
    EXPECT_TRUE(item);
    NSRect r = [item accessibilityFrame];
    return NSMakePoint(NSMidX(r), NSMidY(r));
  };
  auto press = [&](NSPoint at) {
    controls.Move(at, 500);
    controls.Drag(at, at, 1, [](int) {});
    Frames(700);
  };
  const NSRect button = [Find(window, @"Downloads") accessibilityFrame];
  ASSERT_FALSE(NSIsEmptyRect(button));
  const NSPoint over = NSMakePoint(NSMidX(button), NSMidY(button));
  // Onto the page. AppKit sends such a move to the window's content view as
  // well, whose tracking area covers all of it; Move() only sends it to the
  // page, and the chrome would never hear that the pointer left.
  auto leave = [&](int settle_ms) {
    const NSPoint page = NSMakePoint(600, 400);
    controls.Move([window convertPointToScreen:page], 0);
    [window.contentView
        mouseMoved:[NSEvent mouseEventWithType:NSEventTypeMouseMoved
                                      location:page
                                 modifierFlags:0
                                     timestamp:NSProcessInfo.processInfo
                                                   .systemUptime
                                  windowNumber:window.windowNumber
                                       context:nil
                                   eventNumber:0
                                    clickCount:0
                                      pressure:0]];
    Frames(settle_ms);
  };
  auto picture = [&](NSString* shot) {
    return control_test::Cut(controls.Save(shot), window, button);
  };
  // A button left looking hovered never gets there.
  auto difference_at_rest = [&](NSBitmapImageRep* rest, NSString* shot) {
    return control_test::DifferenceOnceLike(rest,
                                            [&] { return picture(shot); });
  };
  leave(700);
  NSBitmapImageRep* rest =
      control_test::AtRest([&] { return picture(@"rest"); });
  ASSERT_TRUE(rest);
  controls.Move(over, 700);
  ASSERT_GT(control_test::DifferenceOnceUnlike(
                rest, [&] { return picture(@"hovered"); }),
            60)
      << "the picture shows the hover";
  leave(900);
  ASSERT_LE(difference_at_rest(rest, @"left"), 4) << "without the Library";
  for (bool escape : {false, true}) {
    SCOPED_TRACE(escape ? "Escape" : "Back to tabs");
    press(over);
    ASSERT_TRUE(control_test::Appears(window, @"Back to tabs"));
    if (escape) {
      leave(200);
      controls.Key(ui::VKEY_ESCAPE);
    } else {
      press(middle(@"Back to tabs"));
    }
    leave(900);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return !Find(window, @"Back to tabs"); }));
    EXPECT_LE(difference_at_rest(rest, escape ? @"escaped" : @"back"), 4);
  }
}

IN_PROC_BROWSER_TEST_F(TangentDownloadTrayTest, ControlsAndWindowIsolation) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto tab = AddTab(host, true, GURL("data:text/html,<title>Tray</title>"));
  SelectSpace(space);
  SelectTab(tab);
  auto* second = AddViewport();
  NSWindow* other = second->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  [window makeKeyWindow];
  control_test::ChromeControl controls(view_, nil);
  Frames(500);
  auto point = [&](NSString* label) {
    id item = control_test::Await(window, label);
    EXPECT_TRUE(item);
    NSRect r = [item accessibilityFrame];
    return NSMakePoint(NSMidX(r), NSMidY(r));
  };
  // Drag the real handle past its minimum and check the resulting tray.
  auto at = [&](double x) {
    return [window convertPointToScreen:NSMakePoint(x, 380)];
  };
  controls.Drag(at(200), at(135), 5, [](int) { Frames(30); });
  for (int appearance : {1, 0}) {
    base::test::TestFuture<Status> changed;
    service_->SetSpaceTheme(space, {"#b2bef5"}, 0, appearance, 0,
                            changed.GetCallback());
    ASSERT_EQ(changed.Get(), Status::kOk);
    Files(5);
    const auto over = point(@"Downloads");
    const auto away = point(@"New Space");
    controls.Move(over, 500);
    id group = control_test::Await(window, @"Recent downloads");
    ASSERT_TRUE(group);
    EXPECT_EQ(NSWidth([group accessibilityFrame]), 160);
    EXPECT_TRUE(control_test::Goes(other, @"Recent downloads"));
    controls.Move(away, 105);
    EXPECT_TRUE(control_test::Goes(window, @"Recent downloads"));
    controls.Move(over, 450);
    ASSERT_TRUE(control_test::Appears(window, @"Recent downloads"));
    // With the page focused, the AppKit local event monitor is the
    // sidebar's Escape route. Sending straight to Views bypasses it.
    for (auto type : {NSEventTypeKeyDown, NSEventTypeKeyUp}) {
      [NSApp sendEvent:[NSEvent keyEventWithType:type
                                        location:NSZeroPoint
                                   modifierFlags:0
                                       timestamp:NSProcessInfo.processInfo.systemUptime
                                    windowNumber:window.windowNumber
                                         context:nil
                                      characters:@"\x1b"
                     charactersIgnoringModifiers:@"\x1b"
                                       isARepeat:NO
                                         keyCode:kVK_Escape]];
    }
    Frames(400);
    EXPECT_TRUE(control_test::Goes(window, @"Recent downloads"));
    controls.Move(away);
    controls.Move(over, 550);
    ASSERT_TRUE(control_test::Appears(window, @"Tray-4.png"));
    // Let the button's own glyph return to rest outside the sample.
    controls.Move(point(@"Tray-3.pdf"), 750);
    controls.Click({.label = @"Tray-4.png",
                    .shot = @"running",
                    .cursor = NSCursor.pointingHandCursor});
    EXPECT_TRUE(control_test::Appears(window, @"Back to tabs"));
    EXPECT_TRUE(control_test::Goes(other, @"Back to tabs"));
    controls.Move(away);
    controls.Key(ui::VKEY_ESCAPE);
    Frames(450);
    EXPECT_TRUE(control_test::Goes(window, @"Back to tabs"));
    Files(5);
    controls.Move(over, 550);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return Find(window, @"Tray-4.png") != nil; }));
    ASSERT_TRUE(controls.TabTo(@"Tray-4.png", @"running"));
    controls.Key(appearance == 1 ? ui::VKEY_RETURN : ui::VKEY_SPACE);
    Frames(400);
    EXPECT_TRUE(control_test::Appears(window, @"Back to tabs"));
    controls.Move(away);
    controls.Key(ui::VKEY_ESCAPE);
    Frames(400);
    EXPECT_TRUE(control_test::Goes(window, @"Back to tabs"));
    EXPECT_TRUE(control_test::Goes(other, @"Recent downloads"));
  }
}

}  // namespace
}  // namespace tangent::presentation_test
