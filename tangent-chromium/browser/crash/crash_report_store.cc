// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/crash/crash_report_store.h"

#include <algorithm>
#include <functional>
#include <iterator>
#include <map>
#include <string>
#include <utility>

#include "base/functional/function_ref.h"
#include "base/threading/platform_thread.h"
#include "third_party/crashpad/crashpad/client/settings.h"
#include "third_party/crashpad/crashpad/handler/minidump_to_upload_parameters.h"
#include "third_party/crashpad/crashpad/snapshot/exception_snapshot.h"
#include "third_party/crashpad/crashpad/snapshot/minidump/process_snapshot_minidump.h"
#include "third_party/crashpad/crashpad/util/file/file_reader.h"
#include "third_party/crashpad/crashpad/util/mach/mach_extensions.h"

namespace tangent::crash {

namespace {

using Database = crashpad::CrashReportDatabase;

// Nobody answered for it: not sent, not tried, not asked for.
bool Unanswered(const Database::Report& report) {
  return !report.uploaded && report.upload_attempts == 0 &&
         !report.upload_explicitly_requested;
}

// Whether Tangent itself went down. A page or helper that crashed says so
// where it happened, and Chromium also writes reports without any crash
// (DumpWithoutCrashing): asking "Tangent quit unexpectedly" would be untrue
// for both.
bool TangentQuit(const base::FilePath& minidump) {
  crashpad::FileReader reader;
  crashpad::ProcessSnapshotMinidump snapshot;
  if (!reader.Open(minidump) || !snapshot.Initialize(&reader)) {
    return false;
  }
  const crashpad::ExceptionSnapshot* exception = snapshot.Exception();
  if (!exception ||
      exception->Exception() ==
          static_cast<uint32_t>(crashpad::kMachExceptionSimulated)) {
    return false;
  }
  const std::map<std::string, std::string> keys =
      crashpad::BreakpadHTTPFormParametersFromMinidump(&snapshot);
  const auto type = keys.find("ptype");
  return type != keys.end() && type->second == "browser";
}

// The handler locks a report for as long as it moves or sends it.
Database::OperationStatus WhenFree(
    base::FunctionRef<Database::OperationStatus()> operation) {
  Database::OperationStatus status = operation();
  for (int tries = 0; status == Database::kBusyError && tries < 5; ++tries) {
    base::PlatformThread::Sleep(base::Milliseconds(200));
    status = operation();
  }
  return status;
}

}  // namespace

CrashReportStore::CrashReportStore(const base::FilePath& database)
    : database_(Database::Initialize(database)) {}

CrashReportStore::~CrashReportStore() = default;

CrashReportStore::State CrashReportStore::Start(base::Time now) {
  if (!database_) {
    return {};
  }
  const bool always = AlwaysSends();
  std::vector<crashpad::UUID> asked;
  for (const Report& report : Reports()) {
    if (base::Time::FromTimeT(report.creation_time) < now - kKeepReportsFor) {
      Delete(report.uuid);
      continue;
    }
    if (report.uploaded || report.upload_explicitly_requested) {
      continue;
    }
    if (report.upload_attempts > 0) {
      // It was tried, so somebody said yes, and it didn't arrive.
      if (report.upload_attempts < kMostUploadAttempts) {
        Request(report.uuid);
      }
      continue;
    }
    // The handler may have moved it since the list was read.
    Report current;
    if (database_->LookUpCrashReport(report.uuid, &current) !=
            Database::kNoError ||
        !TangentQuit(current.file_path)) {
      continue;
    }
    if (asked.size() == kMostCrashesToAskAbout) {
      Delete(report.uuid);
    } else if (always) {
      // Crashpad skips a second crash within the hour. This one matters.
      Request(report.uuid);
      asked.push_back(report.uuid);
    } else {
      asked.push_back(report.uuid);
    }
  }
  return Read(asked);
}

bool CrashReportStore::Send(const std::vector<crashpad::UUID>& reports) {
  if (!database_) {
    return false;
  }
  bool sent = true;
  for (const crashpad::UUID& uuid : reports) {
    if (IsUnanswered(uuid)) {
      sent &= Request(uuid) && !IsUnanswered(uuid);
    }
  }
  return sent;
}

bool CrashReportStore::Forget(const std::vector<crashpad::UUID>& reports) {
  if (!database_) {
    return false;
  }
  bool forgotten = true;
  for (const crashpad::UUID& uuid : reports) {
    if (IsUnanswered(uuid)) {
      forgotten &= Delete(uuid);
    }
  }
  return forgotten;
}

bool CrashReportStore::SetAlwaysSend(
    bool on,
    const std::vector<crashpad::UUID>& reports) {
  if (!database_) {
    return false;
  }
  if (!on) {
    // The setting first: from here on the handler starts no upload by itself.
    if (!WriteAlwaysSend(false)) {
      return false;
    }
    bool deleted = true;
    for (const Report& report : Reports()) {
      deleted &= report.uploaded || Delete(report.uuid);
    }
    return deleted;
  }
  // What is here from before this yes, a page's report for example, was never
  // shown to anybody. It goes first, so that turning uploads on can't send it.
  for (const Report& report : Reports()) {
    if (Unanswered(report) && !std::ranges::contains(reports, report.uuid) &&
        !Delete(report.uuid)) {
      return false;
    }
  }
  if (!WriteAlwaysSend(true)) {
    return false;
  }
  if (!Send(reports)) {
    WriteAlwaysSend(false);
    return false;
  }
  return true;
}

CrashReportStore::State CrashReportStore::Read(
    const std::vector<crashpad::UUID>& reports) {
  State state;
  if (!database_) {
    return state;
  }
  state.open = true;
  state.always_send = AlwaysSends();
  std::ranges::copy_if(
      reports, std::back_inserter(state.unanswered),
      [&](const crashpad::UUID& uuid) { return IsUnanswered(uuid); });
  return state;
}

std::vector<CrashReportStore::Report> CrashReportStore::Reports() {
  std::vector<Report> pending;
  std::vector<Report> completed;
  database_->GetPendingReports(&pending);
  database_->GetCompletedReports(&completed);
  // The handler moves a report from the one list to the other at any time, so
  // it can be in both.
  for (Report& report : completed) {
    if (!std::ranges::contains(pending, report.uuid, &Report::uuid)) {
      pending.push_back(std::move(report));
    }
  }
  std::ranges::stable_sort(pending, std::ranges::greater(),
                           &Report::creation_time);
  return pending;
}

bool CrashReportStore::IsUnanswered(const crashpad::UUID& uuid) {
  Report report;
  // Anything but a plain answer means that it is gone, or that the handler is
  // sending it right now.
  return database_->LookUpCrashReport(uuid, &report) == Database::kNoError &&
         Unanswered(report);
}

bool CrashReportStore::AlwaysSends() {
  bool on = false;
  return database_->GetSettings()->GetUploadsEnabled(&on) && on;
}

bool CrashReportStore::WriteAlwaysSend(bool on) {
  bool now = !on;
  return database_->GetSettings()->SetUploadsEnabled(on) &&
         database_->GetSettings()->GetUploadsEnabled(&now) && now == on;
}

bool CrashReportStore::Request(const crashpad::UUID& uuid) {
  const Database::OperationStatus status =
      WhenFree([&] { return database_->RequestUpload(uuid); });
  // Gone, or sent already: in both cases there is nothing left to do.
  return status == Database::kNoError || status == Database::kReportNotFound ||
         status == Database::kCannotRequestUpload;
}

bool CrashReportStore::Delete(const crashpad::UUID& uuid) {
  const Database::OperationStatus status =
      WhenFree([&] { return database_->DeleteReport(uuid); });
  return status == Database::kNoError || status == Database::kReportNotFound;
}

}  // namespace tangent::crash
