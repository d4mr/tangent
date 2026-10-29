// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/tangent_browser_test_base.h"

#import <AppKit/AppKit.h>

#include "base/command_line.h"
#include "base/functional/bind.h"
#include "chrome/common/chrome_features.h"
#include "content/public/common/content_features.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

namespace tangent {

void TangentBrowserTestBase::SetUp() {
  // DO NOT LET THE TEST PROCESS STEAL FOCUS.
  //
  // Browser tests create real NSWindows, and showing a Views widget normally
  // activates it — so a test run repeatedly yanks focus away from whatever the
  // developer is doing, for the several minutes the tier takes. Intolerable
  // while working, and it makes people avoid running the tests, which is how a
  // tier goes dark.
  //
  // `Prohibited` is available to us specifically because `tangent_browser_tests`
  // is an UNBUNDLED Mach-O with no Info.plist and no bundle identifier: nothing
  // has promoted it to a foreground application, so we can pin that. Chromium
  // only promotes such a process deliberately, in
  // `ui_test_utils::ShowAndFocusNativeWindow` (interactive_test_utils_mac.mm),
  // via TransformProcessType — an interactive-test entry point none of our
  // tests call. If a future test genuinely needs key-window input it must call
  // that helper, which will override this, and it should say why in a comment.
  [NSApplication.sharedApplication
      setActivationPolicy:NSApplicationActivationPolicyProhibited];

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
