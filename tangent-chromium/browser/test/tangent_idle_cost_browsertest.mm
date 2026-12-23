// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// A browser as a person leaves it: 40 tabs in 8 spaces, and nobody does
// anything. This only sets the cases up, names each in the log and then
// stays out of the way. scripts/idle-cost.py starts it, serves the pages and
// measures every process from outside. It is of no use without that script.

#import <AppKit/AppKit.h>

#include <stdlib.h>
#include <unistd.h>

#include <memory>
#include <string>
#include <vector>

#include "base/run_loop.h"
#include "base/strings/string_split.h"
#include "base/task/sequenced_task_runner.h"
#include "base/test/test_timeouts.h"
#include "chrome/browser/browser_process.h"
#include "components/performance_manager/public/user_tuning/prefs.h"
#include "components/prefs/pref_service.h"
#include "components/variations/variations_switches.h"
#include "content/public/common/content_switches.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/test/workspace_presentation_test.h"

namespace tangent::presentation_test {
namespace {

constexpr int kSpaces = 8, kTabsPerSpace = 5;

int Number(const char* name) {
  const char* const value = getenv(name);
  return value ? atoi(value) : 0;
}

// Without a poll, which would be one more thing that wakes the process.
void Wait(base::TimeDelta time) {
  base::RunLoop loop;
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, loop.QuitClosure(), time);
  loop.Run();
}

class TangentIdleCostTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpCommandLine(base::CommandLine* line) override {
    TangentWorkspacePresentationTest::SetUpCommandLine(line);
    // As the app is, not as Chromium's tests are.
    line->AppendSwitch(variations::switches::kDisableFieldTrialTestingConfig);
    line->RemoveSwitch(
        ::switches::kDisableBackgroundingOccludedWindowsForTesting);
    line->AppendSwitchASCII(switches::kTangentSleepAfter, "1");
  }

  static void LetTabsSleep(bool on) {
    namespace prefs = performance_manager::user_tuning::prefs;
    using State = prefs::MemorySaverModeState;
    g_browser_process->local_state()->SetInteger(
        prefs::kMemorySaverModeState,
        static_cast<int>(on ? State::kEnabled : State::kDisabled));
  }

  std::string SpaceIdAt(int n) {
    return base::StringPrintf("1d1e0000-0000-4000-8000-%012d", n + 1);
  }

  void Seed(const std::string& server) {
    // Which page each tab has. The script knows what they do.
    for (int s = 0; s < kSpaces; ++s) {
      Browser* const host = AddBoundSpace(SpaceIdAt(s));
      ASSERT_TRUE(host);
      for (int t = 0; t < kTabsPerSpace; ++t) {
        tabs_.push_back(
            AddTab(host, t == 0,
                   GURL(base::StringPrintf("%s/%d", server.c_str(),
                                           s * kTabsPerSpace + t))));
      }
    }
    SelectSpace(SpaceIdAt(0));
    SelectTab(tabs_[0]);
    for (const std::string& id : tabs_) {
      EXPECT_TRUE(content::WaitForLoadStop(PageOf(id)));
    }
  }
  content::WebContents* PageOf(const std::string& id) {
    return TangentTabId::FindLive(profile_key_, base::Uuid::ParseLowercase(id));
  }
  int Asleep() {
    return std::ranges::count_if(
        tabs_, [&](const auto& id) { return PageOf(id)->WasDiscarded(); });
  }

  void Measure(const std::string& name) {
    Wait(base::Seconds(Number("TANGENT_IDLE_SETTLE")));
    const auto mark = [&](const char* edge) {
      LOG(INFO) << base::StringPrintf(
          "IdleCase %s=%s pid=%d asleep=%d visible=%d hidden=%d", edge,
          name.c_str(), getpid(), Asleep(),
          (window_.occlusionState & NSWindowOcclusionStateVisible) != 0,
          NSApp.hidden);
    };
    mark("begin");
    Wait(base::Seconds(Number("TANGENT_IDLE_SECONDS")));
    mark("end");
  }

  void MeasureAll(const std::string& tabs) {
    Measure(tabs + "-front");
    NSWindow* const cover =
        [[NSWindow alloc] initWithContentRect:NSInsetRect(window_.frame, -8, -8)
                                    styleMask:NSWindowStyleMaskBorderless
                                      backing:NSBackingStoreBuffered
                                        defer:NO];
    cover.releasedWhenClosed = NO;
    cover.opaque = YES;
    cover.backgroundColor = NSColor.grayColor;
    cover.level = window_.level + 1;
    [cover orderFront:nil];
    Measure(tabs + "-covered");
    [cover close];
    [NSApp hide:nil];
    Measure(tabs + "-hidden");
    [NSApp unhideWithoutActivation];
    [window_ orderFront:nil];
  }

  NSWindow* __strong window_ = nil;
  std::vector<std::string> tabs_;
};

IN_PROC_BROWSER_TEST_F(TangentIdleCostTest, MANUAL_NobodyDoesAnything) {
  const char* const server = getenv("TANGENT_IDLE_SERVER");
  ASSERT_TRUE(server) << "Run scripts/idle-cost.py";
  LetTabsSleep(false);
  window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_NO_FATAL_FAILURE(Seed(server));
  window_.level = NSFloatingWindowLevel;
  [window_ setFrame:NSInsetRect(window_.screen.visibleFrame, 60, 60)
            display:YES];
  [window_ orderFront:nil];
  [window_ makeKeyWindow];

  MeasureAll("awake");
  LetTabsSleep(true);
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return Asleep() >= Number("TANGENT_IDLE_SLEEPERS"); }))
      << Asleep();
  MeasureAll("asleep");
}

}  // namespace
}  // namespace tangent::presentation_test
