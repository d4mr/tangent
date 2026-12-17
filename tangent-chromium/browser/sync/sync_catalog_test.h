// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_SYNC_CATALOG_TEST_H_
#define TANGENT_BROWSER_SYNC_SYNC_CATALOG_TEST_H_

#include <array>
#include <deque>

#include "base/base64.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/json/json_reader.h"
#include "base/run_loop.h"
#include "base/test/bind.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "content/public/test/browser_task_environment.h"
#include "content/public/test/test_content_client_initializer.h"
#include "tangent/browser/sync/catalog_recorder.h"
#include "tangent/browser/sync/sync_test_support.h"

namespace tangent::sync_test {

extern "C" Account* sync_test_catalog(const char*);
extern "C" bool sync_test_catalog_id(const Account*,
                                     const char*,
                                     const char*,
                                     char*,
                                     size_t);
extern "C" size_t sync_test_device(const Account*, char*, size_t);
extern "C" bool sync_test_entry(const Account*,
                                const char*,
                                const char*,
                                const char*);

inline constexpr char kOne[] = "30000000-0000-4000-8000-000000000001";
inline constexpr char kTwo[] = "30000000-0000-4000-8000-000000000002";
inline constexpr char kThree[] = "30000000-0000-4000-8000-000000000003";
inline constexpr auto kCuts =
    std::array{Cut::kBeforeCommit, Cut::kBeforeConfirmation,
               Cut::kAfterConfirmation, Cut::kBeforeGive, Cut::kAfterGive};

class CatalogTest : public testing::Test {
 protected:
  using Result = SyncConnection::Result;
  CatalogTest(const char* kind, uint32_t store) : kind(kind), store(store) {}
  virtual void Open() = 0;
  virtual void Close() = 0;
  virtual CatalogRecorder& Recorder() = 0;
  virtual void Put(std::string id, std::string name) = 0;
  virtual void Erase(std::string id) = 0;
  virtual std::vector<std::string> Titles() = 0;
  virtual base::DictValue Disk() = 0;
  virtual base::FilePath File() = 0;
  virtual std::string RemoteValue(std::string name) = 0;
  virtual std::string LocalId(std::string title) = 0;

  AccountPtr New() {
    auto path = dir.GetPath().AppendASCII("sync").value();
    return AccountPtr(store == 4 ? sync_test_new(path.c_str())
                                 : sync_test_catalog(path.c_str()),
                      sync_test_drop);
  }
  void SetUp() override {
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    root = dir.GetPath().AppendASCII("first");
    ASSERT_TRUE(base::CreateDirectory(root));
    account = New();
    Open();
  }
  void TearDown() override {
    Stop();
    Close();
    tasks.RunUntilIdle();
  }
  void Start(base::ScopedClosureRunner stopped = {}) {
    Stop();
    auto* processor = Recorder().change_processor();
    ASSERT_FALSE(processor->GetError());
    auto controller = std::make_unique<syncer::DataTypeController>(
        syncer::PREFERENCES,
        std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            base::SequencedTaskRunner::GetCurrentDefault(),
            base::BindRepeating(
                &syncer::DataTypeLocalChangeProcessor::GetControllerDelegate,
                base::Unretained(processor))),
        nullptr);
    control = controller.get();
    auto channel = std::make_unique<Observed>(SyncChannel::Create(
        *sync_test_port(account.get()), "", syncer::PREFERENCES, store));
    trace = channel.get();
    std::string id(128, '\0');
    auto n = sync_test_device(account.get(), id.data(), id.size());
    ASSERT_LE(n, id.size());
    connection = std::make_unique<SyncConnection>(
        std::move(controller), std::move(channel), id.substr(0, n),
        base::BindLambdaForTesting([this](Result result, std::string error) {
          results.emplace_back(result, error);
          if (waiting)
            std::move(waiting).Run();
        }));
    connection->Start(std::move(stopped));
  }
  void Wait(Result expected = Result::kDelivered) {
    if (results.empty()) {
      base::RunLoop loop;
      waiting = loop.QuitClosure();
      loop.Run();
    }
    ASSERT_FALSE(results.empty());
    ASSERT_EQ(results.front().first, expected) << results.front().second;
    results.pop_front();
    base::RunLoop().RunUntilIdle();
  }
  void Sync() {
    Start();
    Wait();
  }
  void Stop() {
    control = nullptr;
    trace = nullptr;
    connection.reset();
    results.clear();
    base::RunLoop().RunUntilIdle();
  }
  void Restart(bool empty = false) {
    Stop();
    Close();
    tasks.RunUntilIdle();
    sync_test_restart(account.get(), empty);
    Open();
  }
  void Switch() {
    Stop();
    Close();
    tasks.RunUntilIdle();
    sync_test_flush(account.get());
    if (!peer) {
      peer.reset(sync_test_peer(
          account.get(), dir.GetPath().AppendASCII("peer").value().c_str()));
      other = dir.GetPath().AppendASCII("second");
      ASSERT_TRUE(base::CreateDirectory(other));
    } else {
      sync_test_restart(peer.get(), false);
    }
    account.swap(peer);
    std::swap(root, other);
    Open();
  }
  void Pause(Cut cut) {
    if (cut == Cut::kAfterGive)
      return Wait();
    base::RunLoop loop;
    trace->reached = loop.QuitClosure();
    PauseAt(*trace, cut);
    loop.Run();
    ASSERT_TRUE(trace->paused);
  }
  std::string Shared(const std::string& title) {
    std::string id(36, '\0');
    EXPECT_TRUE(sync_test_catalog_id(account.get(), kind, title.c_str(),
                                     id.data(), id.size()))
        << title;
    return id;
  }
  void Remote(std::string id, std::string title) {
    auto value = RemoteValue(title);
    sync_test_change(account.get(), kind, id.c_str(),
                     title.empty() ? nullptr : value.c_str());
  }
  std::string Key(const std::string& id) {
    return std::string(kind) + "\n" + id;
  }
  base::DictValue ReadFile() {
    std::string bytes;
    EXPECT_TRUE(base::ReadFileToString(File(), &bytes));
    auto file = base::JSONReader::ReadDict(bytes, base::JSON_PARSE_RFC);
    EXPECT_TRUE(file);
    return file ? std::move(*file) : base::DictValue();
  }
  sync_pb::EntityMetadata Entry(std::string id) {
    sync_pb::EntityMetadata entry;
    auto disk = Disk();
    auto* entities = disk.FindDict("entities");
    auto* encoded = entities ? entities->FindString(Key(id)) : nullptr;
    std::string bytes;
    EXPECT_TRUE(encoded && base::Base64Decode(*encoded, &bytes) &&
                entry.ParseFromString(bytes))
        << id;
    return entry;
  }
  std::string Token() {
    auto disk = Disk();
    auto* encoded = disk.FindString("state");
    std::string bytes;
    sync_pb::DataTypeState state;
    EXPECT_TRUE(encoded && base::Base64Decode(*encoded, &bytes) &&
                state.ParseFromString(bytes));
    return state.progress_marker().token();
  }

  enum class Op { kJoin, kAdd, kChange, kErase };
  void Interrupt(Op op, Cut cut) {
    Put(kOne, "Home");
    const bool join = op == Op::kJoin;
    const bool add = op == Op::kAdd;
    const bool erase = op == Op::kErase;
    if (!add)
      Put(kTwo, "Work");
    int64_t sequence = 0;
    if (join) {
      Start();
    } else {
      Sync();
      if (!add)
        sequence = Entry(kTwo).sequence_number();
      if (erase)
        Erase(kTwo);
      else
        Put(kTwo, "New");
    }
    Pause(cut);
    Stop();
    EXPECT_FALSE(Token().empty());
    const bool pending =
        cut == Cut::kBeforeCommit || cut == Cut::kBeforeConfirmation;
    if (!erase || pending) {
      auto data = Entry(kTwo);
      EXPECT_EQ(data.is_deleted(), erase);
      EXPECT_EQ(data.sequence_number(), sequence + 1);
      EXPECT_EQ(data.acked_sequence_number(), sequence + !pending);
    } else {
      auto disk = Disk();
      ASSERT_TRUE(disk.FindDict("entities"));
      EXPECT_FALSE(disk.FindDict("entities")->contains(Key(kTwo)));
    }
    Restart();
    Sync();
    auto expected = std::vector<std::string>{"Home"};
    if (!erase)
      expected.push_back(join ? "Work" : "New");
    EXPECT_EQ(Titles(), expected);
    EXPECT_EQ(sync_test_count(account.get(), kind), expected.size());
    if (!join)
      EXPECT_EQ(trace->commits.size(), pending ? 1u : 0u);
    Switch();
    Sync();
    EXPECT_EQ(Titles(), expected);
    EXPECT_TRUE(trace->commits.empty());
  }

  void StopWhileLoading() {
    bool stopped = false;
    Start(base::ScopedClosureRunner(
        base::BindLambdaForTesting([&] { stopped = true; })));
    control = nullptr;
    trace = nullptr;
    connection.reset();
    EXPECT_FALSE(stopped);
    tasks.RunUntilIdle();
    EXPECT_TRUE(stopped);
    Put(kOne, "Home");
    Sync();
    EXPECT_EQ(Shared("Home").size(), 36u);
  }

  void IncomingDeletion(bool before) {
    Put(kOne, "Home");
    Put(kTwo, "Work");
    Sync();
    auto id = Shared("Work");
    base::RunLoop loop;
    if (before) {
      trace->pause_reply = SyncChannel::Reply::kUpdates;
      trace->reached = loop.QuitClosure();
    }
    Remote(id, "");
    if (before) {
      loop.Run();
      EXPECT_EQ(LocalId("Work"), kTwo);
    } else {
      Wait();
      EXPECT_TRUE(LocalId("Work").empty());
    }
    Restart();
    Sync();
    EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
    EXPECT_FALSE(Recorder().PendingDeletion(kTwo));
    EXPECT_TRUE(trace->commits.empty());
    EXPECT_TRUE(sync_test_entry(account.get(), kind, id.c_str(), nullptr));
  }

  void Offline() {
    Put(kOne, "Home");
    Put(kTwo, "Work");
    Sync();
    Stop();
    auto marker = Token();
    auto prior = Entry(kOne);
    Put(kOne, "Local");
    Erase(kTwo);
    EXPECT_EQ(Token(), marker);
    EXPECT_EQ(Entry(kOne).sequence_number(), prior.sequence_number() + 1);
    EXPECT_TRUE(Entry(kTwo).is_deleted());
    Sync();
    EXPECT_EQ(trace->commits.size(), 2u);
    Restart();
    Sync();
    EXPECT_TRUE(trace->commits.empty());
    EXPECT_EQ(sync_test_count(account.get(), kind), 1u);
    EXPECT_FALSE(Shared("Local").empty());
  }

  void Conflict(bool erase) {
    Put(kOne, "Home");
    Put(kTwo, "Work");
    Sync();
    auto version = Entry(kTwo).server_version();
    auto token = Token();
    base::RunLoop loop;
    trace->pause_reply = SyncChannel::Reply::kUpdates;
    trace->reached = loop.QuitClosure();
    Remote(Shared("Work"), "Remote");
    loop.Run();
    ASSERT_TRUE(trace->paused);
    if (erase)
      Erase(kTwo);
    else
      Put(kTwo, "Local");
    std::move(trace->paused).Run();
    Restart();
    auto after = Entry(kTwo);
    EXPECT_NE(Token(), token);
    EXPECT_EQ(after.server_version(), version);
    EXPECT_EQ(after.is_deleted(), erase);
    EXPECT_GT(after.sequence_number(), after.acked_sequence_number());
    Sync();
    ASSERT_EQ(trace->commits.size(), 1u);
    EXPECT_EQ(trace->commits.front().version(), version);
    EXPECT_EQ(trace->commits.front().deleted(), erase);
  }

  void LostCreation() {
    Put(kOne, "Home");
    Sync();
    Put(kTwo, "Work");
    Pause(Cut::kBeforeConfirmation);
    Restart();
    ASSERT_EQ(sync_test_count(account.get(), kind), 2u);
    Erase(kTwo);
    EXPECT_TRUE(Entry(kTwo).is_deleted());
    Sync();
    ASSERT_EQ(trace->commits.size(), 1u);
    EXPECT_TRUE(trace->commits.front().deleted());
    EXPECT_EQ(sync_test_count(account.get(), kind), 1u);
  }

  void Late() {
    Put(kOne, "Home");
    Sync();
    auto token = Token();
    Put(kOne, "Local");
    Pause(Cut::kBeforeConfirmation);
    auto reply = std::move(trace->paused);
    tangent_sync_stop(sync_test_port(account.get()));
    std::move(reply).Run();
    Stop();
    EXPECT_EQ(Token(), token);
    auto entry = Entry(kOne);
    EXPECT_GT(entry.sequence_number(), entry.acked_sequence_number());
  }

  void Retry() {
    Put(kOne, "Home");
    Sync();
    auto before = Entry(kOne);
    auto updates = trace->updates;
    trace->commits.clear();
    base::RunLoop loop;
    trace->on_commit = base::BindLambdaForTesting([&] {
      if (trace->commits.size() == 2) {
        trace->pause_request = SyncChannel::Request::kCommit;
        trace->reached = loop.QuitClosure();
      }
    });
    sync_test_fault(account.get(), true);
    Put(kOne, "Local");
    Wait(Result::kRetry);
    sync_test_fault(account.get(), false);
    loop.Run();
    ASSERT_TRUE(trace->paused);
    trace->on_commit.Reset();
    auto failed = Entry(kOne);
    EXPECT_EQ(trace->updates, updates);
    EXPECT_EQ(failed.sequence_number(), before.sequence_number() + 1);
    EXPECT_LT(failed.acked_sequence_number(), failed.sequence_number());
    std::move(trace->paused).Run();
    Wait();
    ASSERT_EQ(trace->commits.size(), 2u);
    for (const auto& wire : trace->commits)
      EXPECT_EQ(wire.version(), before.server_version());
    EXPECT_EQ(Entry(kOne).acked_sequence_number(), failed.sequence_number());
  }

  void Loss(bool damage) {
    Put(kOne, "Home");
    Put(kTwo, "Work");
    Sync();
    Stop();
    Close();
    tasks.RunUntilIdle();
    if (damage)
      ASSERT_TRUE(base::WriteFile(File(), "{invalid"));
    else
      ASSERT_TRUE(base::DeleteFile(File()));
    sync_test_restart(account.get(), false);
    Open();
    Sync();
    EXPECT_EQ(Titles(), (std::vector<std::string>{"Home", "Work"}));
    EXPECT_TRUE(trace->commits.empty());
    EXPECT_EQ(sync_test_count(account.get(), kind), 2u);
    EXPECT_NE(Shared("Home"), Shared("Work"));
  }

  void EmptyAccount() {
    Put(kOne, "Home");
    Sync();
    Stop();
    Restart(true);
    Sync();
    ASSERT_EQ(trace->commits.size(), 1u);
    EXPECT_EQ(trace->commits.front().version(), -1);
    EXPECT_EQ(Titles(), (std::vector<std::string>{"Home"}));
  }

  void Incoming() {
    Put(kOne, "Home");
    Sync();
    trace->commits.clear();
    Remote(kThree, "Work");
    Wait();
    auto local = LocalId("Work");
    ASSERT_FALSE(local.empty());
    EXPECT_EQ(Entry(local).sequence_number(), 0);
    Remote(kThree, "Change");
    Wait();
    EXPECT_EQ(LocalId("Change"), local);
    Remote(kThree, "");
    Wait();
    EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
    EXPECT_TRUE(trace->commits.empty());
    Restart();
    Sync();
    EXPECT_TRUE(trace->commits.empty());
    EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
  }

  const char* const kind;
  const uint32_t store;
  content::BrowserTaskEnvironment tasks;
  content::TestContentClientInitializer clients;
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(15)};
  base::ScopedTempDir dir;
  AccountPtr account{nullptr, sync_test_drop}, peer{nullptr, sync_test_drop};
  base::FilePath root, other;
  raw_ptr<Observed> trace = nullptr;
  raw_ptr<syncer::DataTypeController> control = nullptr;
  std::unique_ptr<SyncConnection> connection;
  base::OnceClosure waiting;
  std::deque<std::pair<Result, std::string>> results;
};

}  // namespace tangent::sync_test
#endif  // TANGENT_BROWSER_SYNC_SYNC_CATALOG_TEST_H_
