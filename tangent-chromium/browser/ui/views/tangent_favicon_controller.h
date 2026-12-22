// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_FAVICON_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_FAVICON_CONTROLLER_H_

#include <array>
#include <deque>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/task/cancelable_task_tracker.h"
#include "base/time/time.h"
#include "ui/gfx/image/image.h"
#include "url/gurl.h"

namespace network {
class SimpleURLLoader;
}

namespace data_decoder {
class DataDecoder;
}

class Profile;
class SkBitmap;

namespace content {
class WebContents;
}

namespace favicon_base {
struct FaviconRawBitmapResult;
}

namespace gfx {
class Size;
}

namespace tangent {

class TangentBrowserView;

// Space-appearance favicon processing shared by every favicon push. Adapts
// nearly-monochrome artwork whose average ink would vanish into the selected
// space appearance (dark space -> lift dark glyphs, light space -> sink light
// glyphs); brand-colored icons pass through untouched. Returns the icon
// PNG-encoded at its native resolution, empty when the image carries no
// opaque pixels.
std::vector<uint8_t> FaviconPngForAppearance(const gfx::Image& image,
                                             bool dark_background);

// Hi-res favicon supply for one Tangent window's GPUI pushes, split off
// TangentBrowserView (the ReadingListBridge shape: owned unique_ptr, raw_ptr
// back-reference). The NavigationEntry favicon Chromium tracks on desktop is
// the 16-DIP handler's pick — upscaled into the sidebar's 32-56px tiles it
// reads blurry. This controller finds something better per page HOST, in two
// async stages:
//
//   1. FaviconService::GetLargestRawFaviconForPageURL — largest local-DB
//      bitmap preferring manifest > touch > favicon rows (32px on 2x Macs
//      from browsing; bigger when mobile sync populated the DB).
//   2. When stage 1 lands below 64px and the tab is live, download the
//      page's own best declared icon (apple-touch-icon / sized PNG link
//      rel=icon) via WebContents::DownloadImage — the WebAppIconDownloader
//      shape, no Google favicon server involved.
//
// Results are cached per profile, host and icon (raw icon + per-appearance
// processed PNG, lazily encoded once per appearance); when a better icon lands the
// controller re-runs the tab/saved-tab syncs, which pick the bytes up on
// their normal pull path. Tabs of one host can show different icons (a
// document and a sheet, an unread count): the host's entry belongs to the
// first icon its tabs show, and every other icon has an entry of its own,
// resolved once. One entry for all would be resolved again on every push,
// each tab taking it from the other, without end.
class TangentFaviconController {
 public:
  explicit TangentFaviconController(TangentBrowserView* view);
  TangentFaviconController(const TangentFaviconController&) = delete;
  TangentFaviconController& operator=(const TangentFaviconController&) = delete;
  ~TangentFaviconController();

  // Appearance-processed PNG of the best icon known for `page_url`'s host,
  // or empty when nothing beats the caller's 16px fallback yet (caller keeps
  // its existing NavigationEntry/SavedTabGroupTab favicon path). Side
  // effect: schedules the async resolution on first sight of a host and
  // re-schedules it when the live favicon signal changes. `contents` (may be
  // null: saved rows) enables the stage-2 page download and supplies the
  // change signal; `profile` selects the FaviconService.
  std::vector<uint8_t> HiResFaviconPngFor(Profile* profile,
                                          const GURL& page_url,
                                          content::WebContents* contents,
                                          bool dark_background,
                                          bool visible_favorite = false);

  // Prime before the first saved projection and persist for later windows.
  void SeedSavedIcon(Profile* profile, const GURL& page, const GURL& icon,
                     const SkBitmap& bitmap);

  // Times the tab lists were pushed again for an icon.
  int pushes_for_testing() const { return pushes_; }

 private:
  struct HostIcon {
    HostIcon();
    HostIcon(HostIcon&&);
    HostIcon& operator=(HostIcon&&);
    ~HostIcon();

    // An async stage is in flight for this host. Guarded by
    // `lookup_started` staleness so a DownloadImage whose WebContents died
    // mid-flight (its callback never runs) cannot wedge the host forever.
    bool lookup_running = false;
    bool tried_origin = false;
    base::WeakPtr<Profile> favorite_profile;
    GURL favorite_page;
    base::TimeTicks lookup_started;

    // The NavigationEntry favicon URL observed when the current resolution
    // was scheduled — the re-resolve signal (empty until the page's 16-DIP
    // handler picks an icon; transitions re-trigger the lookup).
    GURL signal_icon_url;

    // Best icon found so far (empty = nothing better than the caller's
    // fallback) and its smaller pixel dimension. `pixel_size` resets to 0
    // when a re-resolve is scheduled so the fresh round's stages compare
    // against each other, not the retiring icon.
    gfx::Image image;
    int pixel_size = 0;

    // Round acceptance floor. A re-resolve triggered by the favicon signal
    // merely LANDING (empty -> set: our first round raced the page's own
    // 16-DIP pick) keeps the served icon's size as the floor, so a smaller
    // fresh DB hit cannot transiently downgrade an already-served hi-res
    // icon.
    int min_accept = 0;

    // When a row last asked for this icon.
    base::TimeTicks asked;

    // Appearance-processed PNG, encoded once per appearance then served
    // from here ([0] light space, [1] dark space).
    std::array<std::vector<uint8_t>, 2> processed_png;
    std::array<bool, 2> processed_done = {false, false};
  };

  // Where the icon at `signal` is kept: in the host's entry while that is
  // the host's only icon, or none is known yet.
  std::string IconKey(const std::string& host_key, const GURL& signal) const;

  // Forgets icons beside their host's own that no row asked for `since`.
  void DropUnusedIcons(base::TimeTicks since);

  // Kicks stage 1 for `host`. `contents` may be null (no stage 2 then).
  void StartLookup(const std::string& cache_key,
                   const std::string& host,
                   const GURL& page_url,
                   Profile* profile,
                   content::WebContents* contents);

  void OnFaviconServiceResult(
      const std::string& cache_key,
      const std::string& host,
      base::WeakPtr<content::WebContents> contents,
      const favicon_base::FaviconRawBitmapResult& result);

  // Stage 2: downloads the page's best declared icon (touch icon / sized
  // rel=icon link) when its declared size should beat what stage 1 found.
  // Returns true when a download started (the round stays running until
  // OnPageIconDownloaded).
  bool MaybeStartPageDownload(const std::string& cache_key,
                              const std::string& host,
                              content::WebContents* contents);

  void OnPageIconDownloaded(const std::string& cache_key,
                            const std::string& host,
                            int id,
                            int http_status_code,
                            const GURL& image_url,
                            const std::vector<SkBitmap>& bitmaps,
                            const std::vector<gfx::Size>& sizes);

  void QueueMissingFavorite(const std::string& key, HostIcon& entry);
  void FetchNextFavorite();
  void OnFavoriteResponse(const std::string& key,
                          std::optional<std::string> bytes);
  void OnFavoriteDecoded(const std::string& key, const SkBitmap& bitmap);

  std::deque<std::string> waiting_;
  std::map<std::string, std::unique_ptr<network::SimpleURLLoader>> fetching_;
  std::unique_ptr<data_decoder::DataDecoder> decoder_;

  // Coalesce bursts of icons so a restore does not push the entire
  // catalog once per resolved host.
  void ResyncFavicons();
  void PushFavicons();
  bool push_pending_ = false;
  int pushes_ = 0;

  raw_ptr<TangentBrowserView> view_;

  // Profile key + host (and icon, IconKey) -> best-known icon. TangentTabId
  // and authenticated page state are profile-scoped; equal hosts in two profiles must never
  // share bytes or an in-flight lookup. Session-scoped and bounded by browsing.
  std::map<std::string, HostIcon> cache_;

  // Cancels in-flight FaviconService lookups on destruction.
  base::CancelableTaskTracker tracker_;

  base::WeakPtrFactory<TangentFaviconController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_FAVICON_CONTROLLER_H_
