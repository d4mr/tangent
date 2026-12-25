// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/privacy/page_prefetch.h"

#import <Foundation/Foundation.h>

#include "net/base/schemeful_site.h"
#include "tangent/browser/privacy/tracking_param_stripper.h"

namespace tangent::privacy {

bool IsOwnSitePrefetch(const std::optional<url::Origin>& page,
                       const GURL& url,
                       bool strips_tracking_params) {
  return page && net::SchemefulSite(*page) == net::SchemefulSite(url) &&
         !(strips_tracking_params && StripTrackingQueryParams(url));
}

bool IsLowPowerModeOn() {
  return NSProcessInfo.processInfo.lowPowerModeEnabled;
}

}  // namespace tangent::privacy
