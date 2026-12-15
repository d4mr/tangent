// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_WEB_STORE_PRESENTATION_H_
#define TANGENT_BROWSER_EXTENSIONS_WEB_STORE_PRESENTATION_H_

namespace content {
class WebContents;
}

namespace tangent {

// Attach once alongside Chromium's tab helpers. Only the Chrome Web Store's
// main document receives presentation changes.
void WatchWebStorePresentation(content::WebContents* contents);

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_WEB_STORE_PRESENTATION_H_
