// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSION_ICON_PNGS_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSION_ICON_PNGS_H_

#include <cstddef>
#include <cstdint>
#include <map>
#include <tuple>
#include <vector>

namespace gfx {
class Image;
}

namespace tangent {

// The PNGs of the extension icons one window shows, so that an icon in both
// lists, or in the next push, is encoded once.
//
// The key is the pixels, never the image or the extension. An IconImage keeps
// its ImageSkia while a loaded icon takes the place of the blank one in it, and
// an extension keeps its ID through an update.
class TangentExtensionIconPngs {
 public:
  TangentExtensionIconPngs();
  TangentExtensionIconPngs(const TangentExtensionIconPngs&) = delete;
  TangentExtensionIconPngs& operator=(const TangentExtensionIconPngs&) = delete;
  ~TangentExtensionIconPngs();

  // The 2x Retina representation of `icon` (e.g. 32×32+ px) as a PNG, so
  // extension icons stay sharp on HiDPI displays instead of shipping a blurry
  // 16×16 1x bitmap. Sets `*needs_resync = true` when the 2x rep has not
  // finished decoding yet, once for each bitmap: an icon that has no 2x rep
  // never gets one.
  std::vector<uint8_t> Get(const gfx::Image& icon,
                           bool* needs_resync = nullptr);

  // Drops every PNG that Get() has not returned since the last call.
  void DropUnused();

  // How many bitmaps have been encoded, and how many PNGs are kept.
  size_t encodes_for_testing() const { return encodes_; }
  size_t size_for_testing() const { return pngs_.size(); }

 private:
  // Skia's ID, address, width and height. Parts of one bitmap share the ID.
  using Pixels = std::tuple<uint32_t, uintptr_t, int, int>;
  struct Entry {
    std::vector<uint8_t> png;
    bool used = true;
  };
  std::map<Pixels, Entry> pngs_;
  size_t encodes_ = 0;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_EXTENSION_ICON_PNGS_H_
