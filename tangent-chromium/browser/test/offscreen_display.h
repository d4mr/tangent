// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_OFFSCREEN_DISPLAY_H_
#define TANGENT_BROWSER_TEST_OFFSCREEN_DISPLAY_H_

namespace tangent {

// Call before InProcessBrowserTest creates any windows. Returns false when the
// requested virtual display is unavailable. Desktop runs skip this setup.
bool PrepareOffscreenDisplay();

}  // namespace tangent

#endif  // TANGENT_BROWSER_TEST_OFFSCREEN_DISPLAY_H_
