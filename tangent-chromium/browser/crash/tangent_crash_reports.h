// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_CRASH_TANGENT_CRASH_REPORTS_H_
#define TANGENT_BROWSER_CRASH_TANGENT_CRASH_REPORTS_H_

#include <string_view>

#include "base/callback_list.h"
#include "base/functional/callback_forward.h"

namespace tangent::crash {

// What every window shows about crash reports: a projection of Crashpad's
// database as crash_report_store.h last read it. All windows get the same one.
struct Notice {
  // This build has an address to send reports to, and the database opened.
  bool available = false;
  bool always_send = false;
  int unanswered = 0;
  bool answer_failed = false;
  bool setting_failed = false;

  friend bool operator==(const Notice&, const Notice&) = default;
};

enum class CrashAnswer { kSend, kAlwaysSend, kNotNow };

// "send", "always" and "not_now", as the card says them. Anything else is no
// answer.
bool AnswerFromString(std::string_view text, CrashAnswer& answer);

// Main thread only, like everything here. The first call reads the database.
const Notice& CurrentNotice();
base::CallbackListSubscription ObserveNotice(base::RepeatingClosure observer);

// The one way to answer the card. It speaks for every crash the card counted.
void Answer(CrashAnswer answer);

// The one way to change "Send crash reports".
void SetAlwaysSend(bool on);

}  // namespace tangent::crash

#endif  // TANGENT_BROWSER_CRASH_TANGENT_CRASH_REPORTS_H_
