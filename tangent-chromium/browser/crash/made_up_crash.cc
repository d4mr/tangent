// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/crash/made_up_crash.h"

#include <mach/exception_types.h>
#include <stdint.h>

#include <memory>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "third_party/crashpad/crashpad/client/annotation.h"
#include "third_party/crashpad/crashpad/client/crash_report_database.h"
#include "third_party/crashpad/crashpad/minidump/minidump_file_writer.h"
#include "third_party/crashpad/crashpad/snapshot/annotation_snapshot.h"
#include "third_party/crashpad/crashpad/snapshot/test/test_cpu_context.h"
#include "third_party/crashpad/crashpad/snapshot/test/test_exception_snapshot.h"
#include "third_party/crashpad/crashpad/snapshot/test/test_module_snapshot.h"
#include "third_party/crashpad/crashpad/snapshot/test/test_process_snapshot.h"
#include "third_party/crashpad/crashpad/snapshot/test/test_system_snapshot.h"
#include "third_party/crashpad/crashpad/snapshot/test/test_thread_snapshot.h"
#include "third_party/crashpad/crashpad/util/mach/mach_extensions.h"

namespace tangent::crash {

crashpad::UUID AddMadeUpCrash(const base::FilePath& database,
                              MadeUpCrash kind) {
  constexpr uint64_t kThread = 1;
  constexpr uint32_t kSeed = 1;

  crashpad::test::TestProcessSnapshot process;

  // Crashpad's test threads and exceptions only have room for Intel registers.
  // Nothing here reads them, so the made-up Mac is an Intel one.
  auto system = std::make_unique<crashpad::test::TestSystemSnapshot>();
  system->SetCPUArchitecture(crashpad::kCPUArchitectureX86_64);
  system->SetOperatingSystem(crashpad::SystemSnapshot::kOperatingSystemMacOSX);
  process.SetSystem(std::move(system));

  auto thread = std::make_unique<crashpad::test::TestThreadSnapshot>();
  thread->SetThreadID(kThread);
  crashpad::test::InitializeCPUContextX86_64(thread->MutableContext(), kSeed);
  process.AddThread(std::move(thread));

  auto exception = std::make_unique<crashpad::test::TestExceptionSnapshot>();
  exception->SetThreadID(kThread);
  exception->SetException(
      kind == MadeUpCrash::kBrowserWithoutCrash
          ? static_cast<uint32_t>(crashpad::kMachExceptionSimulated)
          : EXC_BAD_ACCESS);
  crashpad::test::InitializeCPUContextX86_64(exception->MutableContext(),
                                             kSeed);
  process.SetException(std::move(exception));

  // Chromium's crash keys are annotations of the framework.
  const std::string_view type =
      kind == MadeUpCrash::kPage ? "renderer" : "browser";
  auto framework = std::make_unique<crashpad::test::TestModuleSnapshot>();
  framework->SetName("Tangent Framework");
  framework->SetAddressAndSize(0x100000000, 0x1000);
  framework->SetAnnotationObjects({crashpad::AnnotationSnapshot(
      "ptype", static_cast<uint16_t>(crashpad::Annotation::Type::kString),
      std::vector<uint8_t>(type.begin(), type.end()))});
  process.AddModule(std::move(framework));

  const std::unique_ptr<crashpad::CrashReportDatabase> reports =
      crashpad::CrashReportDatabase::Initialize(database);
  std::unique_ptr<crashpad::CrashReportDatabase::NewReport> report;
  if (!reports || reports->PrepareNewCrashReport(&report) !=
                      crashpad::CrashReportDatabase::kNoError) {
    return {};
  }
  process.SetReportID(report->ReportID());

  crashpad::MinidumpFileWriter minidump;
  minidump.InitializeFromSnapshot(&process);
  crashpad::UUID uuid;
  if (!minidump.WriteEverything(report->Writer()) ||
      reports->FinishedWritingCrashReport(std::move(report), &uuid) !=
          crashpad::CrashReportDatabase::kNoError) {
    return {};
  }
  return uuid;
}

}  // namespace tangent::crash
