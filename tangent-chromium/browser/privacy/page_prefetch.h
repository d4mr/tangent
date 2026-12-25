// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_PRIVACY_PAGE_PREFETCH_H_
#define TANGENT_BROWSER_PRIVACY_PAGE_PREFETCH_H_

#include <optional>

#include "url/gurl.h"
#include "url/origin.h"

namespace tangent::privacy {

// Whether `url` may be fetched before anyone opens it. `page` is the open page
// that asks for it, or nullopt when the browser does. Only a page's own site
// qualifies, and never an address that loses tracking parameters on the way to
// the tab: it would be sent with them, and then fetched again without.
bool IsOwnSitePrefetch(const std::optional<url::Origin>& page,
                       const GURL& url,
                       bool strips_tracking_params);

// macOS's Low Power Mode. Chromium's own battery check is for Android only.
bool IsLowPowerModeOn();

}  // namespace tangent::privacy

#endif  // TANGENT_BROWSER_PRIVACY_PAGE_PREFETCH_H_
