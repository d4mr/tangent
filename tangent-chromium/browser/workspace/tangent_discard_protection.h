// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WORKSPACE_TANGENT_DISCARD_PROTECTION_H_
#define TANGENT_BROWSER_WORKSPACE_TANGENT_DISCARD_PROTECTION_H_

#include "tangent/browser/tangent_headless_registry.h"

namespace content {
class WebContents;
}

namespace tangent {

// What Chromium's discard policy should conclude about one tab. Its two stock
// signals describe a Browser that shows its own active tab, which a hidden
// Tangent host does not:
//
// - Renderer visibility misses a displayed tab whose window is occluded.
// - `IsActiveTab` is the host's active tab, so it protects a background
//   space's active tab forever while saying nothing about a split's other
//   pane.
//
// The policy reads this rather than Tangent writing `IsActiveTab`, because
// that fact already has a writer (PageLiveStateDecorator's tab-strip helper),
// which would overwrite anything published there on the next activation.
enum class DiscardProtection {
  // Not a Tangent-hosted tab, or nothing to add: stock signals decide.
  kStock,
  // A viewport shows this tab. Protected as visible.
  kDisplayed,
  // A hidden workspace host's tab that no viewport shows. Its host-active
  // bit does not protect it; attaching it later reloads it.
  kUndisplayedHostTab,
  // A WebKit tab's renderer-less carrier, displayed or not. Discarding it
  // would destroy the page WebKit holds and frees nothing in Chromium.
  kWebKitCarrier,
};

// The decision, separated from the lookups so it can be tested exhaustively.
DiscardProtection ClassifyDiscardProtection(InternalBrowserRole role,
                                            bool displayed,
                                            bool webkit_carrier = false);

// Null-safe. Never creates the workspace service for a stock tab.
DiscardProtection DiscardProtectionFor(content::WebContents* contents);

}  // namespace tangent

#endif  // TANGENT_BROWSER_WORKSPACE_TANGENT_DISCARD_PROTECTION_H_
