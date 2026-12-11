// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_favicon_controller.h"

#include <algorithm>
#include <cmath>
#include <unordered_map>
#include <utility>

#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/ref_counted_memory.h"
#include "base/no_destructor.h"
#include "chrome/browser/favicon/favicon_service_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/favicon/core/favicon_service.h"
#include "components/favicon_base/favicon_types.h"
#include "components/keyed_service/core/service_access_type.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_image_ingest.h"
#include "tangent/browser/ui/views/tangent_profile_scoped_key.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "third_party/blink/public/mojom/favicon/favicon_url.mojom.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/size.h"

namespace tangent {

namespace {

// GetLargestRawFaviconForPageURL minimum: below this the local DB result is
// only a stopgap and stage 2 (page download) still runs. Matches the >=64px
// bar the sidebar tiles need to stay crisp on 2x displays.
constexpr int kDesiredPixelSize = 64;

// Acceptance floor for any stage: a 32px bitmap still doubles the legacy
// 16px NavigationEntry pick, so serve it while (or if) nothing bigger lands.
constexpr int kMinUpgradePixelSize = 32;

// DownloadImage cap: oversized manifest/touch icons come back resized to
// this edge, bounding decode cost and the FFI PNG payload.
constexpr uint32_t kMaxDownloadPixelSize = 256;

// Unsized <link rel="apple-touch-icon"> elements are 180x180 by iOS
// convention — score them as such rather than skipping them.
constexpr int kAssumedTouchIconSize = 180;

// Smaller edge in pixels, 0 for empty.
int MinDimension(const gfx::Size& size) {
  return std::min(size.width(), size.height());
}

// The live favicon signal for re-resolves: the URL of the icon the 16-DIP
// FaviconHandler picked for the visible entry. It flips empty -> set when a
// fresh page's icon lands (our DB lookup may have raced it) and changes when
// a site swaps icons; both must schedule a new resolution.
GURL FaviconSignalUrl(content::WebContents* contents) {
  if (!contents) {
    return GURL();
  }
  content::NavigationEntry* entry = contents->GetController().GetVisibleEntry();
  if (!entry || !entry->GetFavicon().valid) {
    return GURL();
  }
  return entry->GetFavicon().url;
}

}  // namespace

std::vector<uint8_t> FaviconPngForAppearance(const gfx::Image& image,
                                             bool dark_background) {
  if (image.IsEmpty()) {
    return {};
  }
  SkBitmap source = image.AsBitmap();
  if (!IsBitmapSafeForIngest(source, ImageIngestKind::kFavicon)) {
    return {};
  }
  const uint64_t cache_key =
      (static_cast<uint64_t>(source.getGenerationID()) << 1) |
      (dark_background ? 1u : 0u);
  static base::NoDestructor<std::unordered_map<uint64_t, std::vector<uint8_t>>>
      png_cache;
  if (auto it = png_cache->find(cache_key); it != png_cache->end()) {
    return it->second;
  }
  double luminance = 0.0;
  double luminance_sq = 0.0;
  double chroma = 0.0;
  double min_luma = 255.0;
  double max_luma = 0.0;
  size_t samples = 0;
  const size_t total_pixels = static_cast<size_t>(source.width()) *
                              static_cast<size_t>(source.height());
  for (int y = 0; y < source.height(); ++y) {
    for (int x = 0; x < source.width(); ++x) {
      SkColor color = source.getColor(x, y);
      if (SkColorGetA(color) < 32) {
        continue;
      }
      const int r = SkColorGetR(color);
      const int g = SkColorGetG(color);
      const int b = SkColorGetB(color);
      const double luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
      luminance += luma;
      luminance_sq += luma * luma;
      min_luma = std::min(min_luma, luma);
      max_luma = std::max(max_luma, luma);
      chroma += std::max({r, g, b}) - std::min({r, g, b});
      ++samples;
    }
  }
  if (!samples) {
    return {};
  }
  luminance /= samples;
  chroma /= samples;
  const double luminance_stddev =
      std::sqrt(std::max(0.0, luminance_sq / samples - luminance * luminance));
  // Preserve brand-colored favicons, opaque square tiles/emblems (e.g. gold
  // calligraphy on black), AND two-tone monochrome artwork (x.com: black
  // square + white glyph). Flat-recoloring an opaque image overwrites every
  // pixel to one shade and turns it into a solid blob. Only adapt genuinely
  // SINGLE-TONE glyphs whose shape lives in the alpha channel (>=10%
  // transparent background, tight luminance spread) and whose ink would vanish
  // into the appearance.
  const bool has_alpha_shape =
      total_pixels > 0 && (total_pixels - samples) * 10 >= total_pixels;
  const bool single_tone = has_alpha_shape && luminance_stddev < 45.0 &&
                           (max_luma - min_luma) < 120.0;
  const bool needs_light =
      dark_background && single_tone && luminance < 105.0 && chroma < 38.0;
  const bool needs_dark =
      !dark_background && single_tone && luminance > 175.0 && chroma < 38.0;
  const gfx::Image* encoded = &image;
  gfx::Image adjusted_image;
  if (needs_light || needs_dark) {
    SkBitmap adjusted;
    adjusted.allocN32Pixels(source.width(), source.height());
    const uint8_t ink = needs_light ? 232 : 38;
    for (int y = 0; y < source.height(); ++y) {
      for (int x = 0; x < source.width(); ++x) {
        SkColor color = source.getColor(x, y);
        *adjusted.getAddr32(x, y) =
            SkColorSetARGB(SkColorGetA(color), ink, ink, ink);
      }
    }
    adjusted.setImmutable();
    adjusted_image = gfx::Image::CreateFrom1xBitmap(adjusted);
    encoded = &adjusted_image;
  }
  scoped_refptr<base::RefCountedMemory> png = encoded->As1xPNGBytes();
  if (!png || !png->size()) {
    return {};
  }
  std::vector<uint8_t> bytes(png->begin(), png->end());
  if (png_cache->size() >= 128) {
    png_cache->clear();
  }
  png_cache->emplace(cache_key, bytes);
  return bytes;
}

TangentFaviconController::TangentFaviconController(TangentBrowserView* view)
    : view_(view) {}

TangentFaviconController::~TangentFaviconController() = default;

TangentFaviconController::HostIcon::HostIcon() = default;
TangentFaviconController::HostIcon::HostIcon(HostIcon&&) = default;
TangentFaviconController::HostIcon&
TangentFaviconController::HostIcon::operator=(HostIcon&&) = default;
TangentFaviconController::HostIcon::~HostIcon() = default;

std::vector<uint8_t> TangentFaviconController::HiResFaviconPngFor(
    Profile* profile,
    const GURL& page_url,
    content::WebContents* contents,
    bool dark_background) {
  if (!profile || !page_url.is_valid()) {
    return {};
  }
  std::string host(page_url.host());
  if (host.empty()) {
    return {};
  }

  const std::string cache_key =
      ProfileScopedProjectionKey(profile->GetBaseName().AsUTF8Unsafe(), host);
  auto [it, inserted] = cache_.try_emplace(cache_key);
  HostIcon& entry = it->second;
  const GURL signal = FaviconSignalUrl(contents);
  // A DownloadImage whose WebContents died mid-flight never runs its
  // callback; treat a long-running lookup as dead so the host can retry.
  const bool lookup_stale =
      entry.lookup_running &&
      base::TimeTicks::Now() - entry.lookup_started > base::Seconds(15);
  const bool signal_changed =
      !signal.is_empty() && signal != entry.signal_icon_url;
  if (inserted || lookup_stale || (signal_changed && !entry.lookup_running)) {
    // A signal swap (set -> different) means the site changed icons: floor
    // at 0 so the fresh icon replaces the stale one at any size. A signal
    // merely landing (empty -> set, our first round raced the page's own
    // pick) or a stale retry keeps the served size as the floor, so a
    // smaller fresh DB hit cannot transiently downgrade the icon.
    const bool icon_swapped =
        signal_changed && !entry.signal_icon_url.is_empty();
    entry.min_accept =
        (icon_swapped || entry.image.IsEmpty())
            ? 0
            : std::min(entry.image.Width(), entry.image.Height());
    entry.signal_icon_url = signal;
    StartLookup(cache_key, host, page_url, profile, contents);
  }

  if (entry.image.IsEmpty()) {
    return {};
  }
  const size_t appearance = dark_background ? 1 : 0;
  if (!entry.processed_done.at(appearance)) {
    entry.processed_png.at(appearance) =
        FaviconPngForAppearance(entry.image, dark_background);
    entry.processed_done.at(appearance) = true;
  }
  return entry.processed_png.at(appearance);
}

void TangentFaviconController::StartLookup(const std::string& cache_key,
                                           const std::string& host,
                                           const GURL& page_url,
                                           Profile* profile,
                                           content::WebContents* contents) {
  HostIcon& entry = cache_[cache_key];
  entry.lookup_running = true;
  entry.lookup_started = base::TimeTicks::Now();
  // Fresh round: stages compare against each other, not the retiring icon
  // (which keeps serving until something acceptable replaces it).
  entry.pixel_size = 0;

  favicon::FaviconService* service = FaviconServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!service) {
    // No favicon DB (e.g. OTR): the page's own declared icons are still
    // reachable when the tab is live.
    if (!contents || !MaybeStartPageDownload(cache_key, host, contents)) {
      entry.lookup_running = false;
    }
    return;
  }
  VLOG(1) << "Tangent favicon lookup: host=" << host;
  // Largest local bitmap, preferring manifest > touch > classic favicon rows.
  // Desktop browsing only writes 16/32px kFavicon bitmaps (the 16-DIP
  // handler), but mobile sync and previous on-demand stores can hold more.
  service->GetLargestRawFaviconForPageURL(
      page_url,
      {{favicon_base::IconType::kWebManifestIcon},
       {favicon_base::IconType::kTouchIcon,
        favicon_base::IconType::kTouchPrecomposedIcon},
       {favicon_base::IconType::kFavicon}},
      kDesiredPixelSize,
      base::BindOnce(&TangentFaviconController::OnFaviconServiceResult,
                     weak_factory_.GetWeakPtr(), cache_key, host,
                     contents ? contents->GetWeakPtr()
                              : base::WeakPtr<content::WebContents>()),
      &tracker_);
}

void TangentFaviconController::OnFaviconServiceResult(
    const std::string& cache_key,
    const std::string& host,
    base::WeakPtr<content::WebContents> contents,
    const favicon_base::FaviconRawBitmapResult& result) {
  auto it = cache_.find(cache_key);
  if (it == cache_.end()) {
    return;
  }
  HostIcon& entry = it->second;
  bool improved = false;
  if (result.is_valid()) {
    const int size = MinDimension(result.pixel_size);
    if (size >= kMinUpgradePixelSize &&
        size > std::max(entry.pixel_size, entry.min_accept)) {
      std::optional<SkBitmap> decoded =
          DecodePngForIngest(*result.bitmap_data, ImageIngestKind::kFavicon);
      if (decoded) {
        entry.image = gfx::Image::CreateFrom1xBitmap(*decoded);
        entry.pixel_size = size;
        entry.processed_done.fill(false);
        improved = true;
        VLOG(1) << "Tangent favicon: local DB icon " << size << "px for "
                << host;
      }
    }
  }
  // Below the hi-res bar: chase the page's own declared large icon while the
  // tab is still alive. The DB result (if any) keeps serving meanwhile.
  if (entry.pixel_size < kDesiredPixelSize && contents &&
      MaybeStartPageDownload(cache_key, host, contents.get())) {
    entry.lookup_started = base::TimeTicks::Now();
  } else {
    entry.lookup_running = false;
  }
  if (improved) {
    ResyncFavicons();
  }
}

bool TangentFaviconController::MaybeStartPageDownload(
    const std::string& cache_key,
    const std::string& host,
    content::WebContents* contents) {
  // Best declared candidate: touch icons win (180px by convention when
  // unsized), then explicitly sized rel=icon links. Unsized rel=icon is the
  // classic 16/32px .ico — no upgrade there. Chrome-generated defaults
  // (is_default_icon) are what we are trying to beat, skip them.
  GURL best_url;
  int best_declared = 0;
  for (const blink::mojom::FaviconURLPtr& candidate :
       contents->GetFaviconURLs()) {
    if (!candidate || candidate->is_default_icon ||
        !candidate->icon_url.is_valid()) {
      continue;
    }
    int declared = 0;
    for (const gfx::Size& size : candidate->icon_sizes) {
      declared = std::max(declared, MinDimension(size));
    }
    switch (candidate->icon_type) {
      case blink::mojom::FaviconIconType::kTouchIcon:
      case blink::mojom::FaviconIconType::kTouchPrecomposedIcon:
        declared = declared ? declared : kAssumedTouchIconSize;
        break;
      case blink::mojom::FaviconIconType::kFavicon:
        break;
      case blink::mojom::FaviconIconType::kInvalid:
        declared = 0;
        break;
    }
    if (declared > best_declared) {
      best_declared = declared;
      best_url = candidate->icon_url;
    }
  }
  const HostIcon& entry = cache_[cache_key];
  const int have = std::max(entry.pixel_size, entry.min_accept);
  if (best_declared < kMinUpgradePixelSize || best_declared <= have) {
    return false;
  }
  VLOG(1) << "Tangent favicon download: host=" << host
          << " declared=" << best_declared << "px url=" << best_url;
  contents->DownloadImage(
      best_url, /*is_favicon=*/true, /*preferred_size=*/gfx::Size(),
      kMaxDownloadPixelSize, /*bypass_cache=*/false,
      base::BindOnce(&TangentFaviconController::OnPageIconDownloaded,
                     weak_factory_.GetWeakPtr(), cache_key, host));
  return true;
}

void TangentFaviconController::OnPageIconDownloaded(
    const std::string& cache_key,
    const std::string& host,
    int id,
    int http_status_code,
    const GURL& image_url,
    const std::vector<SkBitmap>& bitmaps,
    const std::vector<gfx::Size>& sizes) {
  auto it = cache_.find(cache_key);
  if (it == cache_.end()) {
    return;
  }
  HostIcon& entry = it->second;
  entry.lookup_running = false;
  const SkBitmap* best = nullptr;
  int best_size = 0;
  for (const SkBitmap& bitmap : bitmaps) {
    if (!IsBitmapSafeForIngest(bitmap, ImageIngestKind::kFavicon)) {
      continue;
    }
    const int size = std::min(bitmap.width(), bitmap.height());
    if (size > best_size) {
      best_size = size;
      best = &bitmap;
    }
  }
  if (!best || best_size < kMinUpgradePixelSize ||
      best_size <= std::max(entry.pixel_size, entry.min_accept)) {
    return;
  }
  entry.image = gfx::Image::CreateFrom1xBitmap(*best);
  entry.pixel_size = best_size;
  entry.processed_done.fill(false);
  VLOG(1) << "Tangent favicon: page icon " << best_size << "px for " << host;
  ResyncFavicons();
}

void TangentFaviconController::ResyncFavicons() {
  // Both pushes pull cached bytes from here on their normal path; they are
  // cheap (serialize existing state) and idempotent, so a full re-push per
  // landed icon needs no extra debounce.
  view_->tabs_projection().SyncTabs();
  view_->tabs_projection().SyncSavedTabs();
}

}  // namespace tangent
