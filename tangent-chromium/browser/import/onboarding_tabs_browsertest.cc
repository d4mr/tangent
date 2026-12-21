// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/onboarding_tabs.h"

#include <compression.h>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/numerics/byte_conversions.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "base/threading/thread_restrictions.h"
#include "components/sessions/core/command_storage_backend.h"
#include "components/sessions/core/session_service_commands.h"
#include "content/public/test/browser_test.h"
#include "sql/database.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/test/tangent_browser_test_base.h"

namespace tangent::onboarding {
namespace {
using TangentImportPreviewTest = TangentBrowserTestBase;

std::string Contents(const base::FilePath& path) {
  std::string bytes;
  EXPECT_TRUE(base::ReadFileToString(path, &bytes));
  return bytes;
}

constexpr char kBookmarks[] = R"({"roots":{"other":{"children":[
 {"type":"url","name":"Saved","url":"https://saved.test/"}
]}}})";

IN_PROC_BROWSER_TEST_F(TangentImportPreviewTest, CurrentSessionOnPrivateCopy) {
  base::ScopedAllowBlockingForTesting allow;
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  auto profile = dir.GetPath();
  auto writer = base::MakeRefCounted<sessions::CommandStorageBackend>(
      base::SingleThreadTaskRunner::GetCurrentDefault(), profile,
      sessions::CommandStorageManager::SessionType::kSessionRestore, nullptr);
  std::vector<std::unique_ptr<sessions::SessionCommand>> commands;
  auto window = SessionID::NewUnique();
  auto group = tab_groups::TabGroupId::GenerateNew();
  tab_groups::TabGroupVisualData style;
  style.SetTitle(u"Research");
  commands.push_back(sessions::CreateSetWindowTypeCommand(
      window, sessions::SessionWindow::TYPE_NORMAL));
  commands.push_back(
      sessions::CreateTabGroupMetadataUpdateCommand(group, &style));
  for (int i = 0; i < 2002; ++i) {
    auto tab = SessionID::NewUnique();
    commands.push_back(sessions::CreateSetTabWindowCommand(window, tab));
    commands.push_back(sessions::CreateSetTabIndexInWindowCommand(tab, i));
    sessions::SerializedNavigationEntry nav;
    nav.set_index(0);
    nav.set_virtual_url(GURL("https://tab.test/" + base::NumberToString(i)));
    commands.push_back(sessions::CreateUpdateTabNavigationCommand(tab, nav));
    if (i == 0)
      commands.push_back(sessions::CreatePinnedStateCommand(tab, true));
    if (i == 1)
      commands.push_back(sessions::CreateTabGroupCommand(tab, group));
    if (i == 2)
      commands.push_back(sessions::CreateTabClosedCommand(tab));
  }
  writer->AppendCommands(std::move(commands), true, base::DoNothing());
  const auto live = writer->current_path_for_testing();
  ASSERT_FALSE(live.empty());
  const auto original = Contents(live);
  const auto stale = live.DirName().Append("Session_1");
  ASSERT_TRUE(base::WriteFile(stale, "keep me"));
  ASSERT_TRUE(base::WriteFile(profile.Append("AccountBookmarks"), kBookmarks));
  for (auto* browser_name : {"Chrome", "Brave", "Edge", "Vivaldi"}) {
    SCOPED_TRACE(browser_name);
    auto preview = ReadBrowserPreview({browser_name, "Work", profile});
    ASSERT_TRUE(preview.warning.empty()) << preview.warning;
    ASSERT_EQ(preview.collections.size(), 3u);
    EXPECT_EQ(preview.collections[0].name, "Account bookmarks");
    auto& pinned = preview.collections[1];
    EXPECT_EQ(pinned.name, "Pinned tabs");
    ASSERT_EQ(pinned.entries.size(), 1u);
    EXPECT_EQ(pinned.entries.front().url, GURL("https://tab.test/0"));
    auto& open = preview.collections[2];
    EXPECT_EQ(open.name, "Open tabs");
    ASSERT_EQ(open.entries.size(), 2000u);
    ASSERT_EQ(open.entries.front().path.size(), 1u);
    EXPECT_EQ(open.entries.front().path.front(), u"Research");
    EXPECT_EQ(open.entries[1].url, GURL("https://tab.test/3"));
    EXPECT_TRUE(Contents(live) == original);
    EXPECT_EQ(Contents(stale), "keep me");
  }
  auto encrypted = profile.Append("Sessions_Encrypted");
  ASSERT_TRUE(base::CreateDirectory(encrypted));
  ASSERT_TRUE(base::WriteFile(encrypted.Append(live.BaseName()), "protected"));
  auto preview = ReadBrowserPreview({"Chrome", "Work", profile});
  EXPECT_EQ(preview.collections.size(), 1u);
  EXPECT_TRUE(preview.warning.contains("protects"));
  EXPECT_TRUE(Contents(live) == original);
}

std::string Compressed(std::string_view json) {
  std::string result("mozLz40\0", 8);
  auto length = base::U32ToLittleEndian(static_cast<uint32_t>(json.size()));
  result.append(reinterpret_cast<const char*>(length.data()), length.size());
  std::string block(json.size() + 128, '\0');
  auto size = compression_encode_buffer(
      reinterpret_cast<uint8_t*>(block.data()), block.size(),
      reinterpret_cast<const uint8_t*>(json.data()), json.size(), nullptr,
      COMPRESSION_LZ4_RAW);
  EXPECT_GT(size, 0u);
  return result + block.substr(0, size);
}

IN_PROC_BROWSER_TEST_F(TangentImportPreviewTest, RunningGeckoAndZenWorkspace) {
  base::ScopedAllowBlockingForTesting allow;
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  auto profile = dir.GetPath();
  auto places = profile.Append("places.sqlite");
  sql::Database db(sql::DatabaseOptions(), sql::Database::Tag{"Test"});
  ASSERT_TRUE(db.Open(places));
  ASSERT_TRUE(db.Execute(
      "CREATE TABLE moz_bookmarks(id,parent,type,title,guid,fk,position)"));
  ASSERT_TRUE(db.Execute("CREATE TABLE moz_places(id,url,title)"));
  ASSERT_TRUE(db.Execute(
      "INSERT INTO moz_places VALUES(1,'https://saved.test/','Saved')"));
  ASSERT_TRUE(
      db.Execute("INSERT INTO moz_bookmarks "
                 "VALUES(1,0,2,'','root________',0,0),(2,1,1,'Saved','',1,1)"));
  ASSERT_TRUE(db.Execute("BEGIN EXCLUSIVE"));
  const auto original = Contents(places);
  auto backups = profile.Append("sessionstore-backups");
  ASSERT_TRUE(base::CreateDirectory(backups));
  auto recovery = backups.Append("recovery.jsonlz4");
  auto data = Compressed(R"({"windows":[{"isPrivate":true,"tabs":[
    {"entries":[{"url":"https://private.test/"}]}]},
    {"groups":[{"id":"g","name":"Plans"}],"tabs":[
    {"pinned":true,"entries":[{"url":"https://pin.test/"}]},
    {"groupId":"g","index":1,"entries":[{"url":"https://current.test/"},
       {"url":"https://future.test/"}]},
    {"entries":[{"url":"about:config"}]}]}]})");
  ASSERT_TRUE(base::WriteFile(recovery, data));
  auto preview = ReadBrowserPreview({"Firefox", "Work", profile});
  ASSERT_TRUE(preview.warning.empty()) << preview.warning;
  ASSERT_EQ(preview.collections.size(), 3u);
  EXPECT_EQ(preview.collections[0].name, "Bookmarks");
  EXPECT_EQ(preview.collections[1].name, "Pinned tabs");
  auto& open = preview.collections[2].entries;
  ASSERT_EQ(open.size(), 1u);
  EXPECT_EQ(open.front().url, GURL("https://current.test/"));
  ASSERT_EQ(open.front().path.size(), 1u);
  EXPECT_EQ(open.front().path.front(), u"Plans");
  EXPECT_TRUE(Contents(recovery) == data);
  auto sidebar = profile.Append("zen-sessions.jsonlz4");
  auto zen = Compressed(R"({"spaces":[{"uuid":"w","name":"Studio"}],"tabs":[
    {"zenWorkspace":"w","entries":[{"url":"https://work.test/"}]},
    {"zenEssential":true,"pinned":true,"entries":[{"url":"https://mail.test/"}]}]})");
  ASSERT_TRUE(base::WriteFile(sidebar, zen));
  auto other = ReadBrowserPreview({"Zen", "Work", profile});
  ASSERT_EQ(other.collections.size(), 3u);
  EXPECT_EQ(other.collections[0].name, "Studio");
  EXPECT_TRUE(other.collections[0].style);
  ASSERT_EQ(other.collections[0].entries.size(), 1u);
  EXPECT_EQ(other.collections[0].entries.front().path,
            std::vector<std::u16string>{u"Open tabs"});
  EXPECT_TRUE(other.collections[2].favorite_tiles);
  EXPECT_TRUE(Contents(sidebar) == zen);
  ASSERT_TRUE(base::WriteFile(sidebar, "unknown format"));
  auto broken = ReadBrowserPreview({"Zen", "Work", profile});
  EXPECT_FALSE(broken.warning.empty());
  ASSERT_EQ(broken.collections.size(), 1u);
  EXPECT_EQ(broken.collections.front().name, "Bookmarks");
  EXPECT_TRUE(Contents(places) == original);
  ASSERT_TRUE(db.Execute("ROLLBACK"));
}

IN_PROC_BROWSER_TEST_F(TangentImportPreviewTest, DiaAndArcKeepTheirOwnSources) {
  base::ScopedAllowBlockingForTesting allow;
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  auto profile = dir.GetPath().Append("User Data").Append("Default");
  ASSERT_TRUE(base::CreateDirectory(profile));
  ASSERT_TRUE(base::WriteFile(profile.Append("Bookmarks"), kBookmarks));
  ASSERT_TRUE(base::WriteFile(
      dir.GetPath().Append("StorableSidebar.json"),
      R"({"sidebar":{"containers":[{"spaces":[{"id":"one","title":"Reading",
      "profile":{"default":true},"containerIDs":["pinned","p"]}],
      "items":[{"id":"t","parentID":"p","data":{"tab":{"savedURL":"https://read.test/"}}}]}]}})"));
  auto dia = ReadBrowserPreview({"Dia", "Default", profile});
  EXPECT_TRUE(dia.warning.contains("pins"));
  ASSERT_EQ(dia.collections.size(), 1u);
  EXPECT_EQ(dia.collections.front().name, "Bookmarks");
  auto arc = ReadBrowserPreview({"Arc", "Default", profile});
  ASSERT_EQ(arc.collections.size(), 2u);
  EXPECT_EQ(arc.collections.front().name, "Reading");
  EXPECT_EQ(arc.collections.front().entries.size(), 1u);
  EXPECT_EQ(Contents(profile.Append("Bookmarks")), kBookmarks);
}
}  // namespace
}  // namespace tangent::onboarding
