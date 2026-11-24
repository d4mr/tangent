// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_SPLIT_LINK_ROUTING_H_
#define TANGENT_BROWSER_TABS_SPLIT_LINK_ROUTING_H_

#include "url/gurl.h"

namespace blink {
class WebInputEvent;
}  // namespace blink

namespace content {
class NavigationThrottleRegistry;
struct OpenURLParams;
class WebContents;
}  // namespace content

namespace tangent {

// Link-to-split. A link opened "in split" from a page a window shows lands
// beside it through the workspace's split transactions, never through stock
// code that edits a hidden host's TabStripModel directly: from a single page it
// opens in a new tab as the trailing pane; from a pane of a split it opens in a
// new tab in the OTHER pane's place, and the replaced tab stays open in Today.

// Records whether the mouse-down `event` in `contents` held Option+Shift
// (and neither Command nor Control): Blink classifies that click as a new
// window, which is indistinguishable from a Shift-click once it reaches the
// browser, so the modifier is taken here, from the one browser callback that
// carries it. Any other mouse-down clears it.
void RecordSplitLinkClick(content::WebContents* contents,
                          const blink::WebInputEvent& event);

// The stock BrowserWebContentsDelegate::OpenURLFromTab hook. True when the
// open was a link-to-split (stock's NEW_SPLIT_VIEW disposition, from
// Command+Option-click, or the NEW_WINDOW of a just-recorded Option+Shift
// click) from a page a window shows, and was handed to that window. The
// caller then opens nothing.
bool MaybeOpenLinkInSplit(content::WebContents* source,
                          const content::OpenURLParams& params);

// The stock "Open Link in Split View" context-menu command's hook: the same
// routing for `url` from `source`. True when handed to a window.
bool MaybeOpenContextMenuLinkInSplit(content::WebContents* source,
                                     const GURL& url);

// The per-pane "Open Links in Other Pane" toggle: while it is on for a pane
// of a split, every same-tab link click in that pane opens in the other
// pane's place instead, as a link-to-split does. A runtime fact of the
// pane's contents; it ends with the contents and means nothing while the
// pane is in no split.
void SetOpensLinksInOtherPane(content::WebContents* pane, bool on);
bool OpensLinksInOtherPane(content::WebContents* pane);

// Adds the throttle that carries the toggle out: a primary-main-frame,
// renderer-initiated link click with a user gesture in a pane whose toggle
// is on is cancelled and opened in the other pane's place.
void MaybeAddSplitLinkThrottle(content::NavigationThrottleRegistry& registry);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_SPLIT_LINK_ROUTING_H_
