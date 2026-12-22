// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/onboarding_tabs.h"

#include <map>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/pickle.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "base/threading/thread_restrictions.h"
#include "base/timer/elapsed_timer.h"
#include "components/sessions/core/command_storage_backend.h"
#include "components/sessions/core/session_command.h"
#include "components/sessions/core/session_service_commands.h"
#include "content/public/test/browser_test.h"
#include "sql/database.h"
#include "tangent/browser/import/chromium_secrets.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/import/test_profile.h"
#include "tangent/browser/test/tangent_browser_test_base.h"

namespace tangent::onboarding {
namespace {
using import_test::Contents;
using import_test::MozLz4;
using import_test::ReadBrowserPreview;
using import_test::ReadProtected;
using import_test::Tab;
using Path = std::vector<std::u16string>;

class TangentImportTabsTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    ASSERT_TRUE(dir_.CreateUniqueTempDir());
    profile_ = dir_.GetPath().Append("Profile 2");
    ASSERT_TRUE(base::CreateDirectory(profile_));
  }
  void TearDownOnMainThread() override {
    // Whatever a test read, no private copy outlives it.
    EXPECT_TRUE(base::IsDirectoryEmpty(ImportCopiesDir()) ||
                !base::PathExists(ImportCopiesDir()));
    TangentBrowserTestBase::TearDownOnMainThread();
  }
  Source From(std::string browser, std::string name = "Work") const {
    return {std::move(browser), std::move(name), profile_};
  }
  static SafeStorageKey Key(
      std::string_view password = import_test::kSafeStoragePassword) {
    return std::move(*SafeStorageKey::FromPassword(password));
  }
  void Write(std::string_view name, std::string_view bytes) {
    const auto path = profile_.Append(name);
    ASSERT_TRUE(base::CreateDirectory(path.DirName()));
    ASSERT_TRUE(base::WriteFile(path, bytes));
  }

  base::ScopedAllowBlockingForTesting allow_;
  base::ScopedTempDir dir_;
  base::FilePath profile_;
};

// One line per link, so a failure shows the whole layout.
std::string Layout(const Collection& collection) {
  std::string out;
  for (const auto& entry : collection.entries) {
    for (const auto& folder : entry.path)
      out += base::UTF16ToUTF8(folder) + "/";
    out += base::UTF16ToUTF8(entry.title) + " " + entry.url.spec() + "\n";
  }
  return out;
}

const std::vector<Tab>& Tabs() {
  static const base::NoDestructor<std::vector<Tab>> tabs({
      {"https://pin.test/", u"Pin", true},
      {"https://paper.test/", u"Paper", false, u"Research"},
      {"https://loose.test/", u"Loose"},
      {"https://closed.test/", u"Closed", false, u"", true},
      {"chrome://settings/", u"Settings"},
      {"file:///etc/hosts", u"File"},
      {"https://user:secret@login.test/", u"Credentials"},
      {"https://note.test/", u"Note", false, u"Research"},
  });
  return *tabs;
}
constexpr char kTabsLayout[] =
    "Pin https://pin.test/\n"
    "Research/Paper https://paper.test/\n"
    "Open tabs/Loose https://loose.test/\n"
    "Research/Note https://note.test/\n";

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, PlainSessionOfEveryBrowser) {
  const auto file = import_test::WriteSession(profile_, Tabs(), false);
  // The browser is running and has written half of its next command.
  ASSERT_TRUE(base::AppendToFile(file, std::string_view("\x40\x00\x06", 3)));
  const auto before = Contents(profile_);
  for (const char* browser : {"Chrome", "Brave", "Edge", "Helium"}) {
    SCOPED_TRACE(browser);
    const auto preview = ReadBrowserPreview(From(browser));
    EXPECT_EQ(preview.warning, "");
    ASSERT_EQ(preview.collections.size(), 1u);
    EXPECT_EQ(preview.collections[0].name, "Work");
    EXPECT_TRUE(preview.collections[0].style);
    EXPECT_EQ(Layout(preview.collections[0]), kTabsLayout);
  }
  // A folder name is no name for a space.
  EXPECT_EQ(ReadBrowserPreview(From("Chrome", "Default")).collections[0].name,
            "Chrome");
  EXPECT_EQ(Contents(profile_), before);
}

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, ProtectedSessionNeedsTheKey) {
  // What a browser leaves behind when it starts to encrypt its sessions.
  const auto old = import_test::WriteSession(
      profile_, {{"https://outdated.test/", u"Outdated"}}, false);
  const auto file = import_test::WriteSession(profile_, Tabs(), true);
  EXPECT_NE(old.DirName(), file.DirName());
  const auto before = Contents(profile_);
  const auto preview = ReadBrowserPreview(From("Chrome"));
  EXPECT_EQ(preview.warning, "");
  ASSERT_EQ(preview.collections.size(), 1u);
  EXPECT_EQ(preview.collections[0].locked, Protected::kTabs);
  EXPECT_TRUE(preview.collections[0].entries.empty());

  const auto opened =
      ReadProtected(From("Chrome"), Protected::kTabs, Key());
  EXPECT_EQ(opened.status, ProtectedStatus::kOk);
  ASSERT_EQ(opened.collections.size(), 1u);
  EXPECT_EQ(Layout(opened.collections[0]), kTabsLayout);

  const auto wrong =
      ReadProtected(From("Chrome"), Protected::kTabs, Key("another"));
  EXPECT_EQ(wrong.status, ProtectedStatus::kWrongKey);
  EXPECT_TRUE(wrong.collections.empty());
  EXPECT_EQ(Contents(profile_), before);

  // Damaged, the current session is missing. The outdated one stays out.
  std::string bytes;
  ASSERT_TRUE(base::ReadFileToString(file, &bytes));
  ASSERT_TRUE(base::WriteFile(file, bytes.substr(0, 9)));
  const auto damaged =
      ReadProtected(From("Chrome"), Protected::kTabs, Key());
  EXPECT_NE(damaged.status, ProtectedStatus::kOk);
  EXPECT_TRUE(damaged.collections.empty());
}

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, ThousandsOfTabs) {
  std::vector<Tab> tabs;
  for (int i = 0; i < 5000; ++i)
    tabs.push_back({"https://tab.test/" + base::NumberToString(i), u"Tab"});
  import_test::WriteSession(profile_, tabs, true);
  auto files = ReadProtectedFiles(From("Edge"), Protected::kTabs, Key());
  const base::ElapsedTimer timer;
  const auto opened = FinishProtected(From("Edge"), std::move(files));
  LOG(WARNING) << "main thread: " << timer.Elapsed();
  ASSERT_EQ(opened.collections.size(), 1u);
  EXPECT_EQ(opened.collections[0].entries.size(), tabs.size());
}

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, UnknownSessionsAreReported) {
  EXPECT_TRUE(ReadBrowserPreview(From("Chrome")).collections.empty());
  EXPECT_EQ(ReadBrowserPreview(From("Chrome")).warning, "");
  const auto file = import_test::WriteSession(profile_, Tabs(), false);
  std::string bytes;
  ASSERT_TRUE(base::ReadFileToString(file, &bytes));
  bytes[4] = 9;  // A version from the future.
  ASSERT_TRUE(base::WriteFile(file, bytes));
  auto preview = ReadBrowserPreview(From("Chrome"));
  EXPECT_TRUE(preview.collections.empty());
  EXPECT_EQ(preview.warning, "Chrome’s tabs couldn’t be read. ");
  ASSERT_TRUE(base::WriteFile(file, "not a session"));
  EXPECT_NE(ReadBrowserPreview(From("Chrome")).warning, "");
}

// Current Helium shows its pins in every window and remembers where each
// belongs. Older versions have pins like Chrome's, see PlainSession above.
IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, HeliumPinsAndContainers) {
  const std::vector<Tab> tabs = {
      // Moved on in the first window, still at home in the second.
      {.url = "https://mail.test/thread/7",
       .title = u"Thread",
       .pinned = true,
       .pin_id = "a",
       .pin_url = "https://mail.test/"},
      {.url = "https://docs.test/",
       .title = u"Docs",
       .pinned = true,
       .pin_id = "b",
       .pin_url = "https://docs.test/"},
      // Every tab has been here before, so this pin's title is known.
      {.url = "https://later.test/",
       .title = u"Later",
       .pinned = true,
       .pin_id = "c",
       .pin_url = "https://earlier.test/"},
      {"containers+1b2c:https://bank.test/a?b=c#d", u"Bank"},
      {.url = "https://mail.test/",
       .title = u"Mail",
       .pinned = true,
       .window = 1,
       .pin_id = "a",
       .pin_url = "https://mail.test/"},
      {.url = "https://docs.test/",
       .title = u"Docs",
       .pinned = true,
       .window = 1,
       .pin_id = "b",
       .pin_url = "https://docs.test/"},
      // Two pins may have one address. Neither is lost.
      {.url = "https://docs.test/",
       .title = u"Docs again",
       .pinned = true,
       .window = 1,
       .pin_id = "d",
       .pin_url = "https://docs.test/"},
      {.url = "https://loose.test/", .title = u"Loose", .window = 1},
      // No longer pinned. What's left of the pin doesn't count.
      {.url = "https://docs.test/free",
       .title = u"Free",
       .window = 1,
       .pin_id = "b",
       .pin_url = "https://docs.test/"},
  };
  constexpr char kLayout[] =
      "Mail https://mail.test/\n"
      "Docs https://docs.test/\n"
      "Earlier https://earlier.test/\n"
      "Open tabs/Bank https://bank.test/a?b=c#d\n"
      "Docs again https://docs.test/\n"
      "Open tabs/Loose https://loose.test/\n"
      "Open tabs/Free https://docs.test/free\n";
  import_test::WriteSession(profile_, tabs, false);
  const auto preview = ReadBrowserPreview(From("Helium"));
  EXPECT_EQ(preview.warning, "");
  ASSERT_EQ(preview.collections.size(), 1u);
  EXPECT_EQ(Layout(preview.collections[0]), kLayout);

  import_test::WriteSession(profile_, tabs, true);
  const auto opened = ReadProtected(From("Helium"), Protected::kTabs, Key());
  EXPECT_EQ(opened.status, ProtectedStatus::kOk);
  ASSERT_EQ(opened.collections.size(), 1u);
  EXPECT_EQ(Layout(opened.collections[0]), kLayout);
}

// Vivaldi numbers later commands differently and keeps stacks and workspaces
// in data of its own.
IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, VivaldiStacksAndWorkspaces) {
  using sessions::SessionCommand;
  std::vector<std::unique_ptr<SessionCommand>> commands;
  const auto window = SessionID::NewUnique();
  commands.push_back(sessions::CreateSetWindowTypeCommand(
      window, sessions::SessionWindow::TYPE_NORMAL));
  auto data = [&](int id, SessionID owner, std::string json) {
    base::Pickle pickle;
    pickle.WriteInt(owner.id());
    pickle.WriteString(json);
    commands.push_back(std::make_unique<SessionCommand>(id, pickle));
  };
  data(22, window, R"({"groupTitles":{"s1":"Trip"}})");
  int index = 0;
  auto tab = [&](std::string url, std::string json, bool pinned = false) {
    const auto id = SessionID::NewUnique();
    commands.push_back(sessions::CreateSetTabWindowCommand(window, id));
    commands.push_back(sessions::CreateSetTabIndexInWindowCommand(id, index++));
    sessions::SerializedNavigationEntry nav;
    nav.set_index(0);
    nav.set_virtual_url(GURL(url));
    nav.set_title(u"Page");
    commands.push_back(sessions::CreateUpdateTabNavigationCommand(id, nav));
    if (pinned)
      commands.push_back(sessions::CreatePinnedStateCommand(id, true));
    if (!json.empty())
      data(21, id, json);
    return id;
  };
  tab("https://pin.test/", "", true);
  tab("https://hotel.test/", R"({"group":"s1"})");
  tab("https://named.test/", R"({"group":"s2","fixedGroupTitle":"Named"})");
  tab("https://client.test/", R"({"workspaceId":1700000000001})");
  tab("https://other.test/", R"({"workspaceId":1700000000002,"group":"s3"})");
  // A Chromium group under Vivaldi's own numbers.
  const auto grouped = tab("https://group.test/", "");
  const auto group = tab_groups::TabGroupId::GenerateNew();
  tab_groups::TabGroupVisualData style;
  style.SetTitle(u"Group");
  auto renumber = [&](std::unique_ptr<SessionCommand> from, int id) {
    auto to = std::make_unique<SessionCommand>(
        id, static_cast<SessionCommand::size_type>(from->contents().size()));
    to->contents().copy_from(from->contents());
    commands.push_back(std::move(to));
  };
  auto metadata = sessions::CreateTabGroupMetadataUpdateCommand(group, &style);
  auto member = sessions::CreateTabGroupCommand(grouped, group);
  const std::map<int, int> ids = {{24, 26}, {25, 27}, {27, 29}};
  const int metadata_id = ids.at(metadata->id());
  const int member_id = ids.at(member->id());
  renumber(std::move(metadata), metadata_id);
  renumber(std::move(member), member_id);
  auto writer = base::MakeRefCounted<sessions::CommandStorageBackend>(
      base::SingleThreadTaskRunner::GetCurrentDefault(), profile_,
      sessions::CommandStorageManager::SessionType::kSessionRestore, nullptr);
  writer->AppendCommands(std::move(commands), true, base::DoNothing());
  Write("Preferences", R"({"vivaldi":{"workspaces":{"list":[
      {"id":1700000000001,"name":"Clients","emoji":"x"}]}}})");

  const auto preview = ReadBrowserPreview(From("Vivaldi"));
  EXPECT_EQ(preview.warning, "");
  ASSERT_EQ(preview.collections.size(), 2u);
  EXPECT_EQ(preview.collections[0].name, "Clients");
  // Tabs outside a workspace join the first one.
  EXPECT_EQ(Layout(preview.collections[0]),
            "Open tabs/Page https://client.test/\n"
            "Page https://pin.test/\n"
            "Trip/Page https://hotel.test/\n"
            "Named/Page https://named.test/\n"
            "Group/Page https://group.test/\n");
  EXPECT_EQ(preview.collections[1].name, "Workspace 2");
  EXPECT_EQ(Layout(preview.collections[1]),
            "Tab group/Page https://other.test/\n");
}

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, FirefoxWhileItRuns) {
  import_test::WriteGeckoStores(
      profile_, {{"https://saved.test/", u"Saved"}}, {});
  Write("sessionstore-backups/recovery.jsonlz4", MozLz4(R"({"windows":[
    {"isPrivate":true,"tabs":[{"entries":[{"url":"https://private.test/"}]}]},
    {"groups":[{"id":"g","name":"Plans"},{"id":"n"}],"tabs":[
      {"pinned":true,"entries":[{"url":"https://pin.test/","title":"Pin"}]},
      {"groupId":"g","index":1,"entries":[
        {"url":"https://now.test/","title":"Now"},
        {"url":"https://later.test/"}]},
      {"groupId":"n","entries":[{"url":"https://unnamed.test/","title":"U"}]},
      {"userContextId":2,"entries":[{"url":"https://box.test/","title":"Box"}]},
      {"entries":[{"url":"about:config"}]},{"entries":[]}]}],
    "_closedWindows":[{"tabs":[{"entries":[{"url":"https://gone.test/"}]}]}]
  })"));
  const auto before = Contents(profile_);
  import_test::DatabaseLock lock(profile_.Append("places.sqlite"));
  auto preview = ReadBrowserPreview(From("Firefox"));
  EXPECT_EQ(preview.warning, "");
  ASSERT_EQ(preview.collections.size(), 2u);
  EXPECT_EQ(Layout(preview.collections[0]),
            "Pin https://pin.test/\n"
            "Plans/Now https://now.test/\n"
            "Tab group/U https://unnamed.test/\n"
            "Open tabs/Box https://box.test/\n");
  EXPECT_EQ(preview.collections[1].name, "Bookmarks");
  EXPECT_EQ(Layout(preview.collections[1]), "Saved https://saved.test/\n");
  EXPECT_EQ(Contents(profile_), before);

  // A torn file is what the backup next to it is for.
  Write("sessionstore-backups/recovery.baklz4",
        MozLz4(R"({"windows":[{"tabs":[
          {"entries":[{"url":"https://backup.test/","title":"B"}]}]}]})"));
  Write("sessionstore-backups/recovery.jsonlz4", "mozLz40");
  preview = ReadBrowserPreview(From("Firefox"));
  EXPECT_EQ(Layout(preview.collections[0]),
            "Open tabs/B https://backup.test/\n");
  Write("sessionstore-backups/recovery.baklz4", "newer format");
  preview = ReadBrowserPreview(From("Firefox"));
  EXPECT_EQ(preview.warning, "Firefox’s tabs couldn’t be read. ");
  ASSERT_EQ(preview.collections.size(), 1u);
}

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, ZenSpacesFoldersAndEssentials) {
  const std::string sidebar = MozLz4(R"({
    "spaces":[
      {"uuid":"a","name":"Studio","icon":"🎨","theme":{"gradientColors":[
        {"c":[16,32,48]},{"c":"bad"}]}},
      {"uuid":"b","name":"Home"}],
    "folders":[{"id":"f","name":"Clients"},
      {"id":"sub","name":"Archive","parentId":"f"},
      {"id":"split","splitViewGroup":true,"parentId":"f"}],
    "groups":[{"id":"f","name":"Clients"},{"id":"g","name":"Reading"}],
    "tabs":[
      {"zenEssential":true,"pinned":true,
       "entries":[{"url":"https://mail.test/","title":"Mail"}]},
      {"zenWorkspace":"a","pinned":true,"zenStaticLabel":"Our board",
       "_zenPinnedInitialState":{"entry":{"url":"https://board.test/"}},
       "entries":[{"url":"https://elsewhere.test/","title":"Elsewhere"}]},
      {"zenWorkspace":"a","pinned":true,"groupId":"sub",
       "entries":[{"url":"https://old.test/","title":"Old"}]},
      {"zenWorkspace":"a","pinned":true,"groupId":"split",
       "entries":[{"url":"https://half.test/","title":"Half"}]},
      {"zenWorkspace":"a","pinned":true,"groupId":"f","zenIsEmpty":true,
       "entries":[{"url":"https://placeholder.test/"}]},
      {"zenWorkspace":"a","zenSyncId":"s1",
       "entries":[{"url":"https://open.test/","title":"Open"}]},
      {"zenWorkspace":"a","zenSyncId":"s1",
       "entries":[{"url":"https://open.test/","title":"Open"}]},
      {"zenWorkspace":"b","groupId":"g",
       "entries":[{"url":"https://read.test/","title":"Read"}]}]})");
  import_test::WriteGeckoStores(profile_, {}, {});
  Write("zen-sessions.jsonlz4", sidebar);
  // The browser's own session repeats the same tabs.
  Write("sessionstore.jsonlz4", MozLz4(R"({"windows":[{"tabs":[
      {"entries":[{"url":"https://twice.test/"}]}]}]})"));
  auto check = [&] {
    const auto preview = ReadBrowserPreview(From("Zen"));
    EXPECT_EQ(preview.warning, "");
    ASSERT_EQ(preview.collections.size(), 3u);
    const auto& studio = preview.collections[0];
    EXPECT_EQ(studio.name, "Studio");
    ASSERT_TRUE(studio.style);
    EXPECT_EQ(studio.style->icon, "🎨");
    EXPECT_EQ(studio.style->colors, std::vector<std::string>{"#102030"});
    EXPECT_EQ(Layout(studio),
              "Our board https://board.test/\n"
              "Clients/Archive/Old https://old.test/\n"
              "Clients/Half https://half.test/\n"
              "Open tabs/Open https://open.test/\n");
    EXPECT_EQ(preview.collections[1].name, "Home");
    EXPECT_EQ(Layout(preview.collections[1]),
              "Reading/Read https://read.test/\n");
    EXPECT_TRUE(preview.collections[2].favorite_tiles);
    EXPECT_EQ(Layout(preview.collections[2]), "Mail https://mail.test/\n");
  };
  check();
  // The newest dated backup, once the file itself is damaged.
  Write("zen-sessions-backup/zen-sessions-2026-01-01.jsonlz4",
        MozLz4(R"({"spaces":[{"uuid":"x","name":"Outdated"}]})"));
  Write("zen-sessions-backup/zen-sessions-2026-02-01.jsonlz4", sidebar);
  Write("zen-sessions.jsonlz4", "torn");
  check();
}

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, ZenBeforeItsOwnSessionFile) {
  import_test::WriteGeckoStores(profile_, {}, {});
  sql::Database db(sql::DatabaseOptions(), sql::Database::Tag{"Test"});
  ASSERT_TRUE(db.Open(profile_.Append("places.sqlite")));
  ASSERT_TRUE(db.Execute(
      "CREATE TABLE zen_workspaces(id INTEGER PRIMARY KEY,uuid TEXT,name TEXT,"
      "icon TEXT,position INTEGER)"));
  ASSERT_TRUE(db.Execute(
      "INSERT INTO zen_workspaces VALUES(1,'b','Second','',2000),"
      "(2,'a','First','',1000)"));
  Write("sessionstore.jsonlz4", MozLz4(R"({"windows":[{"tabs":[
      {"zenWorkspace":"b","entries":[{"url":"https://two.test/","title":"2"}]},
      {"zenWorkspace":"a","pinned":true,
       "entries":[{"url":"https://one.test/","title":"1"}]}]}]})"));
  const auto preview = ReadBrowserPreview(From("Zen"));
  ASSERT_EQ(preview.collections.size(), 2u);
  EXPECT_EQ(preview.collections[0].name, "First");
  EXPECT_EQ(Layout(preview.collections[0]), "1 https://one.test/\n");
  EXPECT_EQ(Layout(preview.collections[1]), "Open tabs/2 https://two.test/\n");
}

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, ProtectedBookmarks) {
  const auto json = [](const char* title) {
    return import_test::BookmarksJson(
        {{"https://saved.test/", base::ASCIIToUTF16(title)}});
  };
  import_test::WriteEncryptedBookmarks(profile_.Append("EncryptedBookmarks2"),
                                       json("Current"));
  import_test::WriteEncryptedBookmarks(
      profile_.Append("EncryptedAccountBookmarks2"), json("Account"));
  // Left behind when the browser moved to the encrypted file.
  Write("Bookmarks", json("Outdated"));
  ASSERT_TRUE(base::TouchFile(profile_.Append("Bookmarks"),
                              base::Time::Now() - base::Days(30),
                              base::Time::Now() - base::Days(30)));
  auto preview = ReadBrowserPreview(From("Chrome"));
  EXPECT_EQ(preview.warning, "");
  ASSERT_EQ(preview.collections.size(), 1u);
  EXPECT_EQ(preview.collections[0].locked, Protected::kBookmarks);
  const auto opened =
      ReadProtected(From("Chrome"), Protected::kBookmarks, Key());
  EXPECT_EQ(opened.status, ProtectedStatus::kOk);
  ASSERT_EQ(opened.collections.size(), 2u);
  EXPECT_EQ(Layout(opened.collections[0]), "Current https://saved.test/\n");
  EXPECT_EQ(Layout(opened.collections[1]), "Account https://saved.test/\n");
  const auto wrong =
      ReadProtected(From("Chrome"), Protected::kBookmarks, Key("another"));
  EXPECT_NE(wrong.status, ProtectedStatus::kOk);
  EXPECT_TRUE(wrong.collections.empty());

  // While a browser writes both, the readable one is enough.
  Write("Bookmarks", json("Plain"));
  ASSERT_TRUE(base::DeleteFile(profile_.Append("EncryptedAccountBookmarks2")));
  preview = ReadBrowserPreview(From("Chrome"));
  ASSERT_EQ(preview.collections.size(), 1u);
  EXPECT_EQ(Layout(preview.collections[0]), "Plain https://saved.test/\n");
}

IN_PROC_BROWSER_TEST_F(TangentImportTabsTest, ArcKeepsItsOwnSource) {
  profile_ = dir_.GetPath().Append("User Data").Append("Default");
  Write("Bookmarks",
        import_test::BookmarksJson({{"https://saved.test/", u"Saved"}}));
  import_test::WriteSession(profile_, Tabs(), false);
  ASSERT_TRUE(base::WriteFile(
      dir_.GetPath().Append("StorableSidebar.json"),
      R"({"sidebar":{"containers":[{"spaces":[{"id":"one","title":"Reading",
      "profile":{"default":true},"containerIDs":["pinned","p"]}],
      "items":[{"id":"t","parentID":"p","data":{"tab":{
      "savedURL":"https://read.test/","savedTitle":"Read"}}}]}]}})"));
  const auto arc = ReadBrowserPreview(From("Arc", "Default"));
  ASSERT_EQ(arc.collections.size(), 2u);
  EXPECT_EQ(arc.collections[0].name, "Reading");
  EXPECT_EQ(Layout(arc.collections[0]), "Read https://read.test/\n");
  EXPECT_EQ(Layout(arc.collections[1]), "Saved https://saved.test/\n");
}
}  // namespace
}  // namespace tangent::onboarding
