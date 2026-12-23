// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/safe_browsing/tangent_warning_page.h"

#include <string>

#include "base/strings/utf_string_conversions.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::safe_browsing {
namespace {

constexpr WarningKind kKinds[] = {WarningKind::kDeceptive,
                                  WarningKind::kMalware,
                                  WarningKind::kUnwantedSoftware};

WarningFacts Facts(WarningKind kind) {
  WarningFacts facts;
  facts.kind = kind;
  facts.listed_host = u"listed.test";
  facts.source = GoogleSafeBrowsing();
  return facts;
}

std::string All(const base::DictValue& strings) {
  std::string all;
  for (const auto [key, value] : strings) {
    all += value.GetString() + "\n";
  }
  return all;
}

TEST(TangentWarningPageTest, EveryKindNamesTheSiteAndStaysCautious) {
  for (const WarningKind kind : kKinds) {
    const base::DictValue strings = WarningStrings(Facts(kind));
    const std::string message = *strings.FindString("message");
    EXPECT_TRUE(message.starts_with("<b>listed.test</b> ")) << message;
    // Google's rules for its lists: suspected, may, never "is".
    EXPECT_TRUE(message.contains("suspected") || message.contains("may "))
        << message;
    EXPECT_TRUE(strings.FindString("heading")->contains(" may "));
    EXPECT_EQ(*strings.FindString("tabTitle"), *strings.FindString("heading"));
    EXPECT_FALSE(All(strings).contains("Chrom"));
    EXPECT_TRUE(LearnMoreUrl(kind).SchemeIs("https"));
  }
}

TEST(TangentWarningPageTest, AFrameNamesThePageAndTheListedSite) {
  WarningFacts facts = Facts(WarningKind::kMalware);
  facts.page_host = u"page.test";
  const base::DictValue strings = WarningStrings(facts);
  EXPECT_TRUE(strings.FindString("message")->starts_with(
      "<b>page.test</b> shows content from <b>listed.test</b>, which may "));
  EXPECT_TRUE(strings.FindString("heading")->starts_with("This page"));
}

TEST(TangentWarningPageTest, AHostNameCannotWriteIntoThePage) {
  WarningFacts facts = Facts(WarningKind::kDeceptive);
  facts.listed_host = u"<img src=x>";
  facts.page_host = u"\"><b>";
  const std::string message = *WarningStrings(facts).FindString("message");
  EXPECT_FALSE(message.contains("<img"));
  EXPECT_FALSE(message.contains("\"><b>"));
}

TEST(TangentWarningPageTest, TheAnswersFollowWhatIsPossible) {
  WarningFacts facts = Facts(WarningKind::kDeceptive);
  EXPECT_EQ(*WarningStrings(facts).FindString("primaryButton"), "Go back");
  EXPECT_EQ(*WarningStrings(facts).FindString("proceedHidden"), "");
  facts.can_go_back = false;
  facts.can_proceed = false;
  EXPECT_EQ(*WarningStrings(facts).FindString("primaryButton"),
            "Leave this page");
  EXPECT_EQ(*WarningStrings(facts).FindString("proceedHidden"), "hidden");
}

TEST(TangentWarningPageTest, OnlyAListThatAsksForACreditGetsOne) {
  WarningFacts facts = Facts(WarningKind::kDeceptive);
  EXPECT_EQ(*WarningStrings(facts).FindString("credit"),
            "Advisory provided by Google");
  EXPECT_EQ(*WarningStrings(facts).FindString("creditHidden"), "");
  facts.source.reset();
  EXPECT_FALSE(All(WarningStrings(facts)).contains("Google"));
  EXPECT_EQ(*WarningStrings(facts).FindString("creditHidden"), "hidden");
}

}  // namespace
}  // namespace tangent::safe_browsing
