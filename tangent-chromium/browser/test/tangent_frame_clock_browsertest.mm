// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The demand-driven frame clock in a real window, read from the clock's own
// frame count and the view's Core Animation commit count:
//   - an idle window runs no frames and commits nothing;
//   - a sleeping clock answers demand with a frame at once, not a vsync later;
//   - a GPUI state change reaches a sleeping clock through the wake callback;
//   - an occluded window runs nothing until it is shown, then draws at once.
// The state machine's every transition is covered by
// tangent_frame_clock_policy_unittest.cc.

#include <cstdint>

#include "base/location.h"
#include "base/memory/raw_ptr.h"
#include "base/run_loop.h"
#include "base/task/single_thread_task_runner.h"
#include "base/test/run_until.h"
#include "base/time/time.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/create_browser_window.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_frame_clock.h"
#include "tangent/browser/ui/views/tangent_frame_clock_policy.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/views/view_utils.h"

namespace tangent {
namespace {

using State = FrameClockPolicy::State;

constexpr base::TimeDelta kQuietSpan = base::Milliseconds(500);
constexpr base::TimeDelta kSettleTimeout = base::Seconds(15);

void Wait(base::TimeDelta delay) {
  base::RunLoop loop;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, loop.QuitClosure(), delay);
  loop.Run();
}

class TangentFrameClockTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    view_ = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(browser()));
    ASSERT_NE(view_, nullptr);
    view_->InitializeWorkspaceViewportForTesting();
    ASSERT_TRUE(view_->has_gpui_bridge());
    ASSERT_NE(view_->frame_clock_for_testing(), nullptr);
  }

  void TearDownOnMainThread() override {
    view_ = nullptr;
    TangentBrowserTestBase::TearDownOnMainThread();
  }

  TangentFrameClock* clock() { return view_->frame_clock_for_testing(); }
  uint64_t ticks() { return clock()->ticks_for_testing(); }
  uint64_t flushes() { return view_->core_animation_flushes_for_testing(); }

  // Startup work may legitimately wake the clock, so this waits for the
  // window to settle: one whole span asleep, with no frame and no commit.
  [[nodiscard]] bool SettlesAsleep() {
    const base::TimeTicks deadline = base::TimeTicks::Now() + kSettleTimeout;
    while (base::TimeTicks::Now() < deadline) {
      if (clock()->state_for_testing() != State::kSleeping) {
        Wait(base::Milliseconds(20));
        continue;
      }
      const uint64_t ticks_before = ticks();
      const uint64_t flushes_before = flushes();
      Wait(kQuietSpan);
      if (ticks() == ticks_before && flushes() == flushes_before &&
          clock()->state_for_testing() == State::kSleeping) {
        return true;
      }
    }
    return false;
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
};

IN_PROC_BROWSER_TEST_F(TangentFrameClockTest,
                       AnIdleWindowRunsNoFramesAndCommitsNothing) {
  EXPECT_TRUE(SettlesAsleep());
}

IN_PROC_BROWSER_TEST_F(TangentFrameClockTest, MonitorLeavesAnIdleWindowAsleep) {
  constexpr char kToggle[] = R"({"type":"toggle_frame_rate_monitor"})";
  view_->OnGpuiEvent(kToggle);
  EXPECT_TRUE(SettlesAsleep());
  view_->OnGpuiEvent(kToggle);
}

// Waking from sleep runs the frame inside the call: the next input's frame
// does not wait for a display link to spin back up.
IN_PROC_BROWSER_TEST_F(TangentFrameClockTest,
                       DemandOnASleepingClockRunsAFrameAtOnce) {
  ASSERT_TRUE(SettlesAsleep());
  const uint64_t before = ticks();
  clock()->RequestFrame();
  EXPECT_EQ(ticks(), before + 1);
  EXPECT_NE(clock()->state_for_testing(), State::kSleeping);
}

// A display link can go silent, after sleep or a display change. The window
// must not stand still with it.
IN_PROC_BROWSER_TEST_F(TangentFrameClockTest, ASilentLinkIsReplaced) {
  ASSERT_TRUE(SettlesAsleep());
  clock()->RequestFrame();
  clock()->SilenceLinkForTesting();
  const uint64_t before = ticks();
  clock()->RequestFrame();
  // Without a new link neither the frame nor the way back to sleep comes.
  EXPECT_TRUE(base::test::RunUntil([&] {
    return ticks() > before && clock()->state_for_testing() == State::kSleeping;
  }));
}

// The whole wake path: a GPUI state change, its frame waker, the host
// callback, and the clock.
IN_PROC_BROWSER_TEST_F(TangentFrameClockTest,
                       AGpuiStateChangeWakesASleepingClock) {
  SetLocalHourGpuiMac(view_->gpui_handle(), 3);
  ASSERT_TRUE(SettlesAsleep());
  const uint64_t before = ticks();
  SetLocalHourGpuiMac(view_->gpui_handle(), 4);
  EXPECT_TRUE(base::test::RunUntil([&] { return ticks() > before; }));
}

IN_PROC_BROWSER_TEST_F(TangentFrameClockTest,
                       AnOccludedWindowRunsNothingUntilShown) {
  ASSERT_TRUE(SettlesAsleep());
  view_->SetWindowVisibleForTesting(false);
  ASSERT_EQ(clock()->state_for_testing(), State::kOccluded);
  const uint64_t ticks_hidden = ticks();
  const uint64_t flushes_hidden = flushes();

  // Neither direct demand nor a GPUI state change runs a frame while hidden.
  clock()->RequestFrame();
  SetLocalHourGpuiMac(view_->gpui_handle(), 5);
  SetLocalHourGpuiMac(view_->gpui_handle(), 6);
  Wait(kQuietSpan);
  EXPECT_EQ(ticks(), ticks_hidden);
  EXPECT_EQ(flushes(), flushes_hidden);
  EXPECT_EQ(clock()->state_for_testing(), State::kOccluded);

  view_->SetWindowVisibleForTesting(true);
  EXPECT_EQ(ticks(), ticks_hidden + 1);
  EXPECT_NE(clock()->state_for_testing(), State::kOccluded);
}

IN_PROC_BROWSER_TEST_F(TangentFrameClockTest,
                       ShowPresentsFirstFrameSynchronously) {
  BrowserWindowCreateParams params(browser()->GetProfile(),
                                   /*from_user_gesture=*/false);
  BrowserWindowInterface* fresh = CreateBrowserWindow(std::move(params));
  ASSERT_NE(fresh, nullptr);
  auto* fresh_view = TangentBrowserView::ForBrowser(fresh);
  ASSERT_NE(fresh_view, nullptr);
  fresh_view->InitializeWorkspaceViewportForTesting();
  ASSERT_TRUE(fresh_view->has_gpui_bridge());
  ASSERT_NE(fresh_view->frame_clock_for_testing(), nullptr);

  // Before Show(), no frame has run yet; Show() must present the initial
  // chrome frame synchronously without waiting for a RunLoop turn or vsync.
  EXPECT_EQ(fresh_view->frame_clock_for_testing()->ticks_for_testing(), 0u);
  fresh->GetWindow()->Show();
  EXPECT_GE(fresh_view->frame_clock_for_testing()->ticks_for_testing(), 1u);
  EXPECT_GE(fresh_view->core_animation_flushes_for_testing(), 1u);

  CloseBrowserSynchronously(fresh);
}

}  // namespace
}  // namespace tangent
