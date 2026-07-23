// Copyright 2026 The Tangent Authors

#include "tangent/browser/spaces/space_registry.h"

#include <string>

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

TEST(SpaceRegistryTest, DuplicateIdDiscardsCatalogWholesale) {
  const std::string duplicate_catalog = R"json({
    "active_space": "11111111-1111-4111-8111-111111111111",
    "spaces": [
      {
        "id": "11111111-1111-4111-8111-111111111111",
        "name": "One",
        "icon": "",
        "profile": "Default"
      },
      {
        "id": "11111111-1111-4111-8111-111111111111",
        "name": "Duplicate",
        "icon": "",
        "profile": "Profile 1"
      }
    ]
  })json";
  bool valid = true;
  SpaceRegistry::LoadedCatalog parsed =
      SpaceRegistry::ParseCatalogForTesting(duplicate_catalog, &valid);
  EXPECT_FALSE(valid);
  EXPECT_TRUE(parsed.spaces.empty());
  EXPECT_TRUE(parsed.startup_active_space_id.empty());
}

TEST(SpaceRegistryTest, EmptyProfileDiscardsCatalogWholesale) {
  const std::string empty_profile_catalog = R"json({
    "spaces": [{
      "id": "22222222-2222-4222-8222-222222222222",
      "name": "Invalid",
      "profile": ""
    }]
  })json";
  bool valid = true;
  SpaceRegistry::LoadedCatalog parsed =
      SpaceRegistry::ParseCatalogForTesting(empty_profile_catalog, &valid);
  EXPECT_FALSE(valid);
  EXPECT_TRUE(parsed.spaces.empty());
}

}  // namespace
}  // namespace tangent
