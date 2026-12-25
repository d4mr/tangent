// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_extension_icon_pngs.h"

#include <cstdint>
#include <vector>

#include "testing/gtest/include/gtest/gtest.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkColor.h"
#include "third_party/skia/include/core/SkRect.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/image/image.h"
#include "ui/gfx/image/image_skia.h"
#include "ui/gfx/image/image_skia_rep.h"

namespace tangent {
namespace {

gfx::ImageSkiaRep Rep(SkColor color, float scale = 2.0f) {
  SkBitmap bitmap;
  const int size = static_cast<int>(16 * scale);
  bitmap.allocN32Pixels(size, size);
  bitmap.eraseColor(color);
  return gfx::ImageSkiaRep(bitmap, scale);
}

gfx::Image Icon(SkColor color, float scale = 2.0f) {
  return gfx::Image(gfx::ImageSkia(Rep(color, scale)));
}

SkColor ColorOf(const std::vector<uint8_t>& png) {
  const SkBitmap bitmap = gfx::PNGCodec::Decode(png);
  return bitmap.drawsNothing() ? SK_ColorBLACK : bitmap.getColor(0, 0);
}

TEST(TangentExtensionIconPngsTest, EncodesAnIconOnce) {
  TangentExtensionIconPngs pngs;
  const gfx::Image red = Icon(SK_ColorRED);
  const std::vector<uint8_t> first = pngs.Get(red);
  EXPECT_EQ(ColorOf(first), SK_ColorRED);
  EXPECT_EQ(pngs.Get(red), first);
  // ExtensionAction hands out copies of its images.
  EXPECT_EQ(pngs.Get(gfx::Image(red.AsImageSkia())), first);
  EXPECT_EQ(pngs.encodes_for_testing(), 1u);

  EXPECT_EQ(ColorOf(pngs.Get(Icon(SK_ColorGREEN))), SK_ColorGREEN);
  EXPECT_EQ(pngs.encodes_for_testing(), 2u);
  EXPECT_TRUE(pngs.Get(gfx::Image()).empty());
}

// What IconImage does when an icon has loaded: the ImageSkia stays the same
// object, and only its picture changes.
TEST(TangentExtensionIconPngsTest, ALoadedIconReplacesTheBlankOne) {
  TangentExtensionIconPngs pngs;
  gfx::ImageSkia icon(Rep(SK_ColorTRANSPARENT));
  const void* const object = icon.GetBackingObject();
  EXPECT_EQ(ColorOf(pngs.Get(gfx::Image(icon))), SK_ColorTRANSPARENT);

  icon.RemoveRepresentation(2.0f);
  icon.AddRepresentation(Rep(SK_ColorRED));
  ASSERT_EQ(icon.GetBackingObject(), object);
  EXPECT_EQ(ColorOf(pngs.Get(gfx::Image(icon))), SK_ColorRED);
  EXPECT_EQ(pngs.encodes_for_testing(), 2u);
}

// Two icons cut from one bitmap have one Skia ID.
TEST(TangentExtensionIconPngsTest, TellsPartsOfOneBitmapApart) {
  SkBitmap sheet;
  sheet.allocN32Pixels(64, 32);
  sheet.eraseColor(SK_ColorRED);
  sheet.erase(SK_ColorBLUE, SkIRect::MakeXYWH(32, 0, 32, 32));
  SkBitmap left, right, corner;
  ASSERT_TRUE(sheet.extractSubset(&left, SkIRect::MakeXYWH(0, 0, 32, 32)));
  ASSERT_TRUE(sheet.extractSubset(&right, SkIRect::MakeXYWH(32, 0, 32, 32)));
  ASSERT_TRUE(sheet.extractSubset(&corner, SkIRect::MakeXYWH(0, 0, 16, 16)));
  ASSERT_EQ(left.getGenerationID(), right.getGenerationID());
  ASSERT_EQ(left.getGenerationID(), corner.getGenerationID());

  TangentExtensionIconPngs pngs;
  const auto get = [&](const SkBitmap& bitmap) {
    return gfx::PNGCodec::Decode(
        pngs.Get(gfx::Image(gfx::ImageSkia(gfx::ImageSkiaRep(bitmap, 2.0f)))));
  };
  EXPECT_EQ(get(left).getColor(0, 0), SK_ColorRED);
  EXPECT_EQ(get(right).getColor(0, 0), SK_ColorBLUE);
  EXPECT_EQ(get(corner).width(), 16);
  EXPECT_EQ(get(left).width(), 32);
  EXPECT_EQ(pngs.encodes_for_testing(), 3u);
}

// A window can move to a display of another scale, and Chromium then adds
// bitmaps to the image. The PNG is the 2x one on every display.
TEST(TangentExtensionIconPngsTest, IsThe2xIconAtEveryDisplayScale) {
  TangentExtensionIconPngs pngs;
  gfx::ImageSkia icon(Rep(SK_ColorRED, 1.0f));
  EXPECT_EQ(ColorOf(pngs.Get(gfx::Image(icon))), SK_ColorRED);
  icon.AddRepresentation(Rep(SK_ColorGREEN, 2.0f));
  EXPECT_EQ(ColorOf(pngs.Get(gfx::Image(icon))), SK_ColorGREEN);
  icon.AddRepresentation(Rep(SK_ColorBLUE, 3.0f));
  EXPECT_EQ(ColorOf(pngs.Get(gfx::Image(icon))), SK_ColorGREEN);
  icon.RemoveRepresentation(1.0f);
  EXPECT_EQ(ColorOf(pngs.Get(gfx::Image(icon))), SK_ColorGREEN);
  EXPECT_EQ(pngs.encodes_for_testing(), 2u);
}

// A second push would find the same small icon, and a third, without end.
TEST(TangentExtensionIconPngsTest, AsksForA2xIconOnce) {
  TangentExtensionIconPngs pngs;
  const gfx::Image small = Icon(SK_ColorRED, 1.0f);
  for (const bool first : {true, false, false}) {
    bool needs_resync = false;
    EXPECT_FALSE(pngs.Get(small, &needs_resync).empty());
    EXPECT_EQ(needs_resync, first);
    pngs.DropUnused();
  }
  EXPECT_EQ(pngs.encodes_for_testing(), 1u);

  bool needs_resync = false;
  pngs.Get(Icon(SK_ColorGREEN, 1.0f), &needs_resync);
  EXPECT_TRUE(needs_resync);
  needs_resync = false;
  pngs.Get(Icon(SK_ColorRED), &needs_resync);
  EXPECT_FALSE(needs_resync);
}

TEST(TangentExtensionIconPngsTest, DropsWhatIsNoLongerShown) {
  TangentExtensionIconPngs pngs;
  const gfx::Image red = Icon(SK_ColorRED);
  const gfx::Image green = Icon(SK_ColorGREEN);
  pngs.Get(red);
  pngs.Get(green);
  pngs.DropUnused();

  pngs.Get(red);
  pngs.DropUnused();
  EXPECT_EQ(pngs.encodes_for_testing(), 2u);

  pngs.Get(red);
  EXPECT_EQ(pngs.encodes_for_testing(), 2u);
  EXPECT_EQ(ColorOf(pngs.Get(green)), SK_ColorGREEN);
  EXPECT_EQ(pngs.encodes_for_testing(), 3u);

  pngs.DropUnused();
  pngs.DropUnused();
  EXPECT_EQ(pngs.size_for_testing(), 0u);
}

// An extension that sets a new icon every 100 ms, beside one that never does.
TEST(TangentExtensionIconPngsTest, AnHourOfAnimationKeepsTwoIcons) {
  TangentExtensionIconPngs pngs;
  const gfx::Image still = Icon(SK_ColorRED);
  constexpr size_t kFrames = 60 * 60 * 10;
  for (size_t i = 0; i < kFrames; ++i) {
    const SkColor color = SkColorSetARGB(0xFF, i & 0xFF, (i >> 8) & 0xFF, 1);
    const gfx::ImageSkia frame(Rep(color, 2.0f));
    ASSERT_EQ(ColorOf(pngs.Get(gfx::Image(frame))), color);
    pngs.Get(still);
    ASSERT_LE(pngs.size_for_testing(), 3u);
    pngs.DropUnused();
    ASSERT_EQ(pngs.size_for_testing(), 2u);
  }
  EXPECT_EQ(pngs.encodes_for_testing(), kFrames + 1);
}

}  // namespace
}  // namespace tangent
