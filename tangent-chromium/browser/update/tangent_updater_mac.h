// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UPDATE_TANGENT_UPDATER_MAC_H_
#define TANGENT_BROWSER_UPDATE_TANGENT_UPDATER_MAC_H_

#include <string>

#include "base/callback_list.h"

namespace tangent::updater {

// The single gateway that may create Tangent's Sparkle updater. Called once
// from AppController -initMenuState (appearance.patch) on the browser main
// thread. Idempotent. Inert unless the signed outer bundle carries the staged
// Sparkle framework and the plist keys packaging stamps (docs/releases.md);
// helpers, tests and dev launches never dlopen Sparkle.
void StartBrowserUpdater();

// True once the updater started in this process (diagnostics and tests).
bool IsBrowserUpdaterActive();

struct Notice {
  std::string phase;
  std::string build;
  std::string version;
  bool automatic_checks = false;
  bool automatic_downloads = false;
  // Dismissal affects the sidebar only. About keeps the same live state.
  bool sidebar_visible = false;
  int percent = -1;
  bool can_check = false;
};

// Sends the current snapshot on subscribe, including to late windows.
base::CallbackListSubscription ObserveNotice(
    base::RepeatingCallback<void(const Notice&)> observer);
void ActOnNotice(std::string build, std::string action);


}  // namespace tangent::updater

#endif  // TANGENT_BROWSER_UPDATE_TANGENT_UPDATER_MAC_H_
