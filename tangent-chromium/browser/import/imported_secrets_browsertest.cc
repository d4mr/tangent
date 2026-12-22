// Copyright 2026 The Tangent Authors
// Passwords, cookies and Dia's sidebar from made-up profiles.
#include <algorithm>
#include <array>
#include <string>
#include <utility>
#include <vector>

#include "base/containers/span.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/numerics/byte_conversions.h"
#include "base/process/process.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_view_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/threading/thread_restrictions.h"
#include "base/time/time.h"
#include "content/public/test/browser_test.h"
#include "crypto/hmac.h"
#include "sql/database.h"
#include "sql/initialization.h"
#include "tangent/browser/import/chromium_secrets.h"
#include "tangent/browser/import/dia_database.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/imported_logins.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/import/onboarding_tabs.h"
#include "tangent/browser/import/test_profile.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "third_party/boringssl/src/include/openssl/cipher.h"
#include "third_party/boringssl/src/include/openssl/evp.h"
#include "third_party/sqlite/sqlite3.h"

namespace tangent::onboarding {
namespace {
using import_test::Contents;
using import_test::ReadBrowserPreview;
using import_test::ReadProtected;

class TangentImportSecretsTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    ASSERT_TRUE(dir_.CreateUniqueTempDir());
    profile_ = dir_.GetPath().Append("Default");
    ASSERT_TRUE(base::CreateDirectory(profile_));
  }
  void TearDownOnMainThread() override {
    EXPECT_TRUE(base::IsDirectoryEmpty(ImportCopiesDir()) ||
                !base::PathExists(ImportCopiesDir()));
    TangentBrowserTestBase::TearDownOnMainThread();
  }
  Source From(std::string browser) const {
    return {std::move(browser), "Work", profile_};
  }
  static SafeStorageKey Key(
      std::string_view password = import_test::kSafeStoragePassword) {
    return std::move(*SafeStorageKey::FromPassword(password));
  }
  base::FilePath File(std::string_view name) const {
    return profile_.Append(name);
  }
  // Changes one byte in the middle of a file.
  void Damage(const base::FilePath& path, size_t at) {
    std::string bytes;
    ASSERT_TRUE(base::ReadFileToString(path, &bytes));
    ASSERT_LT(at, bytes.size());
    bytes[at] ^= 1;
    ASSERT_TRUE(base::WriteFile(path, bytes));
  }

  base::ScopedAllowBlockingForTesting allow_;
  base::ScopedTempDir dir_;
  base::FilePath profile_;
};

// The made-up passwords of these profiles may be compared as text. Real ones
// never become a string that could be printed.
std::string List(const LoginResult& result) {
  std::vector<std::string> rows;
  for (const auto& login : result.logins) {
    rows.push_back(base::StrCat({login.url.spec(), " ", login.username, " ",
                                 login.password.view(),
                                 login.note.empty() ? "" : " | ",
                                 login.note.view(), "\n"}));
  }
  std::ranges::sort(rows);
  return base::StrCat(rows);
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, ChromiumPasswords) {
  EXPECT_FALSE(HasLoginStore(From("Chrome")));
  EXPECT_EQ(ReadChromiumLogins(From("Chrome"), Key()).status,
            LoginStatus::kNone);
  import_test::WriteLogins(
      File("Login Data"),
      {{"https://first.test/", u"ann", u"Kennwort-ü", 5, u"Ask Ben"},
       {"https://second.test/", u"ben", u"outdated", 1},
       {"https://no-name.test/", u"", u"only-a-word"}});
  import_test::WriteLogins(File("Login Data For Account"),
                           {{"https://second.test/", u"ben", u"current", 9},
                            {"https://account.test/", u"cleo", u"synced"}});
  const auto before = Contents(profile_);
  EXPECT_TRUE(HasLoginStore(From("Chrome")));
  // Helium has the file and never saves a password in it.
  EXPECT_FALSE(HasLoginStore(From("Helium")));
  for (const char* browser :
       {"Arc", "Dia", "Chrome", "Brave", "Edge", "Vivaldi"}) {
    SCOPED_TRACE(browser);
    const auto result = ReadChromiumLogins(From(browser), Key());
    EXPECT_EQ(result.status, LoginStatus::kOk);
    EXPECT_EQ(result.skipped, 0u);
    EXPECT_EQ(List(result),
              "https://account.test/ cleo synced\n"
              "https://first.test/ ann Kennwort-ü | Ask Ben\n"
              "https://no-name.test/  only-a-word\n"
              "https://second.test/ ben current\n");
  }
  const auto wrong = ReadChromiumLogins(From("Chrome"), Key("another"));
  EXPECT_EQ(wrong.status, LoginStatus::kWrongKey);
  EXPECT_TRUE(wrong.logins.empty());
  {
    // The browser is running and holds its database.
    import_test::DatabaseLock lock(File("Login Data"));
    EXPECT_EQ(ReadChromiumLogins(From("Chrome"), Key()).logins.size(), 4u);
  }
  EXPECT_EQ(Contents(profile_), before);
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, DamagedOrNewerPasswords) {
  import_test::WriteLogins(File("Login Data"),
                           {{"https://first.test/", u"ann", u"word"}});
  import_test::WriteLogins(File("Login Data For Account"),
                           {{"https://second.test/", u"ben", u"word"}});
  ASSERT_TRUE(base::WriteFile(File("Login Data"), "no database at all"));
  auto result = ReadChromiumLogins(From("Chrome"), Key());
  // What could be read arrives, and the rest isn't kept quiet.
  EXPECT_EQ(result.status, LoginStatus::kUnreadable);
  EXPECT_EQ(result.logins.size(), 1u);
  ASSERT_TRUE(base::DeleteFile(File("Login Data For Account")));
  result = ReadChromiumLogins(From("Chrome"), Key());
  EXPECT_EQ(result.status, LoginStatus::kUnreadable);
  EXPECT_TRUE(result.logins.empty());
  ASSERT_TRUE(base::DeleteFile(File("Login Data")));
  {
    sql::Database db(sql::DatabaseOptions(), sql::Database::Tag{"Test"});
    ASSERT_TRUE(db.Open(File("Login Data")));
    ASSERT_TRUE(db.Execute("CREATE TABLE logins(site TEXT, sealed BLOB)"));
  }
  EXPECT_EQ(ReadChromiumLogins(From("Chrome"), Key()).status,
            LoginStatus::kUnreadable);
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, ThousandsOfPasswords) {
  std::vector<import_test::Login> logins;
  for (int i = 0; i < 5000; ++i) {
    logins.push_back({"https://site" + base::NumberToString(i) + ".test/",
                      u"ann", u"word"});
  }
  import_test::WriteLogins(File("Login Data"), logins);
  EXPECT_EQ(ReadChromiumLogins(From("Chrome"), Key()).logins.size(), 5000u);
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, CookiesNeedTheRightKey) {
  std::vector<import_test::Cookie> cookies;
  for (int i = 0; i < 1000; ++i)
    cookies.push_back({"a.test", "c" + base::NumberToString(i), "value"});
  import_test::WriteCookies(profile_, cookies);
  const auto before = Contents(profile_);
  const auto key = Key();
  const auto good = ReadCookies(From("Chrome"), key.bytes());
  EXPECT_EQ(good.status, CookieReadStatus::kOk);
  ASSERT_EQ(good.cookies.size(), 1000u);
  EXPECT_EQ(good.cookies.front()->Value(), "value");
  const auto other = Key("another");
  const auto bad = ReadCookies(From("Chrome"), other.bytes());
  EXPECT_EQ(bad.status, CookieReadStatus::kDecryptFailed);
  EXPECT_TRUE(bad.cookies.empty());
  EXPECT_EQ(Contents(profile_), before);
}

// The files were written by Mozilla's NSS.
IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, FirefoxPasswords) {
  import_test::CopyTestData("gecko_key4.db", File("key4.db"));
  EXPECT_FALSE(HasLoginStore(From("Firefox")));
  import_test::CopyTestData("gecko_logins.json", File("logins.json"));
  const auto before = Contents(profile_);
  EXPECT_TRUE(HasLoginStore(From("Firefox")));
  constexpr char kOlder[] =
      "https://first.test/ ann aes-Kennwort-ü\n"
      "https://no-name.test/  only-a-word\n"
      "https://second.test/ ben des-word\n";
  for (const char* browser : {"Firefox", "Zen"}) {
    const auto result = ReadGeckoLogins(From(browser), "");
    EXPECT_EQ(result.status, LoginStatus::kOk);
    EXPECT_EQ(result.skipped, 0u);
    EXPECT_EQ(List(result), kOlder);
  }
  {
    import_test::DatabaseLock lock(File("key4.db"));
    EXPECT_EQ(List(ReadGeckoLogins(From("Firefox"), "")), kOlder);
  }
  EXPECT_EQ(Contents(profile_), before);

  // The newer store beside it wins, deletions included.
  import_test::CopyTestData("gecko_newer_logins.db", File("logins.db"));
  EXPECT_EQ(List(ReadGeckoLogins(From("Firefox"), "")),
            "https://first.test/ ann aes-Kennwort-ü\n"
            "https://second.test/ ben changed-word\n"
            "https://synced.test/ cleo synced-word\n");
  // And is enough on its own.
  ASSERT_TRUE(base::DeleteFile(File("logins.json")));
  EXPECT_EQ(List(ReadGeckoLogins(From("Firefox"), "")),
            "https://second.test/ ben changed-word\n"
            "https://synced.test/ cleo synced-word\n");

  ASSERT_TRUE(base::WriteFile(File("key4.db"), "damaged"));
  const auto damaged = ReadGeckoLogins(From("Firefox"), "");
  EXPECT_EQ(damaged.status, LoginStatus::kUnreadable);
  EXPECT_TRUE(damaged.logins.empty());
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, FirefoxPrimaryPassword) {
  import_test::CopyTestData("gecko_primary_key4.db", File("key4.db"));
  import_test::CopyTestData("gecko_primary_logins.json", File("logins.json"));
  for (const char* wrong : {"", "a guess"}) {
    const auto result = ReadGeckoLogins(From("Firefox"), wrong);
    EXPECT_EQ(result.status, LoginStatus::kPrimaryPassword);
    EXPECT_TRUE(result.logins.empty());
  }
  const auto right =
      ReadGeckoLogins(From("Firefox"), import_test::kPrimaryPassword);
  EXPECT_EQ(right.status, LoginStatus::kOk);
  EXPECT_EQ(right.logins.size(), 3u);
  // A key that belongs to another profile opens nothing.
  import_test::CopyTestData("gecko_key4.db", File("key4.db"));
  EXPECT_EQ(ReadGeckoLogins(From("Firefox"), "").status,
            LoginStatus::kWrongKey);
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, FirefoxProfileFrom2019) {
  import_test::CopyTestData("gecko_old_key4.db", File("key4.db"));
  import_test::CopyTestData("gecko_old_logins.json", File("logins.json"));
  EXPECT_EQ(List(ReadGeckoLogins(From("Firefox"), "")),
            "https://old.test/ dora old-word\n");
}

std::string Layout(const Collection& collection) {
  std::string out = collection.name + ":";
  for (const auto& entry : collection.entries) {
    out += " ";
    for (const auto& folder : entry.path)
      out += base::UTF16ToUTF8(folder) + "/";
    out += base::UTF16ToUTF8(entry.title);
  }
  return out;
}

// The databases were written by SQLCipher.
IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, DiaSidebar) {
  EXPECT_FALSE(HasDiaSidebar(From("Dia")));
  EXPECT_TRUE(ReadBrowserPreview(From("Dia")).collections.empty());
  import_test::CopyTestData("dia_default.db", File("tabs.db"));
  import_test::CopyTestData("dia_default.db-wal", File("tabs.db-wal"));
  const auto before = Contents(profile_);
  const auto preview = ReadBrowserPreview(From("Dia"));
  ASSERT_EQ(preview.collections.size(), 1u);
  EXPECT_EQ(preview.collections[0].locked, Protected::kTabs);
  EXPECT_EQ(preview.warning, "");

  auto dia = ReadProtected(From("Dia"), Protected::kTabs, Key());
  EXPECT_EQ(dia.status, ProtectedStatus::kOk);
  ASSERT_EQ(dia.collections.size(), 3u);
  EXPECT_EQ(Layout(dia.collections[0]),
            "Studio: Our spec Clients/Client Clients/Archive/Old client "
            "Open tabs/Left Open tabs/Right Research/Paper Open tabs/Latest");
  ASSERT_TRUE(dia.collections[0].style);
  EXPECT_EQ(dia.collections[0].style->colors.size(), 1u);
  EXPECT_EQ(Layout(dia.collections[1]),
            "Reading: Magazine Open tabs/Article");
  EXPECT_EQ(Layout(dia.collections[2]), "Favorites: Mail Calendar");
  EXPECT_TRUE(dia.collections[2].favorite_tiles);
  EXPECT_EQ(dia.collections[0].entries[0].url, GURL("https://spec.test/"));

  // Another browser's password, and this one's for another profile folder.
  dia = ReadProtected(From("Dia"), Protected::kTabs, Key("another"));
  EXPECT_EQ(dia.status, ProtectedStatus::kWrongKey);
  EXPECT_TRUE(dia.collections.empty());
  EXPECT_EQ(Contents(profile_), before);
  auto elsewhere = From("Dia");
  elsewhere.path = dir_.GetPath().Append("Profile 1");
  import_test::CopyTestData("dia_default.db",
                            elsewhere.path.Append("tabs.db"));
  EXPECT_EQ(ReadProtected(elsewhere, Protected::kTabs, Key()).status,
            ProtectedStatus::kWrongKey);
  // That folder's own database, from before Dia had spaces and groups.
  import_test::CopyTestData("dia_profile_1.db",
                            elsewhere.path.Append("tabs.db"));
  dia = ReadProtected(elsewhere, Protected::kTabs, Key());
  EXPECT_EQ(dia.status, ProtectedStatus::kOk);
  ASSERT_EQ(dia.collections.size(), 1u);
  EXPECT_EQ(Layout(dia.collections[0]), "Work: Tickets Open tabs/Review");
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, DiaLogAndDamage) {
  auto read = [&] {
    return ReadProtected(From("Dia"), Protected::kTabs, Key());
  };
  import_test::CopyTestData("dia_default.db", File("tabs.db"));
  // Without its log the database is older, not broken.
  EXPECT_EQ(Layout(read().collections[0]),
            "Studio: Spec Clients/Client Clients/Archive/Old client "
            "Open tabs/First Open tabs/Left Open tabs/Right Research/Paper");
  // A torn log ends at its last complete transaction.
  std::string log;
  ASSERT_TRUE(base::ReadFileToString(
      import_test::TestData("dia_default.db-wal"), &log));
  ASSERT_TRUE(base::WriteFile(File("tabs.db-wal"),
                              log.substr(0, log.size() - 100)));
  EXPECT_EQ(read().status, ProtectedStatus::kOk);
  ASSERT_TRUE(base::WriteFile(File("tabs.db-wal"), log.substr(0, 40)));
  EXPECT_EQ(read().status, ProtectedStatus::kOk);
  ASSERT_TRUE(base::DeleteFile(File("tabs.db-wal")));
  // One changed bit in any page, its number included, is noticed.
  for (size_t at : {4096u * 2 + 100u, 4096u * 5 - 1}) {
    import_test::CopyTestData("dia_default.db", File("tabs.db"));
    Damage(File("tabs.db"), at);
    const auto damaged = read();
    EXPECT_EQ(damaged.status, ProtectedStatus::kUnreadable);
    EXPECT_TRUE(damaged.collections.empty());
  }
  import_test::CopyTestData("dia_newer.db", File("tabs.db"));
  const auto newer = read();
  EXPECT_EQ(newer.status, ProtectedStatus::kUnreadable);
  EXPECT_TRUE(newer.collections.empty());
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, DiaWithThousandsOfTabs) {
  // An ordinary database first, with room for SQLCipher's tag in each page.
  const auto plain = dir_.GetPath().Append("plain.db");
  sql::EnsureSqliteInitialized();
  sqlite3* db = nullptr;
  ASSERT_EQ(sqlite3_open(plain.value().c_str(), &db), SQLITE_OK);
  int reserve = 80;
  ASSERT_EQ(sqlite3_file_control(db, "main", SQLITE_FCNTL_RESERVE_BYTES,
                                 &reserve),
            SQLITE_OK);
  ASSERT_EQ(
      sqlite3_exec(
          db,
          "PRAGMA page_size=4096;"
          "CREATE TABLE nodes(id INTEGER PRIMARY KEY,kind,entity_id,parent_id,"
          "space_id,deleted_at,\"order\");"
          "CREATE TABLE content_panes(id,node_id,custom_title);"
          "CREATE TABLE web_contents(id INTEGER PRIMARY KEY,content_pane_id,"
          "url,title);"
          "INSERT INTO nodes VALUES(1,'window',NULL,NULL,NULL,NULL,0);"
          "WITH RECURSIVE n(i) AS (SELECT 2 UNION ALL SELECT i+1 FROM n "
          "WHERE i<5001) INSERT INTO nodes "
          "SELECT i,'content_pane',i,1,NULL,NULL,i FROM n;"
          "INSERT INTO content_panes SELECT id,id,NULL FROM nodes WHERE id>1;"
          "INSERT INTO web_contents SELECT id,id,'https://tab.test/'||id,'Tab' "
          "FROM nodes WHERE id>1;",
          nullptr, nullptr, nullptr),
      SQLITE_OK);
  sqlite3_close(db);

  std::string file;
  ASSERT_TRUE(base::ReadFileToString(plain, &file));
  ASSERT_EQ(file[20], 80);
  auto bytes = base::as_writable_byte_span(file);
  const auto key = DeriveDiaKey(Key(), "Default");
  std::array<uint8_t, 16> salt;
  std::ranges::fill(salt, 7);
  auto mac_salt = salt;
  for (auto& byte : mac_salt)
    byte ^= 0x3a;
  std::array<uint8_t, 32> mac_key;
  ASSERT_TRUE(PKCS5_PBKDF2_HMAC(
      reinterpret_cast<const char*>(key.span().data()), key.size(),
      mac_salt.data(), mac_salt.size(), 2, EVP_sha512(), mac_key.size(),
      mac_key.data()));
  for (size_t at = 0; at < bytes.size(); at += 4096) {
    auto page = bytes.subspan(at, 4096u);
    const size_t start = at ? 0 : 16;
    auto body = page.subspan(start, 4096u - 80 - start);
    auto iv = page.subspan(4096u - 80, 16u);
    std::ranges::fill(iv, 9);
    bssl::ScopedEVP_CIPHER_CTX ctx;
    int length = 0;
    std::vector<uint8_t> sealed(body.size() + 16);
    ASSERT_TRUE(EVP_EncryptInit_ex(ctx.get(), EVP_aes_256_cbc(), nullptr,
                                   key.span().data(), iv.data()) &&
                EVP_CIPHER_CTX_set_padding(ctx.get(), 0) &&
                EVP_EncryptUpdate(ctx.get(), sealed.data(), &length,
                                  body.data(), static_cast<int>(body.size())));
    body.copy_from(base::span(sealed).first(body.size()));
    crypto::hmac::HmacSigner signer(crypto::hash::HashKind::kSha512, mac_key);
    signer.Update(page.subspan(start, 4096u - 64 - start));
    signer.Update(
        base::U32ToLittleEndian(static_cast<uint32_t>(at / 4096 + 1)));
    signer.Finish(page.last(64u));
  }
  bytes.first<16>().copy_from(salt);
  ASSERT_TRUE(base::WriteFile(File("tabs.db"), file));
  const auto dia = ReadProtected(From("Dia"), Protected::kTabs, Key());
  EXPECT_EQ(dia.status, ProtectedStatus::kOk);
  ASSERT_EQ(dia.collections.size(), 1u);
  EXPECT_EQ(dia.collections[0].entries.size(), 5000u);
}

IN_PROC_BROWSER_TEST_F(TangentImportSecretsTest, LeftoverCopiesAreDeleted) {
  const auto left = ImportCopiesDir().Append("crashed").Append("Login Data");
  ASSERT_TRUE(base::CreateDirectory(left.DirName()));
  ASSERT_TRUE(base::WriteFile(left, "copy"));
  const auto recent = ImportCopiesDir().Append("in use");
  ASSERT_TRUE(base::CreateDirectory(recent));
  const auto before = base::Process::Current().CreationTime() - base::Hours(1);
  ASSERT_TRUE(base::TouchFile(left.DirName(), before, before));
  DeleteLeftoverImportCopies();
  EXPECT_FALSE(base::PathExists(left.DirName()));
  EXPECT_TRUE(base::PathExists(recent));
  ASSERT_TRUE(base::DeletePathRecursively(recent));
  // A copy in use is for this user alone and goes with its object.
  import_test::WriteLogins(File("Login Data"),
                           {{"https://first.test/", u"ann", u"word"}});
  {
    DatabaseCopy copy(sql::Database::Tag{"Test"});
    ASSERT_TRUE(copy.Open(File("Login Data"), 1 << 20));
    int mode = 0;
    ASSERT_TRUE(base::GetPosixFilePermissions(ImportCopiesDir(), &mode));
    EXPECT_EQ(mode, 0700);
    EXPECT_FALSE(base::IsDirectoryEmpty(ImportCopiesDir()));
    EXPECT_FALSE(copy.Open(File("absent"), 1 << 20));
  }
  EXPECT_TRUE(base::IsDirectoryEmpty(ImportCopiesDir()));
  // A link could point anywhere.
  ASSERT_TRUE(
      base::CreateSymbolicLink(File("Login Data"), File("linked")));
  DatabaseCopy linked(sql::Database::Tag{"Test"});
  EXPECT_FALSE(linked.Open(File("linked"), 1 << 20));
}
}  // namespace
}  // namespace tangent::onboarding
