// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Chromium's notification helper starts with the browser and asks macOS for
// permission to notify. The other browser tests leave that out.

#include <memory>

#include "base/memory/raw_ref.h"
#include "base/test/run_until.h"
#include "chrome/browser/chrome_browser_main.h"
#include "chrome/browser/chrome_browser_main_extra_parts.h"
#include "chrome/services/mac_notifications/public/mojom/mac_notifications.mojom.h"
#include "content/public/browser/service_process_host.h"
#include "content/public/browser/service_process_info.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/test/tangent_browser_test_base.h"

namespace tangent {
namespace {

struct Seen {
  int started = 0;
  int ended = 0;
  int crashed = 0;
};

// Watches from before the browser starts any helper.
class Watch : public ChromeBrowserMainExtraParts,
              public content::ServiceProcessHost::Observer {
 public:
  explicit Watch(Seen& seen) : seen_(seen) {}

  // ChromeBrowserMainExtraParts:
  void PreCreateThreads() override {
    content::ServiceProcessHost::AddObserver(this);
  }
  void PostMainMessageLoopRun() override {
    content::ServiceProcessHost::RemoveObserver(this);
  }

  // content::ServiceProcessHost::Observer:
  void OnServiceProcessLaunched(
      const content::ServiceProcessInfo& info) override {
    seen_->started += IsHelper(info);
  }
  void OnServiceProcessTerminatedNormally(
      const content::ServiceProcessInfo& info) override {
    seen_->ended += IsHelper(info);
  }
  void OnServiceProcessCrashed(
      const content::ServiceProcessInfo& info) override {
    seen_->crashed += IsHelper(info);
  }

 private:
  static bool IsHelper(const content::ServiceProcessInfo& info) {
    return info.IsService<mac_notifications::mojom::MacNotificationProvider>();
  }

  const raw_ref<Seen> seen_;
};

class TangentNotificationHelperTest : public TangentBrowserTestBase {
 protected:
  bool StartsNotificationHelper() const override { return true; }

  void CreatedBrowserMainParts(content::BrowserMainParts* parts) override {
    TangentBrowserTestBase::CreatedBrowserMainParts(parts);
    static_cast<ChromeBrowserMainParts*>(parts)->AddParts(
        std::make_unique<Watch>(seen_));
  }

  Seen seen_;
};

IN_PROC_BROWSER_TEST_F(TangentNotificationHelperTest, StartsWithTheBrowser) {
  // With nothing to show it answers, and the browser lets it end.
  EXPECT_TRUE(
      base::test::RunUntil([&] { return seen_.ended + seen_.crashed > 0; }));
  EXPECT_EQ(seen_.started, 1);
  EXPECT_EQ(seen_.ended, 1);
  EXPECT_EQ(seen_.crashed, 0);
}

}  // namespace
}  // namespace tangent
