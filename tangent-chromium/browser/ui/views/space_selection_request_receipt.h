// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_SPACE_SELECTION_REQUEST_RECEIPT_H_
#define TANGENT_BROWSER_UI_VIEWS_SPACE_SELECTION_REQUEST_RECEIPT_H_

#include <cstdint>

#include "base/functional/callback.h"

namespace tangent {

// Completion receipt for one GPUI SpaceSelected command. Values cross the
// C-FFI as uint8_t and are mirrored exhaustively by Rust's
// SpaceSelectionRequestOutcome; append new values, never renumber existing
// ones.
enum class SpaceSelectionRequestOutcome : uint8_t {
  kCommitted = 0,
  kSuperseded = 1,
  kRejectedInvalidViewport = 2,
  kRejectedSpaceMissing = 3,
  kRejectedAlreadyPending = 4,
  kRejectedInvalidRequest = 5,
  kRejectedProfileLoadFailed = 6,
  kRejectedHostPreparationFailed = 7,
  kRejectedHostIdentityMismatch = 8,
  kRejectedPresentationFailed = 9,
};

struct SpaceSelectionRequestPreflight {
  bool viewport_valid = false;
  bool target_exists = false;
  bool identical_target_pending = false;
};

// Emits exactly one terminal receipt for every rejected preflight, or nothing
// when the request may enter the workspace coordinator. Keeping the three
// returns behind this choke point prevents a newly added guard from bypassing
// GPUI's retained-draft recovery again.
inline bool EmitRejectedSpaceSelectionPreflightReceipt(
    const SpaceSelectionRequestPreflight& preflight,
    const base::RepeatingCallback<void(SpaceSelectionRequestOutcome)>&
        emit_receipt) {
  if (!preflight.viewport_valid) {
    emit_receipt.Run(SpaceSelectionRequestOutcome::kRejectedInvalidViewport);
    return true;
  }
  if (!preflight.target_exists) {
    emit_receipt.Run(SpaceSelectionRequestOutcome::kRejectedSpaceMissing);
    return true;
  }
  if (preflight.identical_target_pending) {
    emit_receipt.Run(SpaceSelectionRequestOutcome::kRejectedAlreadyPending);
    return true;
  }
  return false;
}

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_SPACE_SELECTION_REQUEST_RECEIPT_H_
