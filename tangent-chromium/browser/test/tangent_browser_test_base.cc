// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/tangent_browser_test_base.h"

#include "chrome/common/chrome_features.h"
#include "content/public/common/content_features.h"

namespace tangent {

TangentBrowserTestBase::TangentBrowserTestBase() {
  // Disabling `kInitialWebUI` alone is sufficient for the toolbar itself —
  // every WebUI toolbar sub-feature ANDs against it
  // (chrome/browser/ui/ui_features.cc) — but the paint wait ORs in the
  // process-overhead experiment, which reaches the same never-painting view by
  // a different route. Both are named so the wait's guard short-circuits on
  // its FIRST condition and no future sub-feature default can reopen the hang.
  feature_list_.InitWithFeatures(
      /*enabled_features=*/{},
      /*disabled_features=*/{::features::kInitialWebUI,
                             ::features::kWebUIToolbarProcessOverheadExperiment});
}

TangentBrowserTestBase::~TangentBrowserTestBase() = default;

}  // namespace tangent
