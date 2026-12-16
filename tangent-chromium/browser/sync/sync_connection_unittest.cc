// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/sync_connection.h"

#include <deque>
#include <set>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/run_loop.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/bind.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/task_environment.h"
#include "components/os_crypt/async/browser/test_utils.h"
#include "components/password_manager/core/browser/password_store/login_database.h"
#include "components/password_manager/core/browser/password_store/login_database_async_helper.h"
#include "components/password_manager/core/browser/sync/password_proto_utils.h"
#include "components/sync/engine/commit_queue.h"
#include "components/sync/engine/data_type_activation_response.h"
#include "components/sync/model/metadata_batch.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "components/sync/protocol/password_specifics.pb.h"
#include "components/sync/protocol/sync_entity.pb.h"
#include "components/sync/service/data_type_controller.h"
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
            base::BindRepeating(
                &pm::LoginDatabaseAsyncHelper::GetSyncControllerDelegate,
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
    controller->LoadModels(
        context,
        base::BindRepeating([](const std::optional<syncer::ModelError>& error) {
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
    *entity.specifics.mutable_password() =
        pm::SpecificsFromStoredCredential(login);
    entity.client_tag_hash = syncer::ClientTagHash::FromUnhashed(
        syncer::PASSWORDS,
        pm::GetClientTag(pm::SpecificsDataFromStoredCredential(login)));
    entity.id = entity.client_tag_hash.value();
    entity.creation_time = entity.modification_time = login.date_created;
    active->type_processor->OnUpdateReceived(state, std::move(updates),
                                             std::nullopt);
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
  auto bytes = pm::SpecificsDataFromStoredCredential(logins->front())
                   .SerializeAsString();
  EXPECT_TRUE(sync_test_join(bytes.data(), bytes.size()));
}

struct Account;
extern "C" {
Account* sync_test_new(const char* path);
void sync_test_drop(Account*);
const SyncPort* sync_test_port(const Account*);
void sync_test_restart(Account*, bool empty);
void sync_test_remote(const Account*, const char* password);
void sync_test_fault(const Account*, bool fail);
bool sync_test_has(const Account*, bool second, const char* password);
}

constexpr char kProfile[] = "10000000-0000-4000-8000-000000000001";
constexpr char kSecond[] = "10000000-0000-4000-8000-000000000002";

// Pause at the public channel boundary, never inside a store transaction.
// All requests and replies pass through unchanged except in the later test.
class Observed final : public SyncChannel {
 public:
  explicit Observed(std::unique_ptr<SyncChannel> channel)
      : channel_(std::move(channel)) {}

  bool Listen(Receive receive) override {
    receive_ = std::move(receive);
    return channel_->Listen(
        base::BindRepeating(&Observed::ReplyReceived, weak_.GetWeakPtr()));
  }
  bool Active() const override { return channel_->Active(); }

  bool Send(Request request, int64_t marker, const Batch& data) override {
    if (request == Request::kCommit) {
      for (const auto& bytes : data) {
        sync_pb::SyncEntity wire;
        EXPECT_TRUE(wire.ParseFromString(bytes));
        commits.push_back(wire);
      }
      if (on_commit) {
        on_commit.Run();
      }
      if (defer) {
        defer = false;
        base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
            FROM_HERE, base::BindOnce(receive_, Reply::kCommitted,
                                      commits.back().version() + 1,
                                      Batch{commits.back().client_tag_hash()}));
        return true;
      }
    }
    if (request == Request::kUpdates) {
      ++updates;
    }
    if (pause_request == request) {
      pause_request.reset();
      paused = base::BindOnce(&Observed::Forward, weak_.GetWeakPtr(), request,
                              marker, data);
      std::move(reached).Run();
      return true;
    }
    return channel_->Send(request, marker, data);
  }

  void Forward(Request request, int64_t marker, Batch data) {
    EXPECT_TRUE(channel_->Send(request, marker, data));
  }

  void ReplyReceived(Reply reply, int64_t number, Batch data) {
    if (reply == Reply::kReady) {
      ++signals;
    }
    if (reply == Reply::kUpdates && !data.empty() && incoming) {
      std::move(incoming).Run();
    }
    if (pause_reply == reply) {
      pause_reply.reset();
      paused = base::BindOnce(receive_, reply, number, std::move(data));
      std::move(reached).Run();
      return;
    }
    receive_.Run(reply, number, std::move(data));
  }

  void Signal() { receive_.Run(Reply::kReady, 0, {}); }

  std::vector<sync_pb::SyncEntity> commits;
  int updates = 0;
  int signals = 0;
  bool defer = false;
  base::RepeatingClosure on_commit;
  std::optional<Request> pause_request;
  std::optional<Reply> pause_reply;
  base::OnceClosure incoming;
  base::OnceClosure reached;
  base::OnceClosure paused;

 private:
  std::unique_ptr<SyncChannel> channel_;
  Receive receive_;
  base::WeakPtrFactory<Observed> weak_{this};
};

class Connected : public Recorder {
 protected:
  using Result = SyncConnection::Result;

  void SetUp() override {
    Recorder::SetUp();
    account.reset(
        sync_test_new(dir.GetPath().AppendASCII("sync").value().c_str()));
  }

  void TearDown() override { Stop(); }

  void Stop() {
    observed = nullptr;
    connection.reset();
    results.clear();
    tasks.RunUntilIdle();
  }

  void Start() {
    auto channel = SyncChannel::Create(*sync_test_port(account.get()), kProfile,
                                       syncer::PASSWORDS);
    auto trace = std::make_unique<Observed>(std::move(channel));
    observed = trace.get();
    connection = std::make_unique<SyncConnection>(
        Controller(), std::move(trace), "device",
        base::BindRepeating(&Connected::Reported, base::Unretained(this)));
    connection->Start();
  }

  void Reported(Result result, std::string error) {
    if (result == Result::kFailed) {
      ADD_FAILURE() << error;
    }
    results.push_back(result);
    if (waiting) {
      std::move(waiting).Run();
    }
  }

  void Wait(Result expected = Result::kDelivered) {
    if (results.empty()) {
      base::RunLoop loop;
      waiting = loop.QuitClosure();
      loop.Run();
    }
    ASSERT_FALSE(results.empty());
    EXPECT_EQ(results.front(), expected);
    results.pop_front();
    tasks.RunUntilIdle();
  }

  void Check(std::u16string_view password) {
    auto logins = store->GetAllLogins();
    ASSERT_TRUE(logins.has_value());
    ASSERT_EQ(logins->size(), 1u);
    EXPECT_EQ(logins->front().password_value.value(), password);
    EXPECT_EQ(logins->front().date_created, Login().date_created);
  }

  void Edit(std::u16string password) {
    auto login = Login();
    login.password_value = pm::PasswordString(std::move(password));
    ASSERT_TRUE(store->UpdateLogin(login).has_value());
  }

  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(10)};
  std::unique_ptr<Account, decltype(&sync_test_drop)> account{nullptr,
                                                              sync_test_drop};
  std::unique_ptr<SyncConnection> connection;
  raw_ptr<Observed> observed = nullptr;
  std::deque<Result> results;
  base::OnceClosure waiting;
};

TEST_F(Connected, JoinAndReopen) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  Check(u"first");
  EXPECT_TRUE(sync_test_has(account.get(), false, "first"));
  Stop();
  Reopen();
  sync_test_restart(account.get(), false);
  Start();
  Wait();
  Check(u"first");
  EXPECT_TRUE(sync_test_has(account.get(), false, "first"));
}

TEST_F(Connected, JoinFetchesTheLastPage) {
  for (int i = 0; i < 129; ++i) {
    auto login = Login();
    login.username_value = base::NumberToString16(i);
    ASSERT_TRUE(store->AddLogin(std::move(login)).has_value());
  }
  Start();
  Wait();
  ASSERT_EQ(observed->commits.size(), 129u);
  EXPECT_EQ(store->GetAllLogins()->size(), 129u);
  Stop();
  Reopen();
  sync_test_restart(account.get(), false);
  Start();
  Wait();
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_EQ(store->GetAllLogins()->size(), 129u);
}

TEST_F(Connected, LocalChanges) {
  Start();
  Wait();
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Wait();
  EXPECT_TRUE(sync_test_has(account.get(), false, "first"));
  Edit(u"second");
  Wait();
  EXPECT_TRUE(sync_test_has(account.get(), false, "second"));
  ASSERT_TRUE(store->RemoveLogin(FROM_HERE, Login()).has_value());
  Wait();
  EXPECT_TRUE(sync_test_has(account.get(), false, nullptr));
}

TEST_F(Connected, IncomingChanges) {
  Start();
  Wait();
  for (const char* password : {"first", "second"}) {
    sync_test_remote(account.get(), password);
    Wait();
    Check(base::ASCIIToUTF16(password));
    auto batch = Metadata();
    ASSERT_EQ(batch->GetAllMetadata().size(), 1u);
    EXPECT_EQ(batch->GetAllMetadata().begin()->second->sequence_number(), 0);
  }
  sync_test_remote(account.get(), nullptr);
  Wait();
  EXPECT_TRUE(store->GetAllLogins()->empty());
  EXPECT_TRUE(Metadata()->GetAllMetadata().empty());
}

TEST_F(Connected, StopAndStartWithoutClosingStore) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  Stop();
  Edit(u"offline");
  Start();
  Wait();
  EXPECT_TRUE(sync_test_has(account.get(), false, "offline"));
  Stop();
  ASSERT_TRUE(store->RemoveLogin(FROM_HERE, Login()).has_value());
  Start();
  Wait();
  EXPECT_TRUE(sync_test_has(account.get(), false, nullptr));
  EXPECT_TRUE(store->GetAllLogins()->empty());
}

TEST_F(Connected, EmptyLoginFileIsNotADeletion) {
  Start();
  Wait();
  sync_test_remote(account.get(), "remote");
  Wait();
  Check(u"remote");
  Stop();
  database = nullptr;
  store.reset();
  ASSERT_TRUE(base::DeleteFile(dir.GetPath().AppendASCII("Login Data")));
  Open();
  Start();
  Wait();
  Check(u"remote");
  EXPECT_TRUE(sync_test_has(account.get(), false, "remote"));
  EXPECT_TRUE(observed->commits.empty());
}

TEST_F(Connected, EmptySyncFileRejoins) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  Stop();
  sync_test_remote(account.get(), "remote");
  sync_test_restart(account.get(), true);
  Start();
  // The join marker comes first. The engine's next full read compares the
  // two passwords and brings back the original and the copy.
  base::RunLoop compared;
  observed->incoming = compared.QuitClosure();
  compared.Run();
  tasks.RunUntilIdle();
  EXPECT_GT(observed->signals, 0);
  ASSERT_EQ(observed->commits.size(), 1u);
  EXPECT_EQ(observed->commits.front().version(), -1);
  auto logins = store->GetAllLogins();
  ASSERT_TRUE(logins.has_value());
  ASSERT_EQ(logins->size(), 2u);
  std::set<std::u16string> passwords;
  for (const auto& login : *logins) {
    passwords.insert(login.password_value.value());
  }
  EXPECT_EQ(passwords, (std::set<std::u16string>{u"first", u"remote"}));
}

TEST_F(Connected, FailedEditIsOfferedAgainOnRustSignal) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  auto version = Metadata()->GetAllMetadata().begin()->second->server_version();
  const int given = observed->updates;
  const int signals = observed->signals;
  observed->commits.clear();
  std::vector<int64_t> sequences;
  observed->on_commit = base::BindLambdaForTesting([&] {
    auto batch = Metadata();
    ASSERT_EQ(batch->GetAllMetadata().size(), 1u);
    sequences.push_back(
        batch->GetAllMetadata().begin()->second->sequence_number());
  });
  sync_test_fault(account.get(), true);
  Edit(u"retry");
  Wait(Result::kRetry);
  sync_test_fault(account.get(), false);
  EXPECT_EQ(observed->updates, given);
  EXPECT_EQ(observed->commits.size(), 1u);
  Wait();
  EXPECT_GT(observed->signals, signals);
  ASSERT_EQ(observed->commits.size(), 2u);
  ASSERT_EQ(sequences.size(), 2u);
  EXPECT_EQ(sequences[0], sequences[1]);
  for (const auto& wire : observed->commits) {
    EXPECT_EQ(wire.version(), version);
  }
  EXPECT_TRUE(sync_test_has(account.get(), false, "retry"));
}

TEST_F(Connected, DeferredChangeDoesNotLoop) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  auto given = observed->updates;
  observed->commits.clear();
  observed->defer = true;
  Edit(u"deferred");
  Wait();
  EXPECT_EQ(observed->commits.size(), 1u);
  EXPECT_EQ(observed->updates, given + 1);
  EXPECT_TRUE(sync_test_has(account.get(), false, "first"));
  observed->Signal();
  Wait();
  EXPECT_EQ(observed->commits.size(), 2u);
  EXPECT_TRUE(sync_test_has(account.get(), false, "deferred"));
}

TEST_F(Connected, CommitAnswerAfterAccountStop) {
  Start();
  Wait();
  auto marker = Metadata()->GetDataTypeState().progress_marker().token();
  observed->pause_reply = SyncChannel::Reply::kCommitted;
  base::RunLoop loop;
  observed->reached = loop.QuitClosure();
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  loop.Run();
  auto late = std::move(observed->paused);
  tangent_sync_stop(sync_test_port(account.get()));
  std::move(late).Run();
  Stop();
  Reopen();
  auto batch = Metadata();
  EXPECT_EQ(batch->GetDataTypeState().progress_marker().token(), marker);
  ASSERT_EQ(batch->GetAllMetadata().size(), 1u);
  EXPECT_EQ(batch->GetAllMetadata().begin()->second->acked_sequence_number(),
            0);
}

TEST_F(Connected, DeletionAfterLostCreationAnswer) {
  Start();
  Wait();
  observed->pause_reply = SyncChannel::Reply::kCommitted;
  base::RunLoop loop;
  observed->reached = loop.QuitClosure();
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  loop.Run();
  EXPECT_TRUE(sync_test_has(account.get(), false, "first"));
  Stop();
  Reopen();
  sync_test_restart(account.get(), false);
  ASSERT_TRUE(store->RemoveLogin(FROM_HERE, Login()).has_value());
  Start();
  Wait();
  ASSERT_EQ(observed->commits.size(), 1u);
  EXPECT_TRUE(observed->commits.front().deleted());
  EXPECT_TRUE(sync_test_has(account.get(), false, nullptr));
  EXPECT_TRUE(store->GetAllLogins()->empty());
}

enum class Cut {
  kBeforeCommit,
  kBeforeConfirmation,
  kAfterConfirmation,
  kBeforeGive,
  kAfterGive
};

class Interrupted : public Connected,
                    public testing::WithParamInterface<Cut> {
 protected:
  void Interrupt() {
    base::RunLoop loop;
    observed->reached = loop.QuitClosure();
    switch (GetParam()) {
      case Cut::kBeforeCommit:
        observed->pause_request = SyncChannel::Request::kCommit;
        break;
      case Cut::kBeforeConfirmation:
        observed->pause_reply = SyncChannel::Reply::kCommitted;
        break;
      case Cut::kAfterConfirmation:
        observed->pause_request = SyncChannel::Request::kUpdates;
        break;
      case Cut::kBeforeGive:
        observed->pause_reply = SyncChannel::Reply::kUpdates;
        break;
      case Cut::kAfterGive:
        break;
    }
    if (GetParam() == Cut::kAfterGive) {
      Wait();
    } else {
      loop.Run();
      ASSERT_TRUE(observed->paused);
    }
    Stop();
    Reopen();
    sync_test_restart(account.get(), false);
    Start();
    Wait();
  }
};

TEST_P(Interrupted, Join) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Interrupt();
  Check(u"first");
  EXPECT_TRUE(sync_test_has(account.get(), false, "first"));
  EXPECT_EQ(observed->commits.empty(), GetParam() == Cut::kAfterGive);
}

TEST_P(Interrupted, EditAfterJoin) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  Edit(u"edited");
  Interrupt();
  Check(u"edited");
  EXPECT_TRUE(sync_test_has(account.get(), false, "edited"));
  const bool replay = GetParam() == Cut::kBeforeCommit ||
                      GetParam() == Cut::kBeforeConfirmation;
  EXPECT_EQ(observed->commits.size(), replay ? 1u : 0u);
}

INSTANTIATE_TEST_SUITE_P(Crash,
                         Interrupted,
                         testing::Values(Cut::kBeforeCommit,
                                         Cut::kBeforeConfirmation,
                                         Cut::kAfterConfirmation,
                                         Cut::kBeforeGive,
                                         Cut::kAfterGive));

class InFlight : public Connected, public testing::WithParamInterface<bool> {};

TEST_P(InFlight, OriginalBaseSurvivesAnUnseenUpdate) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  auto prior = Metadata();
  ASSERT_EQ(prior->GetAllMetadata().size(), 1u);
  auto version = prior->GetAllMetadata().begin()->second->server_version();
  auto marker = prior->GetDataTypeState().progress_marker().token();
  observed->pause_reply = SyncChannel::Reply::kUpdates;
  base::RunLoop loop;
  observed->reached = loop.QuitClosure();
  sync_test_remote(account.get(), "remote");
  loop.Run();
  ASSERT_TRUE(observed->paused);
  if (GetParam()) {
    ASSERT_TRUE(store->RemoveLogin(FROM_HERE, Login()).has_value());
  } else {
    Edit(u"local");
  }
  std::move(observed->paused).Run();
  // The update has reached the processor queue. Disconnect behind it before
  // the new local nudge can fetch the concurrent change.
  Stop();
  Reopen();
  auto after = Metadata();
  EXPECT_NE(after->GetDataTypeState().progress_marker().token(), marker);
  ASSERT_EQ(after->GetAllMetadata().size(), 1u);
  const auto& entry = *after->GetAllMetadata().begin()->second;
  EXPECT_EQ(entry.server_version(), version);
  EXPECT_GT(entry.sequence_number(), entry.acked_sequence_number());
  if (GetParam()) {
    EXPECT_TRUE(store->GetAllLogins()->empty());
  } else {
    Check(u"local");
  }
  sync_test_restart(account.get(), false);
  Start();
  Wait();
  ASSERT_EQ(observed->commits.size(), 1u);
  EXPECT_EQ(observed->commits.front().version(), version);
  EXPECT_EQ(observed->commits.front().deleted(), GetParam());
}

TEST_P(InFlight, ReopenEitherSideOfAnIncomingDeletion) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  base::RunLoop loop;
  if (GetParam()) {
    observed->pause_reply = SyncChannel::Reply::kUpdates;
    observed->reached = loop.QuitClosure();
  }
  sync_test_remote(account.get(), nullptr);
  if (GetParam()) {
    loop.Run();
    Check(u"first");
  } else {
    Wait();
    ASSERT_TRUE(store->GetAllLogins()->empty());
  }
  Stop();
  Reopen();
  sync_test_restart(account.get(), false);
  Start();
  Wait();
  EXPECT_TRUE(store->GetAllLogins()->empty());
  EXPECT_TRUE(observed->commits.empty());
  EXPECT_TRUE(sync_test_has(account.get(), false, nullptr));
}

INSTANTIATE_TEST_SUITE_P(Recovery, InFlight, testing::Bool());

TEST_F(Connected, StopWhileLoading) {
  Start();
  Stop();
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();
  EXPECT_TRUE(sync_test_has(account.get(), false, "first"));
}

TEST_F(Connected, OneFailedProcessorDoesNotStopTheOtherProfile) {
  ASSERT_TRUE(store->AddLogin(Login()).has_value());
  Start();
  Wait();

  pm::LoginDatabaseAsyncHelper other(
      std::make_unique<pm::LoginDatabase>(
          dir.GetPath().AppendASCII("Other Login Data"),
          pm::IsAccountStore(false)),
      base::SequencedTaskRunner::GetCurrentDefault(),
      syncer::WipeModelUponSyncDisabledBehavior::kNever);
  other.CreateSyncBackend();
  ASSERT_TRUE(other.Initialize(base::DoNothing(), base::DoNothing(),
                               base::DoNothing(), encryptor));
  auto login = Login();
  login.password_value = pm::PasswordString(u"other");
  ASSERT_TRUE(other.AddLogin(std::move(login)).has_value());

  auto controller = std::make_unique<syncer::DataTypeController>(
      syncer::PASSWORDS,
      std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
          base::SequencedTaskRunner::GetCurrentDefault(),
          base::BindRepeating(
              &pm::LoginDatabaseAsyncHelper::GetSyncControllerDelegate,
              base::Unretained(&other))),
      nullptr);
  auto* failing = controller.get();
  base::RunLoop loaded;
  base::RunLoop failed;
  std::string failure;
  SyncConnection second(
      std::move(controller),
      SyncChannel::Create(*sync_test_port(account.get()), kSecond,
                          syncer::PASSWORDS),
      "device",
      base::BindLambdaForTesting([&](Result result, std::string error) {
        if (result == Result::kFailed) {
          failure = std::move(error);
          failed.Quit();
        } else {
          EXPECT_EQ(result, Result::kDelivered);
          loaded.Quit();
        }
      }));
  second.Start();
  loaded.Run();
  tasks.RunUntilIdle();
  EXPECT_TRUE(sync_test_has(account.get(), false, "first"));
  EXPECT_TRUE(sync_test_has(account.get(), true, "other"));
  failing->ReportBridgeErrorForTest();
  failed.Run();
  EXPECT_FALSE(failure.empty());
  Edit(u"still running");
  Wait();
  EXPECT_TRUE(sync_test_has(account.get(), false, "still running"));
  EXPECT_TRUE(sync_test_has(account.get(), true, "other"));
  tasks.RunUntilIdle();
}

}  // namespace
}  // namespace tangent
