// Copyright 2026 The Tangent Authors

#include "tangent/browser/ui/views/tangent_image_ingest.h"

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>

#include "ui/gfx/codec/png_codec.h"

namespace tangent {
namespace {

constexpr std::array<uint8_t, 8> kPngSignature = {
    0x89, 'P', 'N', 'G', 0x0d, 0x0a, 0x1a, 0x0a};
constexpr uint32_t kMaxArtworkEdge = 512;
constexpr uint32_t kMaxFaviconEdge = 256;

uint32_t ReadBigEndian32(base::span<const uint8_t> bytes, size_t offset) {
  return (static_cast<uint32_t>(bytes[offset]) << 24) |
         (static_cast<uint32_t>(bytes[offset + 1]) << 16) |
         (static_cast<uint32_t>(bytes[offset + 2]) << 8) |
         static_cast<uint32_t>(bytes[offset + 3]);
}

uint32_t MaxEdge(ImageIngestKind kind) {
  return kind == ImageIngestKind::kMediaArtwork ? kMaxArtworkEdge
                                                 : kMaxFaviconEdge;
}

bool HasBoundedPngHeader(base::span<const uint8_t> png,
                         ImageIngestKind kind) {
  // Signature + IHDR length/type + width/height + bit depth/color type.
  if (png.size() < 26 || png.size() > kMaxImageIngestBytes ||
      !std::ranges::equal(png.first<8>(), kPngSignature) ||
      ReadBigEndian32(png, 8) != 13 ||
      png[12] != 'I' || png[13] != 'H' || png[14] != 'D' || png[15] != 'R') {
    return false;
  }
  const uint32_t width = ReadBigEndian32(png, 16);
  const uint32_t height = ReadBigEndian32(png, 20);
  const uint32_t max_edge = MaxEdge(kind);
  return width > 0 && height > 0 && width <= max_edge && height <= max_edge;
}

}  // namespace

bool IsBitmapSafeForIngest(const SkBitmap& bitmap, ImageIngestKind kind) {
  const int max_edge = static_cast<int>(MaxEdge(kind));
  return !bitmap.drawsNothing() && bitmap.colorType() == kN32_SkColorType &&
         bitmap.width() > 0 && bitmap.height() > 0 &&
         bitmap.width() <= max_edge && bitmap.height() <= max_edge;
}

std::optional<SkBitmap> DecodePngForIngest(base::span<const uint8_t> png,
                                           ImageIngestKind kind) {
  if (!HasBoundedPngHeader(png, kind)) {
    return std::nullopt;
  }
  SkBitmap decoded = gfx::PNGCodec::Decode(png);
  if (!IsBitmapSafeForIngest(decoded, kind)) {
    return std::nullopt;
  }
  return decoded;
}

std::vector<uint8_t> EncodeBitmapForIngest(const SkBitmap& bitmap,
                                           ImageIngestKind kind) {
  if (!IsBitmapSafeForIngest(bitmap, kind)) {
    return {};
  }
  std::optional<std::vector<uint8_t>> encoded =
      gfx::PNGCodec::EncodeBGRASkBitmap(bitmap,
                                       /*discard_transparency=*/false);
  return encoded ? std::move(*encoded) : std::vector<uint8_t>();
}

}  // namespace tangent
