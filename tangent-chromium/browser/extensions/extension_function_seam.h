// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_EXTENSION_FUNCTION_SEAM_H_
#define TANGENT_BROWSER_EXTENSIONS_EXTENSION_FUNCTION_SEAM_H_

#include <string>

#include "base/functional/callback_helpers.h"
#include "base/values.h"

class ExtensionFunction;

namespace tangent {

// Tangent's one seam in front of an extension function's Run()
// (docs/extension-model.md, "The function seam"). Upstream's
// ExtensionFunction::RunWithValidation asks the installed hook about every
// function after Chromium's own validation and just before Run().
//
// The hook either answers the call itself (the logical-window projection of a
// windows.* read, a refused topology mutation) or lets Run() proceed:
//   kRun               Run() proceeds; `scope` is released after it returns.
//   kRespond           the function responds with `results`; Run() is skipped.
//   kRespondWithError  the function responds with `error`; Run() is skipped.
//
// This header is included by extensions/browser/extension_function.cc, so it
// depends on //base only and declares nothing that is defined in Tangent code.
enum class ExtensionFunctionPreRun {
  kRun,
  kRespond,
  kRespondWithError,
};

using ExtensionFunctionPreRunHook =
    ExtensionFunctionPreRun (*)(ExtensionFunction& function,
                                const base::ListValue& args,
                                base::ListValue& results,
                                std::string& error,
                                base::ScopedClosureRunner& scope);

// The slot extension_function.cc consults; defined there by the wiring.
ExtensionFunctionPreRunHook& ExtensionFunctionPreRunHookSlot();

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_EXTENSION_FUNCTION_SEAM_H_
