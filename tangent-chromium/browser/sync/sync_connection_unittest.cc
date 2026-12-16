// Copyright 2026 The Tangent Authors

#include "base/functional/bind.h"
#include "base/strings/string_number_conversions.h"
#include "components/sync/engine/commit_queue.h"
#include "components/sync/engine/data_type_activation_response.h"
#include "components/sync/model/metadata_batch.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "components/sync/service/data_type_controller.h"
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

class Recorder : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    Open();
  }

  void Open() {
    auto db = std::make_unique<pm::LoginDatabase>(
        dir.GetPath().AppendASCII("Login Data"), pm::IsAccountStore(false));
    database = db.get();
    store = std::make_unique<pm::LoginDatabaseAsyncHelper>(
        std::move(db), base::SequencedTaskRunner::GetCurrentDefault(),
        syncer::WipeModelUponSyncDisabledBehavior::kNever);
    store->CreateSyncBackend();
    ASSERT_TRUE(store->Initialize(base::DoNothing(), base::DoNothing(),
                                  base::DoNothing(), encryptor));
  }

  std::unique_ptr<syncer::DataTypeController> Controller() {
    return std::make_unique<syncer::DataTypeController>(
        syncer::PASSWORDS,
        std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            base::SequencedTaskRunner::GetCurrentDefault(),
            base::BindRepeating(&pm::LoginDatabaseAsyncHelper::GetSyncControllerDelegate,
                                base::Unretained(store.get()))),
        nullptr);
  }

  std::unique_ptr<syncer::MetadataBatch> Metadata() {
    return database->password_sync_metadata_store().GetAllSyncMetadata(
        syncer::PASSWORDS);
  }

  void Reopen() {
    tasks.RunUntilIdle();
    database = nullptr;
    store.reset();
    Open();
  }

  base::test::TaskEnvironment tasks;
  base::ScopedTempDir dir;
  scoped_refptr<os_crypt_async::TestEncryptor> encryptor =
      os_crypt_async::GetTestEncryptorForTesting();
  std::unique_ptr<pm::LoginDatabaseAsyncHelper> store;
  raw_ptr<pm::LoginDatabase> database = nullptr;
};

// Drive the processor alone to distinguish its conflict decisions from Rust's.
class PasswordConflict : public Recorder {
 protected:
  class Queue : public syncer::CommitQueue {
   public:
    void NudgeForCommit() override { ++nudges; }
    int nudges = 0;
  };

  void Connect() {
    controller = Controller();
    syncer::ConfigureContext context;
    context.cache_guid = "device";
    controller->LoadModels(context, base::BindRepeating(
        [](const std::optional<syncer::ModelError>& error) {
          EXPECT_FALSE(error);
        }));
    tasks.RunUntilIdle();
    ASSERT_EQ(controller->state(), syncer::DataTypeController::MODEL_LOADED);
    active = controller->Connect();
    active->type_processor->ConnectSync(std::make_unique<Queue>());
    auto& state = active->data_type_state;
    state.set_initial_sync_state(sync_pb::DataTypeState::INITIAL_SYNC_DONE);
    state.mutable_progress_marker()->set_data_type_id(
        sync_pb::EntitySpecifics::kPasswordFieldNumber);
    state.mutable_progress_marker()->set_token("1");
    active->type_processor->OnUpdateReceived(state, {}, std::nullopt);
    tasks.RunUntilIdle();
  }

  void TearDown() override { Disconnect(); }

  void Disconnect() {
    if (active) {
      active->type_processor->DisconnectSync();
      controller->Stop(syncer::KEEP_METADATA, base::DoNothing());
      tasks.RunUntilIdle();
    }
  }

  std::unique_ptr<syncer::DataTypeController> controller;
  std::unique_ptr<syncer::DataTypeActivationResponse> active;
};

TEST_F(PasswordConflict, DeleteUnconfirmedCreationAfterReopen) {
  Connect();
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Disconnect();
  active.reset();
  controller.reset();
  Reopen();
  ASSERT_TRUE(store->RemoveLogin(FROM_HERE, Login()).has_value());
  auto batch = Metadata();
  ASSERT_EQ(batch->GetAllMetadata().size(), 1u);
  EXPECT_TRUE(batch->GetAllMetadata().begin()->second->is_deleted());
}

TEST_F(PasswordConflict, IncomingEditCannotReplaceLocalDeletion) {
  Connect();
  auto give = [&](int version, std::u16string password) {
    auto login = Login();
    login.password_value = pm::PasswordString(std::move(password));
    auto& state = active->data_type_state;
    state.mutable_progress_marker()->set_token(base::NumberToString(version));
    syncer::UpdateResponseDataList updates(1);
    auto& entry = updates.front();
    entry.response_version = version;
    auto& entity = entry.entity;
    *entity.specifics.mutable_password() = pm::SpecificsFromStoredCredential(login);
    entity.client_tag_hash = syncer::ClientTagHash::FromUnhashed(
        syncer::PASSWORDS, pm::GetClientTag(pm::SpecificsDataFromStoredCredential(login)));
    entity.id = entity.client_tag_hash.value();
    entity.creation_time = entity.modification_time = login.date_created;
    active->type_processor->OnUpdateReceived(state, std::move(updates), std::nullopt);
    tasks.RunUntilIdle();
  };
  give(2, u"first");
  ASSERT_EQ(store->GetAllLogins()->size(), 1u);
  ASSERT_TRUE(store->RemoveLogin(FROM_HERE, Login()).has_value());
  give(3, u"second");
  EXPECT_TRUE(store->GetAllLogins()->empty());
  auto batch = Metadata();
  EXPECT_EQ(batch->GetDataTypeState().progress_marker().token(), "3");
  ASSERT_EQ(batch->GetAllMetadata().size(), 1u);
  EXPECT_EQ(batch->GetAllMetadata().begin()->second->server_version(), 2);
}

TEST_F(Recorder, JoinStoredLogin) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  auto logins = store->GetAllLogins();
  ASSERT_TRUE(logins.has_value());
  ASSERT_EQ(logins->size(), 1u);
  auto bytes = pm::SpecificsDataFromStoredCredential(logins->front()).SerializeAsString();
  EXPECT_TRUE(sync_test_join(bytes.data(), bytes.size()));
}

}  // namespace
}  // namespace tangent
