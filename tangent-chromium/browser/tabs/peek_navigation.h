// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_PEEK_NAVIGATION_H_
#define TANGENT_BROWSER_TABS_PEEK_NAVIGATION_H_

#include "ui/base/window_open_disposition.h"
#include "url/gurl.h"

namespace content {
class NavigationThrottleRegistry;
class RenderFrameHost;
} // namespace content

namespace tangent {

// Adds the primary-main-frame CURRENT_TAB interception throttle. It preserves
// normal Chromium navigation unless the serialized Peek reducer synchronously
// commits the exact Opening generation.
void MaybeAddPeekNavigationThrottle(
    content::NavigationThrottleRegistry &registry);

// Declarative target=_blank interception before Chromium creates a new
// WebContents. Returns true only when Peek Opening committed, in which case the
// caller must deny the otherwise-normal window creation.
bool MaybeOpenPeekForNewWindow(content::RenderFrameHost *opener,
                               const GURL &destination,
                               WindowOpenDisposition disposition,
                               bool has_transient_user_activation,
                               bool is_form_submission,
                               bool was_initiated_by_link_click);

} // namespace tangent

#endif // TANGENT_BROWSER_TABS_PEEK_NAVIGATION_H_
