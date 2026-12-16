// Copyright 2026 The Tangent Authors

#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/test/task_environment.h"
#include "components/os_crypt/async/browser/test_utils.h"
#include "components/password_manager/core/browser/password_store/login_database.h"
#include "components/password_manager/core/browser/password_store/login_database_async_helper.h"
#include "components/password_manager/core/browser/sync/password_proto_utils.h"
#include "components/sync/protocol/password_specifics.pb.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

namespace pm = password_manager;
extern "C" bool sync_test_join(const char* data, size_t size);

pm::StoredCredential Login() {
  pm::StoredCredential login;
  login.url = GURL("https://a.example/login");
  login.signon_realm = "https://a.example/";
  login.username_value = u"user";
  login.password_value = pm::PasswordString(u"first");
  login.date_created = base::Time::FromSecondsSinceUnixEpoch(1500000000);
  return login;
}

TEST(SyncConnection, JoinStoredLogin) {
  base::test::TaskEnvironment tasks;
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  pm::LoginDatabaseAsyncHelper store(
      std::make_unique<pm::LoginDatabase>(dir.GetPath().AppendASCII("Login Data"),
                                          pm::IsAccountStore(false)),
      base::SequencedTaskRunner::GetCurrentDefault(),
      syncer::WipeModelUponSyncDisabledBehavior::kNever);
  store.CreateSyncBackend();
  ASSERT_TRUE(store.Initialize(base::DoNothing(), base::DoNothing(),
                               base::DoNothing(),
                               os_crypt_async::GetTestEncryptorForTesting()));
  ASSERT_TRUE(store.AddLogin(Login()).has_value());
  auto logins = store.GetAllLogins();
  ASSERT_TRUE(logins.has_value());
  ASSERT_EQ(logins->size(), 1u);
  auto bytes = pm::SpecificsDataFromStoredCredential(logins->front()).SerializeAsString();
  EXPECT_TRUE(sync_test_join(bytes.data(), bytes.size()));
}

}  // namespace
}  // namespace tangent
