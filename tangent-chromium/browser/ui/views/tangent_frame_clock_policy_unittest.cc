// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_frame_clock_policy.h"

#include "base/time/time.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

using State = FrameClockPolicy::State;
using Report = FrameClockPolicy::TickReport;

constexpr base::TimeDelta kInterval = base::Hertz(120);

class FrameClockPolicyTest : public testing::Test {
 protected:
  FrameClockPolicyTest() { now_ = base::TimeTicks() + base::Seconds(100); }

  void Advance(base::TimeDelta delta) { now_ += delta; }

  // One vsync, with the frame it may run. Returns whether a frame ran.
  bool VSync(Report report = {}) {
    Advance(kInterval);
    return Finish(policy_.OnVSync(now_, kInterval), report);
  }

  bool Finish(const FrameClockPolicy::Effects& effects, Report report = {}) {
    last_effects_ = effects;
    if (!effects.run_tick) {
      return false;
    }
    ++ticks_;
    last_effects_ = policy_.OnTickFinished(report, now_);
    EXPECT_FALSE(last_effects_.run_tick);
    return true;
  }

  // Started, one clean frame run, coasted out to sleep.
  void GoToSleep() {
    policy_.Start(now_);
    ASSERT_TRUE(VSync());
    ASSERT_EQ(policy_.state(), State::kCoasting);
    Advance(FrameClockPolicy::kCoastDuration);
    ASSERT_FALSE(VSync());
    ASSERT_EQ(policy_.state(), State::kSleeping);
  }

  FrameClockPolicy policy_;
  FrameClockPolicy::Effects last_effects_;
  base::TimeTicks now_;
  int ticks_ = 0;
};

TEST_F(FrameClockPolicyTest, DemandKeepsEveryVSyncTicking) {
  policy_.Start(now_);
  for (int i = 0; i < 10; ++i) {
    EXPECT_TRUE(VSync({.wants_next_vsync = true}));
    EXPECT_EQ(policy_.state(), State::kActive);
  }
  EXPECT_EQ(ticks_, 10);
}

TEST_F(FrameClockPolicyTest, CoastingVSyncsRunNoFrames) {
  policy_.Start(now_);
  ASSERT_TRUE(VSync());
  ASSERT_EQ(policy_.state(), State::kCoasting);
  const int ticks = ticks_;
  for (int i = 0; i < 20; ++i) {
    EXPECT_FALSE(VSync());
    EXPECT_TRUE(last_effects_.wants_vsync);
  }
  EXPECT_EQ(ticks_, ticks);
  EXPECT_EQ(policy_.state(), State::kCoasting);
}

TEST_F(FrameClockPolicyTest, IdleReleasesVSyncAndRunsNothing) {
  GoToSleep();
  EXPECT_FALSE(last_effects_.wants_vsync);
  EXPECT_FALSE(last_effects_.wake_after);
  const int ticks = ticks_;
  Advance(base::Hours(1));
  EXPECT_FALSE(Finish(policy_.OnVSync(now_, kInterval)));
  EXPECT_FALSE(Finish(policy_.OnWakeTimer(now_)));
  EXPECT_EQ(ticks_, ticks);
  EXPECT_EQ(policy_.state(), State::kSleeping);
}

TEST_F(FrameClockPolicyTest, ColdWakeTicksImmediatelyAndRearmsVSync) {
  GoToSleep();
  Advance(base::Seconds(5));
  const FrameClockPolicy::Effects effects = policy_.OnDemand(now_);
  EXPECT_TRUE(effects.run_tick);
  EXPECT_TRUE(effects.wants_vsync);
  EXPECT_EQ(policy_.state(), State::kActive);
  EXPECT_TRUE(Finish(effects));
}

TEST_F(FrameClockPolicyTest, ColdWakeInsideAFrameIntervalWaitsForVSync) {
  GoToSleep();
  policy_.set_min_frame_interval(base::Hours(1));
  const FrameClockPolicy::Effects effects = policy_.OnDemand(now_);
  EXPECT_FALSE(effects.run_tick);
  EXPECT_TRUE(effects.wants_vsync);
  EXPECT_EQ(policy_.state(), State::kActive);
}

TEST_F(FrameClockPolicyTest, DemandWhileCoastingTakesTheNextVSync) {
  policy_.Start(now_);
  ASSERT_TRUE(VSync());
  ASSERT_EQ(policy_.state(), State::kCoasting);
  Advance(base::Milliseconds(1));
  const FrameClockPolicy::Effects effects = policy_.OnDemand(now_);
  EXPECT_FALSE(effects.run_tick);
  EXPECT_EQ(policy_.state(), State::kActive);
  EXPECT_TRUE(VSync());
}

TEST_F(FrameClockPolicyTest, DemandDuringAFrameIsNotLost) {
  policy_.Start(now_);
  Advance(kInterval);
  const FrameClockPolicy::Effects tick = policy_.OnVSync(now_, kInterval);
  ASSERT_TRUE(tick.run_tick);
  EXPECT_FALSE(policy_.OnDemand(now_).run_tick);
  policy_.OnTickFinished({}, now_);
  EXPECT_EQ(policy_.state(), State::kActive);
}

TEST_F(FrameClockPolicyTest, VSyncInsideAFrameDoesNotReenter) {
  policy_.Start(now_);
  Advance(kInterval);
  ASSERT_TRUE(policy_.OnVSync(now_, kInterval).run_tick);
  Advance(kInterval);
  EXPECT_FALSE(policy_.OnVSync(now_, kInterval).run_tick);
  policy_.OnTickFinished({}, now_);
}

TEST_F(FrameClockPolicyTest, BackedUpVSyncsRunOneFrame) {
  policy_.Start(now_);
  ASSERT_TRUE(VSync({.wants_next_vsync = true}));
  Advance(kInterval / 4);
  EXPECT_FALSE(Finish(policy_.OnVSync(now_, kInterval)));
  EXPECT_EQ(policy_.state(), State::kActive);
  EXPECT_TRUE(VSync());
}

TEST_F(FrameClockPolicyTest, TimedWorkSleepsThenWakesOnTheTimer) {
  policy_.Start(now_);
  ASSERT_TRUE(VSync({.wake_in_ms = 1000}));
  ASSERT_EQ(policy_.state(), State::kCoasting);
  Advance(FrameClockPolicy::kCoastDuration);
  ASSERT_FALSE(VSync());
  ASSERT_EQ(policy_.state(), State::kDelayedWake);
  EXPECT_FALSE(last_effects_.wants_vsync);
  ASSERT_TRUE(last_effects_.wake_after);
  EXPECT_GT(*last_effects_.wake_after, base::TimeDelta());

  Advance(*last_effects_.wake_after);
  const FrameClockPolicy::Effects effects = policy_.OnWakeTimer(now_);
  EXPECT_TRUE(effects.run_tick);
  EXPECT_EQ(policy_.state(), State::kActive);
}

TEST_F(FrameClockPolicyTest, TimedWorkDueWhileCoastingRunsOnAVSync) {
  policy_.Start(now_);
  ASSERT_TRUE(VSync({.wake_in_ms = 20}));
  Advance(base::Milliseconds(20));
  EXPECT_TRUE(VSync());
}

TEST_F(FrameClockPolicyTest, OccludedRunsNothingAndHoldsNoVSync) {
  policy_.Start(now_);
  ASSERT_TRUE(VSync({.wants_next_vsync = true}));
  const FrameClockPolicy::Effects hidden =
      policy_.OnVisibilityChanged(false, now_);
  EXPECT_FALSE(hidden.wants_vsync);
  EXPECT_FALSE(hidden.run_tick);
  EXPECT_EQ(policy_.state(), State::kOccluded);

  const int ticks = ticks_;
  Advance(base::Seconds(1));
  EXPECT_FALSE(Finish(policy_.OnDemand(now_)));
  EXPECT_FALSE(Finish(policy_.OnVSync(now_, kInterval)));
  EXPECT_FALSE(Finish(policy_.OnWakeTimer(now_)));
  EXPECT_EQ(ticks_, ticks);
  EXPECT_EQ(policy_.state(), State::kOccluded);
}

TEST_F(FrameClockPolicyTest, ShowingAWindowTicksImmediately) {
  policy_.Start(now_);
  ASSERT_TRUE(VSync());
  policy_.OnVisibilityChanged(false, now_);
  Advance(base::Seconds(1));
  const FrameClockPolicy::Effects shown =
      policy_.OnVisibilityChanged(true, now_);
  EXPECT_TRUE(shown.run_tick);
  EXPECT_TRUE(shown.wants_vsync);
  EXPECT_EQ(policy_.state(), State::kActive);
}

TEST_F(FrameClockPolicyTest, HiddenDuringAFrameStaysHidden) {
  policy_.Start(now_);
  Advance(kInterval);
  ASSERT_TRUE(policy_.OnVSync(now_, kInterval).run_tick);
  policy_.OnVisibilityChanged(false, now_);
  const FrameClockPolicy::Effects done =
      policy_.OnTickFinished({.wants_next_vsync = true}, now_);
  EXPECT_FALSE(done.wants_vsync);
  EXPECT_EQ(policy_.state(), State::kOccluded);
}

TEST_F(FrameClockPolicyTest, StartWhileHiddenStaysOccluded) {
  policy_.OnVisibilityChanged(false, now_);
  EXPECT_FALSE(policy_.Start(now_).wants_vsync);
  EXPECT_EQ(policy_.state(), State::kOccluded);
}

TEST_F(FrameClockPolicyTest, ADeadWindowStopsTheClock) {
  policy_.Start(now_);
  ASSERT_TRUE(VSync({.alive = false}));
  EXPECT_EQ(policy_.state(), State::kStopped);
  EXPECT_FALSE(last_effects_.wants_vsync);
  EXPECT_FALSE(Finish(policy_.OnDemand(now_)));
  EXPECT_EQ(policy_.state(), State::kStopped);
}

TEST_F(FrameClockPolicyTest, InitialShowTicksOnceWhenActiveBeforeFirstFrame) {
  // Stopped or occluded clocks must not tick on OnInitialShow.
  EXPECT_FALSE(policy_.OnInitialShow(now_).run_tick);
  policy_.OnVisibilityChanged(false, now_);
  policy_.Start(now_);
  EXPECT_EQ(policy_.state(), State::kOccluded);
  EXPECT_FALSE(policy_.OnInitialShow(now_).run_tick);

  // An active clock that has not run a frame yet ticks immediately on
  // OnInitialShow, and never twice.
  FrameClockPolicy active;
  active.Start(now_);
  ASSERT_EQ(active.state(), State::kActive);
  const FrameClockPolicy::Effects first = active.OnInitialShow(now_);
  EXPECT_TRUE(first.run_tick);
  EXPECT_TRUE(first.wants_vsync);
  active.OnTickFinished({}, now_);
  EXPECT_FALSE(active.OnInitialShow(now_).run_tick);
}

}  // namespace
}  // namespace tangent
