// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_BOOSTS_BOOST_TAB_HELPER_H_
#define TANGENT_BROWSER_BOOSTS_BOOST_TAB_HELPER_H_

#include <string>

#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"

namespace content {
class NavigationHandle;
class RenderFrameHost;
class WebContents;
}  // namespace content

namespace tangent {

// Per-tab helper that re-applies the active per-origin Boost (persistent CSS/JS
// injection, keyed by serialized origin) on every top-level navigation commit.
// Injection runs in a fixed isolated world so the page's own CSP can't block the
// DOM-appended <style>, and only for origins that have an explicit, enabled
// Boost in the BoostRegistry (no wildcard / all-sites path).
class BoostTabHelper
    : public content::WebContentsObserver,
      public content::WebContentsUserData<BoostTabHelper> {
 public:
  BoostTabHelper(const BoostTabHelper&) = delete;
  BoostTabHelper& operator=(const BoostTabHelper&) = delete;
  ~BoostTabHelper() override;

  // Re-runs injection for the current committed main-frame origin. Called after
  // a save/toggle so the live page reflects the edit without a reload.
  void ReinjectActive();

  // content::WebContentsObserver:
  void DidFinishNavigation(
      content::NavigationHandle* navigation_handle) override;

 private:
  explicit BoostTabHelper(content::WebContents* web_contents);
  friend class content::WebContentsUserData<BoostTabHelper>;

  // Injects the enabled Boost for `origin` into `rfh`'s isolated world if one
  // exists; no-op otherwise.
  void InjectForOrigin(content::RenderFrameHost* rfh,
                       const std::string& origin);

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_BOOSTS_BOOST_TAB_HELPER_H_
