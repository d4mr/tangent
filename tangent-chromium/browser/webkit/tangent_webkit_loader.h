// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_LOADER_H_
#define TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_LOADER_H_

namespace tangent::webkit {

// Loads the system WebKit into THIS process, once, and reports whether the
// classes the tab surface needs are there. False in every child process:
// Chromium's helpers dlopen the framework holding this code after entering
// Seatbelt, so no Tangent target links WebKit and nothing but the browser
// process may ever load it (scripts/check-webkit-not-linked.sh).
//
// Code using WebKit reaches its classes through NSClassFromString and calls
// them through private protocols: a `[WKWebView class]` or an extern WebKit
// constant would be an undefined symbol, which is a link against WebKit.
bool EnsureWebKitLoaded();

}  // namespace tangent::webkit

#endif  // TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_LOADER_H_
