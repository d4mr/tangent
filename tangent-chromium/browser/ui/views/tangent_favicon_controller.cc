// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_favicon_controller.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <unordered_map>
#include <utility>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/hash/hash.h"
#include "base/logging.h"
#include "base/memory/ref_counted_memory.h"
#include "base/no_destructor.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/favicon/favicon_service_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/favicon/core/favicon_service.h"
#include "components/favicon_base/favicon_types.h"
#include "components/keyed_service/core/service_access_type.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"
#include "mojo/public/cpp/bindings/callback_helpers.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/traffic_annotation/network_traffic_annotation.h"
#include "services/data_decoder/public/cpp/data_decoder.h"
#include "services/data_decoder/public/cpp/decode_image.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/shared_url_loader_factory.h"
#include "services/network/public/cpp/simple_url_loader.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_image_ingest.h"
#include "tangent/browser/ui/views/tangent_profile_scoped_key.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "third_party/blink/public/mojom/favicon/favicon_url.mojom.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/size.h"
#include "ui/gfx/image/image_skia.h"
#include "ui/gfx/image/image_skia_rep.h"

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

// When a page is asked for an icon again that was cut off on its way.
constexpr std::array kAskAgainAfter = {base::Seconds(1), base::Seconds(5),
                                       base::Seconds(30)};

// A page can draw its icon anew every second (an unread count, a timer), and
// each is an icon of its own. Past this many, those no row shows go.
constexpr size_t kKeptIcons = 256;

// Smaller edge in pixels, 0 for empty.
int MinDimension(const gfx::Size& size) {
  return std::min(size.width(), size.height());
}

// The icon a page showed last. While the next page of the same site loads it
// has no icon yet, and the tab keeps this one rather than blink.
struct ShownIcon : content::WebContentsUserData<ShownIcon> {
  explicit ShownIcon(content::WebContents* contents)
      : content::WebContentsUserData<ShownIcon>(*contents) {}
  std::string site_key;
  GURL url;
  WEB_CONTENTS_USER_DATA_KEY_DECL();
};
WEB_CONTENTS_USER_DATA_KEY_IMPL(ShownIcon);

const content::FaviconStatus* PageFavicon(content::WebContents* contents) {
  content::NavigationEntry* entry =
      contents->GetController().GetLastCommittedEntry();
  return entry && entry->GetFavicon().valid &&
                 !entry->GetFavicon().image.IsEmpty()
             ? &entry->GetFavicon()
             : nullptr;
}

// Whether the page names an icon of its own, which will arrive if it hasn't.
bool DeclaresIcon(content::WebContents* contents) {
  return std::ranges::any_of(
      contents->GetFaviconURLs(), [](const blink::mojom::FaviconURLPtr& icon) {
        return icon && !icon->is_default_icon &&
               icon->icon_type == blink::mojom::FaviconIconType::kFavicon;
      });
}

// DownloadImage drops its callback if the page or its process goes away. Then
// this runs it without a picture.
content::WebContents::ImageDownloadCallback Always(
    content::WebContents::ImageDownloadCallback callback) {
  return mojo::WrapCallbackWithDefaultInvokeIfNotRun(
      std::move(callback), /*id=*/0, /*http_status_code=*/0, GURL(),
      std::vector<SkBitmap>(), std::vector<gfx::Size>());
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

// Waits for a page to name its icons. Chromium passes them on after it says
// that the page is loaded, and long after if the page adds a frame then.
class TangentFaviconController::IconsToCome
    : public content::WebContentsObserver {
 public:
  IconsToCome(TangentFaviconController* controller,
              content::WebContents* contents)
      : content::WebContentsObserver(contents), controller_(controller) {}

  // content::WebContentsObserver:
  void DidUpdateFaviconURL(
      content::RenderFrameHost* frame,
      const std::vector<blink::mojom::FaviconURLPtr>& icons,
      blink::mojom::FaviconUpdateReason reason) override {
    controller_->ResyncFavicons();
    Done();
  }
  void WebContentsDestroyed() override { Done(); }

 private:
  // Deletes this.
  void Done() {
    std::erase_if(controller_->icons_to_come_, [this](const auto& waiting) {
      return waiting.get() == this;
    });
  }

  const raw_ptr<TangentFaviconController> controller_;
};

TangentFaviconController::TangentFaviconController(TangentBrowserView* view)
    : view_(view) {}

TangentFaviconController::~TangentFaviconController() = default;

TangentFaviconController::HostIcon::HostIcon() = default;
TangentFaviconController::HostIcon::HostIcon(HostIcon&&) = default;
TangentFaviconController::HostIcon&
TangentFaviconController::HostIcon::operator=(HostIcon&&) = default;
TangentFaviconController::HostIcon::~HostIcon() = default;

void TangentFaviconController::SeedSavedIcon(Profile* profile,
                                              const GURL& page,
                                              const GURL& icon,
                                              const SkBitmap& bitmap) {
  if (!profile || profile->IsOffTheRecord() ||
      !IsBitmapSafeForIngest(bitmap, ImageIngestKind::kFavicon)) {
    return;
  }
  auto& entry = cache_[ProfileScopedProjectionKey(
      profile->GetBaseName().AsUTF8Unsafe(), page.host())];
  if (!entry.image.IsEmpty()) {
    return;
  }
  entry.image = gfx::Image::CreateFrom1xBitmap(bitmap);
  entry.min_accept = entry.pixel_size = std::min(bitmap.width(), bitmap.height());
  entry.processed_done.fill(false);
  if (auto* service = FaviconServiceFactory::GetForProfile(
          profile, ServiceAccessType::EXPLICIT_ACCESS)) {
    service->SetOnDemandFavicons(page, icon, favicon_base::IconType::kFavicon,
                                 entry.image, base::DoNothing());
  }
}

std::vector<uint8_t> TangentFaviconController::HiResFaviconPngFor(
    Profile* profile,
    const GURL& page_url,
    content::WebContents* contents,
    bool dark_background,
    bool visible_favorite) {
  if (!profile || !page_url.is_valid()) {
    return {};
  }
  std::string host(page_url.host());
  if (host.empty()) {
    return {};
  }

  const std::string cache_key =
      ProfileScopedProjectionKey(profile->GetBaseName().AsUTF8Unsafe(), host);
  std::vector<uint8_t> shown;
  if (contents) {
    bool site_icon_does = false;
    shown = PageIconPng(cache_key, contents, dark_background, &site_icon_does);
    if (!shown.empty() && !site_icon_does) {
      return shown;
    }
    // Its touch icon is worth a download only when no icon is coming.
    // And a page names its icons only once it is loaded, while a small one it
    // had before shows at once. A sleeping one names none.
    if (!contents->GetPrimaryMainFrame()->IsRenderFrameLive()) {
      contents = nullptr;
    } else if (contents->GetFaviconURLs().empty()) {
      if (std::ranges::none_of(icons_to_come_, [&](const auto& waiting) {
            return waiting->web_contents() == contents;
          })) {
        icons_to_come_.push_back(std::make_unique<IconsToCome>(this, contents));
      }
      contents = nullptr;
    } else if (shown.empty() &&
               (contents->IsLoading() || DeclaresIcon(contents))) {
      contents = nullptr;
    }
  }

  HostIcon& entry = cache_[cache_key];
  const bool ask_page = contents && !entry.asked_page &&
                        base::TimeTicks::Now() >= entry.ask_after;
  if (entry.looked_up && ask_page && entry.lookup_running) {
    entry.page_waits = true;
  } else if (!entry.looked_up || ask_page) {
    entry.min_accept =
        entry.image.IsEmpty()
            ? 0
            : std::min(entry.image.Width(), entry.image.Height());
    entry.looked_up = true;
    entry.asked_page |= ask_page;
    StartLookup(cache_key, host, page_url, profile, contents);
  }

  if (!shown.empty() &&
      (entry.image.IsEmpty() ||
       std::min(entry.image.Width(), entry.image.Height()) <=
           kMinUpgradePixelSize)) {
    return shown;
  }
  if (entry.image.IsEmpty()) {
    if (visible_favorite && !entry.tried_origin && !profile->IsOffTheRecord()) {
      entry.favorite_profile = profile->GetWeakPtr();
      entry.favorite_page = page_url;
      if (!entry.lookup_running) {
        QueueMissingFavorite(cache_key, entry);
      }
    }
    return {};
  }
  return Processed(entry, dark_background);
}

std::vector<uint8_t> TangentFaviconController::PageIconPng(
    const std::string& site_key,
    content::WebContents* contents,
    bool dark_background,
    bool* site_icon_does) {
  ShownIcon::CreateForWebContents(contents);
  ShownIcon* shown = ShownIcon::FromWebContents(contents);
  const content::FaviconStatus* favicon = PageFavicon(contents);
  if (favicon) {
    shown->site_key = site_key;
    shown->url = favicon->url;
  } else if (shown->site_key != site_key) {
    return {};
  }
  // A data URL can be long: its hash names it as well.
  const std::string cache_key =
      base::StrCat({site_key, "\n",
                    base::NumberToString(base::FastHash(shown->url.spec()))});
  auto it = cache_.find(cache_key);
  if (it == cache_.end()) {
    if (!favicon) {
      return {};
    }
    // The bitmap for a 2x display. AsBitmap() would be the 16px one.
    const SkBitmap bitmap =
        favicon->image.AsImageSkia().GetRepresentation(2.0f).GetBitmap();
    if (!IsBitmapSafeForIngest(bitmap, ImageIngestKind::kFavicon)) {
      return {};
    }
    it = cache_.try_emplace(cache_key).first;
    SetImage(it->second, bitmap);
  }
  HostIcon& entry = it->second;
  // A sleeping page can't be asked, and is once it wakes.
  if (favicon && !entry.asked_page && !entry.lookup_running &&
      base::TimeTicks::Now() >= entry.ask_after &&
      contents->GetPrimaryMainFrame()->IsRenderFrameLive()) {
    entry.asked_page = entry.lookup_running = true;
    contents->DownloadImage(
        shown->url, /*is_favicon=*/true,
        /*preferred_size=*/gfx::Size(kDesiredPixelSize, kDesiredPixelSize),
        kMaxDownloadPixelSize, /*bypass_cache=*/false,
        Always(base::BindOnce(&TangentFaviconController::OnShownIconDownloaded,
                              weak_factory_.GetWeakPtr(), cache_key)));
  }
  entry.asked = base::TimeTicks::Now();
  HostIcon& site = cache_[site_key];
  if (site.first_shown.is_empty()) {
    site.first_shown = shown->url;
  }
  if (site.image.IsEmpty()) {
    site.image = entry.image;
    site.pixel_size = entry.pixel_size;
    site.processed_done.fill(false);
  }
  *site_icon_does = entry.small && site.first_shown == shown->url;
  return Processed(entry, dark_background);
}

void TangentFaviconController::OnShownIconDownloaded(
    const std::string& cache_key,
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
  EndLookup(entry);
  if (AskAgainLater(entry, http_status_code, bitmaps)) {
    return;
  }
  // The smallest that is sharp everywhere, else the largest.
  const SkBitmap* best = nullptr;
  int best_size = 0;
  bool exact = false;
  for (const SkBitmap& bitmap : bitmaps) {
    if (!IsBitmapSafeForIngest(bitmap, ImageIngestKind::kFavicon)) {
      continue;
    }
    const int size = std::min(bitmap.width(), bitmap.height());
    exact |= size == kMinUpgradePixelSize;
    if (best_size < kDesiredPixelSize
            ? size > best_size
            : size >= kDesiredPixelSize && size < best_size) {
      best_size = size;
      best = &bitmap;
    }
  }
  if (!best) {
    return;
  }
  if (best_size < kMinUpgradePixelSize) {
    entry.small = true;
  } else if (best_size > entry.pixel_size &&
             (best_size >= kDesiredPixelSize || !exact)) {
    SetImage(entry, *best);
  } else {
    return;
  }
  ResyncFavicons();
}

bool TangentFaviconController::AskAgainLater(
    HostIcon& entry,
    int http_status_code,
    const std::vector<SkBitmap>& bitmaps) {
  // 0 is no answer at all, and 400 is Chromium's word for a page without a
  // process. A site that has no such icon says so.
  if (!bitmaps.empty() || (http_status_code != 0 && http_status_code != 400) ||
      entry.cut_off == kAskAgainAfter.size()) {
    return false;
  }
  const base::TimeDelta wait = kAskAgainAfter[entry.cut_off++];
  entry.asked_page = false;
  entry.ask_after = base::TimeTicks::Now() + wait;
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, base::BindOnce(&TangentFaviconController::ResyncFavicons,
                                weak_factory_.GetWeakPtr()),
      wait);
  return true;
}

void TangentFaviconController::EndLookup(HostIcon& entry) {
  entry.lookup_running = false;
  if (std::exchange(entry.page_waits, false)) {
    ResyncFavicons();
  }
}

// static
void TangentFaviconController::SetImage(HostIcon& entry,
                                        const SkBitmap& bitmap) {
  entry.image = gfx::Image::CreateFrom1xBitmap(bitmap);
  entry.pixel_size = std::min(bitmap.width(), bitmap.height());
  entry.processed_done.fill(false);
}

// static
std::vector<uint8_t> TangentFaviconController::Processed(HostIcon& entry,
                                                         bool dark_background) {
  const size_t appearance = dark_background ? 1 : 0;
  if (!entry.processed_done.at(appearance)) {
    entry.processed_png.at(appearance) =
        FaviconPngForAppearance(entry.image, dark_background);
    entry.processed_done.at(appearance) = true;
  }
  return entry.processed_png.at(appearance);
}

void TangentFaviconController::DropUnusedIcons(base::TimeTicks since) {
  if (cache_.size() <= kKeptIcons) {
    return;
  }
  std::erase_if(cache_, [since](const auto& item) {
    return item.first.find('\n') != std::string::npos &&
           item.second.asked < since;
  });
}

void TangentFaviconController::StartLookup(const std::string& cache_key,
                                           const std::string& host,
                                           const GURL& page_url,
                                           Profile* profile,
                                           content::WebContents* contents) {
  HostIcon& entry = cache_[cache_key];
  entry.lookup_running = true;
  // Fresh round: stages compare against each other, not the retiring icon
  // (which keeps serving until something acceptable replaces it).
  entry.pixel_size = 0;

  favicon::FaviconService* service = FaviconServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!service) {
    // No favicon DB (e.g. OTR): the page's own declared icons are still
    // reachable when the tab is live.
    if (!contents || !MaybeStartPageDownload(cache_key, host, contents)) {
      EndLookup(entry);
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
                     contents ? std::optional(contents->GetWeakPtr())
                              : std::nullopt),
      &tracker_);
}

void TangentFaviconController::OnFaviconServiceResult(
    const std::string& cache_key,
    const std::string& host,
    std::optional<base::WeakPtr<content::WebContents>> page,
    const favicon_base::FaviconRawBitmapResult& result) {
  auto it = cache_.find(cache_key);
  if (it == cache_.end()) {
    return;
  }
  HostIcon& entry = it->second;
  bool improved = false;
  if (result.is_valid()) {
    const int size = MinDimension(result.pixel_size);
    // Saved rows have no NavigationEntry fallback. Keep even a small
    // local bitmap while a live page can still supply an upgrade.
    if ((size >= kMinUpgradePixelSize || entry.image.IsEmpty()) &&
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
  content::WebContents* const contents = page ? page->get() : nullptr;
  if (entry.pixel_size >= kDesiredPixelSize || !contents ||
      !MaybeStartPageDownload(cache_key, host, contents)) {
    if (page && !contents) {
      // The tab closed before it was asked. Another one can answer.
      entry.asked_page = false;
      entry.page_waits = true;
    }
    EndLookup(entry);
  }
  if (improved) {
    ResyncFavicons();
  } else if (entry.image.IsEmpty() && !entry.lookup_running) {
    QueueMissingFavorite(cache_key, entry);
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
      Always(base::BindOnce(&TangentFaviconController::OnPageIconDownloaded,
                            weak_factory_.GetWeakPtr(), cache_key, host)));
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
  EndLookup(entry);
  if (AskAgainLater(entry, http_status_code, bitmaps)) {
    return;
  }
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

// Only an on-screen Favorite with a local cache miss can request its own
// public HTTPS origin's icon. Never navigate a tab, send the saved path to
// a proxy, follow redirects, or include the user's credentials.
void TangentFaviconController::QueueMissingFavorite(const std::string& key,
                                                     HostIcon& entry) {
  namespace domains = net::registry_controlled_domains;
  const GURL& page = entry.favorite_page;
  if (entry.tried_origin || !entry.favorite_profile ||
      !page.SchemeIs("https") || page.has_port() || page.has_username() ||
      page.has_password() || page.HostIsIPAddress() ||
      !domains::HostHasRegistryControlledDomain(
          page.host(), domains::EXCLUDE_UNKNOWN_REGISTRIES,
          domains::INCLUDE_PRIVATE_REGISTRIES)) {
    return;
  }
  entry.tried_origin = true;
  waiting_.push_back(key);
  FetchNextFavorite();
}

void TangentFaviconController::FetchNextFavorite() {
  static constexpr auto annotation = net::DefineNetworkTrafficAnnotation(
      "tangent_favorite_site_icon", R"(
        semantics {
          sender: "Tangent Favorites"
          description: "Retrieves a missing icon for a site in the Favorites grid."
          trigger: "The profile shows the favorite and has no cached icon."
          data: "A fixed /favicon.ico request to the saved site's HTTPS origin."
          destination: WEBSITE
        }
        policy {
          cookies_allowed: NO
          setting: "Users can remove sites from Favorites."
          policy_exception_justification: "No separate policy for shortcut icons."
        })");
  while (fetching_.size() < 4 && !waiting_.empty()) {
    std::string key = std::move(waiting_.front());
    waiting_.pop_front();
    HostIcon& entry = cache_.at(key);
    if (!entry.favorite_profile || !entry.image.IsEmpty()) {
      continue;
    }
    auto request = std::make_unique<network::ResourceRequest>();
    request->url = entry.favorite_page.Resolve("/favicon.ico");
    request->credentials_mode = network::mojom::CredentialsMode::kOmit;
    request->redirect_mode = network::mojom::RedirectMode::kError;
    auto& loader = fetching_[key];
    loader = network::SimpleURLLoader::Create(std::move(request), annotation);
    // SimpleURLLoader follows a redirect after the callback unless the
    // callback destroys the loader. An icon miss must stay on this origin.
    loader->SetOnRedirectCallback(base::BindRepeating(
        [](base::WeakPtr<TangentFaviconController> controller, std::string key,
           const GURL&, const net::RedirectInfo&,
           const network::mojom::URLResponseHead&, std::vector<std::string>*) {
          if (controller) {
            controller->OnFavoriteResponse(key, std::nullopt);
          }
        },
        weak_factory_.GetWeakPtr(), key));
    loader->SetTimeoutDuration(base::Seconds(6));
    auto factory = entry.favorite_profile->GetDefaultStoragePartition()
                       ->GetURLLoaderFactoryForBrowserProcess();
    loader->DownloadToString(
        factory.get(),
        base::BindOnce(&TangentFaviconController::OnFavoriteResponse,
                       weak_factory_.GetWeakPtr(), key),
        256 * 1024);
  }
}

void TangentFaviconController::OnFavoriteResponse(
    const std::string& key, std::optional<std::string> bytes) {
  if (!bytes || bytes->empty()) {
    fetching_.erase(key);
    FetchNextFavorite();
    return;
  }
  if (!decoder_) {
    decoder_ = std::make_unique<data_decoder::DataDecoder>();
  }
  data_decoder::DecodeImage(
      decoder_.get(), base::as_byte_span(*bytes),
      data_decoder::mojom::ImageCodec::kDefault, true, 256 * 256 * 4,
      gfx::Size(kDesiredPixelSize, kDesiredPixelSize),
      base::BindOnce(&TangentFaviconController::OnFavoriteDecoded,
                     weak_factory_.GetWeakPtr(), key));
}

void TangentFaviconController::OnFavoriteDecoded(const std::string& key,
                                                 const SkBitmap& bitmap) {
  fetching_.erase(key);
  HostIcon& entry = cache_.at(key);
  if (entry.favorite_profile && entry.image.IsEmpty() &&
      IsBitmapSafeForIngest(bitmap, ImageIngestKind::kFavicon)) {
    SeedSavedIcon(entry.favorite_profile.get(), entry.favorite_page,
                  entry.favorite_page.Resolve("/favicon.ico"), bitmap);
    ResyncFavicons();
  }
  FetchNextFavorite();
}

void TangentFaviconController::ResyncFavicons() {
  if (push_pending_) {
    return;
  }
  push_pending_ = true;
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, base::BindOnce(&TangentFaviconController::PushFavicons,
                                weak_factory_.GetWeakPtr()),
      base::Milliseconds(16));
}

void TangentFaviconController::PushFavicons() {
  push_pending_ = false;
  ++pushes_;
  const base::TimeTicks started = base::TimeTicks::Now();
  view_->tabs_projection().SyncTabs();
  view_->tabs_projection().SyncSavedTabs();
  DropUnusedIcons(started);
}

}  // namespace tangent
