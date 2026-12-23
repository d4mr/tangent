// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_CRASH_MADE_UP_CRASH_H_
#define TANGENT_BROWSER_CRASH_MADE_UP_CRASH_H_

#include "base/files/file_path.h"
#include "third_party/crashpad/crashpad/util/misc/uuid.h"

namespace tangent::crash {

enum class MadeUpCrash {
  kBrowser,
  kPage,
  // What Chromium's DumpWithoutCrashing() writes: the browser went on.
  kBrowserWithoutCrash,
};

// Puts a small, readable report into Crashpad's database, as its handler does
// after a real crash. Nothing crashes, so macOS shows no window about it.
// A null UUID if it couldn't be written.
crashpad::UUID AddMadeUpCrash(const base::FilePath& database, MadeUpCrash kind);

}  // namespace tangent::crash

#endif  // TANGENT_BROWSER_CRASH_MADE_UP_CRASH_H_
