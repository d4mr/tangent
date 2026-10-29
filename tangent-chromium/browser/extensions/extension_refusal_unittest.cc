// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_refusal.h"

#include "tangent/browser/extensions/tab_list_mutation.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

TEST(ExtensionRefusalTest, EveryRefusedVerdictNamesItsKind) {
  using enum TabListMutation;
  struct Row {
    TabListOwner owner;
    TabListMutation mutation;
    bool displayed;
    ExtensionRefusalKind kind;
  };
  constexpr Row kRows[] = {
      {TabListOwner::kSpaceHost, kHighlightMany, false,
       ExtensionRefusalKind::kMultiSelection},
      {TabListOwner::kSpaceHost, kCreateSplit, false,
       ExtensionRefusalKind::kSplit},
      {TabListOwner::kSpaceHost, kUnsplit, false, ExtensionRefusalKind::kSplit},
      {TabListOwner::kSpaceHost, kCreateTabGroup, false,
       ExtensionRefusalKind::kGroups},
      {TabListOwner::kSpaceHost, kInsertWebContents, false,
       ExtensionRefusalKind::kInsertion},
      {TabListOwner::kSpaceHost, kDetachWebContents, false,
       ExtensionRefusalKind::kInsertion},
      {TabListOwner::kSpaceHost, kDiscardTab, true,
       ExtensionRefusalKind::kDisplayedDiscard},
      {TabListOwner::kFavoritesHost, kHighlightMany, false,
       ExtensionRefusalKind::kFavoriteOrPeek},
      {TabListOwner::kPeekHost, kActivateTab, false,
       ExtensionRefusalKind::kFavoriteOrPeek},
  };
  for (const Row& row : kRows) {
    const TabListVerdict verdict =
        ClassifyTabListMutation(row.owner, row.mutation, row.displayed);
    EXPECT_EQ(verdict.disposition, TabListDisposition::kRefuse)
        << static_cast<int>(row.mutation);
    EXPECT_EQ(verdict.refusal_kind, row.kind) << static_cast<int>(row.mutation);
  }
}

}  // namespace
}  // namespace tangent
