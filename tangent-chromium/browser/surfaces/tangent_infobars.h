// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_INFOBARS_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_INFOBARS_H_

namespace content {
class WebContents;
}

namespace infobars {
class InfoBarDelegate;
}

namespace tangent::surfaces {

// Publishes every infobar of `contents` as an owned surface of the tab, for
// the tab's life. the Chromium patch calls it in TabHelpers::AttachTabHelpers, right
// after the tab's ContentInfoBarManager is created (there is no global
// infobar observer).
//
// InfoBarManager keeps every decision: which infobars exist, when they expire
// on navigation, and what an answer does. A confirm infobar
// (ConfirmInfoBarDelegate) is published as Chromium's message, link and button
// labels, and an answer runs exactly what the stock ConfirmInfoBar view runs
// (Accept / Cancel / LinkClicked, then RemoveSelf when the delegate says so;
// InfoBarDismissed then RemoveSelf for close). Any other infobar kind has a
// custom view Tangent does not draw: it is reported to the surface audit as
// unowned, never silently lost.
void WatchInfoBars(content::WebContents* contents);

// Whether Tangent draws infobars of `delegate`'s kind itself (a GPUI card):
// the confirm kinds. The one predicate both readers use: WatchInfoBars
// publishes exactly these as cards and reports every other kind unowned, and
// a viewport pane's stock strip (PaneStockSurfaces) shows exactly the others,
// so an infobar is drawn once, either as a card or as stock UI.
bool IsOwnedInfoBar(const infobars::InfoBarDelegate& delegate);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_INFOBARS_H_
