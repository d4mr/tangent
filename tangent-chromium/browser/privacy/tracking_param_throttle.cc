// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/privacy/tracking_param_throttle.h"

#include <memory>
#include <optional>
#include <utility>

#include "base/functional/bind.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/profiles/profile.h"
#include "components/prefs/pref_service.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/navigation_throttle.h"
#include "content/public/browser/navigation_throttle_registry.h"
#include "content/public/browser/page_navigator.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/privacy/tracking_param_stripper.h"
#include "tangent/common/tangent_privacy_prefs.h"
#include "ui/base/window_open_disposition.h"

namespace tangent::privacy {

namespace {

bool IsTrackingParamStrippingEnabled(content::WebContents* web_contents) {
  if (!web_contents) {
    return false;
  }
  Profile* profile =
      Profile::FromBrowserContext(web_contents->GetBrowserContext());
  if (!profile || !profile->GetPrefs()) {
    return false;
  }
  return profile->GetPrefs()->GetBoolean(kStripTrackingParamsPref);
}

class TrackingParamThrottle final : public content::NavigationThrottle {
 public:
  explicit TrackingParamThrottle(content::NavigationThrottleRegistry& registry)
      : content::NavigationThrottle(registry) {}
  ~TrackingParamThrottle() override = default;

  ThrottleCheckResult WillStartRequest() override { return MaybeStrip(); }
  ThrottleCheckResult WillRedirectRequest() override { return MaybeStrip(); }

  const char* GetNameForLogging() override {
    return "TangentTrackingParamThrottle";
  }

 private:
  ThrottleCheckResult MaybeStrip() {
    content::NavigationHandle* handle = navigation_handle();
    if (!handle || !handle->IsInPrimaryMainFrame() || handle->IsPost() ||
        handle->IsFormSubmission() || handle->IsSameDocument()) {
      return PROCEED;
    }

    content::WebContents* web_contents = handle->GetWebContents();
    if (!IsTrackingParamStrippingEnabled(web_contents)) {
      return PROCEED;
    }

    std::optional<GURL> cleaned = StripTrackingQueryParams(handle->GetURL());
    if (!cleaned) {
      return PROCEED;
    }

    content::OpenURLParams params(
        *cleaned, handle->GetReferrer(), WindowOpenDisposition::CURRENT_TAB,
        handle->GetPageTransition(), handle->IsRendererInitiated());
    params.initiator_origin = handle->GetInitiatorOrigin();
    params.has_user_gesture = handle->HasUserGesture();
    params.should_replace_current_entry = handle->ShouldReplaceCurrentEntry();

    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(
            [](base::WeakPtr<content::WebContents> wc,
               content::OpenURLParams open_params) {
              if (wc) {
                wc->OpenURL(open_params, /*navigation_handle_callback=*/{});
              }
            },
            web_contents->GetWeakPtr(), std::move(params)));
    return CANCEL_AND_IGNORE;
  }
};

}  // namespace

void MaybeAddTrackingParamThrottle(
    content::NavigationThrottleRegistry& registry) {
  content::NavigationHandle& handle = registry.GetNavigationHandle();
  if (!handle.IsInPrimaryMainFrame() || !handle.GetURL().SchemeIsHTTPOrHTTPS()) {
    return;
  }
  registry.AddThrottle(std::make_unique<TrackingParamThrottle>(registry));
}

}  // namespace tangent::privacy
