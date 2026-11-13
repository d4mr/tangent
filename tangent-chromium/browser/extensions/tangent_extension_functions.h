// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_TANGENT_EXTENSION_FUNCTIONS_H_
#define TANGENT_BROWSER_EXTENSIONS_TANGENT_EXTENSION_FUNCTIONS_H_

#include <string>
#include <string_view>

#include "base/functional/callback_helpers.h"
#include "base/values.h"
#include "tangent/browser/extensions/extension_function_seam.h"

class ExtensionFunction;

namespace tangent {

// The Tangent half of the extension function seam (extension_function_seam.h,
// docs/extension-model.md). Each chrome.windows / chrome.tabs function whose
// answer or refusal Tangent owns is handled here, by name, before its stock
// Run(): the logical-window reads answer from the projection, and the topology
// refusals the gateway would give are given before the function's first effect.
// Everything else runs the stock function unchanged.
//
// Installs the hook into ExtensionFunctionPreRunHookSlot(). Idempotent.
void InstallTangentExtensionFunctions();

// The hook itself, exposed for tests: `name` is the function's registered
// name (e.g. "windows.getAll").
ExtensionFunctionPreRun RunTangentExtensionFunctionPreRun(
    ExtensionFunction& function,
    const base::ListValue& args,
    base::ListValue& results,
    std::string& error,
    base::ScopedClosureRunner& scope);

// Whether Tangent handles the function registered as `name` before Run().
bool HandlesExtensionFunctionForTesting(std::string_view name);

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_TANGENT_EXTENSION_FUNCTIONS_H_
