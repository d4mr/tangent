// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_window_tag_controller.h"

#include <cstdint>
#include <map>
#include <string>

#include "chrome/browser/ui/browser_window/public/create_browser_window.h"
#include "chrome/test/base/testing_profile.h"
#include "content/public/test/browser_task_environment.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

using Kind = RestoredWindowIdentity::Kind;
using ExtraData = std::map<std::string, std::string>;

constexpr char kSpaceId[] = "10000000-0000-4000-8000-000000000001";

TEST(TangentRestoredWindowIdentityTest, CompleteRecordsParse) {
  EXPECT_EQ(ParseRestoredWindowIdentity({}).kind, Kind::kOrdinary);
  EXPECT_EQ(ParseRestoredWindowIdentity({{"unrelated", "value"}}).kind,
            Kind::kOrdinary);

  const RestoredWindowIdentity space = ParseRestoredWindowIdentity(
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue},
       {kSessionWindowSpaceUuidKey, kSpaceId}});
  EXPECT_EQ(space.kind, Kind::kSpaceHost);
  EXPECT_EQ(space.space_id, kSpaceId);

  const RestoredWindowIdentity favorites = ParseRestoredWindowIdentity(
      {{kSessionWindowRoleKey, kSessionWindowRoleFavoritesValue}});
  EXPECT_EQ(favorites.kind, Kind::kFavoritesHost);
  EXPECT_TRUE(favorites.space_id.empty());
}

// A session file truncated between the role and SpaceId commands (or written by
// anything else) must never produce half an identity. A space role with no
// usable SpaceId would reach RegisterInternalBrowser's CHECK on every launch.
TEST(TangentRestoredWindowIdentityTest, HalfRecordsAreMalformedNotHosts) {
  const ExtraData cases[] = {
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue}},
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue},
       {kSessionWindowSpaceUuidKey, ""}},
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue},
       {kSessionWindowSpaceUuidKey, "not-a-uuid"}},
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue},
       {kSessionWindowSpaceUuidKey, "10000000-0000-4000-8000-00000000000A"}},
      {{kSessionWindowSpaceUuidKey, kSpaceId}},
      {{kSessionWindowRoleKey, kSessionWindowRoleFavoritesValue},
       {kSessionWindowSpaceUuidKey, kSpaceId}},
      {{kSessionWindowRoleKey, "peek"}},
      {{kSessionWindowRoleKey, ""}},
  };
  for (const ExtraData& extra_data : cases) {
    const RestoredWindowIdentity identity =
        ParseRestoredWindowIdentity(extra_data);
    EXPECT_EQ(identity.kind, Kind::kMalformed);
    EXPECT_TRUE(identity.space_id.empty());
    // A malformed record stays out of visible-window bookkeeping too.
    EXPECT_TRUE(IsTangentInternalSessionWindow(extra_data));
  }
}

// A viewport shell's record carries the SpaceId it showed (or none), restores
// as a visible window, and is never an internal host.
TEST(TangentRestoredWindowIdentityTest, ViewportRecordsParseAsVisibleWindows) {
  const ExtraData with_space = {{kSessionWindowViewportSpaceKey, kSpaceId}};
  const RestoredWindowIdentity viewport =
      ParseRestoredWindowIdentity(with_space);
  EXPECT_EQ(viewport.kind, Kind::kViewport);
  EXPECT_EQ(viewport.space_id, kSpaceId);
  EXPECT_FALSE(IsTangentInternalSessionWindow(with_space));

  const ExtraData without_space = {{kSessionWindowViewportSpaceKey, ""}};
  const RestoredWindowIdentity empty =
      ParseRestoredWindowIdentity(without_space);
  EXPECT_EQ(empty.kind, Kind::kViewport);
  EXPECT_TRUE(empty.space_id.empty());
  EXPECT_FALSE(IsTangentInternalSessionWindow(without_space));
}

// A viewport key beside a host role, or with no valid SpaceId, is half of two
// identities: skipped like every malformed record, never shown.
TEST(TangentRestoredWindowIdentityTest, MixedViewportRecordsAreMalformed) {
  const ExtraData cases[] = {
      {{kSessionWindowViewportSpaceKey, "not-a-uuid"}},
      {{kSessionWindowViewportSpaceKey,
        "10000000-0000-4000-8000-00000000000A"}},
      {{kSessionWindowViewportSpaceKey, kSpaceId},
       {kSessionWindowRoleKey, kSessionWindowRoleSpaceValue},
       {kSessionWindowSpaceUuidKey, kSpaceId}},
      {{kSessionWindowViewportSpaceKey, kSpaceId},
       {kSessionWindowRoleKey, kSessionWindowRoleFavoritesValue}},
      {{kSessionWindowViewportSpaceKey, ""},
       {kSessionWindowSpaceUuidKey, kSpaceId}},
  };
  for (const ExtraData& extra_data : cases) {
    const RestoredWindowIdentity identity =
        ParseRestoredWindowIdentity(extra_data);
    EXPECT_EQ(identity.kind, Kind::kMalformed);
    EXPECT_TRUE(identity.space_id.empty());
    EXPECT_TRUE(IsTangentInternalSessionWindow(extra_data));
  }
}

// session_restore.cc skips exactly the records the parser calls malformed.
TEST(TangentRestoredWindowIdentityTest, OnlyMalformedRecordsAreSkipped) {
  EXPECT_FALSE(SkipMalformedSessionWindow({}));
  EXPECT_FALSE(SkipMalformedSessionWindow(
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue},
       {kSessionWindowSpaceUuidKey, kSpaceId}}));
  EXPECT_FALSE(SkipMalformedSessionWindow(
      {{kSessionWindowRoleKey, kSessionWindowRoleFavoritesValue}}));
  EXPECT_FALSE(
      SkipMalformedSessionWindow({{kSessionWindowViewportSpaceKey, kSpaceId}}));
  EXPECT_TRUE(SkipMalformedSessionWindow(
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue}}));
  EXPECT_TRUE(SkipMalformedSessionWindow({{kSessionWindowRoleKey, "peek"}}));
}

class TangentRestoredWindowParamsTest : public testing::Test {
 protected:
  BrowserWindowCreateParams Params() {
    return BrowserWindowCreateParams(&profile_, /*from_user_gesture=*/false);
  }

  content::BrowserTaskEnvironment task_environment_;
  TestingProfile profile_;
};

// A host's identity enters its creation params, before CreateBrowserWindow;
// every other record keeps Chromium's params untouched.
TEST_F(TangentRestoredWindowParamsTest, OnlyHostIdentityEntersCreateParams) {
  BrowserWindowCreateParams space = Params();
  ApplyRestoredWindowIdentity(
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue},
       {kSessionWindowSpaceUuidKey, kSpaceId}},
      space);
  EXPECT_EQ(space.tangent_internal_browser_role,
            static_cast<int32_t>(InternalBrowserRole::kSpace));
  EXPECT_EQ(space.tangent_space_id, kSpaceId);

  BrowserWindowCreateParams favorites = Params();
  ApplyRestoredWindowIdentity(
      {{kSessionWindowRoleKey, kSessionWindowRoleFavoritesValue}}, favorites);
  EXPECT_EQ(favorites.tangent_internal_browser_role,
            static_cast<int32_t>(InternalBrowserRole::kFavoritesHost));
  EXPECT_TRUE(favorites.tangent_space_id.empty());

  const ExtraData others[] = {
      {},
      {{kSessionWindowViewportSpaceKey, kSpaceId}},
      {{kSessionWindowRoleKey, kSessionWindowRoleSpaceValue}},
  };
  for (const ExtraData& extra_data : others) {
    BrowserWindowCreateParams params = Params();
    ApplyRestoredWindowIdentity(extra_data, params);
    EXPECT_EQ(params.tangent_internal_browser_role,
              static_cast<int32_t>(InternalBrowserRole::kNone));
    EXPECT_TRUE(params.tangent_space_id.empty());
  }
}

}  // namespace
}  // namespace tangent
