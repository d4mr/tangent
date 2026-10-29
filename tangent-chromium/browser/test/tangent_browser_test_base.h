// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_TANGENT_BROWSER_TEST_BASE_H_
#define TANGENT_BROWSER_TEST_TANGENT_BROWSER_TEST_BASE_H_

#include <vector>

#include "base/test/scoped_feature_list.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "tangent/browser/extensions/extension_refusal.h"

namespace tangent {

// The base every Tangent browser test derives from.
//
// It exists for ONE reason, and that reason is load bearing enough to have
// silently darkened the entire browser-test tier: Chromium's
// `InProcessBrowserTest::PreRunTestOnMainThread` calls
// `WaitUntilInitialWebUIPaintAndFlushMetricsForTesting`, which blocks on the
// WebUI toolbar's first non-empty paint. Tangent replaces Chromium's toolbar
// with the GPUI chrome, so that view is constructed but never painted, and the
// wait runs until the 30s per-test timeout — every test in the binary failing
// with an unhelpful RunLoop-timeout stack that names none of our code.
//
// Both gating features are DISABLED_BY_DEFAULT in Chromium's source
// (`content::features::kInitialWebUI`,
// `features::kWebUIToolbarProcessOverheadExperiment`), so this is not
// something a code reader would predict: browser tests enable them through the
// field-trial testing config. Pinning them off here is the honest fix — the
// features describe a toolbar this product does not have.
//
// Diagnosed 2026-07-29 after 25 of 28 browser tests began timing out. Verified
// by bisection against a clean tree: the failure predated the changes under
// test, which is exactly why a dark tier is dangerous — it had stopped
// reporting on anything at all, and nothing said so.
//
// NOTE (production, deliberately NOT changed here): the same wait proves the
// WebUI toolbar view is instantiated in Tangent at runtime, so a shipping
// build may be paying for a toolbar renderer nobody can see. That is a real
// question but a separate one, with its own verification; a test base is not
// the place to decide it.
class TangentBrowserTestBase : public InProcessBrowserTest {
 public:
  TangentBrowserTestBase();
  ~TangentBrowserTestBase() override;

  TangentBrowserTestBase(const TangentBrowserTestBase&) = delete;
  TangentBrowserTestBase& operator=(const TangentBrowserTestBase&) = delete;

  // Pins the process to a non-activating application policy before Chromium's
  // setup runs, so a test run cannot take focus from whoever is working, and
  // turns on --tangent-strict-surfaces. See the implementation for why that is
  // available to us and what it does not cover.
  void SetUp() override;

 protected:
  // Every extension refusal reported to GPUI during the test, in order. They
  // are taken here instead of reaching GPUI, so no native alert opens over a
  // test's window.
  const std::vector<ExtensionRefusalFact>& extension_refusals() const {
    return extension_refusals_;
  }

 private:
  std::vector<ExtensionRefusalFact> extension_refusals_;
  // Constructed before any browser exists so the disable is in force for the
  // whole fixture, including Chromium's own setup.
  base::test::ScopedFeatureList feature_list_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TEST_TANGENT_BROWSER_TEST_BASE_H_
