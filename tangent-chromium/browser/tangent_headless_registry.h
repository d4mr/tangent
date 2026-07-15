// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TANGENT_HEADLESS_REGISTRY_H_
#define TANGENT_BROWSER_TANGENT_HEADLESS_REGISTRY_H_

#include <cstdint>

class BrowserWindowInterface;

namespace tangent {

// Tagged pool identity for headless home browsers. A hidden per-profile
// home Browser registers its window session id when it is marked headless
// (TangentBrowserView::MarkHeadlessHomeBrowser) and unregisters on view
// destruction. This tiny id-set exists so code in Chromium's frozen
// `extensions/` layer can ask "is this window Tangent infrastructure?"
// without including any Tangent view header — the anchored wiring edits in
// browser_extension_window_controller.cc / chrome_extension_function_details
// .cc / extension_tab_util.cc call these predicates to keep hidden homes out
// of the extension API's world (phantom windows, current-window fallbacks,
// tabs.create-by-windowId pool injection).
//
// All functions are UI-thread only (matches every registration and query
// site); ids are SessionID values, which are never reused within a process.
void RegisterHeadlessHomeWindow(int32_t window_session_id);
void UnregisterHeadlessHomeWindow(int32_t window_session_id);
bool IsHeadlessHomeWindowId(int32_t window_session_id);

// Convenience overload for call sites that hold the window object rather
// than its id. Null-safe (returns false).
bool IsHeadlessHomeBrowser(const BrowserWindowInterface* browser);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TANGENT_HEADLESS_REGISTRY_H_
