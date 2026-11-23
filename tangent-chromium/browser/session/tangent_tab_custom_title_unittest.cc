// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include <map>
#include <memory>
#include <string>

#include "base/uuid.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

using ExtraData = std::map<std::string, std::string>;

std::string TitleKey() {
  return std::string(TangentTabId::kCustomTitleExtraDataKey);
}

class TangentTabCustomTitleTest : public ChromeRenderViewHostTestHarness {
 protected:
  std::unique_ptr<content::WebContents> NewTab() {
    std::unique_ptr<content::WebContents> tab = CreateTestWebContents();
    TangentTabId::GetOrCreate(tab.get());
    return tab;
  }
};

TEST_F(TangentTabCustomTitleTest, TitleSurvivesTheSessionRoundTrip) {
  std::unique_ptr<content::WebContents> tab = NewTab();
  const base::Uuid uuid = *TangentTabId::Get(tab.get());
  ASSERT_TRUE(TangentTabId::SetCustomTitle(tab.get(), "Inbox \xE2\x9C\x89"));

  ExtraData saved;
  TangentTabId::PopulateExtraData(tab.get(), &saved);
  EXPECT_EQ(saved.at(TitleKey()), "Inbox \xE2\x9C\x89");
  tab.reset();  // A profile holds one live carrier per identity.

  std::unique_ptr<content::WebContents> restored = CreateTestWebContents();
  ASSERT_TRUE(TangentTabId::RestoreFromExtraData(restored.get(), saved));
  EXPECT_EQ(*TangentTabId::Get(restored.get()), uuid);
  EXPECT_EQ(TangentTabId::CustomTitle(restored.get()), u"Inbox \u2709");
}

TEST_F(TangentTabCustomTitleTest, ClearingRemovesTheTitleFromSessionData) {
  std::unique_ptr<content::WebContents> tab = NewTab();
  ASSERT_TRUE(TangentTabId::SetCustomTitle(tab.get(), "Named"));
  ExtraData saved;
  TangentTabId::PopulateExtraData(tab.get(), &saved);
  ASSERT_TRUE(saved.contains(TitleKey()));

  ASSERT_TRUE(TangentTabId::SetCustomTitle(tab.get(), ""));

  EXPECT_TRUE(TangentTabId::CustomTitle(tab.get()).empty());
  TangentTabId::PopulateExtraData(tab.get(), &saved);
  EXPECT_FALSE(saved.contains(TitleKey()));
}

TEST_F(TangentTabCustomTitleTest, RestoreTreatsAnEmptyLoggedTitleAsCleared) {
  const base::Uuid uuid = base::Uuid::GenerateRandomV4();
  std::unique_ptr<content::WebContents> tab = CreateTestWebContents();
  ExtraData saved = {{std::string(TangentTabId::kExtraDataKey),
                      uuid.AsLowercaseString()},
                     {TitleKey(), ""}};
  ASSERT_TRUE(TangentTabId::RestoreFromExtraData(tab.get(), saved));
  EXPECT_TRUE(TangentTabId::CustomTitle(tab.get()).empty());
}

TEST_F(TangentTabCustomTitleTest, DiscardCarriesTheTitleToTheReplacement) {
  std::unique_ptr<content::WebContents> old_tab = NewTab();
  ASSERT_TRUE(TangentTabId::SetCustomTitle(old_tab.get(), "Keep me"));
  std::unique_ptr<content::WebContents> replacement = CreateTestWebContents();

  ASSERT_TRUE(TangentTabId::Migrate(old_tab.get(), replacement.get()));

  EXPECT_EQ(TangentTabId::CustomTitle(replacement.get()), u"Keep me");
  // The released carrier still answers, so the row cannot flash the page
  // title before the model swaps, but it can no longer be written.
  EXPECT_EQ(TangentTabId::CustomTitle(old_tab.get()), u"Keep me");
  EXPECT_FALSE(TangentTabId::SetCustomTitle(old_tab.get(), "Stale"));
  EXPECT_EQ(TangentTabId::CustomTitle(replacement.get()), u"Keep me");
}

TEST_F(TangentTabCustomTitleTest, HostileTitlesChangeNothing) {
  std::unique_ptr<content::WebContents> tab = NewTab();
  ASSERT_TRUE(TangentTabId::SetCustomTitle(tab.get(), "Good"));

  EXPECT_FALSE(TangentTabId::SetCustomTitle(
      tab.get(), std::string(TangentTabId::kMaxCustomTitleBytes + 1, 'a')));
  EXPECT_FALSE(TangentTabId::SetCustomTitle(tab.get(), "bad\xFF"));
  EXPECT_EQ(TangentTabId::CustomTitle(tab.get()), u"Good");

  EXPECT_TRUE(TangentTabId::SetCustomTitle(
      tab.get(), std::string(TangentTabId::kMaxCustomTitleBytes, 'a')));
}

TEST_F(TangentTabCustomTitleTest, ContentsWithNoIdentityCannotBeNamed) {
  std::unique_ptr<content::WebContents> tab = CreateTestWebContents();
  EXPECT_FALSE(TangentTabId::SetCustomTitle(tab.get(), "Name"));
  EXPECT_FALSE(TangentTabId::SetCustomTitle(nullptr, "Name"));
  EXPECT_TRUE(TangentTabId::CustomTitle(tab.get()).empty());
  EXPECT_TRUE(TangentTabId::CustomTitle(nullptr).empty());
}

TEST_F(TangentTabCustomTitleTest, MalformedPersistedTitleKeepsTheIdentity) {
  const base::Uuid uuid = base::Uuid::GenerateRandomV4();
  std::unique_ptr<content::WebContents> tab = CreateTestWebContents();
  ExtraData saved = {{std::string(TangentTabId::kExtraDataKey),
                      uuid.AsLowercaseString()},
                     {TitleKey(), "bad\xFF"}};

  ASSERT_TRUE(TangentTabId::RestoreFromExtraData(tab.get(), saved));

  EXPECT_EQ(*TangentTabId::Get(tab.get()), uuid);
  EXPECT_TRUE(TangentTabId::CustomTitle(tab.get()).empty());
}

}  // namespace
}  // namespace tangent
