// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_EXTENSIONS_EXTENSION_REFUSAL_H_
#define TANGENT_BROWSER_EXTENSIONS_EXTENSION_REFUSAL_H_

#include <cstdint>
#include <string>

#include "base/files/file_path.h"
#include "base/values.h"

class ExtensionFunction;

namespace tangent {

// Which refusal Tangent made to an extension call. The values are the wire
// (`TANGENT_EXTENSION_REFUSED_*` in tangent_gpui.h); GPUI decides which of
// them the user hears about (tangent-ui/src/extension_refusals.rs).
enum class ExtensionRefusalKind : uint8_t {
  kNewWindow = 1,
  kIncognitoWindow = 2,
  kPopupTakesTab = 3,
  kSplit = 4,
  kMultiSelection = 5,
  kGroups = 6,
  kInsertion = 7,
  kDisplayedDiscard = 8,
  kFavoriteOrPeek = 9,
  kMove = 10,
  kUnresolved = 11,
};

// One refusal, as GPUI receives it.
struct ExtensionRefusalFact {
  ExtensionRefusalKind kind = ExtensionRefusalKind::kUnresolved;
  std::string extension_id;
  std::string extension_name;
  std::string extension_version;
  // The extension API, e.g. "windows.create".
  std::string api;
  // The call's arguments with every URL reduced to its origin.
  std::string arguments_json;
  std::string tangent_version;
  base::FilePath user_data_dir;
};

// `arguments` as JSON, with every string that is a URL with a host replaced
// by that URL's origin, so a report never carries a path or query.
std::string ArgumentsWithOrigins(const base::ListValue& arguments);

// Reports that Tangent refused `function` with `kind`. Calls without an
// extension (WebUI) report nothing. The fact reaches GPUI on a later task,
// never inside the extension call.
void ReportExtensionRefusal(const ExtensionFunction& function,
                            ExtensionRefusalKind kind);

}  // namespace tangent

#endif  // TANGENT_BROWSER_EXTENSIONS_EXTENSION_REFUSAL_H_
