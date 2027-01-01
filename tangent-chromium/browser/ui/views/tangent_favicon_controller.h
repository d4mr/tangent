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
// back-reference). It keeps two kinds of icon, per profile and host:
//
//   A page's icon, for a live tab: the icon the page asks for now
//   (FaviconStatus), and no other. A site says things with it, such as a dot
//   for unread messages, that its home-screen icon doesn't show. It is drawn
//   at once from Chromium's own copy; one download of the same address then
//   finds a sharper bitmap of the same icon. Each address has an entry of its
//   own, so tabs of one site can differ without taking an entry from each
//   other.
//
//   The site's icon, for a row with no live tab: the largest bitmap in the
//   local favicon DB, else the first icon a page of the site showed. It also
//   stands in for a page's icon that has no bitmap of 32px, which would be
//   blurred, but only for the first icon the site shows: a later one is news.
//   For that the page's touch icon is downloaded (the WebAppIconDownloader
//   shape, no Google favicon server involved).
//
// PNGs are encoded once per appearance; when a better icon lands the
// controller re-runs the tab/saved-tab syncs, which pick the bytes up on
// their normal pull path.
class TangentFaviconController {
 public:
  explicit TangentFaviconController(TangentBrowserView* view);
  TangentFaviconController(const TangentFaviconController&) = delete;
  TangentFaviconController& operator=(const TangentFaviconController&) = delete;
  ~TangentFaviconController();

  // Appearance-processed PNG of the icon `contents` shows, or of the site's
  // icon when `contents` is null (saved rows). Empty while none is known; the
  // caller keeps its own fallback. Side effect: schedules the async lookups on
  // first sight. `profile` selects the FaviconService.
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

    // An async stage is in flight for this icon. Every stage ends with its
    // callback, also if the page it asked goes away.
    bool lookup_running = false;
    bool tried_origin = false;
    base::WeakPtr<Profile> favorite_profile;
    GURL favorite_page;

    // The site's icon only: whether it was looked for.
    bool looked_up = false;
    // Whether a page was asked for it, and answered or has yet to. A page that
    // went away before it answered, or a lost connection, doesn't count: the
    // next row that wants the icon after `ask_after` asks again.
    bool asked_page = false;
    base::TimeTicks ask_after;
    size_t cut_off = 0;
    // A page could be asked, but another lookup has to end first.
    bool page_waits = false;

    // The site's icon only: the first icon a page of the site showed.
    GURL first_shown;

    // A page's icon only: the site has no bitmap of it that is sharp in a row.
    bool small = false;

    // Best icon found so far (empty = nothing better than the caller's
    // fallback) and its smaller pixel dimension. `pixel_size` resets to 0
    // when a re-resolve is scheduled so the fresh round's stages compare
    // against each other, not the retiring icon.
    gfx::Image image;
    int pixel_size = 0;

    // Round acceptance floor: a second round (the page is asked too, or the
    // first one died) keeps the served icon's size as the floor, so a smaller
    // DB hit cannot downgrade it.
    int min_accept = 0;

    // When a row last asked for this icon.
    base::TimeTicks asked;

    // Appearance-processed PNG, encoded once per appearance then served
    // from here ([0] light space, [1] dark space).
    std::array<std::vector<uint8_t>, 2> processed_png;
    std::array<bool, 2> processed_done = {false, false};
  };

  // The icon the live page shows. `site_icon_does` says that the site's icon
  // stands in for it if there is a sharp one.
  std::vector<uint8_t> PageIconPng(const std::string& site_key,
                                   content::WebContents* contents,
                                   bool dark_background,
                                   bool* site_icon_does);

  void OnShownIconDownloaded(const std::string& cache_key,
                             int id,
                             int http_status_code,
                             const GURL& image_url,
                             const std::vector<SkBitmap>& bitmaps,
                             const std::vector<gfx::Size>& sizes);

  static void SetImage(HostIcon& entry, const SkBitmap& bitmap);
  static std::vector<uint8_t> Processed(HostIcon& entry, bool dark_background);

  // Forgets pages' icons that no row asked for `since`.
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
      std::optional<base::WeakPtr<content::WebContents>> page,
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

  // Ends the lookup of an icon that a page was asked for. True if it gave no
  // answer and is asked again later.
  bool AskAgainLater(HostIcon& entry,
                     int http_status_code,
                     const std::vector<SkBitmap>& bitmaps);
  void EndLookup(HostIcon& entry);

  // The pages that haven't named their icons yet. The lists are pushed again
  // when one does.
  class IconsToCome;
  std::vector<std::unique_ptr<IconsToCome>> icons_to_come_;

  // Coalesce bursts of icons so a restore does not push the entire
  // catalog once per resolved host.
  void ResyncFavicons();
  void PushFavicons();
  bool push_pending_ = false;
  int pushes_ = 0;

  raw_ptr<TangentBrowserView> view_;

  // Profile key + host (and a page's icon address) -> best-known icon. TangentTabId
  // and authenticated page state are profile-scoped; equal hosts in two profiles must never
  // share bytes or an in-flight lookup. Session-scoped and bounded by browsing.
  std::map<std::string, HostIcon> cache_;

  // Cancels in-flight FaviconService lookups on destruction.
  base::CancelableTaskTracker tracker_;

  base::WeakPtrFactory<TangentFaviconController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_FAVICON_CONTROLLER_H_
