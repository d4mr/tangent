// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_SAD_TAB_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_SAD_TAB_H_

#include <memory>

#include "chrome/browser/ui/sad_tab_types.h"

class SadTab;

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// Chromium's Sad Tab as an owned surface of the tab. the Chromium patch makes
// SadTab::Create, the one factory SadTabHelper installs every sad tab
// through, return this instead of the stock SadTabController, whose view
// looks for the tab in its host Browser's window and so is never seen.
//
// SadTab keeps every decision: which words fit this crash (first or
// repeated; crashed, killed or out of memory), what the button does and
// where the help link goes. Tangent publishes those words and runs
// SadTab::PerformAction for the answer. The card lives exactly as long as
// SadTabHelper keeps the sad tab, which is until the renderer comes back; it
// has no dismiss, as the stock page has none.
std::unique_ptr<SadTab> CreateSadTab(content::WebContents* contents,
                                     SadTabKind kind);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_SAD_TAB_H_
