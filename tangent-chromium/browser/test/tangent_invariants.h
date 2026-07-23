// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_TANGENT_INVARIANTS_H_
#define TANGENT_BROWSER_TEST_TANGENT_INVARIANTS_H_

#include <string>
#include <vector>

#include "base/values.h"

namespace tangent {

struct TangentInvariantResult {
  bool ok() const { return errors.empty(); }
  base::DictValue ToValue() const;

  std::vector<std::string> errors;
};

// Read-only system checker spanning WorkspaceState, host TabStripModels,
// BookmarkModel saved bindings, and TransplantController attachment receipts.
class TangentInvariants {
 public:
  TangentInvariants() = delete;

  static TangentInvariantResult Check();
};

// Separate checked-effect invariant for DevTools. DevTools frontend contents
// intentionally remain outside WorkspaceState, claims, TangentTabId, and the
// core TangentInvariants domain.
class TangentDevToolsDockInvariants {
 public:
  TangentDevToolsDockInvariants() = delete;

  static TangentInvariantResult Check();
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TEST_TANGENT_INVARIANTS_H_
