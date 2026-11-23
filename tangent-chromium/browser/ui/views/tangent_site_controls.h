// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SITE_CONTROLS_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SITE_CONTROLS_H_

#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>

#include "base/callback_list.h"
#include "base/functional/callback.h"
#include "components/page_info/page_info_ui.h"
#include "content/public/browser/web_contents_observer.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "url/gurl.h"

class ChromePageInfoUiDelegate;
class PageInfo;

namespace tangent {

// The site menu's Chromium half: one PageInfo session for the page the menu
// was opened on, projected into GpuiSiteControls and pushed whole on every
// change. Chromium owns every fact here and every write goes through
// PageInfo's own gateways, as the stock Page Info bubble's controls do; this
// class translates, it never decides. Lives as long as the open menu
// (TangentBrowserView owns it); destruction is PageInfo's "UI closing", which
// raises Chromium's reload infobar when a change needs one.
class TangentSiteControls : public PageInfoUI,
                            public content::WebContentsObserver {
 public:
  using Push = base::RepeatingCallback<void(const GpuiSiteControls&)>;

  // `generation` is the opening's, chosen by GPUI: every push carries it and
  // every write must name it, so neither side acts on another opening.
  // `on_stale` runs (posted) when the page changes under the menu.
  TangentSiteControls(content::WebContents* contents,
                      uint64_t generation,
                      Push push,
                      base::OnceClosure on_stale);
  TangentSiteControls(const TangentSiteControls&) = delete;
  TangentSiteControls& operator=(const TangentSiteControls&) = delete;
  ~TangentSiteControls() override;

  uint64_t generation() const { return generation_; }
  content::WebContents* contents() const { return web_contents(); }

  // Writes, each Chromium's own transition. `row` indexes the permission
  // list of the last push for this generation.
  void TogglePermission(size_t row);
  void SetThirdPartyCookiesBlocked(bool blocked);
  // The WebKit tab's "always use WebKit for this site" choice.
  void SetEngineRemembered(bool remember);
  // Chromium's settings page for this site (chrome::ShowSiteSettings'
  // destination); the owner opens it through its one URL-open path.
  GURL SiteSettingsUrl() const;

  // PageInfoUI:
  void SetCookieInfo(const CookiesInfo& cookie_info) override;
  void SetPermissionInfo(const PermissionInfoList& permission_info_list,
                         ChosenObjectInfoList chosen_object_info_list) override;
  void SetIdentityInfo(const IdentityInfo& identity_info) override;

  // content::WebContentsObserver:
  void PrimaryPageChanged(content::Page& page) override;
  void WebContentsDestroyed() override;

 private:
  void Publish();
  void MarkStale();
  void ProjectEngineFacts();
  void OnEngineFactsChanged();

  const uint64_t generation_;
  Push push_;
  base::OnceClosure on_stale_;
  std::unique_ptr<ChromePageInfoUiDelegate> ui_delegate_;
  std::unique_ptr<PageInfo> page_info_;
  // The last facts Chromium handed the UI. Pushed only once PageInfo has
  // presented everything (`initialized_`), so the menu never shows a
  // half-populated first frame.
  PermissionInfoList permissions_;
  GpuiSiteControls facts_;
  bool initialized_ = false;
  // A WebKit tab's session: the site it opened on, and the engine's changes.
  std::string engine_site_;
  base::CallbackListSubscription engine_changed_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_SITE_CONTROLS_H_
