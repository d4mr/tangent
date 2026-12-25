// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_extension_icon_pngs.h"

#include <optional>
#include <utility>

#include "base/memory/ref_counted_memory.h"
#include "base/memory/scoped_refptr.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/image/image.h"
#include "ui/gfx/image/image_skia.h"
#include "ui/gfx/image/image_skia_rep.h"

namespace tangent {

TangentExtensionIconPngs::TangentExtensionIconPngs() = default;
TangentExtensionIconPngs::~TangentExtensionIconPngs() = default;

std::vector<uint8_t> TangentExtensionIconPngs::Get(const gfx::Image& icon,
                                                   bool* needs_resync) {
  if (icon.IsEmpty()) {
    return {};
  }
  const gfx::ImageSkia skia = icon.AsImageSkia();
  if (!skia.isNull()) {
    const gfx::ImageSkiaRep& rep = skia.GetRepresentation(2.0f);
    if (!rep.is_null() && !rep.GetBitmap().drawsNothing()) {
      // An ImageSkiaRep's bitmap is immutable, and Skia never gives new pixels
      // an old ID.
      const SkBitmap& bitmap = rep.GetBitmap();
      const Pixels pixels(bitmap.getGenerationID(),
                          reinterpret_cast<uintptr_t>(bitmap.getPixels()),
                          bitmap.width(), bitmap.height());
      if (auto it = pngs_.find(pixels); it != pngs_.end()) {
        it->second.used = true;
        return it->second.png;
      }
      if (needs_resync && rep.scale() < 1.9f) {
        *needs_resync = true;
      }
      ++encodes_;
      if (std::optional<std::vector<uint8_t>> png =
              gfx::PNGCodec::FastEncodeBGRASkBitmap(
                  bitmap, /*discard_transparency=*/false);
          png && !png->empty()) {
        Entry& entry = pngs_[pixels];
        entry.png = std::move(*png);
        return entry.png;
      }
    }
  }
  scoped_refptr<base::RefCountedMemory> png = icon.As1xPNGBytes();
  if (png && png->size() > 0) {
    return std::vector<uint8_t>(png->begin(), png->end());
  }
  return {};
}

void TangentExtensionIconPngs::DropUnused() {
  std::erase_if(pngs_, [](const auto& item) { return !item.second.used; });
  for (auto& [pixels, entry] : pngs_) {
    entry.used = false;
  }
}

}  // namespace tangent
