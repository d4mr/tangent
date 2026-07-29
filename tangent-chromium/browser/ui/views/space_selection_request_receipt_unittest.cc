// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/space_selection_request_receipt.h"

#include <vector>

#include "base/functional/bind.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

TEST(SpaceSelectionRequestReceiptTest,
     EveryRejectedPreflightEmitsItsTerminalReceipt) {
  struct Scenario {
    SpaceSelectionRequestPreflight preflight;
    SpaceSelectionRequestOutcome expected;
  };
  const Scenario scenarios[] = {
      {{.viewport_valid = false,
        .target_exists = true,
        .identical_target_pending = false},
       SpaceSelectionRequestOutcome::kRejectedInvalidViewport},
      {{.viewport_valid = true,
        .target_exists = false,
        .identical_target_pending = false},
       SpaceSelectionRequestOutcome::kRejectedSpaceMissing},
      {{.viewport_valid = true,
        .target_exists = true,
        .identical_target_pending = true},
       SpaceSelectionRequestOutcome::kRejectedAlreadyPending},
  };

  for (const Scenario& scenario : scenarios) {
    std::vector<SpaceSelectionRequestOutcome> receipts;
    const bool rejected = EmitRejectedSpaceSelectionPreflightReceipt(
        scenario.preflight,
        base::BindRepeating(
            [](std::vector<SpaceSelectionRequestOutcome>* receipts,
               SpaceSelectionRequestOutcome outcome) {
              receipts->push_back(outcome);
            },
            &receipts));

    EXPECT_TRUE(rejected);
    ASSERT_EQ(receipts.size(), 1u);
    EXPECT_EQ(receipts.front(), scenario.expected);
  }
}

TEST(SpaceSelectionRequestReceiptTest,
     AcceptedPreflightDefersReceiptToCoordinatorCompletion) {
  std::vector<SpaceSelectionRequestOutcome> receipts;
  EXPECT_FALSE(EmitRejectedSpaceSelectionPreflightReceipt(
      {.viewport_valid = true,
       .target_exists = true,
       .identical_target_pending = false},
      base::BindRepeating(
          [](std::vector<SpaceSelectionRequestOutcome>* receipts,
             SpaceSelectionRequestOutcome outcome) {
            receipts->push_back(outcome);
          },
          &receipts)));
  EXPECT_TRUE(receipts.empty());
}

}  // namespace
}  // namespace tangent
