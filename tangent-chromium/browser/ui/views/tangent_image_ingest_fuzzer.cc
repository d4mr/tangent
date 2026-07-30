// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <cstddef>
#include <cstdint>

#include "base/compiler_specific.h"
#include "base/containers/span.h"
#include "tangent/browser/ui/views/tangent_image_ingest.h"
#include "third_party/skia/include/core/SkBitmap.h"

extern "C" int LLVMFuzzerTestOneInput(const uint8_t* data, size_t size) {
  const auto png = UNSAFE_BUFFERS(base::span(data, size));
  // Both ingest kinds share the guard family but may bound differently;
  // exercise both. A decode that returns a bitmap must satisfy the same
  // guard the direct-bitmap path enforces — re-checking here turns any
  // guard/decode disagreement into a fuzzer finding instead of a runtime
  // CHECK inside gfx::Image.
  for (const tangent::ImageIngestKind kind :
       {tangent::ImageIngestKind::kMediaArtwork,
        tangent::ImageIngestKind::kFavicon}) {
    if (auto bitmap = tangent::DecodePngForIngest(png, kind)) {
      if (!tangent::IsBitmapSafeForIngest(*bitmap, kind)) {
        __builtin_trap();
      }
      tangent::EncodeBitmapForIngest(*bitmap, kind);
    }
  }
  return 0;
}
