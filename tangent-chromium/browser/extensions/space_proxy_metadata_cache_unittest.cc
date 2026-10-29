// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/space_proxy_metadata_cache.h"

#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

ProxyMetadata Metadata(int x) {
  ProxyMetadata metadata;
  metadata.bounds = gfx::Rect(x, 0, 800, 600);
  metadata.state = "normal";
  return metadata;
}

// The cache keeps no entry for a deleted space.
TEST(ExtensionProxyMetadataCacheTest, RecordDropsSpacesThatLeftTheCatalog) {
  SpaceProxyMetadataCache cache;
  cache.Record("a", Metadata(1), {"a"});
  cache.Record("b", Metadata(2), {"a", "b"});
  ASSERT_EQ(cache.size(), 2u);

  // "a" was deleted; the next write by any space forgets it.
  cache.Record("b", Metadata(3), {"b"});
  EXPECT_EQ(cache.size(), 1u);
  EXPECT_EQ(cache.Find("a"), nullptr);
  ASSERT_NE(cache.Find("b"), nullptr);
  EXPECT_EQ(*cache.Find("b"), Metadata(3));
}

TEST(ExtensionProxyMetadataCacheTest, RecordKeepsTheReportingSpace) {
  SpaceProxyMetadataCache cache;
  cache.Record("a", Metadata(1), {});
  ASSERT_NE(cache.Find("a"), nullptr);
  EXPECT_EQ(*cache.Find("a"), Metadata(1));
}

TEST(ExtensionProxyMetadataCacheTest, BackgroundSpacesKeepTheirLastBounds) {
  SpaceProxyMetadataCache cache;
  cache.Record("a", Metadata(1), {"a", "b"});
  cache.Record("b", Metadata(2), {"a", "b"});
  ASSERT_NE(cache.Find("a"), nullptr);
  EXPECT_EQ(*cache.Find("a"), Metadata(1));
}

}  // namespace
}  // namespace tangent
