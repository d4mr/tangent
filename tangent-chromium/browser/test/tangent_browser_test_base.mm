// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/tangent_browser_test_base.h"

#import <AppKit/AppKit.h>

#include "base/command_line.h"
#include "base/functional/bind.h"
#include "chrome/common/chrome_features.h"
#include "content/public/common/content_features.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/test/offscreen_display.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

namespace tangent {

void TangentBrowserTestBase::SetUp() {
  // Focus and placement are independent. Keep the test process out of the
  // foreground. Only an offscreen run needs to intercept window placement.
  ASSERT_TRUE([NSApplication.sharedApplication
      setActivationPolicy:NSApplicationActivationPolicyProhibited]);
  if (getenv("SECANT_OFFSCREEN_DISPLAY")) {
    ASSERT_TRUE(PrepareOffscreenDisplay())
        << "Cannot use the requested Secant Offscreen display";
  }

  // Every browser test runs with the surface audit strict, so a test that
  // wanders into UI Tangent does not draw fails instead of passing over a
  // hidden prompt. Appended here rather than in SetUpCommandLine, which a
  // fixture could override without calling up. A test that raises an unowned
  // surface on purpose names it with
  // SurfaceAudit::ScopedExpectedUnownedForTesting.
  base::CommandLine::ForCurrentProcess()->AppendSwitch(
      switches::kTangentStrictSurfaces);
  // An extension refusal would put up a native alert sheet on the test's
  // window; the test records the fact instead (extension_refusals()).
  SetExtensionRefusedPushCallbackForTesting(base::BindRepeating(
      [](std::vector<ExtensionRefusalFact>* refusals,
         const ExtensionRefusalFact& fact) { refusals->push_back(fact); },
      base::Unretained(&extension_refusals_)));
  InProcessBrowserTest::SetUp();
}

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

TangentBrowserTestBase::~TangentBrowserTestBase() {
  SetExtensionRefusedPushCallbackForTesting({});
}

}  // namespace tangent
