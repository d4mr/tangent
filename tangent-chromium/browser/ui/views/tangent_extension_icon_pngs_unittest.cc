// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_extension_icon_pngs.h"

#include <cstdint>
#include <vector>

#include "testing/gtest/include/gtest/gtest.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkColor.h"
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

TEST(TangentExtensionIconPngsTest, AsksForA2xIconEveryTime) {
  TangentExtensionIconPngs pngs;
  const gfx::Image small = Icon(SK_ColorRED, 1.0f);
  for (int i = 0; i < 2; ++i) {
    bool needs_resync = false;
    EXPECT_FALSE(pngs.Get(small, &needs_resync).empty());
    EXPECT_TRUE(needs_resync);
  }
  EXPECT_EQ(pngs.encodes_for_testing(), 1u);
  bool needs_resync = false;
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
}

}  // namespace
}  // namespace tangent
