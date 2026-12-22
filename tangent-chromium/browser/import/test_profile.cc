// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/test_profile.h"

#include <compression.h>
#include <signal.h>

#include <functional>
#include <optional>
#include <utility>

#include "base/base_paths.h"
#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_writer.h"
#include "base/numerics/byte_conversions.h"
#include "base/path_service.h"
#include "base/process/launch.h"
#include "base/run_loop.h"
#include "base/strings/string_view_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "base/task/thread_pool.h"
#include "base/test/bind.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "base/values.h"
#include "components/os_crypt/async/common/algorithm.mojom.h"
#include "components/os_crypt/async/common/encryptor.h"
#include "components/password_manager/core/browser/password_store/login_database.h"
#include "components/password_manager/core/browser/password_store/stored_credential.h"
#include "components/sessions/core/command_storage_backend.h"
#include "components/sessions/core/session_command.h"
#include "components/sessions/core/session_service_commands.h"
#include "components/sessions/core/session_id.h"
#include "crypto/hash.h"
#include "sql/database.h"
#include "sql/statement.h"
#include "sql/transaction.h"
#include "tangent/browser/import/chromium_secrets.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::import_test {
namespace {
// The constructor that takes a key is for subclasses.
class FixedEncryptor : public os_crypt_async::Encryptor {
 public:
  explicit FixedEncryptor(KeyRing keys) : Encryptor(std::move(keys), "v10") {}

 private:
  ~FixedEncryptor() override = default;
};
}  // namespace

base::FilePath TestData(std::string_view name) {
  return base::PathService::CheckedGet(base::DIR_SRC_TEST_DATA_ROOT)
      .Append("tangent/browser/import/testdata")
      .Append(name);
}

void CopyTestData(std::string_view name, const base::FilePath& to) {
  ASSERT_TRUE(base::CreateDirectory(to.DirName()));
  ASSERT_TRUE(base::CopyFile(TestData(name), to)) << name;
}

std::map<std::string, std::string> Contents(const base::FilePath& dir) {
  std::map<std::string, std::string> out;
  base::FileEnumerator files(dir, true, base::FileEnumerator::FILES);
  for (auto path = files.Next(); !path.empty(); path = files.Next()) {
    std::string bytes;
    EXPECT_TRUE(base::ReadFileToString(path, &bytes));
    out[path.value()] = std::move(bytes);
  }
  return out;
}

scoped_refptr<os_crypt_async::Encryptor> EncryptorFor(
    std::string_view password) {
  const auto key = onboarding::DeriveChromiumMacCookieKey(password);
  os_crypt_async::Encryptor::KeyRing ring;
  ring.emplace("v10", os_crypt_async::Encryptor::Key(
                          *key, os_crypt_async::mojom::Algorithm::kAES128CBC));
  return base::MakeRefCounted<FixedEncryptor>(std::move(ring));
}

void WriteLogins(const base::FilePath& path,
                 const std::vector<Login>& logins,
                 std::string_view password) {
  password_manager::LoginDatabase db(path,
                                     password_manager::IsAccountStore(false));
  ASSERT_TRUE(db.Init(base::NullCallback(), EncryptorFor(password)));
  auto all = db.CreateTransaction();
  ASSERT_TRUE(all->Begin());
  for (const auto& login : logins) {
    password_manager::StoredCredential row;
    row.url = GURL(login.site);
    row.signon_realm = login.site;
    row.username_value = login.username;
    row.password_value =
        password_manager::PasswordString(std::u16string(login.password));
    row.date_created = base::Time::UnixEpoch() + base::Days(1);
    row.date_password_modified =
        base::Time::UnixEpoch() + base::Days(1 + login.changed);
    if (!login.note.empty())
      row.SetPasswordNote(login.note);
    ASSERT_EQ(db.AddLogin(std::move(row)).size(), 1u);
  }
  ASSERT_TRUE(all->Commit());
}

base::FilePath WriteSession(const base::FilePath& profile,
                            const std::vector<Tab>& tabs,
                            bool encrypted,
                            bool vivaldi) {
  auto writer = base::MakeRefCounted<sessions::CommandStorageBackend>(
      base::SingleThreadTaskRunner::GetCurrentDefault(), profile,
      sessions::CommandStorageManager::SessionType::kSessionRestore,
      encrypted ? EncryptorFor() : nullptr);
  std::vector<std::unique_ptr<sessions::SessionCommand>> commands;
  struct Window {
    SessionID id = SessionID::NewUnique();
    int tabs = 0;
  };
  std::map<int, Window> windows;
  std::map<std::u16string, tab_groups::TabGroupId> groups;
  for (const auto& tab : tabs) {
    const auto [at, added] = windows.try_emplace(tab.window);
    Window& window = at->second;
    if (added) {
      commands.push_back(sessions::CreateSetWindowTypeCommand(
          window.id, sessions::SessionWindow::TYPE_NORMAL));
    }
    const auto id = SessionID::NewUnique();
    commands.push_back(sessions::CreateSetTabWindowCommand(window.id, id));
    commands.push_back(
        sessions::CreateSetTabIndexInWindowCommand(id, window.tabs++));
    // The page before the current one must not arrive.
    for (int i = 0; i < 2; ++i) {
      sessions::SerializedNavigationEntry nav;
      nav.set_index(i);
      nav.set_virtual_url(GURL(i ? tab.url : "https://earlier.test/"));
      nav.set_title(i ? tab.title : u"Earlier");
      commands.push_back(sessions::CreateUpdateTabNavigationCommand(id, nav));
    }
    commands.push_back(
        sessions::CreateSetSelectedNavigationIndexCommand(id, 1));
    if (tab.pinned)
      commands.push_back(sessions::CreatePinnedStateCommand(id, true));
    if (!tab.pin_id.empty()) {
      commands.push_back(sessions::CreateAddTabExtraDataCommand(
          id, "helium.pinned_tab_id", tab.pin_id));
      commands.push_back(sessions::CreateAddTabExtraDataCommand(
          id, "helium.pinned_tab_url", tab.pin_url));
    }
    if (!tab.group.empty()) {
      auto it = groups.find(tab.group);
      if (it == groups.end()) {
        it = groups.emplace(tab.group, tab_groups::TabGroupId::GenerateNew())
                 .first;
        tab_groups::TabGroupVisualData style;
        style.SetTitle(tab.group);
        commands.push_back(
            sessions::CreateTabGroupMetadataUpdateCommand(it->second, &style));
      }
      commands.push_back(sessions::CreateTabGroupCommand(id, it->second));
    }
    if (tab.closed)
      commands.push_back(sessions::CreateTabClosedCommand(id));
  }
  for (auto& command : commands) {
    if (!vivaldi || command->id() <= 20)
      continue;
    auto moved = std::make_unique<sessions::SessionCommand>(
        command->id() + 2, static_cast<sessions::SessionCommand::size_type>(
                               command->contents().size()));
    moved->contents().copy_from(command->contents());
    command = std::move(moved);
  }
  writer->AppendCommands(std::move(commands), true, base::DoNothing());
  EXPECT_FALSE(writer->current_path_for_testing().empty());
  return writer->current_path_for_testing();
}

void WriteCookies(const base::FilePath& profile,
                  const std::vector<Cookie>& cookies,
                  std::string_view password) {
  const auto dir = profile.Append("Network");
  ASSERT_TRUE(base::CreateDirectory(dir));
  sql::Database db(sql::DatabaseOptions(), sql::Database::Tag{"Test"});
  ASSERT_TRUE(db.Open(dir.Append("Cookies")));
  ASSERT_TRUE(db.Execute(
      "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT)"));
  ASSERT_TRUE(
      db.Execute("INSERT OR REPLACE INTO meta VALUES('version','24')"));
  ASSERT_TRUE(db.Execute(
      "CREATE TABLE IF NOT EXISTS cookies(creation_utc INTEGER,"
      "host_key TEXT,top_frame_site_key TEXT,name TEXT,value TEXT,"
      "encrypted_value BLOB,path TEXT,expires_utc INTEGER,is_secure INTEGER,"
      "is_httponly INTEGER,last_access_utc INTEGER,has_expires INTEGER,"
      "is_persistent INTEGER,priority INTEGER,samesite INTEGER,"
      "source_scheme INTEGER,source_port INTEGER,last_update_utc INTEGER,"
      "source_type INTEGER,has_cross_site_ancestor INTEGER)"));
  const auto encryptor = EncryptorFor(password);
  const int64_t now =
      base::Time::Now().ToDeltaSinceWindowsEpoch().InMicroseconds();
  sql::Transaction all(&db);
  ASSERT_TRUE(all.Begin());
  for (const auto& cookie : cookies) {
    const auto hash = crypto::hash::Sha256(base::as_byte_span(cookie.host));
    const auto sealed = encryptor->EncryptString(
        std::string(base::as_string_view(hash)) + cookie.value);
    ASSERT_TRUE(sealed);
    sql::Statement add(db.GetUniqueStatement(
        "INSERT INTO cookies VALUES(?,?,'',?,'',?,'/',?,1,1,?,1,1,1,1,2,443,"
        "?,1,0)"));
    add.BindInt64(0, now);
    add.BindString(1, cookie.host);
    add.BindString(2, cookie.name);
    add.BindBlob(3, *sealed);
    add.BindInt64(4, now + base::Days(cookie.days).InMicroseconds());
    add.BindInt64(5, now);
    add.BindInt64(6, now);
    ASSERT_TRUE(add.Run());
  }
  ASSERT_TRUE(all.Commit());
}

DatabaseLock::DatabaseLock(const base::FilePath& path) {
  EXPECT_TRUE(dir_.CreateUniqueTempDir());
  const auto ready = dir_.GetPath().Append("ready");
  base::LaunchOptions options;
  options.new_process_group = true;
  process_ = base::LaunchProcess(
      {"/bin/sh", "-c",
       "{ echo 'BEGIN EXCLUSIVE;'; echo \".shell touch '$1'\"; sleep 120; } | "
       "/usr/bin/sqlite3 \"$0\"",
       path.value(), ready.value()},
      options);
  EXPECT_TRUE(process_.IsValid());
  const auto deadline = base::TimeTicks::Now() + base::Seconds(20);
  while (!base::PathExists(ready) && base::TimeTicks::Now() < deadline)
    base::PlatformThread::Sleep(base::Milliseconds(20));
  EXPECT_TRUE(base::PathExists(ready));
}
DatabaseLock::~DatabaseLock() {
  killpg(process_.Pid(), SIGKILL);
  process_.WaitForExit(nullptr);
}

std::string BookmarksJson(const std::vector<Tab>& links) {
  base::ListValue children;
  for (const auto& link : links) {
    children.Append(base::DictValue()
                        .Set("type", "url")
                        .Set("name", base::UTF16ToUTF8(link.title))
                        .Set("url", link.url));
  }
  return base::WriteJson(
             base::DictValue().Set(
                 "roots",
                 base::DictValue().Set(
                     "other",
                     base::DictValue().Set("children", std::move(children)))))
      .value();
}

void WriteEncryptedBookmarks(const base::FilePath& path,
                             const std::string& json) {
  const auto sealed = EncryptorFor()->EncryptString(json);
  ASSERT_TRUE(sealed);
  ASSERT_TRUE(base::WriteFile(path, *sealed));
}

std::string MozLz4(std::string_view json) {
  std::string result("mozLz40\0", 8);
  result += base::as_string_view(
      base::U32ToLittleEndian(static_cast<uint32_t>(json.size())));
  std::string block(json.size() + json.size() / 200 + 128, '\0');
  const size_t size = compression_encode_buffer(
      reinterpret_cast<uint8_t*>(block.data()), block.size(),
      reinterpret_cast<const uint8_t*>(json.data()), json.size(), nullptr,
      COMPRESSION_LZ4_RAW);
  EXPECT_GT(size, 0u);
  return result + block.substr(0, size);
}

void WriteGeckoStores(const base::FilePath& profile,
                      const std::vector<Tab>& bookmarks,
                      const std::vector<Cookie>& cookies) {
  ASSERT_TRUE(base::CreateDirectory(profile));
  {
    sql::Database db(sql::DatabaseOptions(), sql::Database::Tag{"Test"});
    ASSERT_TRUE(db.Open(profile.Append("places.sqlite")));
    ASSERT_TRUE(db.Execute(
        "CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY,parent,type,title,"
        "guid,fk,position)"));
    ASSERT_TRUE(db.Execute(
        "CREATE TABLE moz_places(id INTEGER PRIMARY KEY,url,title,visit_count,"
        "typed,last_visit_date,hidden)"));
    ASSERT_TRUE(db.Execute(
        "INSERT INTO moz_bookmarks VALUES(1,0,2,'','root________',0,0)"));
    int id = 2;
    for (const auto& item : bookmarks) {
      sql::Statement place(db.GetUniqueStatement(
          "INSERT INTO moz_places VALUES(?,?,?,1,0,0,0)"));
      place.BindInt(0, id);
      place.BindString(1, item.url);
      place.BindString16(2, item.title);
      ASSERT_TRUE(place.Run());
      sql::Statement mark(db.GetUniqueStatement(
          "INSERT INTO moz_bookmarks VALUES(?,1,1,?,?,?,?)"));
      mark.BindInt(0, id);
      mark.BindString16(1, item.title);
      mark.BindString(2, "bookmark" + base::ToString(id));
      mark.BindInt(3, id);
      mark.BindInt(4, id);
      ASSERT_TRUE(mark.Run());
      ++id;
    }
  }
  sql::Database db(sql::DatabaseOptions(), sql::Database::Tag{"Test"});
  ASSERT_TRUE(db.Open(profile.Append("cookies.sqlite")));
  ASSERT_TRUE(db.Execute(
      "CREATE TABLE moz_cookies(id INTEGER PRIMARY KEY,originAttributes TEXT,"
      "name TEXT,value TEXT,host TEXT,path TEXT,expiry INTEGER,"
      "lastAccessed INTEGER,creationTime INTEGER,isSecure INTEGER,"
      "isHttpOnly INTEGER,sameSite INTEGER)"));
  const base::Time now = base::Time::Now();
  for (const auto& cookie : cookies) {
    sql::Statement add(db.GetUniqueStatement(
        "INSERT INTO moz_cookies VALUES(NULL,'',?,?,?,'/',?,?,?,1,1,1)"));
    add.BindString(0, cookie.name);
    add.BindString(1, cookie.value);
    add.BindString(2, cookie.host);
    add.BindInt64(3, (now + base::Days(30)).InSecondsFSinceUnixEpoch());
    add.BindInt64(4, (now - base::Time::UnixEpoch()).InMicroseconds());
    add.BindInt64(5, (now - base::Time::UnixEpoch()).InMicroseconds());
    ASSERT_TRUE(add.Run());
  }
}
namespace {
template <typename T>
T InBackground(base::OnceCallback<T()> read) {
  const auto before = SessionID::NewUnique();
  std::optional<T> out;
  base::RunLoop loop;
  base::ThreadPool::PostTaskAndReplyWithResult(
      FROM_HERE, {base::MayBlock()}, std::move(read),
      base::OnceCallback<void(T)>(base::BindLambdaForTesting([&](T result) {
        out.emplace(std::move(result));
        loop.Quit();
      })));
  loop.Run();
  EXPECT_EQ(SessionID::NewUnique().id(), before.id() + 1);
  return std::move(*out);
}
}  // namespace

onboarding::Preview ReadBrowserPreview(const onboarding::Source& source) {
  return onboarding::FinishPreview(InBackground(
      base::BindOnce(&onboarding::ReadPreviewFiles, source)));
}
onboarding::ProtectedResult ReadProtected(
    const onboarding::Source& source,
    onboarding::Protected what,
    const onboarding::SafeStorageKey& key) {
  return onboarding::FinishProtected(
      source, InBackground(base::BindOnce(&onboarding::ReadProtectedFiles,
                                          source, what, std::cref(key))));
}

}  // namespace tangent::import_test
