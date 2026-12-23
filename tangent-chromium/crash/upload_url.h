// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_CRASH_UPLOAD_URL_H_
#define TANGENT_CRASH_UPLOAD_URL_H_

#include <string>

#include "base/command_line.h"

namespace tangent::crash {

// Development builds only, for tests: where Crashpad sends its reports.
inline constexpr char kUploadUrlSwitch[] = "tangent-crash-report-url";

// Where crash reports go, or nothing if this build can't send any. Crashpad's
// handler and the card and switch about reports all ask here. In a release the
// address comes from features.gni through :client_config, which every target
// that includes this must have.
inline std::string UploadUrl() {
#if defined(TANGENT_CRASH_REPORT_URL)
  return TANGENT_CRASH_REPORT_URL;
#elif defined(OFFICIAL_BUILD)
  return std::string();
#else
  return base::CommandLine::ForCurrentProcess()->GetSwitchValueASCII(
      kUploadUrlSwitch);
#endif
}

}  // namespace tangent::crash

#endif  // TANGENT_CRASH_UPLOAD_URL_H_
