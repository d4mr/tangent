// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/ublock_bridge.h"

#include <string>
#include <string_view>
#include <vector>

#include "base/json/json_reader.h"
#include "base/strings/strcat.h"
#include "base/time/time.h"
#include "base/values.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

TEST(UBlockBridgeTest, ParsesUserSettingsListsWhitelistAndLocalData) {
  UBlockSnapshot snapshot;

  auto user_settings = base::JSONReader::ReadDict(R"JSON({
    "collapseBlocked": false,
    "showIconBadge": false,
    "contextMenuEnabled": false,
    "cloudStorageEnabled": true,
    "uiTheme": "dark",
    "uiAccentCustom": true,
    "uiAccentCustom0": "#3498d6",
    "colorBlindFriendly": true,
    "tooltipsDisabled": true,
    "advancedUserEnabled": true,
    "prefetchingDisabled": false,
    "hyperlinkAuditingDisabled": false,
    "webrtcIPAddressHidden": true,
    "canLeakLocalIPAddresses": true,
    "noCSPReports": true,
    "noCosmeticFiltering": true,
    "noLargeMedia": true,
    "largeMediaSize": 250,
    "noRemoteFonts": true,
    "noScripting": true,
    "autoUpdate": false,
    "suspendUntilListsAreLoaded": false,
    "parseAllABPHideFilters": false,
    "ignoreGenericCosmeticFilters": true
  })JSON",
                                                  base::JSON_PARSE_RFC);
  ASSERT_TRUE(user_settings.has_value());
  ParseUBlockUserSettings(*user_settings, &snapshot);

  EXPECT_FALSE(snapshot.collapse_blocked);
  EXPECT_FALSE(snapshot.show_icon_badge);
  EXPECT_FALSE(snapshot.context_menu_enabled);
  EXPECT_TRUE(snapshot.cloud_storage_enabled);
  EXPECT_EQ(snapshot.ui_theme, "dark");
  EXPECT_TRUE(snapshot.ui_accent_custom);
  EXPECT_EQ(snapshot.ui_accent_custom0, "#3498d6");
  EXPECT_TRUE(snapshot.color_blind_friendly);
  EXPECT_TRUE(snapshot.tooltips_disabled);
  EXPECT_TRUE(snapshot.advanced_user_enabled);
  EXPECT_FALSE(snapshot.prefetching_disabled);
  EXPECT_FALSE(snapshot.hyperlink_auditing_disabled);
  EXPECT_TRUE(snapshot.webrtc_ip_address_hidden);
  EXPECT_TRUE(snapshot.can_leak_local_ip_addresses);
  EXPECT_TRUE(snapshot.no_csp_reports);
  EXPECT_FALSE(snapshot.cname_uncloak_supported);
  EXPECT_TRUE(snapshot.no_cosmetic_filtering);
  EXPECT_TRUE(snapshot.no_large_media);
  EXPECT_EQ(snapshot.large_media_size, 250);
  EXPECT_TRUE(snapshot.no_remote_fonts);
  EXPECT_TRUE(snapshot.no_scripting);

  auto lists = base::JSONReader::ReadDict(R"JSON({
    "autoUpdate": true,
    "suspendUntilListsAreLoaded": true,
    "parseCosmeticFilters": true,
    "ignoreGenericCosmeticFilters": false,
    "isUpdating": false,
    "netFilterCount": 123456,
    "cosmeticFilterCount": 45678,
    "available": {
      "user-filters": {
        "content": "filters",
        "group": "user",
        "title": "My filters"
      },
      "easylist": {
        "content": "filters",
        "group": "ads",
        "title": "EasyList",
        "off": false,
        "entryCount": 60000,
        "entryUsedCount": 59900
      },
      "ublock-filters": {
        "content": "filters",
        "group": "default",
        "title": "uBlock filters",
        "off": false,
        "entryCount": 40000,
        "entryUsedCount": 39950
      },
      "https://example.com/custom.txt": {
        "content": "filters",
        "group": "custom",
        "title": "My Custom List",
        "off": true,
        "entryCount": 120,
        "entryUsedCount": 0
      },
      "public_suffix_list.dat": {
        "content": "internal",
        "group": "internal"
      }
    }
  })JSON",
                                          base::JSON_PARSE_RFC);
  ASSERT_TRUE(lists.has_value());
  ParseUBlockLists(*lists, &snapshot);

  EXPECT_EQ(snapshot.net_filter_count, 123456);
  EXPECT_EQ(snapshot.cosmetic_filter_count, 45678);
  ASSERT_EQ(snapshot.filter_lists.size(), 3u);
  EXPECT_EQ(snapshot.filter_lists[0].key, "ublock-filters");
  EXPECT_EQ(snapshot.filter_lists[1].key, "easylist");
  EXPECT_EQ(snapshot.filter_lists[2].key, "https://example.com/custom.txt");
  EXPECT_TRUE(snapshot.filter_lists[2].is_custom);
  EXPECT_FALSE(snapshot.filter_lists[2].enabled);

  auto whitelist = base::JSONReader::ReadDict(R"JSON({
    "whitelist": ["chrome-extension-scheme", " example.org ", ""]
  })JSON",
                                              base::JSON_PARSE_RFC);
  ASSERT_TRUE(whitelist.has_value());
  ParseUBlockWhitelist(*whitelist, &snapshot);
  ASSERT_EQ(snapshot.trusted_sites.size(), 2u);
  EXPECT_EQ(snapshot.trusted_sites[1], "example.org");

  auto local_data = base::JSONReader::ReadDict(R"JSON({
    "storageUsed": 204800,
    "cloudStorageSupported": true,
    "privacySettingsSupported": true
  })JSON",
                                               base::JSON_PARSE_RFC);
  ASSERT_TRUE(local_data.has_value());
  ParseUBlockLocalData(*local_data, &snapshot);
  EXPECT_EQ(snapshot.storage_used_bytes, 204800);
  EXPECT_TRUE(snapshot.cloud_storage_supported);

  base::DictValue serialized = SerializeUBlockSnapshot(snapshot);
  EXPECT_EQ(*serialized.FindInt("net_filter_count"), 123456);
  EXPECT_EQ(serialized.FindList("filter_lists")->size(), 3u);
  EXPECT_EQ(serialized.FindList("trusted_sites")->size(), 2u);
}

// The outcome of an update is what uBO's own answer proves, no more.
TEST(UBlockBridgeTest, SaysHowAListUpdateEnded) {
  const auto outcome = [](std::string_view easylist, bool offline = false) {
    auto answer = base::JSONReader::ReadDict(
        base::StrCat({R"JSON({
          "isUpdating": false,
          "available": {
            "easylist": {"content": "filters", "group": "ads"},
            "spare": {"content": "filters", "group": "ads", "off": true}
          },
          "cache": {
            "spare": {"writeTime": 9000, "error": {"time": 9000}},
            "easylist": )JSON",
                      easylist, "}}"}),
        base::JSON_PARSE_RFC);
    CHECK(answer);
    UBlockSnapshot snapshot;
    ParseUBlockLists(*answer, &snapshot);
    return OutcomeOfListUpdate(
        snapshot, base::Time::FromMillisecondsSinceUnixEpoch(5000), offline);
  };
  using enum UBlockUpdateOutcome;
  EXPECT_EQ(outcome(R"({"writeTime": 5000})"), kUpdated);
  EXPECT_EQ(outcome(R"({"writeTime": 4999})"), kCurrent);
  // A list that was only looked at with no network proves nothing.
  EXPECT_EQ(outcome(R"({"writeTime": 4999})", /*offline=*/true), kFailed);
  EXPECT_EQ(outcome(R"({"writeTime": 1, "error": {"time": 5000}})"), kFailed);
  // An old failure counts only while the list still waits for its download.
  EXPECT_EQ(outcome(R"({"writeTime": 1, "error": {"time": 2}})"), kCurrent);
  EXPECT_EQ(
      outcome(R"({"writeTime": 1, "obsolete": true, "error": {"time": 2}})"),
      kFailed);
  // Never downloaded: the copy that came with uBO is in use.
  EXPECT_EQ(outcome(R"({"writeTime": 0, "obsolete": true})"), kCurrent);
}

TEST(UBlockBridgeTest, SettingsLearnTheNewestListInUse) {
  UBlockSnapshot snapshot;
  EXPECT_EQ(SerializeUBlockSnapshot(snapshot).FindDouble("lists_updated"), 0);
  snapshot.filter_lists.resize(3);
  snapshot.filter_lists[0].enabled = true;
  snapshot.filter_lists[0].written =
      base::Time::FromMillisecondsSinceUnixEpoch(1766480000900);
  snapshot.filter_lists[1].enabled = true;
  snapshot.filter_lists[2].written =
      base::Time::FromMillisecondsSinceUnixEpoch(1766490000000);
  snapshot.update_outcome = UBlockUpdateOutcome::kFailed;
  base::DictValue serialized = SerializeUBlockSnapshot(snapshot);
  EXPECT_EQ(serialized.FindDouble("lists_updated"), 1766480000);
  EXPECT_EQ(*serialized.FindString("update_outcome"), "failed");
}

TEST(UBlockBridgeTest, UpdatesFilterListSelectionAndWhitelistDeterministically) {
  UBlockFilterList a;
  a.key = "ublock-filters";
  a.enabled = true;
  UBlockFilterList b;
  b.key = "easylist";
  b.enabled = false;
  std::vector<UBlockFilterList> lists = {a, b};

  EXPECT_EQ(
      BuildUpdatedFilterListSelection(lists, /*user_filters_enabled=*/true,
                                      "easylist", true),
      (std::vector<std::string>{"user-filters", "ublock-filters", "easylist"}));
  EXPECT_EQ(
      BuildUpdatedFilterListSelection(lists, /*user_filters_enabled=*/false,
                                      "ublock-filters", false),
      (std::vector<std::string>{}));

  std::vector<std::string> wl = {"chrome-extension-scheme"};
  wl = BuildUpdatedWhitelist(wl, "  news.ycombinator.com  ", true);
  EXPECT_EQ(wl, (std::vector<std::string>{"chrome-extension-scheme",
                                          "news.ycombinator.com"}));
  // Duplicate add is a no-op.
  EXPECT_EQ(BuildUpdatedWhitelist(wl, "news.ycombinator.com", true), wl);
  // Removal strips exact entry.
  EXPECT_EQ(BuildUpdatedWhitelist(wl, "news.ycombinator.com", false),
            (std::vector<std::string>{"chrome-extension-scheme"}));
}

TEST(UBlockBridgeTest, RejectsUnknownSettingNames) {
  EXPECT_TRUE(IsAllowedUBlockUserSetting("collapseBlocked"));
  EXPECT_TRUE(IsAllowedUBlockUserSetting("noScripting"));
  EXPECT_TRUE(IsAllowedUBlockUserSetting("uiTheme"));
  EXPECT_TRUE(IsAllowedUBlockUserSetting("webrtcIPAddressHidden"));
  EXPECT_FALSE(IsAllowedUBlockUserSetting("arbitraryCode"));
  EXPECT_FALSE(IsAllowedUBlockUserSetting(""));
}

}  // namespace
}  // namespace tangent
