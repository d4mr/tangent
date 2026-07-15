// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_TANGENT_TOASTS_H_
#define TANGENT_BROWSER_UI_TANGENT_TOASTS_H_

class BrowserWindowInterface;

namespace tangent {

// True when Chrome's native toast bubbles (chrome/browser/ui/toasts) must be
// suppressed for `browser`'s window: Tangent windows hide all of Chrome's own
// chrome (GPUI draws the frame), and ToastController anchors its bubble to
// kTopContainerElementId — a view Tangent's layout zeroes — so every toast
// collapsed to a ~0px-wide sliver at the window origin (kClosePinnedTab on
// Cmd+W over a pinned tab, kLinkCopied on copy-link, kAddedToReadingList,
// kImageCopied, ...). Called from ToastController::MaybeShowToast, the single
// entry point every toast (shown or queued) passes through.
bool ShouldSuppressNativeToasts(const BrowserWindowInterface* browser);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_TANGENT_TOASTS_H_
