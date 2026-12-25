// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_image_ingest.h"
#include "tangent/browser/ui/views/tangent_profile_scoped_key.h"

#include <cstdint>
#include <optional>
#include <vector>

#include "base/containers/span.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/gfx/codec/png_codec.h"

namespace tangent {
namespace {

SkBitmap SmallN32Bitmap() {
  SkBitmap bitmap;
  bitmap.allocN32Pixels(4, 4);
  bitmap.eraseColor(SK_ColorMAGENTA);
  return bitmap;
}

TEST(TangentImageIngestTest, GuardRejectsTheLiveCrashShapes) {
  // Media artwork that must be refused: dimensionless,
  // dimensioned-but-pixel-less, and non-N32 bitmaps all reach CHECKs inside
  // gfx::Image if accepted.
  SkBitmap empty;
  EXPECT_FALSE(IsBitmapSafeForIngest(empty, ImageIngestKind::kMediaArtwork));

  SkBitmap no_pixels;
  no_pixels.setInfo(SkImageInfo::MakeN32Premul(16, 16));
  EXPECT_FALSE(
      IsBitmapSafeForIngest(no_pixels, ImageIngestKind::kMediaArtwork));

  SkBitmap a8;
  a8.allocPixels(SkImageInfo::MakeA8(8, 8));
  EXPECT_FALSE(IsBitmapSafeForIngest(a8, ImageIngestKind::kMediaArtwork));

  EXPECT_TRUE(IsBitmapSafeForIngest(SmallN32Bitmap(),
                                    ImageIngestKind::kMediaArtwork));
  EXPECT_TRUE(
      IsBitmapSafeForIngest(SmallN32Bitmap(), ImageIngestKind::kFavicon));
}

TEST(TangentImageIngestTest, MalformedPngBytesAreRejected) {
  const auto reject = [](base::span<const uint8_t> bytes) {
    EXPECT_FALSE(
        DecodePngForIngest(bytes, ImageIngestKind::kMediaArtwork).has_value());
    EXPECT_FALSE(
        DecodePngForIngest(bytes, ImageIngestKind::kFavicon).has_value());
  };

  reject({});

  const uint8_t not_png[] = {'h', 'e', 'l', 'l', 'o'};
  reject(not_png);

  // Valid signature, garbage after: must fail cleanly, not crash.
  const uint8_t truncated[] = {0x89, 'P', 'N', 'G', 0x0D, 0x0A,
                               0x1A, 0x0A, 0xDE, 0xAD, 0xBE, 0xEF};
  reject(truncated);
}

TEST(TangentImageIngestTest, OversizePayloadRejectedBeforeDecode) {
  // A PNG that decodes until its size alone rules it out.
  std::optional<std::vector<uint8_t>> png =
      gfx::PNGCodec::EncodeBGRASkBitmap(SmallN32Bitmap(),
                                        /*discard_transparency=*/false);
  ASSERT_TRUE(png.has_value());
  png->resize(kMaxImageIngestBytes);
  EXPECT_TRUE(
      DecodePngForIngest(*png, ImageIngestKind::kMediaArtwork).has_value());
  png->push_back(0);
  EXPECT_FALSE(
      DecodePngForIngest(*png, ImageIngestKind::kMediaArtwork).has_value());
}

TEST(TangentImageIngestTest, WellFormedPngRoundTripsThroughTheGuard) {
  std::optional<std::vector<uint8_t>> png =
      gfx::PNGCodec::EncodeBGRASkBitmap(SmallN32Bitmap(),
                                        /*discard_transparency=*/false);
  ASSERT_TRUE(png.has_value());
  std::optional<SkBitmap> decoded =
      DecodePngForIngest(*png, ImageIngestKind::kMediaArtwork);
  ASSERT_TRUE(decoded.has_value());
  EXPECT_TRUE(
      IsBitmapSafeForIngest(*decoded, ImageIngestKind::kMediaArtwork));
  EXPECT_FALSE(
      EncodeBitmapForIngest(*decoded, ImageIngestKind::kMediaArtwork).empty());
}

TEST(TangentImageIngestTest, EncodeRefusesGuardedRejects) {
  SkBitmap no_pixels;
  no_pixels.setInfo(SkImageInfo::MakeN32Premul(16, 16));
  EXPECT_TRUE(
      EncodeBitmapForIngest(no_pixels, ImageIngestKind::kMediaArtwork).empty());
}

TEST(TangentImageIngestTest, ProjectionKeysIncludeTheProfileNamespace) {
  EXPECT_NE(
      ProfileScopedProjectionKey(
          "Profile A", "11111111-1111-4111-8111-111111111111"),
      ProfileScopedProjectionKey(
          "Profile B", "11111111-1111-4111-8111-111111111111"));
}

}  // namespace
}  // namespace tangent
