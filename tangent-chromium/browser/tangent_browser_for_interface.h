// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TANGENT_BROWSER_FOR_INTERFACE_H_
#define TANGENT_BROWSER_TANGENT_BROWSER_FOR_INTERFACE_H_

#include <type_traits>

#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"

namespace tangent {

// The one place Tangent turns a BrowserWindowInterface into the Browser that
// implements it. Chromium 156 deleted
// BrowserWindowInterface::GetBrowserForMigrationOnly() (Project Bedrock);
// Browser's implementation of it was `return this`, and this is that downcast.
// On desktop, Browser is the only production implementer of the interface
// (the other implementers are Android's window and unit-test mocks, neither of
// which reaches Tangent code). New Tangent code should take the interface
// instead; every remaining call site is migration debt with this one owner.
static_assert(std::is_base_of_v<BrowserWindowInterface, Browser>);

inline Browser* BrowserForInterface(BrowserWindowInterface* window) {
  return static_cast<Browser*>(window);
}

inline const Browser* BrowserForInterface(
    const BrowserWindowInterface* window) {
  return static_cast<const Browser*>(window);
}

}  // namespace tangent

#endif  // TANGENT_BROWSER_TANGENT_BROWSER_FOR_INTERFACE_H_
