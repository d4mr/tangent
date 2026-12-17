// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/sync_catalog_test.h"

#include "base/base64.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/run_loop.h"
#include "components/sync/model/metadata_change_list.h"

namespace tangent::sync_test {
CatalogTest::CatalogTest(const char* kind, uint32_t store)
    : kind(kind), store(store) {}
CatalogTest::~CatalogTest() = default;

AccountPtr CatalogTest::New() {
  auto path = dir.GetPath().AppendASCII("sync").value();
  return AccountPtr(store == 4 ? sync_test_new(path.c_str())
                               : sync_test_catalog(path.c_str()),
                    sync_test_drop);
}

void CatalogTest::SetUp() {
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  root = dir.GetPath().AppendASCII("first");
  ASSERT_TRUE(base::CreateDirectory(root));
  account = New();
  Open();
}

void CatalogTest::TearDown() {
  Stop();
  Close();
  tasks.RunUntilIdle();
}

void CatalogTest::Start(base::ScopedClosureRunner stopped) {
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
      *sync_test_port(account.get()), "", syncer::PREFERENCES, store, profiles));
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
      }), SyncConnection::List{}, SyncConnection::BookmarkFolders{},
      base::BindRepeating(&CatalogRecorder::DeletedLinks,
                          base::Unretained(&Recorder())));
  connection->Start(std::move(stopped));
}

void CatalogTest::Wait(Result expected) {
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

void CatalogTest::Sync() {
  Start();
  Wait();
}

void CatalogTest::Stop() {
  control = nullptr;
  trace = nullptr;
  connection.reset();
  results.clear();
  base::RunLoop().RunUntilIdle();
}

void CatalogTest::Restart(bool empty) {
  Stop();
  Close();
  tasks.RunUntilIdle();
  sync_test_restart(account.get(), empty);
  Open();
}

void CatalogTest::Switch() {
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

void CatalogTest::Pause(Cut cut) {
  if (cut == Cut::kAfterGive)
    return Wait();
  base::RunLoop loop;
  trace->reached = loop.QuitClosure();
  PauseAt(*trace, cut);
  loop.Run();
  ASSERT_TRUE(trace->paused);
}

std::string CatalogTest::Shared(const std::string& title) {
  std::string id(36, '\0');
  EXPECT_TRUE(sync_test_catalog_id(account.get(), kind, title.c_str(),
                                   id.data(), id.size()))
      << title;
  return id;
}

void CatalogTest::Remote(std::string id, std::string title) {
  auto value = RemoteValue(title);
  sync_test_change(account.get(), kind, id.c_str(),
                   title.empty() ? nullptr : value.c_str());
}

std::string CatalogTest::Key(const std::string& id) {
  return std::string(kind) + "\n" + id;
}

base::DictValue CatalogTest::ReadFile() {
  std::string bytes;
  EXPECT_TRUE(base::ReadFileToString(File(), &bytes));
  auto file = base::JSONReader::ReadDict(bytes, base::JSON_PARSE_RFC);
  EXPECT_TRUE(file);
  return file ? std::move(*file) : base::DictValue();
}

sync_pb::EntityMetadata CatalogTest::Entry(std::string id) {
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

std::string CatalogTest::Token() {
  auto disk = Disk();
  auto* encoded = disk.FindString("state");
  std::string bytes;
  sync_pb::DataTypeState state;
  EXPECT_TRUE(encoded && base::Base64Decode(*encoded, &bytes) &&
              state.ParseFromString(bytes));
  return state.progress_marker().token();
}

void CatalogTest::Interrupt(Op op, Cut cut) {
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

void CatalogTest::StopWhileLoading() {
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

void CatalogTest::IncomingDeletion(bool before) {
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
  // Profile cleanup verifies the directories on a worker after delivery.
  tasks.RunUntilIdle();
  EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
  EXPECT_FALSE(Recorder().PendingDeletion(kTwo));
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_TRUE(sync_test_entry(account.get(), kind, id.c_str(), nullptr));
}

void CatalogTest::Offline() {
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

void CatalogTest::Conflict(bool erase) {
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

void CatalogTest::LostCreation() {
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

void CatalogTest::Late() {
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

void CatalogTest::Retry() {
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

void CatalogTest::CorruptMarker(std::string path) {
  ASSERT_TRUE(Recorder().PendingDeletion(kTwo));
  Stop();
  Close();
  tasks.RunUntilIdle();
  auto file = ReadFile();
  auto* metadata = file.FindDictByDottedPath(path);
  ASSERT_TRUE(metadata);
  auto* raw = metadata->FindString("state");
  std::string bytes;
  sync_pb::DataTypeState saved;
  ASSERT_TRUE(raw && base::Base64Decode(*raw, &bytes) &&
              saved.ParseFromString(bytes));
  saved.mutable_progress_marker()->set_token("bad");
  metadata->Set("state", base::Base64Encode(saved.SerializeAsString()));
  ASSERT_TRUE(base::WriteFile(File(), *base::WriteJson(file)));
  Open();
  tasks.RunUntilIdle();
  EXPECT_FALSE(Recorder().PendingDeletion(kTwo));
  EXPECT_EQ(LocalId("Work"), kTwo);
}

void CatalogTest::Loss(bool damage) {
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

void CatalogTest::EmptyAccount() {
  Put(kOne, "Home");
  Sync();
  Stop();
  Restart(true);
  Sync();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_EQ(trace->commits.front().version(), -1);
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Home"}));
}

extern "C" bool sync_test_lost_title(const Account*,
                                     const char*,
                                     const char*,
                                     const char*);

void CatalogTest::DeletedBeforeEdit() {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  auto shared = Shared("Work");
  base::RunLoop loop;
  trace->pause_reply = SyncChannel::Reply::kUpdates;
  trace->reached = loop.QuitClosure();
  Remote(shared, "");
  loop.Run();
  ASSERT_TRUE(trace->paused);
  Put(kTwo, "Late edit");
  std::move(trace->paused).Run();
  Restart();
  Sync();
  EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
  EXPECT_EQ(LocalId("Home"), kOne);
  EXPECT_TRUE(
      sync_test_lost_title(account.get(), kind, shared.c_str(), "Late edit"));
  Restart();
  Sync();
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_EQ(sync_test_count(account.get(), kind), 1u);
  EXPECT_TRUE(
      sync_test_lost_title(account.get(), kind, shared.c_str(), "Late edit"));
}

void CatalogTest::FirstDropsUnsentDeletion() {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  Stop();
  auto shared = Shared("Work");
  Erase(kTwo);
  ASSERT_TRUE(Entry(kTwo).is_deleted());
  Restart(true);
  Sync();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_EQ(trace->commits.front().specifics().preference().name(), Key(kOne));
  EXPECT_EQ(trace->commits.front().version(), -1);
  EXPECT_EQ(Shared("Work"), shared);
  EXPECT_FALSE(LocalId("Work").empty());
  EXPECT_EQ(LocalId("Home"), kOne);
}

void CatalogTest::RejectPartialBatch() {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  Stop();
  const auto before = Disk();
  syncer::DataTypeSyncBridge& bridge = Recorder();
  auto changes = bridge.CreateMetadataChangeList();
  sync_pb::DataTypeState next;
  next.mutable_progress_marker()->set_token("98765");
  changes->UpdateDataTypeState(next);
  syncer::EntityChangeList batch;
  batch.push_back(syncer::EntityChange::CreateDelete(Key(kTwo), {}));
  syncer::EntityData broken;
  broken.specifics.mutable_preference()->set_value("{");
  batch.push_back(
      syncer::EntityChange::CreateUpdate(Key(kOne), std::move(broken)));
  EXPECT_TRUE(
      bridge.ApplyIncrementalSyncChanges(std::move(changes), std::move(batch)));
  EXPECT_EQ(Disk(), before);
  Restart();
  EXPECT_FALSE(Recorder().PendingDeletion(kTwo));
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Home", "Work"}));
}

void CatalogTest::Incoming() {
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
}  // namespace tangent::sync_test
