// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_REPOST_FORM_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_REPOST_FORM_H_

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// BrowserWebContentsDelegate::ShowRepostFormWarningDialog, Tangent's way: a
// card of the tab asking whether to send the form again. Chromium's own
// RepostFormWarningController keeps every decision and every word. It runs
// exactly one of ContinuePendingReload / CancelPendingReload, closes the
// question when a page starts loading, and cancels it when a newer repost
// warning replaces it.
//
// Returns false, showing nothing, for contents that are not a tab: the caller
// then shows the stock dialog.
bool ShowRepostFormWarning(content::WebContents* contents);

// The card without the tab check: a unit test's contents is in no tab strip.
void ShowRepostFormWarningForTesting(content::WebContents* contents);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_REPOST_FORM_H_
