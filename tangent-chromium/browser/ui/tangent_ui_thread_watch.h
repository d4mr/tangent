// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_TANGENT_UI_THREAD_WATCH_H_
#define TANGENT_BROWSER_UI_TANGENT_UI_THREAD_WATCH_H_

#include <vector>

#include "base/no_destructor.h"
#include "base/task/task_observer.h"
#include "base/time/time.h"

namespace tangent {

// Slow UI-thread task receipts, on only with `TANGENT_FRAME_STATS` set — the
// same switch as GPUI's frame-cadence receipts ("frame-stats: dropped at tick
// N: gap Xms"). A dropped tick in the Rust log says the UI thread was held;
// this says BY WHAT: every task that held the UI thread longer than one 120Hz
// frame is logged at its end with its duration and its posting site, so the
// Chromium log timestamps attribute a gap to the task that caused it (task
// start = log time − duration). Diagnostics only: no product behaviour reads
// it, and a normal run never installs it.
class UiThreadWatch : public base::TaskObserver {
 public:
  // Idempotent; UI thread. No-op unless TANGENT_FRAME_STATS is set.
  static void InstallIfEnabled();

  // base::TaskObserver:
  void WillProcessTask(const base::PendingTask& pending_task,
                       bool was_blocked_or_low_priority) override;
  void DidProcessTask(const base::PendingTask& pending_task) override;

 private:
  friend class base::NoDestructor<UiThreadWatch>;
  UiThreadWatch() = default;
  ~UiThreadWatch() override = default;

  // Nested run loops (modal dialogs) nest tasks; one start per depth.
  std::vector<base::TimeTicks> started_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_TANGENT_UI_THREAD_WATCH_H_
