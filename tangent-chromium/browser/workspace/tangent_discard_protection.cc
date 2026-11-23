// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/workspace/tangent_discard_protection.h"

#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "components/tabs/public/tab_interface.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

DiscardProtection ClassifyDiscardProtection(InternalBrowserRole role,
                                            bool displayed,
                                            bool webkit_carrier) {
  if (webkit_carrier) {
    return DiscardProtection::kWebKitCarrier;
  }
  switch (role) {
    case InternalBrowserRole::kNone:
      return DiscardProtection::kStock;
    case InternalBrowserRole::kSpace:
    case InternalBrowserRole::kFavoritesHost:
      return displayed ? DiscardProtection::kDisplayed
                       : DiscardProtection::kUndisplayedHostTab;
    // A sealed Incognito window shows its own strip, so its active tab means
    // what stock means by it. An unbound spare Peek host has no logical Peek.
    case InternalBrowserRole::kEphemeralViewport:
    case InternalBrowserRole::kPeek:
      return displayed ? DiscardProtection::kDisplayed
                       : DiscardProtection::kStock;
  }
}

DiscardProtection DiscardProtectionFor(content::WebContents* contents) {
  if (TangentContentEngine::IsCarrier(contents)) {
    return DiscardProtection::kWebKitCarrier;
  }
  tabs::TabInterface* const tab =
      contents ? tabs::TabInterface::MaybeGetFromContents(contents) : nullptr;
  BrowserWindowInterface* const window =
      tab ? tab->GetBrowserWindowInterface() : nullptr;
  if (!window) {
    return DiscardProtection::kStock;
  }
  const InternalBrowserRole role =
      GetInternalBrowserRole(window->GetSessionID().id());
  if (role == InternalBrowserRole::kNone) {
    return DiscardProtection::kStock;
  }
  return ClassifyDiscardProtection(
      role, TangentWorkspaceService::GetInstance()->IsTabDisplayedInAnyViewport(
                contents));
}

}  // namespace tangent
