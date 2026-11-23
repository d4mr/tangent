// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/tangent_ui_thread_watch.h"

#include <cstdlib>

#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/pending_task.h"
#include "base/task/current_thread.h"
#include "content/public/browser/browser_thread.h"

namespace tangent {

namespace {

// One 120Hz frame. Anything longer drops a GPUI tick on its own.
constexpr base::TimeDelta kSlowTask = base::Milliseconds(8);

}  // namespace

// static
UiThreadWatch::UiThreadWatch() = default;

UiThreadWatch::~UiThreadWatch() = default;

void UiThreadWatch::InstallIfEnabled() {
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  static bool installed = false;
  if (installed || !getenv("TANGENT_FRAME_STATS")) {
    return;
  }
  installed = true;
  static base::NoDestructor<UiThreadWatch> watch;
  base::CurrentThread::Get()->AddTaskObserver(watch.get());
  LOG(INFO) << "tangent-diag: UI thread watch installed (slow task >= "
            << kSlowTask.InMilliseconds() << "ms)";
}

void UiThreadWatch::WillProcessTask(const base::PendingTask& pending_task,
                                    bool was_blocked_or_low_priority) {
  started_.push_back(base::TimeTicks::Now());
}

void UiThreadWatch::DidProcessTask(const base::PendingTask& pending_task) {
  if (started_.empty()) {
    return;
  }
  const base::TimeDelta took = base::TimeTicks::Now() - started_.back();
  started_.pop_back();
  if (took < kSlowTask) {
    return;
  }
  LOG(INFO) << "tangent-diag: slow UI task " << took.InMillisecondsF()
            << "ms from " << pending_task.posted_from.ToString();
}

}  // namespace tangent
