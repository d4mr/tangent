// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/extension_refusal.h"

#include "base/json/json_reader.h"
#include "tangent/browser/extensions/tab_list_mutation.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

base::ListValue Arguments(std::string_view json) {
  return base::JSONReader::Read(json, base::JSON_PARSE_RFC).value().TakeList();
}

TEST(ExtensionRefusalTest, ArgumentsKeepOnlyTheOriginOfEachUrl) {
  EXPECT_EQ(ArgumentsWithOrigins(Arguments(
                R"([{"url":["https://example.com/a/b?q=secret#frag",)"
                R"("http://user:pw@host.test:8080/path"],"focused":true,)"
                R"("tabId":7,"type":"normal"}])")),
            R"([{"focused":true,"tabId":7,"type":"normal",)"
            R"("url":["https://example.com","http://host.test:8080"]}])");
}

TEST(ExtensionRefusalTest, StringsThatAreNotHostUrlsStay) {
  // A relative extension page, about:blank and plain words have no host, so
  // they carry no path to strip.
  EXPECT_EQ(ArgumentsWithOrigins(
                Arguments(R"(["vault.html","about:blank","popup"])")),
            R"(["vault.html","about:blank","popup"])");
  EXPECT_EQ(ArgumentsWithOrigins(base::ListValue()), "[]");
}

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
