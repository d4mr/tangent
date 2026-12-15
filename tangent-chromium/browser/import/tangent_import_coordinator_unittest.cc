// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/import/tangent_import_coordinator.h"
#include "tangent/browser/import/tangent_onboarding_service.h"

#include <array>

#include "base/command_line.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/time/time.h"
#include "components/prefs/testing_pref_service.h"
#include "crypto/aes_cbc.h"
#include "crypto/hash.h"
#include "net/cookies/cookie_constants.h"
#include "sql/database.h"
#include "sql/statement.h"
#include "tangent/browser/saved_tabs/tangent_bookmark_import.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {

TEST(TangentOnboardingServiceTest, PrefGateAndCommandLineOverrides) {
  TestingPrefServiceSimple local_state;
  RegisterOnboardingLocalStatePrefs(local_state.registry());

  base::CommandLine normal_cmd(base::CommandLine::NO_PROGRAM);
  EXPECT_FALSE(IsOnboardingCompleted(&local_state));
  EXPECT_TRUE(ShouldPresentOnboarding(&local_state, normal_cmd));

  base::CommandLine skip_cmd(base::CommandLine::NO_PROGRAM);
  skip_cmd.AppendSwitch(kSkipOnboardingSwitch);
  EXPECT_FALSE(ShouldPresentOnboarding(&local_state, skip_cmd));

  MarkOnboardingCompleted(&local_state, /*skipped=*/false);
  EXPECT_TRUE(IsOnboardingCompleted(&local_state));
  EXPECT_FALSE(ShouldPresentOnboarding(&local_state, normal_cmd));
}

TEST(TangentImportCoordinatorTest, ValidatesWireMigrationPlanStrictly) {
  constexpr char kValidJson[] = R"json({
    "targets": [
      {
        "id": "tangent-profile-1",
        "name": "Personal",
        "is_existing": false,
        "primary_session_source_id": "arc:Default",
        "sources": [
          {
            "source_id": "arc:Default",
            "browser": "arc",
            "profile_dir_name": "Default",
            "profile_path": "/Users/test/Library/Application Support/Arc/User Data/Default",
            "categories": {
              "spaces": true,
              "bookmarks": true,
              "history": true,
              "logins": true,
              "sessions": true
            }
          }
        ]
      }
    ]
  })json";

  auto plan = ParseMigrationPlanJson(kValidJson);
  ASSERT_TRUE(plan.has_value());
  ASSERT_EQ(plan->targets.size(), 1u);
  EXPECT_EQ(plan->targets[0].name, "Personal");
  ASSERT_EQ(plan->targets[0].sources.size(), 1u);
  EXPECT_EQ(plan->targets[0].sources[0].browser, ImportBrowserKind::kArc);

  // Rejects parent-directory traversal paths.
  constexpr char kTraversalJson[] = R"json({
    "targets": [
      {
        "id": "t1",
        "name": "Personal",
        "is_existing": false,
        "sources": [
          {
            "source_id": "chrome:Default",
            "browser": "chrome",
            "profile_dir_name": "Default",
            "profile_path": "/Users/test/../etc/passwd",
            "categories": { "bookmarks": true }
          }
        ]
      }
    ]
  })json";
  EXPECT_FALSE(ParseMigrationPlanJson(kTraversalJson).has_value());
}

TEST(TangentImportCoordinatorTest, ChromiumBookmarksFeedPlanBookmarkImport) {
  constexpr char kBookmarksJson[] = R"json({
    "roots": {
      "bookmark_bar": {
        "name": "Bookmarks Bar",
        "type": "folder",
        "children": [
          { "name": "Tangent", "type": "url", "url": "https://tangent.browser/" },
          { "name": "Bad", "type": "url", "url": "javascript:alert(1)" },
          {
            "name": "Design",
            "type": "folder",
            "children": [
              { "name": "Spec", "type": "url", "url": "https://example.com/spec" }
            ]
          }
        ]
      }
    }
  })json";

  const auto entries = ParseChromiumBookmarksJson(kBookmarksJson);
  ASSERT_EQ(entries.size(), 2u);

  const TangentBookmarkImportPlan import_plan = PlanBookmarkImport(entries);
  EXPECT_EQ(import_plan.dropped, 0u);
  // 1 top-level URL + 1 folder ("Design") + 1 nested URL = 3 visible rows.
  EXPECT_EQ(import_plan.visible.size(), 3u);
}

TEST(TangentImportCoordinatorTest, ExtractsArcSpacesAndFavoritesPerProfile) {
  constexpr char kArcSidebar[] = R"json({
    "sidebar": {
      "containers": [
        { "global": {} },
        {
          "topAppsContainerIDs": [ { "default": true }, "top-def" ],
          "spaces": [
            "sp-1", {
              "id": "sp-1",
              "title": "Atelier",
              "profile": { "default": true },
              "containerIDs": [ "pinned", "c-1" ]
            }
          ],
          "items": [
            "it-1", {
              "id": "it-1",
              "parentID": "c-1",
              "title": "Studio",
              "data": { "tab": { "savedURL": "https://studio.example/" } }
            },
            "it-2", {
              "id": "it-2",
              "parentID": "top-def",
              "title": "Mail",
              "data": { "tab": { "savedURL": "https://mail.example/" } }
            }
          ]
        }
      ]
    }
  })json";

  const auto extract = ParseArcSidebarSpacesJson(kArcSidebar, "Default");
  ASSERT_EQ(extract.spaces.size(), 1u);
  EXPECT_EQ(extract.spaces[0].title, "Atelier");
  ASSERT_EQ(extract.spaces[0].saved_entries.size(), 1u);
  EXPECT_EQ(extract.spaces[0].saved_entries[0].url, GURL("https://studio.example/"));
  ASSERT_EQ(extract.favorites.size(), 1u);
  EXPECT_EQ(extract.favorites[0].url, GURL("https://mail.example/"));
}

TEST(TangentImportCoordinatorTest, ArcPickerNamesUseSearchableSpaceIcons) {
  constexpr char kSidebar[] = R"json({
    "sidebar":{"containers":[{"spaces":[
      {"id":"a","title":"Music","profile":{"default":true},
       "customInfo":{"iconType":{"icon":"musicalNotes"}}},
      {"id":"b","title":"Maps","profile":{"default":true},
       "customInfo":{"iconType":{"icon":"map"}}},
      {"id":"c","title":"Unrecognized","profile":{"default":true},
       "customInfo":{"iconType":{"icon":"not-a-picker-icon"}}}
    ]}]}
  })json";
  const auto data = ParseArcSidebarSpacesJson(kSidebar, "Default");
  ASSERT_EQ(data.spaces.size(), 3u);
  EXPECT_EQ(data.spaces[0].style.icon, "phosphor:music-notes");
  EXPECT_EQ(data.spaces[1].style.icon, "phosphor:map-trifold");
  EXPECT_EQ(data.spaces[2].style.icon, "phosphor:bookmarks");
}

TEST(TangentImportCoordinatorTest, PreservesArcStylesWithinTheChosenProfile) {
  constexpr char kSidebar[] = R"json({
    "sidebar":{"containers":[{"global":{}},{"spaces":[
      "a",{"id":"a","title":"Studio","profile":{"default":true},
        "customInfo":{"iconType":{"icon":"medical"},"windowTheme":{
          "background":{"single":{"_0":{"contentOverBackgroundAppearance":"light",
            "style":{"color":{"_0":{"blendedGradient":{"_0":{
              "baseColors":[{"red":0.25,"green":0.5,"blue":0.75},
                            {"red":1.1,"green":-0.1,"blue":0}],
              "modifiers":{"noiseFactor":0.3}
            }}}}}}}}}}},
      "b",{"id":"b","title":"Work","profile":{"custom":{"_0":{
        "directoryBasename":"Profile 1"}}},"customInfo":{"iconType":{"icon":"planet"}}}
    ]}]}
  })json";
  const auto home = ParseArcSidebarSpacesJson(kSidebar, "Default");
  ASSERT_EQ(home.spaces.size(), 1u);
  const auto& style = home.spaces.front().style;
  EXPECT_EQ(style.icon, "phosphor:asterisk");
  EXPECT_EQ(style.colors, (std::vector<std::string>{"#4080bf", "#ff0000"}));
  EXPECT_DOUBLE_EQ(style.grain, 0.3);
  EXPECT_EQ(style.appearance, 1);
  const auto work = ParseArcSidebarSpacesJson(kSidebar, "Profile 1");
  ASSERT_EQ(work.spaces.size(), 1u);
  EXPECT_EQ(work.spaces.front().style.icon, "phosphor:planet");
  EXPECT_TRUE(work.spaces.front().style.colors.empty());
}

TEST(TangentImportCoordinatorTest, ReadsAndDecryptsChromiumV24Cookies) {
  base::ScopedTempDir temp;
  ASSERT_TRUE(temp.CreateUniqueTempDir());
  const base::FilePath profile_dir = temp.GetPath().Append("Default");
  ASSERT_TRUE(base::CreateDirectory(profile_dir));
  const base::FilePath cookies_path = profile_dir.Append("Cookies");

  auto key = onboarding::DeriveChromiumMacCookieKey("test-safe-storage-secret");
  ASSERT_TRUE(key.has_value());

  constexpr std::array<uint8_t, crypto::aes_cbc::kBlockSize> kIv = {
      ' ', ' ', ' ', ' ', ' ', ' ', ' ', ' ',
      ' ', ' ', ' ', ' ', ' ', ' ', ' ', ' '};
  auto encrypt_v24 = [&](std::string_view host_key, std::string_view value) {
    const auto hash = crypto::hash::Sha256(host_key);
    std::vector<uint8_t> plain(hash.begin(), hash.end());
    plain.insert(plain.end(), value.begin(), value.end());
    std::vector<uint8_t> ct = crypto::aes_cbc::Encrypt(*key, kIv, plain);
    std::vector<uint8_t> out = {'v', '1', '0'};
    out.insert(out.end(), ct.begin(), ct.end());
    return out;
  };

  sql::Database db(sql::DatabaseOptions(), sql::Database::Tag{"Test"});
  ASSERT_TRUE(db.Open(cookies_path));
  ASSERT_TRUE(db.Execute(
      "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);"
      "INSERT INTO meta VALUES('version', '24');"
      "CREATE TABLE cookies("
      "creation_utc INTEGER, host_key TEXT, top_frame_site_key TEXT, "
      "name TEXT, value TEXT, encrypted_value BLOB, path TEXT, "
      "expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER, "
      "last_access_utc INTEGER, has_expires INTEGER, is_persistent INTEGER, "
      "priority INTEGER, samesite INTEGER, source_scheme INTEGER, "
      "source_port INTEGER, last_update_utc INTEGER, source_type INTEGER, "
      "has_cross_site_ancestor INTEGER);"));

  const base::Time now = base::Time::Now();
  const int64_t created_us =
      (now - base::Hours(2)).ToDeltaSinceWindowsEpoch().InMicroseconds();
  const int64_t accessed_us =
      (now - base::Minutes(5)).ToDeltaSinceWindowsEpoch().InMicroseconds();
  const int64_t future_us =
      (now + base::Days(30)).ToDeltaSinceWindowsEpoch().InMicroseconds();
  const int64_t expired_us =
      (now - base::Days(1)).ToDeltaSinceWindowsEpoch().InMicroseconds();

  auto insert_row = [&](std::string_view host, std::string_view name,
                        std::string_view plain_val,
                        const std::vector<uint8_t>& enc_val, int64_t expires_us,
                        int has_expires, int secure, int httponly,
                        int samesite) {
    sql::Statement s(db.GetUniqueStatement(
        "INSERT INTO cookies VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"));
    s.BindInt64(0, created_us);
    s.BindString(1, host);
    s.BindString(2, "");
    s.BindString(3, name);
    s.BindString(4, plain_val);
    s.BindBlob(5, enc_val);
    s.BindString(6, "/");
    s.BindInt64(7, expires_us);
    s.BindInt(8, secure);
    s.BindInt(9, httponly);
    s.BindInt64(10, accessed_us);
    s.BindInt(11, has_expires);
    s.BindInt(12, has_expires);
    s.BindInt(13, 1);
    s.BindInt(14, samesite);
    s.BindInt(15, secure ? 2 : 1);
    s.BindInt(16, secure ? 443 : 80);
    s.BindInt64(17, accessed_us);
    s.BindInt(18, 1);
    s.BindInt(19, 0);
    ASSERT_TRUE(s.Run());
  };

  insert_row(".github.com", "user_session", "",
             encrypt_v24(".github.com", "ghs_secret_123"), future_us, 1, 1, 1,
             1);
  insert_row("linear.app", "session_ephemeral", "",
             encrypt_v24("linear.app", "lin_tok"), 0, 0, 1, 1, 1);
  insert_row(".expired.example", "old", "",
             encrypt_v24(".expired.example", "gone"), expired_us, 1, 1, 0, 1);
  db.Close();

  onboarding::Source src{"Arc", "Personal", profile_dir, false, true};
  auto spec = onboarding::SafeStorageKeychainForBrowser("Arc");
  ASSERT_TRUE(spec.has_value());
  EXPECT_EQ(spec->service, "Arc Safe Storage");
  EXPECT_EQ(spec->account, "Arc");

  auto res = onboarding::ReadCookies(src, base::span<const uint8_t, 16>(*key));
  EXPECT_EQ(res.status, onboarding::CookieReadStatus::kOk);
  ASSERT_EQ(res.cookies.size(), 2u);
  bool found_gh = false, found_linear = false;
  for (const auto& c : res.cookies) {
    if (c->Name() == "user_session") {
      found_gh = true;
      EXPECT_EQ(c->Domain(), ".github.com");
      EXPECT_EQ(c->Value(), "ghs_secret_123");
      EXPECT_TRUE(c->SecureAttribute());
      EXPECT_TRUE(c->IsHttpOnly());
      EXPECT_EQ(c->SameSite(), net::CookieSameSite::LAX_MODE);
      EXPECT_TRUE(c->IsPersistent());
    } else if (c->Name() == "session_ephemeral") {
      found_linear = true;
      EXPECT_EQ(c->Domain(), "linear.app");
      EXPECT_EQ(c->Value(), "lin_tok");
      EXPECT_FALSE(c->IsPersistent());
    }
  }
  EXPECT_TRUE(found_gh);
  EXPECT_TRUE(found_linear);

  // Wrong key fails cleanly without returning bogus values.
  auto bad_key = onboarding::DeriveChromiumMacCookieKey("wrong-secret");
  ASSERT_TRUE(bad_key.has_value());
  auto bad_res =
      onboarding::ReadCookies(src, base::span<const uint8_t, 16>(*bad_key));
  EXPECT_EQ(bad_res.status, onboarding::CookieReadStatus::kDecryptFailed);
  EXPECT_TRUE(bad_res.cookies.empty());
}

TEST(TangentImportCoordinatorTest, ReadsGeckoCookiesAndSkipsContainers) {
  base::ScopedTempDir temp;
  ASSERT_TRUE(temp.CreateUniqueTempDir());
  const base::FilePath profile_dir = temp.GetPath().Append("abcd.default");
  ASSERT_TRUE(base::CreateDirectory(profile_dir));
  const base::FilePath cookies_path = profile_dir.Append("cookies.sqlite");

  sql::Database db(sql::DatabaseOptions(), sql::Database::Tag{"Test"});
  ASSERT_TRUE(db.Open(cookies_path));
  ASSERT_TRUE(db.Execute(
      "CREATE TABLE moz_cookies("
      "name TEXT, value TEXT, host TEXT, path TEXT, expiry INTEGER, "
      "isSecure INTEGER, isHttpOnly INTEGER, sameSite INTEGER, "
      "creationTime INTEGER, lastAccessed INTEGER, originAttributes TEXT);"));

  const int64_t now_sec =
      (base::Time::Now() - base::Time::UnixEpoch()).InSeconds();
  const int64_t now_us = now_sec * 1000000LL;
  sql::Statement ins(db.GetUniqueStatement(
      "INSERT INTO moz_cookies VALUES(?,?,?,?,?,?,?,?,?,?,?)"));
  // Valid default-container cookie.
  ins.BindString(0, "sid");
  ins.BindString(1, "abc123");
  ins.BindString(2, ".example.com");
  ins.BindString(3, "/");
  ins.BindInt64(4, now_sec + 86400);
  ins.BindInt(5, 1);
  ins.BindInt(6, 1);
  ins.BindInt(7, 2);  // Strict
  ins.BindInt64(8, now_us - 60000000);
  ins.BindInt64(9, now_us - 1000000);
  ins.BindString(10, "");
  ASSERT_TRUE(ins.Run());
  // Non-default container cookie should be excluded.
  ins.Reset(true);
  ins.BindString(0, "container_sid");
  ins.BindString(1, "isolated");
  ins.BindString(2, ".example.com");
  ins.BindString(3, "/");
  ins.BindInt64(4, now_sec + 86400);
  ins.BindInt(5, 1);
  ins.BindInt(6, 1);
  ins.BindInt(7, 1);
  ins.BindInt64(8, now_us - 60000000);
  ins.BindInt64(9, now_us - 1000000);
  ins.BindString(10, "^userContextId=2");
  ASSERT_TRUE(ins.Run());
  db.Close();

  EXPECT_FALSE(onboarding::SafeStorageKeychainForBrowser("Firefox").has_value());
  onboarding::Source src{"Firefox", "default", profile_dir, false, true};
  auto res = onboarding::ReadCookies(src, std::nullopt);
  EXPECT_EQ(res.status, onboarding::CookieReadStatus::kOk);
  ASSERT_EQ(res.cookies.size(), 1u);
  EXPECT_EQ(res.cookies[0]->Name(), "sid");
  EXPECT_EQ(res.cookies[0]->Value(), "abc123");
  EXPECT_EQ(res.cookies[0]->SameSite(), net::CookieSameSite::STRICT_MODE);
}

}  // namespace tangent
