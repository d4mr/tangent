// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_IMAGE_INGEST_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_IMAGE_INGEST_H_

#include <cstddef>
#include <cstdint>
#include <optional>
#include <vector>

#include "base/containers/span.h"
#include "third_party/skia/include/core/SkBitmap.h"

namespace tangent {

enum class ImageIngestKind {
  kMediaArtwork,
  kFavicon,
};

inline constexpr size_t kMaxImageIngestBytes = 4 * 1024 * 1024;

// Shared trust-boundary guards for decoded media artwork and favicons.
// ImageSkiaRep assumes drawable N32 pixels; accepting an empty/pixel-less or
// other-color-type SkBitmap reaches a CHECK inside gfx::Image.
bool IsBitmapSafeForIngest(const SkBitmap& bitmap, ImageIngestKind kind);

// Validates the PNG signature/IHDR dimensions before decoding, bounds payload
// and output size, and applies the same bitmap guard as direct artwork input.
std::optional<SkBitmap> DecodePngForIngest(base::span<const uint8_t> png,
                                           ImageIngestKind kind);

// Encodes only a guarded direct bitmap. Empty means rejected or encode failed.
std::vector<uint8_t> EncodeBitmapForIngest(const SkBitmap& bitmap,
                                           ImageIngestKind kind);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_IMAGE_INGEST_H_
