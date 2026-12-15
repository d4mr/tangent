// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UPDATE_TANGENT_UPDATER_MAC_H_
#define TANGENT_BROWSER_UPDATE_TANGENT_UPDATER_MAC_H_

namespace tangent::updater {

// The single gateway that may create Tangent's Sparkle updater. Called once
// from AppController -initMenuState (appearance.patch) on the browser main
// thread. Idempotent. Inert unless the signed outer bundle carries the staged
// Sparkle framework and the plist keys packaging stamps (docs/releases.md);
// helpers, tests and dev launches never dlopen Sparkle.
void StartBrowserUpdater();

// True once the updater started in this process (diagnostics and tests).
bool IsBrowserUpdaterActive();

}  // namespace tangent::updater

#endif  // TANGENT_BROWSER_UPDATE_TANGENT_UPDATER_MAC_H_
