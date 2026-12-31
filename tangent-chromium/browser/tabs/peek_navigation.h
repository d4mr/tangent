// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_PEEK_NAVIGATION_H_
#define TANGENT_BROWSER_TABS_PEEK_NAVIGATION_H_

#include <optional>
#include <vector>

#include "ui/base/window_open_disposition.h"
#include "ui/gfx/geometry/rect.h"
#include "url/gurl.h"

namespace blink {
class WebInputEvent;
} // namespace blink

namespace content {
class NavigationThrottleRegistry;
struct OpenURLParams;
class RenderFrameHost;
class WebContents;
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

// The stock BrowserWebContentsDelegate::OpenURLFromTab hook. A Shift+click on
// a link asks Blink for a new window, and Chromium hands that request to the
// browser as a NEW_WINDOW open on this path, never through CanCreateWindow.
// True when the click was a Shift-click on a displayed favourite that became
// the Peek (or landed in its space); the caller then opens nothing.
bool MaybeOpenPeekForShiftClick(content::WebContents *source,
                                const content::OpenURLParams &params);

// Records where a click landed inside `contents`, so a Peek opened by that
// click can grow out of it. Non-mouse-down events are ignored. Called from
// Chromium's user-interaction hook; a throttle sees a URL, never a cursor. The
// link SNAPSHOT captured for the last click in `contents`: PNG pixels of the
// clicked anchor element's rect, taken on the mouse-down that preceded the
// Peek. Non-null only while `origin_in_screen` is exactly the rect the snapshot
// was taken for; a Peek that opened from a different click gets nothing rather
// than a stale picture.
const std::vector<uint8_t> *
PeekClickSnapshotFor(content::WebContents *contents,
                     const gfx::Rect &origin_in_screen);

void RecordPeekClickOrigin(content::WebContents *contents,
                           const blink::WebInputEvent &event);

// The SCREEN-space rect a Peek grows from, held on the Peek's OWN contents from
// creation until that contents dies. The growth replays from here on every
// reattach, so it survives parking; a Peek that parks and reattaches in another
// window grows from the same physical place.
void SetPeekGrowthOrigin(content::WebContents *peek_contents,
                         std::optional<gfx::Rect> origin_in_screen);
std::optional<gfx::Rect> PeekGrowthOriginFor(
    content::WebContents *peek_contents);

} // namespace tangent

#endif // TANGENT_BROWSER_TABS_PEEK_NAVIGATION_H_
