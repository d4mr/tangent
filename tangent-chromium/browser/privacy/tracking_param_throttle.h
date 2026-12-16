// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_PRIVACY_TRACKING_PARAM_THROTTLE_H_
#define TANGENT_BROWSER_PRIVACY_TRACKING_PARAM_THROTTLE_H_

namespace content {
class NavigationThrottleRegistry;
}

namespace tangent::privacy {

void MaybeAddTrackingParamThrottle(
    content::NavigationThrottleRegistry& registry);

}  // namespace tangent::privacy

#endif  // TANGENT_BROWSER_PRIVACY_TRACKING_PARAM_THROTTLE_H_
