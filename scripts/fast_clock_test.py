#!/usr/bin/env python3
"""fast_clock.mm in a program of its own: every wait, and every clock, at 1 and at 4."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[1] / "tangent-chromium/browser/test/fast_clock.mm"

# A library named like the interface reads the clock through its own imports.
LIBRARY = """
#include <mach/mach_time.h>
extern "C" unsigned long long ticks() { return mach_absolute_time(); }
"""
PROGRAM = r"""
#import <AppKit/AppKit.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>
#include <time.h>
#include <mach/mach.h>
#include <mach/mach_time.h>
#include <poll.h>
#include <pthread.h>
#include <stdio.h>
#include <sys/event.h>
#include <sys/time.h>
#include <unistd.h>
extern "C" unsigned long long ticks();
static double Ticks(unsigned long long t) {
  mach_timebase_info_data_t b; mach_timebase_info(&b); return t * 1e-9 * b.numer / b.denom;
}
static double Now() { return Ticks(mach_absolute_time()); }
template <typename F> void Wait(const char* name, F f) {
  double a = Now(); f(); printf("%s %f\n", name, Now() - a);
}
static double Date() { timeval t; gettimeofday(&t, 0); return t.tv_sec + t.tv_usec / 1e6; }
static CVReturn Frame(CVDisplayLinkRef, const CVTimeStamp* now, const CVTimeStamp*, CVOptionFlags,
                      CVOptionFlags*, void* seen) {
  auto* times = static_cast<double*>(seen);
  times[0] = Now() - Ticks(now->hostTime);
  times[1] = double(now->videoRefreshPeriod) / now->videoTimeScale;
  __atomic_store_n(reinterpret_cast<long*>(times + 2), 1, __ATOMIC_RELEASE);
  return kCVReturnSuccess;
}
int main(int argc, char** argv) {
  @autoreleasepool {
    double clocks[] = {Now(), CACurrentMediaTime(), CFAbsoluteTimeGetCurrent(), Date(),
                       Ticks(ticks()), clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) / 1e9};
    double system = NSProcessInfo.processInfo.systemUptime;
    Wait("usleep", [] { usleep(400000); });
    double after[] = {Now(), CACurrentMediaTime(), CFAbsoluteTimeGetCurrent(), Date(),
                      Ticks(ticks()), clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) / 1e9};
    for (int i = 0; i < 6; ++i) printf("clock%d %f\n", i, after[i] - clocks[i]);
    printf("system %f\n", NSProcessInfo.processInfo.systemUptime - system);
    Wait("nanosleep", [] { timespec t = {0, 400000000}; nanosleep(&t, nullptr); });
    Wait("condition", [] {
      pthread_mutex_t m = PTHREAD_MUTEX_INITIALIZER; pthread_cond_t c = PTHREAD_COND_INITIALIZER;
      timespec t = {0, 400000000};
      pthread_mutex_lock(&m); pthread_cond_timedwait_relative_np(&c, &m, &t); });
    Wait("deadline", [] {
      pthread_mutex_t m = PTHREAD_MUTEX_INITIALIZER; pthread_cond_t c = PTHREAD_COND_INITIALIZER;
      timespec t; clock_gettime(CLOCK_REALTIME, &t); t.tv_nsec += 400000000;
      if (t.tv_nsec >= 1000000000) { t.tv_nsec -= 1000000000; ++t.tv_sec; }
      pthread_mutex_lock(&m); pthread_cond_timedwait(&c, &m, &t); });
    Wait("kqueue", [] { int q = kqueue(); struct kevent64_s e = {};
      e.filter = EVFILT_TIMER; e.flags = EV_ADD | EV_ONESHOT; e.fflags = NOTE_USECONDS;
      e.data = 400000; kevent64(q, &e, 1, &e, 1, 0, nullptr); });
    Wait("poll", [] { poll(nullptr, 0, 400); });
    Wait("mach", [] { mach_port_t p; mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &p);
      struct { mach_msg_header_t h; char b[64]; } m = {};
      mach_msg(&m.h, MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, sizeof m, p, 400, 0); });
    Wait("dispatch", [] { dispatch_semaphore_wait(dispatch_semaphore_create(0),
      dispatch_time(DISPATCH_TIME_NOW, 400 * NSEC_PER_MSEC)); });
    Wait("runloop", [] { CFRunLoopTimerRef t = CFRunLoopTimerCreate(nullptr,
        CFAbsoluteTimeGetCurrent() + 0.4, 0, 0, 0,
        [](CFRunLoopTimerRef, void*) { CFRunLoopStop(CFRunLoopGetCurrent()); }, nullptr);
      CFRunLoopAddTimer(CFRunLoopGetCurrent(), t, kCFRunLoopCommonModes); CFRunLoopRun(); });
    NSEvent* real = [NSEvent mouseEventWithType:NSEventTypeMouseMoved location:NSZeroPoint
        modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:0
        context:nil eventNumber:0 clickCount:0 pressure:0];
    printf("event %f\n", Now() - real.timestamp);
    printf("waited %f\n", NSProcessInfo.processInfo.systemUptime - system);
    // No frame comes while the display sleeps.
    CVDisplayLinkRef link = nullptr; double seen[3] = {}; CVTimeStamp at = {};
    if (!CVDisplayLinkCreateWithActiveCGDisplays(&link) && link) {
      CVDisplayLinkSetOutputCallback(link, &Frame, seen);
      CVDisplayLinkStart(link);
      for (int i = 0; i < 100 && !__atomic_load_n(reinterpret_cast<long*>(seen + 2), __ATOMIC_ACQUIRE); ++i)
        usleep(20000);
      if (__atomic_load_n(reinterpret_cast<long*>(seen + 2), __ATOMIC_ACQUIRE)) {
        CVTime period = CVDisplayLinkGetNominalOutputVideoRefreshPeriod(link);
        printf("frame %f\nperiod %f\nnominal %f\n", seen[0], seen[1],
               double(period.timeValue) / period.timeScale);
        if (!CVDisplayLinkGetCurrentTime(link, &at)) printf("current %f\n", Now() - Ticks(at.hostTime));
      }
      CVDisplayLinkStop(link);
    }
  }
}
"""
WAITS = ("usleep", "nanosleep", "condition", "deadline", "kqueue", "poll", "mach",
         "dispatch", "runloop")


@unittest.skipUnless(sys.platform == "darwin" and shutil.which("xcrun"), "needs Xcode")
class FastClockTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.root = Path(tempfile.mkdtemp(prefix="tangent-fast-clock-"))
        cls.addClassCleanup(shutil.rmtree, cls.root, True)
        (cls.root / "library.cc").write_text(LIBRARY)
        (cls.root / "program.mm").write_text(PROGRAM)
        clang = ["xcrun", "clang++", "-std=c++20", "-fobjc-arc", "-mmacosx-version-min=14.0",
                 "-Wno-deprecated-declarations"]
        subprocess.run([*clang, "-dynamiclib", "library.cc", "-install_name",
                        "@rpath/libtangent_ui.dylib", "-o", "libtangent_ui.dylib"],
                       cwd=cls.root, check=True)
        subprocess.run([*clang, "program.mm", SOURCE, "libtangent_ui.dylib", "-framework",
                        "AppKit", "-framework", "QuartzCore", "-Wl,-rpath,@executable_path",
                        "-o", "program"], cwd=cls.root, check=True)

    def run_program(self, *args: str, **env: str) -> dict[str, float]:
        clean = {k: v for k, v in os.environ.items() if not k.startswith("TANGENT_TEST_CLOCK")}
        out = subprocess.run([self.root / "program", *args], env={**clean, **env}, text=True,
                             capture_output=True, check=True, timeout=30).stdout
        lines = (line.split() for line in out.splitlines())
        return {name: float(value) for name, value in lines}

    def check(self, seen: dict[str, float], scale: int) -> None:
        for name in WAITS:
            self.assertGreater(seen[name], 0.395, name)
            self.assertLess(seen[name], 0.4 + 0.1 * scale, name)
        for i in range(6):
            self.assertAlmostEqual(seen[f"clock{i}"], seen["usleep"], delta=0.02 * scale)
        self.assertLess(abs(seen["event"]), 0.02 * scale)
        if "frame" in seen:
            self.assertLess(abs(seen["frame"]), 0.05 * scale)
            self.assertLess(abs(seen["current"]), 0.05 * scale)
            for period in ("period", "nominal"):
                self.assertGreater(seen[period], scale / 250, period)
                self.assertLess(seen[period], scale / 20, period)

    def test_without_the_variable_time_is_real(self) -> None:
        seen = self.run_program("--type=renderer")
        self.check(seen, 1)
        self.assertGreater(seen["waited"], 0.4 * len(WAITS))

    def test_every_wait_keeps_its_length_on_a_faster_clock(self) -> None:
        for process in ("--type=renderer", "--single-process-tests"):
            seen = self.run_program(process, TANGENT_TEST_CLOCK="4")
            self.check(seen, 4)
            self.assertLess(seen["system"], 0.2)
            self.assertLess(seen["waited"], 0.4 * len(WAITS) / 2)

    def test_the_launcher_keeps_real_time(self) -> None:
        seen = self.run_program("--test-launcher-jobs=6", TANGENT_TEST_CLOCK="4")
        self.check(seen, 1)
        self.assertGreater(seen["waited"], 0.4 * len(WAITS))

    def test_no_build_target_lists_it(self) -> None:
        for path in SOURCE.parents[2].rglob("*.gn*"):
            self.assertNotIn(SOURCE.name, path.read_text(), path)


if __name__ == "__main__":
    unittest.main()
