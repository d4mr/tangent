// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_PREWARM_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_PREWARM_H_

namespace tangent {

// Starts loading libtangent_ui.dylib and warming its shared Secant GPU context
// and font caches on a ThreadPool worker through the same single loader
// gateway that InitGpuiBridgeMac uses. Safe to call once during startup
// (PostCreateThreads); no-op if already started or completed.
void PrewarmGpuiBridgeMac();

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_PREWARM_H_
