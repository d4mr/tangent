// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_PROTECTED_MEDIA_TEST_H_
#define TANGENT_BROWSER_TEST_PROTECTED_MEDIA_TEST_H_

#include <optional>
#include <variant>

#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/ui/browser_commands.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/test/test_navigation_observer.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"

namespace tangent::media_test {

// Exercise Blink's rejection and its real document-scoped Mojo pipe. There
// is deliberately no key request on the clear sibling player.
inline void Refuse(content::RenderFrameHost* frame) {
  ASSERT_EQ("NotSupportedError", content::EvalJs(frame, R"JS(
    navigator.requestMediaKeySystemAccess('com.widevine.alpha', [{
      initDataTypes: ['webm'],
      videoCapabilities: [{contentType: 'video/webm; codecs="vp8"'}]
    }]).then(() => 'unexpected success', e => e.name)
  )JS"));
}

inline std::optional<surfaces::Surface> Notice(content::WebContents* page) {
  std::optional<surfaces::Surface> result;
  for (const auto& surface : surfaces::TangentTabSurfaces::SurfacesOf(page)) {
    auto* info = std::get_if<surfaces::InfoBarFacts>(&surface.facts);
    if (info && info->title == "This video needs Apple FairPlay") {
      EXPECT_FALSE(result) << "duplicate notice";
      result = surface;
    }
  }
  return result;
}

}  // namespace tangent::media_test

#endif  // TANGENT_BROWSER_TEST_PROTECTED_MEDIA_TEST_H_
