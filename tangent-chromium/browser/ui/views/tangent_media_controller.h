// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_MEDIA_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_MEDIA_CONTROLLER_H_

#include <cstdint>
#include <map>
#include <memory>
#include <string>

#include "base/memory/raw_ptr.h"
#include "base/time/time.h"

namespace content {
class WebContents;
}  // namespace content

namespace tangent {

class TangentBrowserView;

// Per-visible-window read-only projection of Chromium MediaSession state.
// Each tracked WebContents remains owned by its permanent kSpace or
// kFavoritesHost TabStripModel; this controller stores observers and a
// recency counter only, never a second tab catalog/order.
class TangentMediaController {
 public:
  explicit TangentMediaController(TangentBrowserView* owner);
  TangentMediaController(const TangentMediaController&) = delete;
  TangentMediaController& operator=(const TangentMediaController&) = delete;
  ~TangentMediaController();

  void RefreshTabs();
  void Control(const std::string& profile_key,
               const std::string& tab_id,
               const std::string& control);
  void SeekTo(const std::string& profile_key,
              const std::string& tab_id,
              base::TimeDelta seek_time);

 private:
  class SessionObserver;

  void Recompute();

  raw_ptr<TangentBrowserView> owner_;
  std::map<raw_ptr<content::WebContents>, std::unique_ptr<SessionObserver>>
      observers_;
  uint64_t next_recency_ = 0;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_MEDIA_CONTROLLER_H_
