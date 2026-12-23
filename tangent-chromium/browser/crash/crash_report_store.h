// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_CRASH_CRASH_REPORT_STORE_H_
#define TANGENT_BROWSER_CRASH_CRASH_REPORT_STORE_H_

#include <memory>
#include <vector>

#include "base/files/file_path.h"
#include "base/time/time.h"
#include "third_party/crashpad/crashpad/client/crash_report_database.h"
#include "third_party/crashpad/crashpad/util/misc/uuid.h"

namespace tangent::crash {

// Reports older than this are deleted here, sent or not.
inline constexpr base::TimeDelta kKeepReportsFor = base::Days(14);
// A crash loop asks about its newest crashes and forgets the older ones.
inline constexpr size_t kMostCrashesToAskAbout = 5;
// Crashpad tries an upload once. One that failed is asked for again at the
// next starts, this often in all.
inline constexpr int kMostUploadAttempts = 4;

// What a person has decided about crash reports, and what is still open.
//
// Crashpad's database holds both facts and nothing here keeps a second copy:
//  - its `uploads_enabled` setting is "Send crash reports", because the crash
//    handler obeys exactly that, also while no browser is running;
//  - a crash is unanswered while its report is there and was neither sent, nor
//    tried, nor asked for. Not Now deletes the report, so it can't ask again.
//
// Blocking, one caller at a time. Every write is read back.
class CrashReportStore {
 public:
  struct State {
    bool open = false;
    bool always_send = false;
    // The browser's own crashes nobody has answered for, newest first.
    std::vector<crashpad::UUID> unanswered;
  };

  explicit CrashReportStore(const base::FilePath& database);
  CrashReportStore(const CrashReportStore&) = delete;
  CrashReportStore& operator=(const CrashReportStore&) = delete;
  ~CrashReportStore();

  // Once per start, before anybody is asked: deletes old reports, asks again
  // for uploads that failed, and reads the state.
  State Start(base::Time now);

  // Sends these reports and no other one. True if every one of them that was
  // still unanswered is now on its way.
  bool Send(const std::vector<crashpad::UUID>& reports);

  // Deletes these reports.
  bool Forget(const std::vector<crashpad::UUID>& reports);

  // On: sends `reports` and every later one; what else is there from before
  // this yes is deleted. If one of them can't be sent, it stays off.
  // Off: also deletes every report that hasn't left yet.
  bool SetAlwaysSend(bool on, const std::vector<crashpad::UUID>& reports);

  // `reports` without those that got an answer, and the setting as it is now.
  State Read(const std::vector<crashpad::UUID>& reports);

 private:
  using Report = crashpad::CrashReportDatabase::Report;

  std::vector<Report> Reports();
  bool IsUnanswered(const crashpad::UUID& uuid);
  bool AlwaysSends();
  bool WriteAlwaysSend(bool on);
  bool Request(const crashpad::UUID& uuid);
  bool Delete(const crashpad::UUID& uuid);

  std::unique_ptr<crashpad::CrashReportDatabase> database_;
};

}  // namespace tangent::crash

#endif  // TANGENT_BROWSER_CRASH_CRASH_REPORT_STORE_H_
