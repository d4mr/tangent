// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_TANGENT_BROWSER_TEST_BASE_H_
#define TANGENT_BROWSER_TEST_TANGENT_BROWSER_TEST_BASE_H_

#include <vector>

#include "chrome/test/base/in_process_browser_test.h"
#include "tangent/browser/extensions/extension_refusal.h"

namespace tangent {

// The base every Tangent browser test derives from.
//
// Sets a non-activating application policy, enables offscreen display routing
// when requested, turns on --tangent-strict-surfaces, keeps the Favorites hint
// away, and captures extension refusals before they can open a native alert
// sheet.
//
// Historical note: Chromium's `InProcessBrowserTest::PreRunTestOnMainThread`
// calls `WaitUntilInitialWebUIPaintAndFlushMetricsForTesting`, which blocks
// until the WebUI toolbar paints whenever `features::IsWebUIToolbarEnabled()`
// is true. Chromium's WebUI toolbar is now unconditionally disabled in
// `chrome/browser/ui/ui_features.cc` (Tangent draws top chrome in Secant), so
// every browser test also serves as a live guard against field trials
// re-enabling the WebUI toolbar or its `--top-chrome-webui` renderer.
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
  // Whether this test starts with the sidebar's Favorites hint up, as a new
  // install does. Every test process shares one place for that setting, so a
  // test that reads or changes the stored one must take turns with the others.
  virtual bool UsesStoredFavoritesHint() const;

  // Whether Chromium's notification helper starts with the browser, as it does
  // in the app. It asks macOS for permission to notify, and that takes a
  // seventh of the work of a browser's start. Otherwise it starts with the first
  // notification.
  virtual bool StartsNotificationHelper() const;

  // Every extension refusal reported to GPUI during the test, in order. They
  // are taken here instead of reaching GPUI, so no native alert opens over a
  // test's window.
  const std::vector<ExtensionRefusalFact>& extension_refusals() const {
    return extension_refusals_;
  }

 private:
  std::vector<ExtensionRefusalFact> extension_refusals_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TEST_TANGENT_BROWSER_TEST_BASE_H_
