// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/extensions/bundled_extensions.h"

#include <string>

#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "chrome/browser/extensions/external_provider_impl.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

TEST(BundledExtensionsTest, LoadsValidManifestAndRejectsUnsafeEntries) {
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath dir = temp_dir.GetPath();

  const std::string crx_name = std::string(kUBlockOriginExtensionId) + ".crx";
  ASSERT_TRUE(base::WriteFile(dir.AppendASCII(crx_name), "Cr24fake"));

  const std::string manifest = R"JSON({
    "extensions": [
      {
        "id": "fkgkibajhfbepljeaefdnfnegdcjomkh",
        "name": "uBlock Origin",
        "version": "1.77.4",
        "crx": "fkgkibajhfbepljeaefdnfnegdcjomkh.crx"
      },
      {
        "id": "not-a-valid-id",
        "version": "1.0.0",
        "crx": "fkgkibajhfbepljeaefdnfnegdcjomkh.crx"
      },
      {
        "id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "version": "1.0.0",
        "crx": "../escape.crx"
      },
      {
        "id": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "version": "1.0.0",
        "crx": "missing.crx"
      }
    ]
  })JSON";
  ASSERT_TRUE(base::WriteFile(dir.AppendASCII("manifest.json"), manifest));

  base::DictValue prefs = LoadBundledExtensionsPrefsFromDir(dir);
  EXPECT_EQ(prefs.size(), 1u);

  const base::DictValue* ubo = prefs.FindDict(kUBlockOriginExtensionId);
  ASSERT_NE(ubo, nullptr);
  const std::string* crx_path =
      ubo->FindString(extensions::ExternalProviderImpl::kExternalCrx);
  const std::string* version =
      ubo->FindString(extensions::ExternalProviderImpl::kExternalVersion);
  ASSERT_NE(crx_path, nullptr);
  ASSERT_NE(version, nullptr);
  EXPECT_EQ(*version, "1.77.4");
  EXPECT_EQ(base::FilePath::FromUTF8Unsafe(*crx_path),
            dir.AppendASCII(crx_name));

  auto found = FindBundledUBlockOriginInDir(dir);
  ASSERT_TRUE(found.has_value());
  EXPECT_EQ(found->id, kUBlockOriginExtensionId);
  EXPECT_EQ(found->version, "1.77.4");
}

TEST(BundledExtensionsTest, MissingDirectoryReturnsEmptyPrefs) {
  base::DictValue prefs = LoadBundledExtensionsPrefsFromDir(base::FilePath());
  EXPECT_TRUE(prefs.empty());
  EXPECT_FALSE(FindBundledUBlockOriginInDir(base::FilePath()).has_value());
}

}  // namespace
}  // namespace tangent
