// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/crash/tangent_crash_reports.h"

#include <optional>
#include <utility>
#include <vector>

#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/no_destructor.h"
#include "base/sequence_checker.h"
#include "base/task/task_traits.h"
#include "base/task/thread_pool.h"
#include "base/threading/sequence_bound.h"
#include "base/time/time.h"
#include "components/crash/core/app/crashpad.h"
#include "tangent/browser/crash/crash_report_store.h"
#include "tangent/crash/upload_url.h"

namespace tangent::crash {

namespace {

using State = CrashReportStore::State;
using Reports = std::vector<crashpad::UUID>;

// What the store did, and what it reads afterwards.
struct Outcome {
  bool done = false;
  State state;
};

// The store on its own sequence, with each write and the read after it in one
// step, so that no other answer gets between them.
class Worker {
 public:
  explicit Worker(const base::FilePath& database) : store_(database) {}

  State Start() { return store_.Start(base::Time::Now()); }

  Outcome Answer(CrashAnswer answer, const Reports& reports) {
    bool done = false;
    switch (answer) {
      case CrashAnswer::kSend:
        done = store_.Send(reports);
        break;
      case CrashAnswer::kAlwaysSend:
        done = store_.SetAlwaysSend(true, reports);
        break;
      case CrashAnswer::kNotNow:
        done = store_.Forget(reports);
        break;
    }
    return {done, store_.Read(reports)};
  }

  Outcome SetAlwaysSend(bool on, const Reports& reports) {
    const bool done = store_.SetAlwaysSend(on, reports);
    return {done, store_.Read(reports)};
  }

 private:
  CrashReportStore store_;
};

class CrashReports {
 public:
  static CrashReports& Get() {
    static base::NoDestructor<CrashReports> instance;
    return *instance;
  }

  CrashReports() {
    // Crashpad got the same address when its handler started. Without one no
    // report can leave, so there is nothing to ask and nothing to switch.
    const std::optional<base::FilePath> database =
        crash_reporter::GetCrashpadDatabasePath();
    if (!database || database->empty() || UploadUrl().empty()) {
      return;
    }
    // An answer given while quitting still counts.
    worker_ = base::SequenceBound<Worker>(
        base::ThreadPool::CreateSequencedTaskRunner(
            {base::MayBlock(), base::TaskPriority::USER_VISIBLE,
             base::TaskShutdownBehavior::BLOCK_SHUTDOWN}),
        *database);
    worker_.AsyncCall(&Worker::Start)
        .Then(base::BindOnce(&CrashReports::Show, base::Unretained(this), false,
                             false));
  }

  const Notice& notice() const { return notice_; }

  base::CallbackListSubscription Observe(base::RepeatingClosure observer) {
    return observers_.Add(std::move(observer));
  }

  void Answer(CrashAnswer answer) {
    DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
    if (!notice_.available || unanswered_.empty()) {
      return;  // Another window answered first.
    }
    worker_.AsyncCall(&Worker::Answer)
        .WithArgs(answer, unanswered_)
        .Then(base::BindOnce(
            [](CrashReports* self, Outcome outcome) {
              self->Show(!outcome.done, false, std::move(outcome.state));
            },
            base::Unretained(this)));
  }

  void SetAlwaysSend(bool on) {
    DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
    if (!notice_.available) {
      return;
    }
    worker_.AsyncCall(&Worker::SetAlwaysSend)
        .WithArgs(on, unanswered_)
        .Then(base::BindOnce(
            [](CrashReports* self, Outcome outcome) {
              self->Show(false, !outcome.done, std::move(outcome.state));
            },
            base::Unretained(this)));
  }

 private:
  void Show(bool answer_failed, bool setting_failed, State state) {
    DCHECK_CALLED_ON_VALID_SEQUENCE(sequence_checker_);
    unanswered_ = std::move(state.unanswered);
    const Notice notice{.available = state.open,
                        .always_send = state.always_send,
                        .unanswered = static_cast<int>(unanswered_.size()),
                        .answer_failed = answer_failed,
                        .setting_failed = setting_failed};
    if (notice_ != notice) {
      notice_ = notice;
      observers_.Notify();
    }
  }

  // Never destroyed, so Unretained() above is safe.
  base::SequenceBound<Worker> worker_;
  Notice notice_;
  // What the card asks about, and so what an answer is for.
  Reports unanswered_;
  base::RepeatingClosureList observers_;
  SEQUENCE_CHECKER(sequence_checker_);
};

}  // namespace

bool AnswerFromString(std::string_view text, CrashAnswer& answer) {
  if (text == "send") {
    answer = CrashAnswer::kSend;
  } else if (text == "always") {
    answer = CrashAnswer::kAlwaysSend;
  } else if (text == "not_now") {
    answer = CrashAnswer::kNotNow;
  } else {
    return false;
  }
  return true;
}

const Notice& CurrentNotice() {
  return CrashReports::Get().notice();
}

base::CallbackListSubscription ObserveNotice(base::RepeatingClosure observer) {
  return CrashReports::Get().Observe(std::move(observer));
}

void Answer(CrashAnswer answer) {
  CrashReports::Get().Answer(answer);
}

void SetAlwaysSend(bool on) {
  CrashReports::Get().SetAlwaysSend(on);
}

}  // namespace tangent::crash
