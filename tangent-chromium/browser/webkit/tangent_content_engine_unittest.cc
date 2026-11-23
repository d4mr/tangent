// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/webkit/tangent_content_engine_core.h"

#include <map>
#include <string>

#include "base/strings/string_number_conversions.h"
#include "base/uuid.h"
#include "base/values.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/tangent_discard_protection.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

namespace tangent::webkit {
namespace {

using ExtraData = std::map<std::string, std::string>;

const char kSite[] = "https://video.test/watch?v=1";

base::Uuid Id(int n) {
  return base::Uuid::ParseLowercase(
      "00000000-0000-4000-8000-" +
      std::string(12 - base::NumberToString(n).size(), '0') +
      base::NumberToString(n));
}

GURL UrlOfLength(size_t bytes) {
  const std::string prefix = "https://video.test/";
  return GURL(prefix + std::string(bytes - prefix.size(), 'a'));
}

TEST(TangentContentEngineTest, OnlyBoundedCredentialFreeHttpsIsAdmissible) {
  EXPECT_TRUE(IsValidWebKitUrl(GURL(kSite)));
  EXPECT_TRUE(IsValidWebKitUrl(UrlOfLength(kMaxWebKitUrlBytes)));

  EXPECT_FALSE(IsValidWebKitUrl(UrlOfLength(kMaxWebKitUrlBytes + 1)));
  for (const char* url :
       {"", "not a url", "http://video.test/", "file:///etc/hosts",
        "about:blank", "data:text/html,x", "chrome://settings",
        "https://user@video.test/", "https://user:pw@video.test/"}) {
    EXPECT_FALSE(IsValidWebKitUrl(GURL(url))) << url;
  }
}

TEST(TangentContentEngineTest, SessionRoundTrips) {
  ExtraData data{{"unrelated", "kept"}};
  WriteWebKitSession(GURL(kSite), &data);
  EXPECT_EQ(ParseWebKitSession(data), GURL(kSite));

  EraseWebKitSession(&data);
  EXPECT_EQ(ParseWebKitSession(data), std::nullopt);
  EXPECT_EQ(data, (ExtraData{{"unrelated", "kept"}}));
}

TEST(TangentContentEngineTest, InadmissibleUrlErasesTheSessionRow) {
  ExtraData data;
  WriteWebKitSession(GURL(kSite), &data);
  WriteWebKitSession(GURL("http://video.test/"), &data);
  EXPECT_TRUE(data.empty());
}

TEST(TangentContentEngineTest, MalformedSessionRestoresAsChromium) {
  const std::string oversized =
      "https://video.test/" + std::string(kMaxWebKitUrlBytes, 'a');
  const ExtraData malformed[] = {
      {},
      {{kContentEngineExtraDataKey, kWebKitEngineValue}},
      {{kWebKitUrlExtraDataKey, kSite}},
      {{kContentEngineExtraDataKey, ""}, {kWebKitUrlExtraDataKey, kSite}},
      {{kContentEngineExtraDataKey, "WEBKIT"}, {kWebKitUrlExtraDataKey, kSite}},
      {{kContentEngineExtraDataKey, "chromium"},
       {kWebKitUrlExtraDataKey, kSite}},
      {{kContentEngineExtraDataKey, kWebKitEngineValue},
       {kWebKitUrlExtraDataKey, ""}},
      {{kContentEngineExtraDataKey, kWebKitEngineValue},
       {kWebKitUrlExtraDataKey, "not a url"}},
      {{kContentEngineExtraDataKey, kWebKitEngineValue},
       {kWebKitUrlExtraDataKey, "http://video.test/"}},
      {{kContentEngineExtraDataKey, kWebKitEngineValue},
       {kWebKitUrlExtraDataKey, "https://user:pw@video.test/"}},
      {{kContentEngineExtraDataKey, kWebKitEngineValue},
       {kWebKitUrlExtraDataKey, oversized}},
  };
  for (const ExtraData& data : malformed) {
    EXPECT_EQ(ParseWebKitSession(data), std::nullopt);
  }
}

TEST(TangentContentEngineTest, OriginsAreRememberedByOrigin) {
  base::ListValue origins;
  EXPECT_EQ(SetOriginRemembered(origins, GURL(kSite), true),
            RememberResult::kChanged);
  EXPECT_TRUE(IsOriginRemembered(origins, GURL("https://video.test/other")));
  EXPECT_FALSE(IsOriginRemembered(origins, GURL("https://sub.video.test/")));
  EXPECT_FALSE(IsOriginRemembered(origins, GURL("https://video.test:8443/")));
  EXPECT_FALSE(IsOriginRemembered(origins, GURL("http://video.test/")));

  EXPECT_EQ(SetOriginRemembered(origins, GURL(kSite), true),
            RememberResult::kUnchanged);
  EXPECT_EQ(origins.size(), 1u);

  EXPECT_EQ(SetOriginRemembered(origins, GURL(kSite), false),
            RememberResult::kChanged);
  EXPECT_TRUE(origins.empty());
  EXPECT_EQ(SetOriginRemembered(origins, GURL(kSite), false),
            RememberResult::kUnchanged);
}

TEST(TangentContentEngineTest, RejectedRememberChangesNothing) {
  base::ListValue origins;
  origins.Append("https://kept.test");
  const base::ListValue before = origins.Clone();
  for (const char* url : {"http://video.test/", "file:///tmp/x", "about:blank",
                          "https://user@video.test/"}) {
    EXPECT_EQ(SetOriginRemembered(origins, GURL(url), true),
              RememberResult::kRejected)
        << url;
    EXPECT_EQ(SetOriginRemembered(origins, GURL(url), false),
              RememberResult::kRejected)
        << url;
    EXPECT_EQ(origins, before) << url;
  }
}

TEST(TangentContentEngineTest, RememberedOriginsAreCapped) {
  base::ListValue origins;
  for (size_t i = 0; i < kMaxWebKitOrigins; ++i) {
    const GURL url("https://site" + base::NumberToString(i) + ".test/");
    ASSERT_EQ(SetOriginRemembered(origins, url, true),
              RememberResult::kChanged);
  }
  const base::ListValue full = origins.Clone();
  EXPECT_EQ(SetOriginRemembered(origins, GURL("https://one-more.test/"), true),
            RememberResult::kRejected);
  EXPECT_EQ(origins, full);

  // A full list still answers for, and can forget, what it holds.
  const GURL held("https://site7.test/");
  EXPECT_TRUE(IsOriginRemembered(origins, held));
  EXPECT_EQ(SetOriginRemembered(origins, held, true),
            RememberResult::kUnchanged);
  EXPECT_EQ(SetOriginRemembered(origins, held, false),
            RememberResult::kChanged);
  EXPECT_EQ(origins.size(), kMaxWebKitOrigins - 1);
}

TEST(TangentContentEngineTest, MalformedOriginEntriesAreNeverMatched) {
  base::ListValue origins;
  origins.Append(1);
  origins.Append(base::DictValue());
  origins.Append("video.test");
  EXPECT_FALSE(IsOriginRemembered(origins, GURL(kSite)));
}

TEST(TangentContentEngineTest, DataStoreRowIsStableOnceCreated) {
  base::DictValue table;
  const std::optional<DataStoreRow> first =
      GetOrCreateDataStoreRow(table, "Profile 1", Id(1));
  ASSERT_TRUE(first);
  EXPECT_EQ(first->id, Id(1));
  EXPECT_EQ(first->state, DataStoreState::kActive);

  EXPECT_EQ(GetOrCreateDataStoreRow(table, "Profile 1", Id(2)), first);
  EXPECT_EQ(ReadDataStoreRow(table, "Profile 1"), first);

  const std::optional<DataStoreRow> other =
      GetOrCreateDataStoreRow(table, "Profile 2", Id(3));
  ASSERT_TRUE(other);
  EXPECT_NE(other->id, first->id);
}

TEST(TangentContentEngineTest, DataStoreRefusesUnusableInput) {
  base::DictValue table;
  EXPECT_EQ(GetOrCreateDataStoreRow(table, "", Id(1)), std::nullopt);
  EXPECT_EQ(GetOrCreateDataStoreRow(table, "Profile 1", base::Uuid()),
            std::nullopt);
  EXPECT_TRUE(table.empty());
}

TEST(TangentContentEngineTest, MalformedDataStoreRowIsReplaced) {
  base::DictValue table;
  table.Set("not a dict", 1);
  table.Set("no state", base::DictValue().Set("uuid", Id(1).AsLowercaseString()));
  table.Set("bad uuid",
            base::DictValue().Set("uuid", "nope").Set("state", "active"));
  table.Set("bad state", base::DictValue()
                             .Set("uuid", Id(1).AsLowercaseString())
                             .Set("state", "paused"));
  for (const char* basename :
       {"not a dict", "no state", "bad uuid", "bad state"}) {
    EXPECT_EQ(ReadDataStoreRow(table, basename), std::nullopt) << basename;
    const std::optional<DataStoreRow> row =
        GetOrCreateDataStoreRow(table, basename, Id(9));
    ASSERT_TRUE(row) << basename;
    EXPECT_EQ(row->id, Id(9)) << basename;
  }
}

TEST(TangentContentEngineTest, DeletingStoreIsNeverHandedOutAgain) {
  base::DictValue table;
  ASSERT_TRUE(GetOrCreateDataStoreRow(table, "Profile 1", Id(1)));
  EXPECT_TRUE(MarkDataStoreDeleting(table, "Profile 1"));

  EXPECT_EQ(GetOrCreateDataStoreRow(table, "Profile 1", Id(2)), std::nullopt);
  const std::optional<DataStoreRow> row = ReadDataStoreRow(table, "Profile 1");
  ASSERT_TRUE(row);
  EXPECT_EQ(row->id, Id(1));
  EXPECT_EQ(row->state, DataStoreState::kDeleting);
}

TEST(TangentContentEngineTest, MarkDeletingNeedsAWellFormedRow) {
  base::DictValue table;
  EXPECT_FALSE(MarkDataStoreDeleting(table, "Profile 1"));
  table.Set("Profile 1", 7);
  EXPECT_FALSE(MarkDataStoreDeleting(table, "Profile 1"));
}

TEST(TangentContentEngineTest, PendingDeletionsAreExactlyTheDeletingRows) {
  base::DictValue table;
  ASSERT_TRUE(GetOrCreateDataStoreRow(table, "active", Id(1)));
  ASSERT_TRUE(GetOrCreateDataStoreRow(table, "deleting", Id(2)));
  ASSERT_TRUE(MarkDataStoreDeleting(table, "deleting"));
  table.Set("garbage", "x");

  const auto pending = DataStoresPendingDeletion(table);
  ASSERT_EQ(pending.size(), 1u);
  EXPECT_EQ(pending[0].first, "deleting");
  EXPECT_EQ(pending[0].second, Id(2));
}

TEST(TangentContentEngineTest, OnlyAConfirmedRemovalForgetsTheRow) {
  base::DictValue table;
  ASSERT_TRUE(GetOrCreateDataStoreRow(table, "Profile 1", Id(1)));

  // Still active: the removal of a live store is not confirmable.
  EXPECT_FALSE(ForgetDeletedDataStore(table, "Profile 1", Id(1)));
  ASSERT_TRUE(MarkDataStoreDeleting(table, "Profile 1"));
  // A stale completion for another identifier.
  EXPECT_FALSE(ForgetDeletedDataStore(table, "Profile 1", Id(2)));
  EXPECT_TRUE(ReadDataStoreRow(table, "Profile 1"));

  EXPECT_TRUE(ForgetDeletedDataStore(table, "Profile 1", Id(1)));
  EXPECT_EQ(ReadDataStoreRow(table, "Profile 1"), std::nullopt);
  EXPECT_TRUE(DataStoresPendingDeletion(table).empty());

  // The profile can start over, on a new identifier.
  const std::optional<DataStoreRow> fresh =
      GetOrCreateDataStoreRow(table, "Profile 1", Id(5));
  ASSERT_TRUE(fresh);
  EXPECT_EQ(fresh->id, Id(5));
}

TEST(TangentContentEngineTest, CarrierIsProtectedInEveryRole) {
  for (const InternalBrowserRole role :
       {InternalBrowserRole::kNone, InternalBrowserRole::kSpace,
        InternalBrowserRole::kFavoritesHost,
        InternalBrowserRole::kEphemeralViewport, InternalBrowserRole::kPeek}) {
    for (const bool displayed : {false, true}) {
      EXPECT_EQ(ClassifyDiscardProtection(role, displayed,
                                          /*webkit_carrier=*/true),
                DiscardProtection::kWebKitCarrier);
    }
  }
}

TEST(TangentContentEngineTest, NonCarrierClassificationIsUnchanged) {
  EXPECT_EQ(ClassifyDiscardProtection(InternalBrowserRole::kNone, true),
            DiscardProtection::kStock);
  EXPECT_EQ(ClassifyDiscardProtection(InternalBrowserRole::kSpace, true),
            DiscardProtection::kDisplayed);
  EXPECT_EQ(ClassifyDiscardProtection(InternalBrowserRole::kSpace, false),
            DiscardProtection::kUndisplayedHostTab);
  EXPECT_EQ(ClassifyDiscardProtection(InternalBrowserRole::kPeek, false),
            DiscardProtection::kStock);
}

}  // namespace
}  // namespace tangent::webkit
