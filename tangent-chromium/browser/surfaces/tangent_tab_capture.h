// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_TAB_CAPTURE_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_TAB_CAPTURE_H_

#include <cstdint>

namespace content {
class WebContents;
}

namespace tangent::surfaces {

// What `contents` is capturing right now, as TANGENT_TAB_CAPTURE_* flags.
// MediaStreamCaptureIndicator is the authority and this only reads it. Each
// change there fires INVALIDATE_TYPE_TAB, which reaches OnTabChangedAt and so
// the tab projection, with no observer of Tangent's own.
uint8_t TabCaptureFlags(content::WebContents* contents);

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_TAB_CAPTURE_H_
