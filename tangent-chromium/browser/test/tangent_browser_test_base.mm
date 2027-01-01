// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/tangent_browser_test_base.h"

#import <AppKit/AppKit.h>

#include "base/command_line.h"
#include "base/functional/bind.h"
#include "chrome/browser/notifications/mac/notification_dispatcher_mojo.h"
#include "chrome/common/chrome_switches.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/test/offscreen_display.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

namespace tangent {

void TangentBrowserTestBase::SetUp() {
  // Focus and placement are independent. Keep the test process out of the
  // foreground. Only an offscreen run needs to intercept window placement.
  // macOS can refuse that for a moment while many apps start at once.
  bool prohibited = false;
  for (int i = 0; i < 50 && !prohibited; ++i) {
    if (i) {
      [NSThread sleepForTimeInterval:0.1];
    }
    prohibited = [NSApplication.sharedApplication
        setActivationPolicy:NSApplicationActivationPolicyProhibited];
  }
  ASSERT_TRUE(prohibited);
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
  base::CommandLine* command_line = base::CommandLine::ForCurrentProcess();
  command_line->AppendSwitch(switches::kTangentStrictSurfaces);
  // Chromium samples the stacks of its own threads for a report nobody gets.
  command_line->AppendSwitch(::switches::kDisableStackProfiler);
  NotificationDispatcherMojo::SetStartsServiceEarlyForTesting(
      StartsNotificationHelper());
  // An extension refusal would put up a native alert sheet on the test's
  // window; the test records the fact instead (extension_refusals()).
  SetExtensionRefusedPushCallbackForTesting(base::BindRepeating(
      [](std::vector<ExtensionRefusalFact>* refusals,
         const ExtensionRefusalFact& fact) { refusals->push_back(fact); },
      base::Unretained(&extension_refusals_)));
  if (!UsesStoredFavoritesHint()) {
    // Arguments come before what is stored, and only this process has them.
    NSUserDefaults* defaults = NSUserDefaults.standardUserDefaults;
    NSMutableDictionary* arguments = [NSMutableDictionary
        dictionaryWithDictionary:[defaults volatileDomainForName:
                                               NSArgumentDomain]];
    arguments[@"TangentFavoritesHintDismissed"] = @YES;
    [defaults setVolatileDomain:arguments forName:NSArgumentDomain];
  }
  InProcessBrowserTest::SetUp();
}

bool TangentBrowserTestBase::UsesStoredFavoritesHint() const {
  return false;
}

bool TangentBrowserTestBase::StartsNotificationHelper() const {
  return false;
}

TangentBrowserTestBase::TangentBrowserTestBase() = default;

TangentBrowserTestBase::~TangentBrowserTestBase() {
  SetExtensionRefusedPushCallbackForTesting({});
}

}  // namespace tangent
