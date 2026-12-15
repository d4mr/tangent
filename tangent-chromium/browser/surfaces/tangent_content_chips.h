// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_CONTENT_CHIPS_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_CONTENT_CHIPS_H_

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// The location bar's content-setting chips that Tangent owns (blocked
// pop-ups) as surfaces of the tab. the Chromium patch calls this first in
// content_settings::UpdateLocationBarUiForWebContents, the one seam every
// content-setting change refreshes the location bar's icons through; the
// stock icons resolve the tab's host Browser, which nobody sees.
//
// Chromium keeps every decision. The chip's ContentSettingImageModel says
// whether it shows and in what words; its ContentSettingBubbleModel lists
// what was blocked, offers the allow / keep-blocking choice, and runs each
// answer: opening a blocked pop-up, committing the choice, opening settings.
// Settings open as a new tab of this tab, through the tab's own OpenURL, not
// through the host Browser.
void UpdateContentChips(content::WebContents* contents);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_CONTENT_CHIPS_H_
