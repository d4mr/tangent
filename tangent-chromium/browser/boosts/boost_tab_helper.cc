// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/boosts/boost_tab_helper.h"

#include <string>

#include "base/functional/callback_helpers.h"
#include "base/json/string_escape.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/profiles/profile.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/isolated_world_ids.h"
#include "tangent/browser/boosts/boost_registry.h"
#include "url/gurl.h"
#include "url/origin.h"

namespace tangent {

namespace {

// Isolated world for Boost injection. RenderFrameHost::ExecuteJavaScriptInIsolatedWorld
// CHECKs the id is in (ISOLATED_WORLD_ID_GLOBAL, ISOLATED_WORLD_ID_MAX] — a tiny
// embedder-reserved range (MAX = CONTENT_END + 10), NOT an arbitrary id (31337
// CHECK-crashed the browser on every boosted navigation). CONTENT_END is the
// designated start for embedder custom worlds.
constexpr int32_t kBoostWorldId = content::ISOLATED_WORLD_ID_CONTENT_END;

// Builds the isolated-world script: append (or replace) a <style> carrying the
// boost CSS to document.head, then run the boost JS. The CSS is embedded as a
// JSON-quoted string literal (base::GetQuotedJSONString escapes quotes/newlines/
// non-ASCII), so arbitrary CSS is safe. Creating the <style> from an isolated
// world bypasses the page's style-src CSP.
std::u16string BuildInjection(const std::string& css, const std::string& js) {
  std::string script;
  script += "(function(){try{";
  script += "var id='__tangent_boost_style__';";
  script += "var p=document.getElementById(id); if(p){p.remove();}";
  script += "var s=document.createElement('style'); s.id=id;";
  script += "s.textContent=";
  script += base::GetQuotedJSONString(css);
  script += ";";
  script += "(document.head||document.documentElement).appendChild(s);";
  script += "}catch(e){}";
  if (!js.empty()) {
    script += "try{";
    script += js;
    script += "\n}catch(e){}";
  }
  script += "})();";
  return base::UTF8ToUTF16(script);
}

}  // namespace

BoostTabHelper::BoostTabHelper(content::WebContents* web_contents)
    : content::WebContentsObserver(web_contents),
      content::WebContentsUserData<BoostTabHelper>(*web_contents) {}

BoostTabHelper::~BoostTabHelper() = default;

void BoostTabHelper::ReinjectActive() {
  content::RenderFrameHost* rfh = web_contents()->GetPrimaryMainFrame();
  if (!rfh) {
    return;
  }
  // Construct std::string explicitly (Serialize() returns std::string; the URL
  // pieces feeding it may be string_view).
  std::string origin =
      url::Origin::Create(rfh->GetLastCommittedURL()).Serialize();
  InjectForOrigin(rfh, origin);
}

void BoostTabHelper::DidFinishNavigation(
    content::NavigationHandle* navigation_handle) {
  if (!navigation_handle->IsInPrimaryMainFrame() ||
      !navigation_handle->HasCommitted() ||
      navigation_handle->IsSameDocument()) {
    return;
  }
  content::RenderFrameHost* rfh = navigation_handle->GetRenderFrameHost();
  if (!rfh) {
    return;
  }
  std::string origin =
      url::Origin::Create(rfh->GetLastCommittedURL()).Serialize();
  InjectForOrigin(rfh, origin);
}

void BoostTabHelper::InjectForOrigin(content::RenderFrameHost* rfh,
                                     const std::string& origin) {
  if (origin.empty() || origin == "null") {
    return;
  }
  Profile* profile =
      Profile::FromBrowserContext(web_contents()->GetBrowserContext());
  if (!profile || !profile->IsRegularProfile()) {
    return;
  }
  const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
  const Boost* boost =
      BoostRegistry::GetInstance()->FindByOrigin(profile_key, origin);
  if (!boost || !boost->enabled) {
    return;
  }
  if (boost->css.empty() && boost->js.empty()) {
    return;
  }
  rfh->ExecuteJavaScriptInIsolatedWorld(BuildInjection(boost->css, boost->js),
                                        base::DoNothing(), kBoostWorldId);
}

WEB_CONTENTS_USER_DATA_KEY_IMPL(BoostTabHelper);

}  // namespace tangent
