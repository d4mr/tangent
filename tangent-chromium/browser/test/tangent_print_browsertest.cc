// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/common/pref_names.h"
#include "components/prefs/pref_service.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/test/tangent_browser_test_base.h"

namespace tangent {
namespace {

using TangentPrintTest = TangentBrowserTestBase;

// Chromium's print preview would open on a hidden host browser.
IN_PROC_BROWSER_TEST_F(TangentPrintTest, PrintPreviewIsOffByDefault) {
  EXPECT_TRUE(browser()->GetProfile()->GetPrefs()->GetBoolean(
      prefs::kPrintPreviewDisabled));
}

}  // namespace
}  // namespace tangent
