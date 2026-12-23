// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TAB_SLEEP_H_
#define TANGENT_BROWSER_TABS_TAB_SLEEP_H_

#include "base/time/time.h"

class PrefRegistrySimple;

namespace content {
class WebContents;
}

namespace tangent {

// A tab nobody has looked at for a while sleeps: its page ends and its row
// stays (docs/tab-model.md, "Sleeping tabs"). Chromium's Memory Saver does all
// of it. What is Tangent's is here: that it's on, after how long, and which
// tabs stay awake.

// Turns Memory Saver on, at two hours, for whoever never chose. It changes the
// defaults of prefs Chromium has registered, so a choice made in Settings
// stays.
void SetSleepDefaults(PrefRegistrySimple& registry);

// How long a tab is out of sight before it sleeps. `chosen` is Chromium's
// answer, and the answer, unless --tangent-sleep-after names a shorter time.
base::TimeDelta TimeBeforeSleep(base::TimeDelta chosen);

// Whether a tab out of sight stays awake for a reason of Tangent's own.
// Chromium's own reasons (sound, a call's camera, typing, notifications, ...)
// are in DiscardEligibilityPolicy.
bool StaysAwake(content::WebContents* contents);

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TAB_SLEEP_H_
