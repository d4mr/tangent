// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <numbers>

#include "base/strings/string_number_conversions.h"
#include "base/test/run_until.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "ui/events/event.h"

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
    auto tab =
        AddTab(host, true, GURL("data:text/html,<title>Field notes</title>"));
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
    ASSERT_TRUE(Appears(@"Colour 1"));
  }

  id Control(NSString* label) { return Find(Find(window_, @"Theme"), label); }
  bool Appears(NSString* label) {
    return base::test::RunUntil([&] { return Control(label) != nil; });
  }
  bool Goes(NSString* label) {
    return base::test::RunUntil([&] { return Control(label) == nil; });
  }

  NSPoint Centre(NSString* label) {
    NSRect rect = [Control(label) accessibilityFrame];
    EXPECT_FALSE(NSIsEmptyRect(rect)) << base::SysNSStringToUTF8(label);
    return NSMakePoint(NSMidX(rect), NSMidY(rect));
  }

  void Press(NSString* label) {
    ASSERT_TRUE(Appears(label)) << base::SysNSStringToUTF8(label);
    NSPoint p = Centre(label);
    ChromeControl(view_, nil).Drag(p, p, 0, [](int) {});
  }

  void Pointer(ui::EventType type, NSPoint screen) {
    NSPoint local = [window_ convertPointFromScreen:screen];
    const gfx::Point at(
        std::lround(local.x),
        std::lround(NSHeight(window_.contentView.bounds) - local.y));
    const int changed =
        type == ui::EventType::kMouseDragged ? 0 : ui::EF_LEFT_MOUSE_BUTTON;
    ui::MouseEvent event(type, at, at, base::TimeTicks::Now(),
                         ui::EF_LEFT_MOUSE_BUTTON, changed);
    const bool handled = ForwardMouseEventGpuiMac(view_->gpui_handle(), event);
    if (type == ui::EventType::kMousePressed)
      EXPECT_TRUE(handled);
    Frames(20);
  }

  void Key(ui::KeyboardCode code) {
    for (auto type :
         {ui::EventType::kKeyPressed, ui::EventType::kKeyReleased}) {
      ui::KeyEvent event(type, code, ui::EF_NONE, base::TimeTicks::Now());
      ForwardKeyEventGpuiMac(view_->gpui_handle(), event);
    }
    Frames();
  }

  void Drag(NSString* label, double hue, double radius = 111) {
    const double angle = hue * std::numbers::pi / 180;
    NSPoint p = Centre(@"Colour");
    p.x += radius * std::cos(angle);
    p.y -= radius * std::sin(angle);
    const NSPoint from = Centre(label);
    Pointer(ui::EventType::kMousePressed, from);
    for (int i = 1; i <= 8; ++i) {
      Pointer(ui::EventType::kMouseDragged,
              NSMakePoint(from.x + (p.x - from.x) * i / 8,
                          from.y + (p.y - from.y) * i / 8));
    }
    Pointer(ui::EventType::kMouseReleased, p);
    Frames();
    // The host can commit before AccessKit publishes the last drag frame.
    // Wait for that frame without sending another input or changing the goal.
    auto distance = [&] {
      const NSPoint result = Centre(label);
      return std::hypot(result.x - p.x, result.y - p.y);
    };
    for (int i = 0; i < 20 && distance() >= 17.0; ++i)
      Frames(50);
    EXPECT_LT(distance(), 17.0);
  }

  workspace::SpaceRecord Record() {
    for (const auto& row : service_->CatalogSnapshot().spaces) {
      if (row.id == workspace::SpaceId(space_))
        return row;
    }
    NOTREACHED() << "Missing test space";
  }

  std::vector<std::string> Colours() { return Record().theme_colors; }

  static std::array<double, 3> Channels(const std::string& hex) {
    unsigned value = 0;
    EXPECT_TRUE(base::HexStringToUInt(hex.substr(1), &value)) << hex;
    return {static_cast<double>(value >> 16),
            static_cast<double>((value >> 8) & 0xff),
            static_cast<double>(value & 0xff)};
  }

  // How far the colour is from grey, 0 to 255.
  static double Strength(const std::string& hex) {
    const auto c = Channels(hex);
    return std::ranges::max(c) - std::ranges::min(c);
  }

  // OKLab lightness, the value the Depth wave moves.
  static double Lightness(const std::string& hex) {
    auto c = Channels(hex);
    for (double& v : c) {
      v /= 255;
      v = v <= 0.04045 ? v / 12.92 : std::pow((v + 0.055) / 1.055, 2.4);
    }
    return 0.2104542553 * std::cbrt(0.4122214708 * c[0] + 0.5363325363 * c[1] +
                                    0.0514459929 * c[2]) +
           0.7936177850 * std::cbrt(0.2119034982 * c[0] + 0.6806995451 * c[1] +
                                    0.1073969566 * c[2]) -
           0.0040720468 * std::cbrt(0.0883024619 * c[0] + 0.2817188376 * c[1] +
                                    0.6299787005 * c[2]);
  }

  NSWindow* window_;
  const std::string space_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
};

IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, IndependentThenTogether) {
  Press(@"Add Colour");
  ASSERT_EQ(Colours().size(), 2u);
  ChromeControl camera(
      view_, NSProcessInfo.processInfo.environment[@"TANGENT_THEME_STUDY"]);
  camera.Move(Centre(@"Link Colours"), 680);
  camera.Save(@"link-tip");
  Press(@"Link Colours");
  camera.Move(Centre(@"Colour 1"));
  camera.Save(@"unlinked");
  const auto before = Colours();
  Drag(@"Colour 1", 150, 86);
  const auto apart = Colours();
  ASSERT_EQ(apart.size(), 2u);
  EXPECT_NE(before[0], apart[0]);
  EXPECT_EQ(before[1], apart[1]);
  Press(@"Link Colours");
  EXPECT_EQ(apart, Colours());
  Drag(@"Colour 2", 60, 62);
  const auto together = Colours();
  ASSERT_EQ(together.size(), 2u);
  EXPECT_NE(apart[0], together[0]);
  EXPECT_NE(apart[1], together[1]);
}

// A pick at the rim is the strong colour the disc shows, without another
// step. Once the wave sets the depth, a pick changes the hue and leaves it.
IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, StrongColour) {
  for (bool light : {false, true}) {
    SCOPED_TRACE(light ? "light" : "dark");
    // A new space stores no colour yet, and starts on Midnight.
    Press(@"Slate");
    Press(@"Midnight");
    if (light)
      Press(@"Light");
    const double quiet = Strength(Colours()[0]);
    for (double hue : {15, 150, 280}) {
      Drag(@"Colour 1", hue);
      EXPECT_GT(Strength(Colours()[0]), quiet + 20) << hue;
    }
    const double strong = Lightness(Colours()[0]);
    Press(@"Depth");
    const double chosen = Lightness(Colours()[0]);
    EXPECT_GT(std::abs(chosen - strong), 0.02);
    Drag(@"Colour 1", 15);
    EXPECT_NEAR(Lightness(Colours()[0]), chosen, 0.02);
    Drag(@"Colour 1", 150);
    EXPECT_NEAR(Lightness(Colours()[0]), chosen, 0.02);
  }
}

IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, ControlsAndSecondWindow) {
  auto* widget = view_->GetWidget();
  auto bounds = widget->GetWindowBoundsInScreen();
  bounds.set_size(gfx::Size(600, 400));
  widget->SetBounds(bounds);
  Frames(350);
  ASSERT_EQ(widget->GetWindowBoundsInScreen().width(), 600);
  ChromeControl camera(
      view_, NSProcessInfo.processInfo.environment[@"TANGENT_THEME_STUDY"]);
  for (NSString* name in @[
         @"Deep Sea", @"Pine", @"Merlot", @"Slate", @"Mauve", @"Sage", @"Clay",
         @"Linen", @"Shell", @"Graphite", @"Fog", @"Midnight"
       ]) {
    const auto before = Colours();
    Press(name);
    EXPECT_NE(before, Colours()) << base::SysNSStringToUTF8(name);
    EXPECT_EQ(Colours().size(), 1u);
  }
  Press(@"Add Colour");
  Press(@"Add Colour");
  ASSERT_EQ(Colours().size(), 3u);
  ASSERT_TRUE(Appears(@"Add Colour"));
  EXPECT_FALSE([Control(@"Add Colour") isAccessibilityEnabled]);
  const auto full = Colours();
  Press(@"Add Colour");
  EXPECT_EQ(full, Colours());
  camera.Save(@"narrow-dark");
  Press(@"Light");
  EXPECT_EQ(Record().theme_appearance, 1);
  camera.Save(@"narrow-light");
  Press(@"Dark");
  EXPECT_EQ(Record().theme_appearance, 0);
  Press(@"Remove Colour");
  ASSERT_EQ(Colours().size(), 2u);
  Press(@"Link Colours");
  const auto start = Colours();
  Press(@"Depth");
  EXPECT_EQ(start[0], Colours()[0]);
  EXPECT_NE(start[1], Colours()[1]);
  Press(@"Glass");
  EXPECT_NEAR(Record().theme_translucency, 0.5, 0.02);
  const auto knob = Centre(@"Texture");
  Pointer(ui::EventType::kMousePressed, knob);
  const auto turn = NSMakePoint(knob.x, knob.y + 130);
  Pointer(ui::EventType::kMouseDragged, turn);
  Pointer(ui::EventType::kMouseReleased, turn);
  Frames();
  EXPECT_GT(Record().theme_grain, 0.0);
  auto* second = AddViewport();
  ASSERT_TRUE(second);
  NSWindow* other = second->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(control_test::Goes(other, @"Colour 1"));
  OpenThemePickerGpuiMac(second->gpui_handle(), space_);
  Frames(300);
  ASSERT_TRUE(control_test::Appears(other, @"Colour 2"));
  Key(ui::VKEY_ESCAPE);
  EXPECT_TRUE(Goes(@"Colour 1"));
  EXPECT_TRUE(control_test::Appears(other, @"Colour 2"));
  Open();
  Press(@"Remove Colour");
  EXPECT_EQ(Colours().size(), 1u);
  EXPECT_TRUE(Goes(@"Link Colours"));
  EXPECT_TRUE(control_test::Appears(other, @"Colour 1"));
}

IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, PointerFeedback) {
  ChromeControl camera(
      view_, NSProcessInfo.processInfo.environment[@"TANGENT_THEME_STUDY"],
      @"Theme");
  Press(@"Add Colour");
  // Approach from the panel padding so a previous hand cannot pass the
  // next check. Light and the add control overhang the page host.
  NSPoint padding = Centre(@"Colour");
  padding.x -= 140;
  for (NSString* label in @[
         @"Light", @"Colour", @"Colour 1", @"Colour 2", @"Depth", @"Texture",
         @"Glass", @"Remove Colour", @"Add Colour", @"Deep Sea", @"Pine",
         @"Merlot", @"Slate", @"Mauve", @"Sage", @"Clay", @"Linen", @"Shell",
         @"Graphite", @"Fog", @"Midnight"
       ]) {
    SCOPED_TRACE(base::SysNSStringToUTF8(label));
    // The native host receives moves over the page without a Views move.
    // Give Views distinct entry and motion points, like ChromeControl::Click.
    // Otherwise it can see the exact same padding point twice in a row.
    camera.Move(NSMakePoint(padding.x + 280, padding.y), 100);
    EXPECT_TRUE([NSCursor.currentCursor isEqual:NSCursor.arrowCursor]);
    camera.Move(NSMakePoint(padding.x + 6, padding.y), 32);
    camera.Move(padding);
    EXPECT_TRUE([NSCursor.currentCursor isEqual:NSCursor.arrowCursor]);
    camera.Move(Centre(label));
    EXPECT_TRUE([NSCursor.currentCursor isEqual:NSCursor.pointingHandCursor])
        << base::SysNSStringToUTF8(label);
  }
  // Check both transitions on the toggle. Move away between clicks to
  // compare the resting paint with hover, then hover with the held button.
  for (NSString* state in @[ @"linked", @"unlinked" ]) {
    camera.Move(Centre(@"Colour"));
    camera.Click({.label = @"Link Colours",
                  .shot = state,
                  .cursor = NSCursor.pointingHandCursor});
  }
  Press(@"Light");
  camera.Move(Centre(@"Dark"));
  EXPECT_TRUE([NSCursor.currentCursor isEqual:NSCursor.pointingHandCursor]);
  Press(@"Add Colour");
  camera.Move(Centre(@"Colour 3"));
  EXPECT_TRUE([NSCursor.currentCursor isEqual:NSCursor.pointingHandCursor]);
  camera.Click({.label = @"Add Colour",
                .shot = @"limit",
                .feedback = control_test::Feedback::kDisabled});
}

IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, Keyboard) {
  [window_ makeKeyWindow];
  Frames();
  auto focus = [&](NSString* label) {
    for (int n = 0; n < 26; ++n) {
      Key(ui::VKEY_TAB);
      if ([Control(label) isAccessibilityFocused])
        return true;
    }
    return false;
  };
  ASSERT_TRUE(focus(@"Add Colour"));
  Key(ui::VKEY_RETURN);
  ASSERT_EQ(Colours().size(), 2u);
  ASSERT_TRUE(focus(@"Link Colours"));
  ChromeControl(view_,
                NSProcessInfo.processInfo.environment[@"TANGENT_THEME_STUDY"])
      .Save(@"focus");
  Key(ui::VKEY_SPACE);
  ASSERT_TRUE(focus(@"Colour 1"));
  const auto before = Colours();
  Key(ui::VKEY_RIGHT);
  EXPECT_NE(before[0], Colours()[0]);
  EXPECT_EQ(before[1], Colours()[1]);
  ASSERT_TRUE(focus(@"Depth"));
  Key(ui::VKEY_LEFT);
  ASSERT_TRUE(focus(@"Texture"));
  Key(ui::VKEY_UP);
  EXPECT_GT(Record().theme_grain, 0);
  ASSERT_TRUE(focus(@"Glass"));
  Key(ui::VKEY_UP);
  EXPECT_GT(Record().theme_translucency, 0);
  Key(ui::VKEY_ESCAPE);
  EXPECT_TRUE(Goes(@"Colour 1"));
}

IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, LegacyColours) {
  ChromeControl camera(
      view_, NSProcessInfo.processInfo.environment[@"TANGENT_THEME_STUDY"]);
  Key(ui::VKEY_ESCAPE);
  for (bool light : {false, true}) {
    std::vector<std::string> colours{"#ff0000", "#211d2a", "#0000ff"};
    base::test::TestFuture<Status> changed;
    service_->SetSpaceTheme(space_, colours, 0, light ? 1 : 0, 0,
                            changed.GetCallback());
    ASSERT_EQ(changed.Get(), Status::kOk);
    Frames(350);
    camera.Save(light ? @"legacy-light" : @"legacy-dark");
    Open();
    EXPECT_EQ(Colours(), colours);
    Press(@"Link Colours");
    Drag(@"Colour 2", 85);
    auto edited = Colours();
    ASSERT_EQ(edited.size(), 3u);
    EXPECT_EQ(edited[0], colours[0]);
    EXPECT_NE(edited[1], colours[1]);
    EXPECT_EQ(edited[2], colours[2]);
    Key(ui::VKEY_ESCAPE);
    EXPECT_EQ(Colours(), edited);
  }
}

// Optional photographic record. Use the same gestures and starting depth
// in both builds, including the existing disc's full saturation at the rim.
IN_PROC_BROWSER_TEST_F(TangentThemePickerTest, ColourStudy) {
  NSString* prefix =
      NSProcessInfo.processInfo.environment[@"TANGENT_THEME_STUDY"];
  if (!prefix)
    GTEST_SKIP() << "Pass an output filename prefix to record the study";
  ChromeControl camera(view_, prefix);
  for (bool light : {false, true}) {
    for (int i = 0; i < 9; ++i) {
      @autoreleasepool {
        constexpr int hues[] = {15, 85, 152, 200, 235, 280, 15, 152, 280};
        if (i || light) {
          Press(@"Midnight");
          Frames(120);
        }
        if (light)
          Press(@"Light");
        Drag(@"Colour 1", hues[i]);
        if (i >= 6)
          Press(@"Add Colour");
        if (i == 8)
          Press(@"Add Colour");
        ASSERT_EQ(Colours().size(), i < 6 ? 1u : i == 8 ? 3u : 2u);
        NSString* name =
            [NSString stringWithFormat:@"%@-%d-%d", light ? @"light" : @"dark",
                                       i, hues[i]];
        for (const auto& colour : Colours())
          LOG(INFO) << "Theme sample " << base::SysNSStringToUTF8(name) << " "
                    << colour;
        camera.Move(
            NSMakePoint(NSMaxX(window_.frame) - 70, NSMidY(window_.frame)));
        ASSERT_TRUE(camera.Save([name stringByAppendingString:@"-picker"]));
        Key(ui::VKEY_ESCAPE);
        Frames();
        ASSERT_TRUE(Goes(@"Colour 1"));
        ASSERT_TRUE(camera.Save([name stringByAppendingString:@"-window"]));
        Open();
      }
    }
  }
}
}  // namespace
}  // namespace tangent::presentation_test
