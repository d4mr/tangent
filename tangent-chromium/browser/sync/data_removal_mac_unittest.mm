// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/sync/data_removal_mac.h"

#import <Foundation/Foundation.h>
#include <sys/stat.h>
#include <unistd.h>

#include <set>
#include <string>

#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/json/json_reader.h"
#include "base/strings/sys_string_conversions.h"
#include "base/uuid.h"
#include "chrome/common/chrome_paths_internal.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::data_removal {
namespace {

constexpr char kHome[] = "5a000000-0000-4000-8000-000000000001";
constexpr char kOld[] = "5a000000-0000-4000-8000-000000000002";
constexpr char kStore[] = "5b000000-0000-4000-8000-000000000001";
constexpr char kOldStore[] = "5b000000-0000-4000-8000-000000000002";
constexpr char kSecret[] = "nobody may read this";

class DataRemovalTest : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_TRUE(temp_.CreateUniqueTempDir());
    folder_ = temp_.GetPath().Append("Tangent");
    outside_ = temp_.GetPath().Append("outside");
    cache_ = temp_.GetPath().Append("cache");
    elsewhere_.paths = {cache_, temp_.GetPath().Append("never there")};
    Fill();
  }

  static void Put(const base::FilePath& path, const std::string& text) {
    ASSERT_TRUE(base::CreateDirectory(path.DirName()));
    ASSERT_TRUE(base::WriteFile(path, text));
  }

  void Fill() {
    for (const char* name :
         {"Login Data", "Network/Cookies", "Extensions/abc/1.0/a.js",
          "Sync Extension Settings/abc/000003.log"}) {
      Put(folder_.Append(kHome).Append(name), kSecret);
    }
    Put(folder_.Append("Tangent Sync/0011.sqlite"), kSecret);
    Put(folder_.Append("Tangent Sync/0011.sqlite-wal"), kSecret);
    Put(folder_.Append("TangentSpaces.json"), kSecret);
    Put(folder_.Append(".hidden"), kSecret);
    Put(folder_.Append("Crashpad/settings.dat"), kSecret);
    Put(folder_.Append("Crashpad/completed/one.dmp"), kSecret);
    Put(folder_.Append("SingletonCookie"), "1");
    Put(folder_.Append("Local State"),
        std::string(R"({"profile":{"name":")") + kSecret +
            R"("},"tangent":{"webkit_data_stores":{")" + kHome +
            R"(":{"uuid":")" + kStore + R"(","state":"active"},")" + kOld +
            R"(":{"uuid":")" + kOldStore +
            R"(","state":"deleting"},"x":{"uuid":")" + kSecret + R"("}}}})");
    Put(cache_.Append(kHome).Append("Cache/data_1"), kSecret);
    Put(outside_.Append("mine.txt"), kSecret);
    for (const char* name : {"link", "Crashpad/completed/link"}) {
      ASSERT_TRUE(base::DeleteFile(folder_.Append(name)));
      ASSERT_TRUE(base::CreateSymbolicLink(outside_, folder_.Append(name)));
    }
  }

  // What's in the data folder and the caches, by its path in them.
  std::set<std::string> Files() {
    std::set<std::string> files;
    for (const auto& root : {folder_, cache_}) {
      base::FileEnumerator all(
          root, true,
          base::FileEnumerator::FILES | base::FileEnumerator::SHOW_SYM_LINKS);
      for (auto path = all.Next(); !path.empty(); path = all.Next()) {
        std::string text;
        base::ReadFileToString(path, &text);
        EXPECT_EQ(text.find(kSecret), std::string::npos) << path;
        base::FilePath name;
        EXPECT_TRUE(temp_.GetPath().AppendRelativePath(path, &name));
        files.insert(name.value());
      }
    }
    return files;
  }

  void ExpectRemoved() {
    EXPECT_EQ(Files(), (std::set<std::string>{"Tangent/Local State",
                                              "Tangent/SingletonCookie"}));
    // The crash handler of this start goes on using its folders.
    EXPECT_TRUE(base::DirectoryExists(folder_.Append("Crashpad/completed")));
    // WebKit's stores are still to be removed, the ones from before as well.
    std::string text;
    EXPECT_TRUE(base::ReadFileToString(folder_.Append("Local State"), &text));
    const auto state = base::JSONReader::ReadDict(text, base::JSON_PARSE_RFC);
    ASSERT_TRUE(state);
    EXPECT_EQ(state->size(), 1u);
    const auto* table = state->FindDictByDottedPath(
        webkit::kWebKitDataStoresPref);
    ASSERT_TRUE(table);
    EXPECT_EQ(webkit::DataStoresPendingDeletion(*table),
              (std::vector<std::pair<std::string, base::Uuid>>{
                  {kHome, base::Uuid::ParseLowercase(kStore)},
                  {kOld, base::Uuid::ParseLowercase(kOldStore)}}));
    EXPECT_EQ(Read(folder_), Request::kNone);
    // Links go, not what they lead to.
    EXPECT_TRUE(base::PathExists(outside_.Append("mine.txt")));
  }

  base::ScopedTempDir temp_;
  base::FilePath folder_;
  base::FilePath outside_;
  base::FilePath cache_;
  Elsewhere elsewhere_;
};

TEST_F(DataRemovalTest, RemovesEverythingOnce) {
  ASSERT_TRUE(Write(folder_, Request::kConfirmed));
  ASSERT_TRUE(Write(folder_, Request::kSignedOut));
  EXPECT_EQ(Read(folder_), Request::kSignedOut);
  EXPECT_TRUE(Finish(folder_, elsewhere_));
  ExpectRemoved();
  // What comes later is new, so it stays.
  Put(folder_.Append(kHome).Append("Login Data"), "new");
  EXPECT_TRUE(Finish(folder_, elsewhere_));
  EXPECT_TRUE(base::PathExists(folder_.Append(kHome).Append("Login Data")));
}

TEST_F(DataRemovalTest, NeedsASignedOutRequest) {
  // Never asked, still signing out, taken back, and broken.
  const auto keeps = [&] {
    EXPECT_TRUE(Finish(folder_, elsewhere_));
    return base::PathExists(folder_.Append(kHome).Append("Login Data")) &&
           base::PathExists(cache_) &&
           base::PathExists(folder_.Append("Crashpad/completed/one.dmp"));
  };
  EXPECT_TRUE(keeps());
  ASSERT_TRUE(Write(folder_, Request::kConfirmed));
  EXPECT_EQ(Read(folder_), Request::kConfirmed);
  EXPECT_TRUE(keeps());
  EXPECT_EQ(Read(folder_), Request::kConfirmed);
  ASSERT_TRUE(Write(folder_, Request::kNone));
  EXPECT_EQ(Read(folder_), Request::kNone);
  EXPECT_TRUE(keeps());
  for (const char* text : {"", "signed", "signed out", "signed out\n\n",
                           "Signed out\n", "confirmed\nsigned out\n"}) {
    Put(folder_.Append("Tangent Removal"), text);
    EXPECT_EQ(Read(folder_), Request::kNone) << text;
    EXPECT_TRUE(keeps()) << text;
  }
}

// Ended at any moment, the next start has the same request and goes on.
TEST_F(DataRemovalTest, GoesOnAfterBeingInterrupted) {
  ASSERT_TRUE(Write(folder_, Request::kSignedOut));
  const std::vector<std::string> steps = {
      std::string(kHome) + "/Login Data", kHome, "Tangent Sync",
      "TangentSpaces.json", "Crashpad/completed/one.dmp"};
  for (size_t done = 0; done <= steps.size(); ++done) {
    Fill();
    ASSERT_TRUE(Write(folder_, Request::kSignedOut));
    for (size_t i = 0; i < done; ++i) {
      ASSERT_TRUE(base::DeletePathRecursively(folder_.Append(steps[i])));
    }
    EXPECT_TRUE(Finish(folder_, elsewhere_)) << done;
    ExpectRemoved();
  }
  // Ended right before the request itself went.
  ASSERT_TRUE(Write(folder_, Request::kSignedOut));
  EXPECT_TRUE(Finish(folder_, elsewhere_));
  ExpectRemoved();
}

TEST_F(DataRemovalTest, KeepsTheRequestWhileSomethingIsLeft) {
  ASSERT_TRUE(Write(folder_, Request::kSignedOut));
  const auto locked = folder_.Append(kHome).Append("Network");
  ASSERT_EQ(chmod(locked.value().c_str(), 0500), 0);
  EXPECT_FALSE(Finish(folder_, elsewhere_));
  EXPECT_EQ(Read(folder_), Request::kSignedOut);
  ASSERT_EQ(chmod(locked.value().c_str(), 0700), 0);
  EXPECT_TRUE(Finish(folder_, elsewhere_));
  ExpectRemoved();

  // A folder that can't be listed isn't an empty one.
  Fill();
  ASSERT_TRUE(Write(folder_, Request::kSignedOut));
  ASSERT_EQ(chmod(folder_.value().c_str(), 0300), 0);
  EXPECT_FALSE(Finish(folder_, elsewhere_));
  ASSERT_EQ(chmod(folder_.value().c_str(), 0700), 0);
  EXPECT_EQ(Read(folder_), Request::kSignedOut);
}

TEST_F(DataRemovalTest, LeavesNoLocalStateWithoutStores) {
  for (const char* text : {"{}", "not json", R"({"tangent":[]})"}) {
    Put(folder_.Append("Local State"), text);
    ASSERT_TRUE(Write(folder_, Request::kSignedOut));
    EXPECT_TRUE(Finish(folder_, elsewhere_));
    EXPECT_FALSE(base::PathExists(folder_.Append("Local State"))) << text;
  }
}

TEST_F(DataRemovalTest, NeverTakesAFolderWithSomeonesOtherFiles) {
  const auto home = base::GetHomeDir();
  EXPECT_FALSE(Write(home, Request::kConfirmed));
  EXPECT_FALSE(Write(home.DirName(), Request::kSignedOut));
  EXPECT_FALSE(Write(base::FilePath("/"), Request::kConfirmed));
  for (const char* name : {"Documents", "Desktop", "Downloads", "Library",
                           "Library/Application Support", "Library/Caches"}) {
    EXPECT_FALSE(Write(home.Append(name), Request::kConfirmed)) << name;
    EXPECT_FALSE(base::PathExists(home.Append(name).Append("Tangent Removal")));
  }
  EXPECT_FALSE(Write(folder_.Append("missing"), Request::kConfirmed));
  const auto link = temp_.GetPath().Append("to home");
  ASSERT_TRUE(base::CreateSymbolicLink(home, link));
  EXPECT_FALSE(Write(link, Request::kConfirmed));
  EXPECT_FALSE(base::PathExists(home.Append("Tangent Removal")));
}

TEST_F(DataRemovalTest, TakesWhatIsSharedOnlyWithTheUsualFolder) {
  base::FilePath usual;
  ASSERT_TRUE(chrome::GetDefaultUserDataDirectory(&usual));
  const auto mine = ElsewhereFor(usual);
  EXPECT_EQ(mine.paths.size(), 3u);
  EXPECT_NE(mine.paths[0], usual);
  const auto other = ElsewhereFor(folder_);
  EXPECT_TRUE(other.paths.empty());
  EXPECT_TRUE(other.preferences.empty());
}

TEST_F(DataRemovalTest, ForgetsPreferences) {
  const std::string domain =
      "place.tangent.test." +
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  NSString* name = base::SysUTF8ToNSString(domain);
  NSUserDefaults* defaults = NSUserDefaults.standardUserDefaults;
  [defaults setPersistentDomain:@{@"folder" : @"secret"} forName:name];
  ASSERT_EQ([defaults persistentDomainForName:name].count, 1u);
  ASSERT_TRUE(Write(folder_, Request::kSignedOut));
  elsewhere_.preferences = domain;
  EXPECT_TRUE(Finish(folder_, elsewhere_));
  EXPECT_EQ([defaults persistentDomainForName:name].count, 0u);
}

}  // namespace
}  // namespace tangent::data_removal
