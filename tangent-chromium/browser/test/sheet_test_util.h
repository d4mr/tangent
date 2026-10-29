// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_SHEET_TEST_UTIL_H_
#define TANGENT_BROWSER_TEST_SHEET_TEST_UTIL_H_

#include <optional>
#include <string>
#include <string_view>

#include "ui/gfx/native_ui_types.h"

namespace tangent::sheet_test {

// The text of the native sheet attached to any of the app's windows (an
// NSAlert's message and informative text, one per line), if one is up.
// GPUI presents Tangent's own alerts (tangent-ui/src/alerts.rs), so a test
// reads them through AppKit, as the user sees them.
std::optional<std::string> SheetText();

// Clicks the button titled `title` on that sheet, as the user would: the
// sheet's completion handler runs. False when no sheet has that button.
bool PressSheetButton(std::string_view title);

// Whether `window` has a sheet attached.
bool HasSheet(gfx::NativeWindow window);

}  // namespace tangent::sheet_test

#endif  // TANGENT_BROWSER_TEST_SHEET_TEST_UTIL_H_
