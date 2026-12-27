// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DOCUMENT_PIP_MAC_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DOCUMENT_PIP_MAC_H_

namespace views {
class Widget;
}

namespace tangent {

// Styles a Document Picture-in-Picture widget's macOS NSWindow to match
// Tangent's Video Picture-in-Picture window: continuous 14pt rounded corners,
// clear background with drop shadow, and transient floating-window traits so
// tiling window managers treat it as a floating popup across Spaces.
void ApplyDocumentPipWindowStyleMac(views::Widget* widget);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_DOCUMENT_PIP_MAC_H_
