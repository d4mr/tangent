// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include <cmath>
#include <numbers>

#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

namespace tangent::presentation_test {
namespace {
using control_test::ChromeControl;
using control_test::Find;
using control_test::Frames;

class TangentThemePickerTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    auto* host = AddBoundSpace(space_);
    ASSERT_TRUE(host);
    auto tab = AddTab(host, true, GURL("data:text/html,<title>Field notes</title>"));
    SelectSpace(space_);
    SelectTab(tab);
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    Frames(400);
    Open();
  }

  void Open() {
    OpenThemePickerGpuiMac(view_->gpui_handle(), space_);
    Frames(300);
    ASSERT_TRUE(Control(@"Colour 1"));
  }

  id Control(NSString* label) {
    return Find(Find(window_, @"Theme"), label);
  }

  NSPoint Centre(NSString* label) {
    NSRect rect = [Control(label) accessibilityFrame];
    EXPECT_FALSE(NSIsEmptyRect(rect)) << base::SysNSStringToUTF8(label);
    return NSMakePoint(NSMidX(rect), NSMidY(rect));
  }

  void Press(NSString* label) {
    ASSERT_TRUE(Control(label)) << base::SysNSStringToUTF8(label);
    NSPoint p = Centre(label);
    ChromeControl(view_, nil).Drag(p, p, 0, [](int) {});
  }

  void Drag(NSString* label, double hue, double radius = 111) {
    const double angle = hue * std::numbers::pi / 180;
    NSPoint p = Centre(@"Colour");
    p.x += radius * std::cos(angle);
    p.y -= radius * std::sin(angle);
    ChromeControl(view_, nil).Drag(Centre(label), p, 8, [](int) {});
  }

  std::vector<std::string> Colours() {
    for (const auto& row : service_->CatalogSnapshot().spaces) {
      if (row.id == workspace::SpaceId(space_))
        return row.theme_colors;
    }
    ADD_FAILURE() << "Missing test space";
    return {};
  }

  NSWindow* window_;
  const std::string space_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
};

IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, IndependentThenTogether) {
  Press(@"Add Colour");
  ASSERT_EQ(Colours().size(), 2u);
  Press(@"Link Colours");
  const auto before = Colours();
  Drag(@"Colour 1", 150, 86);
  const auto apart = Colours();
  ASSERT_EQ(apart.size(), 2u);
  EXPECT_NE(before[0], apart[0]);
  EXPECT_EQ(before[1], apart[1]);
  Press(@"Link Colours");
  EXPECT_EQ(apart, Colours());
  Drag(@"Colour 2", 60);
  const auto together = Colours();
  ASSERT_EQ(together.size(), 2u);
  EXPECT_NE(apart[0], together[0]);
  EXPECT_NE(apart[1], together[1]);
}

IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, StrongColour) {
  Drag(@"Colour 1", 280);
  Press(@"Add Colour");
  const auto before = Colours();
  ASSERT_EQ(before.size(), 2u);
  Press(@"Vivid");
  const auto vivid = Colours();
  ASSERT_EQ(vivid.size(), 2u);
  EXPECT_NE(before[0], vivid[0]);
  EXPECT_NE(before[1], vivid[1]);
}

// Optional photographic record. Use the same gestures and starting depth
// in both builds, including the existing disc's full saturation at the rim.
IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, ColourStudy) {
  NSString* prefix = NSProcessInfo.processInfo.environment[@"TANGENT_THEME_STUDY"];
  if (!prefix)
    GTEST_SKIP() << "Pass an output filename prefix to record the study";
  ChromeControl camera(view_, prefix);
  for (bool light : {false, true}) {
    for (int i = 0; i < 9; ++i) {
      @autoreleasepool {
        constexpr int hues[] = {15, 85, 152, 200, 235, 280, 15, 152, 280};
        if (i || light)
          Press(@"Midnight");
        if (light)
          Press(@"Light");
        Drag(@"Colour 1", hues[i]);
        if (i >= 6)
          Press(@"Add Colour");
        if (i == 8)
          Press(@"Add Colour");
        if (Control(@"Vivid"))
          Press(@"Vivid");
        ASSERT_EQ(Colours().size(), i < 6 ? 1u : i == 8 ? 3u : 2u);
        NSString* name = [NSString stringWithFormat:@"%@-%d-%d",
                              light ? @"light" : @"dark", i, hues[i]];
        for (const auto& colour : Colours())
          LOG(INFO) << "Theme sample " << base::SysNSStringToUTF8(name) << " " << colour;
        camera.Move(NSMakePoint(NSMaxX(window_.frame) - 70, NSMidY(window_.frame)));
        ASSERT_TRUE(camera.Save([name stringByAppendingString:@"-picker"]));
        camera.Key(ui::VKEY_ESCAPE);
        Frames();
        ASSERT_FALSE(Control(@"Colour 1"));
        ASSERT_TRUE(camera.Save([name stringByAppendingString:@"-window"]));
        Open();
      }
    }
  }
}
}  // namespace
}  // namespace tangent::presentation_test
