// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/bundled_extensions.h"

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

TEST(BundledExtensionsTest, ParsesValidBundledComponentDirectory) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());

  const base::FilePath ext_dir = temp_dir.GetPath().AppendASCII("ublock-origin");
  ASSERT_TRUE(base::CreateDirectory(ext_dir));
  ASSERT_TRUE(base::WriteFile(ext_dir.AppendASCII("manifest.json"),
                              R"({"manifest_version":2,"version":"1.77.4"})"));
  ASSERT_TRUE(base::WriteFile(
      temp_dir.GetPath().AppendASCII("manifest.json"),
      R"({
        "extensions": [
          {
            "id": "fkgkibajhfbepljeaefdnfnegdcjomkh",
            "name": "uBlock Origin",
            "version": "1.77.4",
            "dir": "ublock-origin"
          }
        ]
      })"));

  auto found = FindBundledUBlockOriginInDir(temp_dir.GetPath());
  ASSERT_TRUE(found.has_value());
  EXPECT_EQ(found->id, kUBlockOriginExtensionId);
  EXPECT_EQ(found->version, "1.77.4");
  EXPECT_EQ(found->extension_dir, ext_dir);
}

TEST(BundledExtensionsTest, RejectsTraversalAndMissingManifestEntries) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());

  ASSERT_TRUE(base::WriteFile(
      temp_dir.GetPath().AppendASCII("manifest.json"),
      R"({
        "extensions": [
          {
            "id": "fkgkibajhfbepljeaefdnfnegdcjomkh",
            "version": "1.77.4",
            "dir": "../escape"
          },
          {
            "id": "not-a-valid-extension-id",
            "version": "1.77.4",
            "dir": "ublock-origin"
          },
          {
            "id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "version": "1.0.0",
            "dir": "missing-dir"
          }
        ]
      })"));

  EXPECT_FALSE(FindBundledUBlockOriginInDir(temp_dir.GetPath()).has_value());
}

}  // namespace
}  // namespace tangent
