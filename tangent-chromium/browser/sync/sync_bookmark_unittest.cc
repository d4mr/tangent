// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/bookmark_folders.h"

#include <algorithm>
#include <map>
#include <optional>
#include <set>
#include <string_view>
#include <tuple>
#include <utility>

#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/logging.h"
#include "base/memory/raw_ref.h"
#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/current_thread.h"
#include "base/task/task_observer.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/task_environment.h"
#include "base/test/test_future.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/favicon/favicon_service_factory.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/sync/local_or_syncable_bookmark_sync_service_factory.h"
#include "chrome/test/base/testing_browser_process.h"
#include "chrome/test/base/testing_profile_manager.h"
#include "components/bookmarks/browser/base_bookmark_model_observer.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/common/bookmark_metrics.h"
#include "components/bookmarks/test/bookmark_test_helpers.h"
#include "components/bookmarks/test/test_bookmark_client.h"
#include "components/favicon/core/test/mock_favicon_service.h"
#include "components/os_crypt/async/browser/test_utils.h"
#include "components/sync/base/server_defined_unique_tags.h"
#include "components/sync/base/unique_position.h"
#include "components/sync/model/forwarding_data_type_controller_delegate.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "components/sync/protocol/bookmark_model_metadata.pb.h"
#include "components/sync/protocol/bookmark_specifics.pb.h"
#include "components/sync_bookmarks/bookmark_model_merger.h"
#include "components/sync_bookmarks/bookmark_model_view.h"
#include "components/sync_bookmarks/bookmark_remote_updates_handler.h"
#include "components/sync_bookmarks/bookmark_sync_service.h"
#include "components/sync_bookmarks/synced_bookmark_tracker.h"
#include "content/public/test/browser_task_environment.h"
#include "tangent/browser/saved_tabs/space_folder_retirement.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/sync/space_recorder.h"
#include "tangent/browser/sync/store_sync.h"
#include "tangent/browser/sync/sync_profile_test_process.h"
#include "tangent/browser/sync/sync_test_support.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/base/models/tree_node_iterator.h"
#include "ui/base/resource/resource_bundle.h"
#include "ui/gfx/image/image_unittest_util.h"

namespace tangent::sync_test {

// ChromeUnitTestSuite supplies this process in the regular unit_tests binary.
void InstallBridgeProfiles() {
  class BridgeProfiles final : public testing::EmptyTestEventListener {
    void OnTestStart(const testing::TestInfo& test) override {
      if (std::string_view(test.test_suite_name()).starts_with(
              "TangentSavedTabBridge"))
        process_.emplace();
    }
    void OnTestEnd(const testing::TestInfo&) override { process_.reset(); }
    std::optional<ProfileTestProcess> process_;
  };
  testing::UnitTest::GetInstance()->listeners().Append(new BridgeProfiles);
}

namespace {

using Node = bookmarks::BookmarkNode;
using Model = bookmarks::BookmarkModel;
using Service = sync_bookmarks::BookmarkSyncService;
using Wipe = syncer::WipeModelUponSyncDisabledBehavior;
using Result = SyncConnection::Result;
constexpr auto kEdit = bookmarks::metrics::BookmarkEditSource::kOther;
constexpr char kSpace[] = "20000000-0000-4000-8000-000000000001";
constexpr char kPeerSpace[] = "20000000-0000-4000-8000-000000000002";
constexpr char kPage[] = "https://reading.example/";

extern "C" void sync_test_space(const Account*, const char*, bool);
extern "C" bool sync_test_catalog_id(const Account*,
                                     const char*,
                                     const char*,
                                     char*,
                                     size_t);
extern "C" bool sync_test_entry(const Account*,
                                const char*,
                                const char*,
                                const char*);

// The same two views and wipe policies as ChromeBookmarkClient. Only the
// local-or-syncable tree belongs to Tangent. Never attach its connection to
// Google's account store, which clears its nodes on CLEAR_METADATA.
class Client final : public bookmarks::TestBookmarkClient {
 public:
  using bookmarks::TestBookmarkClient::TestBookmarkClient;

  void Init(Model* model) override {
    bookmarks::TestBookmarkClient::Init(model);
    owner = model;
  }

  std::string EncodeLocalOrSyncableBookmarkSyncMetadata() override {
    return local.EncodeBookmarkSyncMetadata();
  }

  std::string EncodeAccountBookmarkSyncMetadata() override {
    return account.EncodeBookmarkSyncMetadata();
  }

  void DecodeLocalOrSyncableBookmarkSyncMetadata(
      const std::string& data,
      const base::RepeatingClosure& save) override {
    local.DecodeBookmarkSyncMetadata(
        data, save,
        std::make_unique<
            sync_bookmarks::BookmarkModelViewUsingLocalOrSyncableNodes>(
            owner.get()));
  }

  DecodeAccountBookmarkSyncMetadataResult DecodeAccountBookmarkSyncMetadata(
      const std::string& data,
      const base::RepeatingClosure& save) override {
    account.DecodeBookmarkSyncMetadata(
        data, save,
        std::make_unique<sync_bookmarks::BookmarkModelViewUsingAccountNodes>(
            owner.get()));
    return account.IsTrackingMetadata()
               ? DecodeAccountBookmarkSyncMetadataResult::kSuccess
               : DecodeAccountBookmarkSyncMetadataResult::
                     kMustRemoveAccountPermanentFolders;
  }

  void OnBookmarkNodeRemovedUndoable(const Node*,
                                      size_t,
                                      std::unique_ptr<Node> node) override {
    if (on_remove) {
      std::move(on_remove).Run(std::move(node));
    }
  }

  base::OnceCallback<void(std::unique_ptr<Node>)> on_remove;
  raw_ptr<Model> owner = nullptr;
  Service local{Wipe::kNever};
  Service account{Wipe::kAlways};
};

const Node* Tagged(const Node* parent,
                   const std::string& key,
                   const std::string& value) {
  if (parent) {
    for (const auto& child : parent->children()) {
      std::string text;
      if (child->GetMetaInfo(key, &text) && text == value) {
        return child.get();
      }
    }
  }
  return nullptr;
}

struct Spaces {
  enum Phase { kIdle, kMoving, kAsking };
  explicit Spaces(std::string id) : id(std::move(id)) {}

  const std::string id;
  std::string profile = kProfile;
  Phase phase = kIdle;
  int checks = 0;
  base::RepeatingClosureList finished;
};

class Store {
 public:
  Store(base::FilePath directory,
        Account* account,
        std::string profile,
        Spaces& catalog)
      : path(std::move(directory)),
        engine(account),
        profile_id(std::move(profile)),
        spaces(catalog) {
    Open();
  }

  void Open() {
    ASSERT_TRUE(base::CreateDirectory(path));
    model = std::make_unique<Model>(std::make_unique<Client>(crypt.get()));
    model->Load(path);
    bookmarks::test::WaitForBookmarkModelToLoad(model.get());
  }

  Client& client() { return *static_cast<Client*>(model->client()); }
  const Node* bar() const { return model->bookmark_bar_node(); }
  const Node* other() const { return model->other_node(); }
  const Node* root() const { return Tagged(other(), "tangent.root", "1"); }
  const Node* favorites() const {
    return Tagged(root(), "tangent.favorites", "1");
  }
  const Node* space() const {
    return Tagged(root(), "tangent.space_uuid", spaces->id);
  }
  const Node* Find(const base::Uuid& id) const {
    return model->GetNodeByUuid(
        id, Model::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  }

  const Node* Ensure(bool favorite) {
    if (auto* existing = favorite ? favorites() : space()) {
      return existing;
    }
    if (!root()) {
      Node::MetaInfoMap tag{{"tangent.root", "1"}};
      model->AddFolder(other(), 0, u"Tangent", &tag);
    }
    Node::MetaInfoMap tag;
    tag[favorite ? "tangent.favorites" : "tangent.space_uuid"] =
        favorite ? "1" : spaces->id;
    return model->AddFolder(root(), 0, favorite ? u"Favorites" : u"Reading",
                            &tag);
  }

  sync_pb::BookmarkModelMetadata Metadata() {
    sync_pb::BookmarkModelMetadata data;
    EXPECT_TRUE(
        data.ParseFromString(client().local.EncodeBookmarkSyncMetadata()));
    return data;
  }

  sync_pb::EntityMetadata Row(const Node* node) {
    auto data = Metadata();
    for (const auto& row : data.bookmarks_metadata()) {
      if (row.id() == node->id()) {
        return row.metadata();
      }
    }
    ADD_FAILURE() << "No tracker row for " << node->uuid();
    return {};
  }

  void Start(std::optional<Cut> cut = std::nullopt) {
    SyncConnection::BookmarkFolders folders{
        base::BindLambdaForTesting(
            [this] { return ReadBookmarkFolders(*other()); }),
        profile_id,
        base::BindLambdaForTesting([this](const std::string& id)
                                       -> std::optional<workspace::SpaceRecord> {
          if (id != spaces->id) {
            return std::nullopt;
          }
          workspace::SpaceRecord row;
          row.id = workspace::SpaceId(id);
          row.profile_key = workspace::ProfileKey(spaces->profile);
          row.name = "Reading";
          return row;
        }),
        base::BindLambdaForTesting([this](const std::optional<base::Uuid>& id,
                                          const std::string& title) {
          if (id) {
            EXPECT_EQ(id->AsLowercaseString(), spaces->id);
            EXPECT_EQ(title, "Reading");
            Ensure(false);
          } else if (allow_favorites) {
            Ensure(true);
          }
        }),
        base::BindLambdaForTesting([this] {
          ++spaces->checks;
          return spaces->phase == Spaces::kMoving;
        }),
        base::BindLambdaForTesting([this](base::RepeatingClosure resume) {
          return spaces->finished.Add(std::move(resume));
        }),
        base::BindRepeating(&BookmarkSpace, base::Unretained(model.get()))};
    StartWith(std::move(folders), cut);
  }

  void StartWith(SyncConnection::BookmarkFolders folders,
                 std::optional<Cut> cut = std::nullopt) {
    delivered = 0;
    failed = false;
    auto delegate = client().local.GetBookmarkSyncControllerDelegate(&icons);
    auto controller = std::make_unique<syncer::DataTypeController>(
        syncer::BOOKMARKS,
        std::make_unique<syncer::ForwardingDataTypeControllerDelegate>(
            delegate.get()),
        nullptr);
    auto channel = std::make_unique<Observed>(SyncChannel::Create(
        *sync_test_port(engine), profile_id, syncer::BOOKMARKS));
    observed = channel.get();
    if (cut) {
      PauseAt(*observed, *cut);
      observed->reached = base::DoNothing();
    }
    connection = std::make_unique<SyncConnection>(
        std::move(controller), std::move(channel), "bookmark-test",
        base::BindLambdaForTesting([this](Result result, std::string error) {
          if (result == Result::kDelivered) {
            ++delivered;
          } else if (result == Result::kRetry) {
            ++retries;
            if (retry) {
              std::move(retry).Run();
            } else {
              ADD_FAILURE() << error;
            }
          } else {
            failure = std::move(error);
            failed = true;
          }
        }),
        SyncConnection::List(), std::move(folders));
    connection->Start();
  }

  void Wait(int previous = 0) {
    ASSERT_TRUE(base::test::RunUntil([&] {
      return failed || (delivered > previous && connection->IsSettled());
    }));
    ASSERT_FALSE(failed) << failure;
  }

  void Paused() {
    ASSERT_TRUE(
        base::test::RunUntil([&] { return failed || !!observed->paused; }));
    ASSERT_FALSE(failed) << failure;
  }

  void Stop() {
    observed = nullptr;
    connection.reset();
  }

  const base::FilePath path;
  const raw_ptr<Account> engine;
  const std::string profile_id;
  const raw_ref<Spaces> spaces;
  testing::NiceMock<favicon::MockFaviconService> icons;
  // The default test client generates a new key on every load. Reopen the
  // encrypted file with this store's original key, as a real profile does.
  std::unique_ptr<os_crypt_async::OSCryptAsync> crypt =
      os_crypt_async::GetTestOSCryptAsyncForTesting();
  std::unique_ptr<Model> model;
  int delivered = 0;
  int retries = 0;
  bool failed = false;
  bool allow_favorites = true;
  std::string failure;
  base::OnceClosure retry;
  std::unique_ptr<SyncConnection> connection;
  raw_ptr<Observed> observed = nullptr;
};

}  // namespace

class MoveStore : public Store {
 public:
  using Store::Store;

  std::unique_ptr<TangentSavedTabBridge> ObserveLoad(
      base::OnceCallback<void(std::string)> opened) {
    model = std::make_unique<Model>(std::make_unique<Client>(crypt.get()));
    auto bridge = Bridge();
    bridge->opened_ = std::move(opened);
    model->Load(path);
    return bridge;
  }

  std::unique_ptr<TangentSavedTabBridge> Bridge() {
    return std::unique_ptr<TangentSavedTabBridge>(
        new TangentSavedTabBridge(model.get(), profile_id));
  }
};

namespace {

class Bookmarks : public testing::Test {
 protected:
  void SetUp() override {
    ui::ResourceBundle::InitSharedInstanceWithPakPath(
        base::PathService::CheckedGet(base::DIR_EXE)
            .AppendASCII("components_tests_resources.pak"));
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    account.reset(sync_test_new(File("engine").value().c_str()));
    sync_test_space(account.get(), kSpace, false);
    first =
        std::make_unique<Store>(File("one"), account.get(), kProfile, spaces);
  }

  void TearDown() override {
    second.reset();
    first.reset();
    tasks.RunUntilIdle();
    peer.reset();
    account.reset();
    ui::ResourceBundle::CleanupSharedInstance();
  }

  base::FilePath File(const char* name) const {
    return dir.GetPath().AppendASCII(name);
  }

  void Reopen(bool empty_engine = false, bool empty_model = false) {
    first->Stop();
    first->model.reset();
    tasks.RunUntilIdle();
    sync_test_restart(account.get(), empty_engine);
    if (empty_engine) {
      sync_test_space(account.get(), kSpace, false);
    }
    if (empty_model) {
      ASSERT_TRUE(base::DeletePathRecursively(first->path));
    }
    first->Open();
  }

  void Peer() {
    sync_test_flush(account.get());
    peer.reset(sync_test_peer(account.get(), File("peer").value().c_str()));
    sync_test_space(peer.get(), kPeerSpace, false);
    second =
        std::make_unique<Store>(File("two"), peer.get(), kProfile, peer_spaces);
  }

  void Exchange(Store& from, Store& to) {
    sync_test_flush(from.engine);
    sync_test_flush(to.engine);
    int before = to.delivered;
    to.observed->Signal();
    to.Wait(before);
  }

  base::test::TaskEnvironment tasks;
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(30)};
  base::ScopedTempDir dir;
  AccountPtr account{nullptr, sync_test_drop};
  AccountPtr peer{nullptr, sync_test_drop};
  Spaces spaces{kSpace};
  Spaces peer_spaces{kPeerSpace};
  std::unique_ptr<Store> first;
  std::unique_ptr<Store> second;
};

TEST_F(Bookmarks, LocalTreeOnly) {
  auto& s = *first;
  ASSERT_TRUE(s.client().account.bookmark_model_view());
  s.model->CreateAccountPermanentFolders();
  auto* private_bar = s.model->account_bookmark_bar_node();
  s.model->AddFolder(private_bar, 0, u"account only");
  auto* folder = s.model->AddFolder(s.bar(), 0, u"read");
  s.Start();
  s.Wait();
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
  EXPECT_EQ(private_bar->children().size(), 1u);
  EXPECT_FALSE(s.client().account.IsTrackingMetadata());
  EXPECT_EQ(s.Row(folder).sequence_number(),
            s.Row(folder).acked_sequence_number());
  Peer();
  second->Start();
  second->Wait();
  ASSERT_EQ(second->bar()->children().size(), 1u);
  EXPECT_EQ(second->bar()->children()[0]->GetTitle(), u"read");
  EXPECT_TRUE(second->observed->commits.empty());
}

class BookmarkCut : public Bookmarks,
                    public testing::WithParamInterface<Cut> {};

TEST_P(BookmarkCut, Join) {
  auto& s = *first;
  const auto id = s.model->AddFolder(s.bar(), 0, u"first")->uuid();
  s.Start(GetParam());
  if (GetParam() == Cut::kAfterGive) {
    s.Wait();
  } else {
    s.Paused();
  }
  Reopen();
  ASSERT_TRUE(s.Find(id));
  s.Start();
  s.Wait();
  ASSERT_EQ(s.bar()->children().size(), 1u);
  EXPECT_EQ(s.bar()->children().front()->uuid(), id);
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
  EXPECT_EQ(s.Row(s.Find(id)).sequence_number(),
            s.Row(s.Find(id)).acked_sequence_number());
  Reopen();
  s.Start();
  s.Wait();
  EXPECT_TRUE(s.observed->commits.empty());
}

TEST_P(BookmarkCut, RenameAndDelete) {
  auto& s = *first;
  s.Start();
  s.Wait();
  const auto id = s.model->AddFolder(s.bar(), 0, u"old")->uuid();
  auto* gone = s.model->AddFolder(s.bar(), 1, u"gone");
  s.Wait(s.delivered);
  s.Stop();
  s.model->SetTitle(s.Find(id), u"new", kEdit);
  s.model->Remove(gone, kEdit, FROM_HERE);
  s.Start(GetParam());
  if (GetParam() == Cut::kAfterGive) {
    s.Wait();
  } else {
    s.Paused();
  }
  Reopen();
  s.Start();
  s.Wait();
  ASSERT_EQ(s.bar()->children().size(), 1u);
  ASSERT_TRUE(s.Find(id));
  EXPECT_EQ(s.Find(id)->GetTitle(), u"new");
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
  EXPECT_TRUE(sync_test_entry(account.get(), "item",
                              id.AsLowercaseString().c_str(),
                              R"({"title":"new","parent":"bar"})"));
}

INSTANTIATE_TEST_SUITE_P(Recovery,
                         BookmarkCut,
                         testing::Values(Cut::kBeforeCommit,
                                         Cut::kBeforeConfirmation,
                                         Cut::kAfterConfirmation,
                                         Cut::kBeforeGive,
                                         Cut::kAfterGive));

TEST_F(Bookmarks, DeleteAfterLostCreationResponse) {
  auto& s = *first;
  s.Start();
  s.Wait();
  PauseAt(*s.observed, Cut::kBeforeConfirmation);
  s.observed->reached = base::DoNothing();
  auto id = s.model->AddFolder(s.bar(), 0, u"lost")->uuid();
  s.Paused();
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
  Reopen();
  ASSERT_TRUE(s.Find(id));
  s.model->Remove(s.Find(id), kEdit, FROM_HERE);
  s.Start();
  s.Wait();
  ASSERT_EQ(s.observed->commits.size(), 1u);
  EXPECT_TRUE(s.observed->commits.front().deleted());
  EXPECT_EQ(sync_test_count(account.get(), "item"), 0u);
  EXPECT_TRUE(s.bar()->children().empty());
}

TEST_F(Bookmarks, EmptyFilesRejoin) {
  auto& s = *first;
  s.model->AddFolder(s.bar(), 0, u"keep");
  s.Start();
  s.Wait();
  sync_test_flush(account.get());
  Reopen(false, true);
  ASSERT_TRUE(s.bar()->children().empty());
  s.Start();
  s.Wait();
  ASSERT_EQ(s.bar()->children().size(), 1u);
  EXPECT_EQ(s.bar()->children().front()->GetTitle(), u"keep");
  EXPECT_TRUE(s.observed->commits.empty());
  Reopen(true);
  s.Start();
  s.Wait();
  ASSERT_EQ(s.observed->commits.size(), 1u);
  EXPECT_EQ(s.observed->commits.front().version(), -1);
  EXPECT_EQ(s.bar()->children().size(), 1u);
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
}

TEST_F(Bookmarks, RetryPreservesBaseAndSequence) {
  auto& s = *first;
  s.Start();
  s.Wait();
  auto* node = s.model->AddFolder(s.bar(), 0, u"old");
  s.Wait(s.delivered);
  const auto before = s.Row(node);
  const int updates = s.observed->updates;
  sync_test_fault(account.get(), true);
  s.retry = base::BindLambdaForTesting([&] {
    EXPECT_EQ(s.observed->updates, updates);
    EXPECT_EQ(s.Row(node).acked_sequence_number(),
              before.acked_sequence_number());
    sync_test_fault(account.get(), false);
  });
  s.model->SetTitle(node, u"new", kEdit);
  s.Wait(s.delivered);
  EXPECT_EQ(s.retries, 1);
  ASSERT_EQ(s.observed->commits.size(), 3u);
  EXPECT_EQ(s.observed->commits[1].SerializeAsString(),
            s.observed->commits[2].SerializeAsString());
  EXPECT_EQ(s.observed->commits[2].version(), before.server_version());
  EXPECT_EQ(s.Row(node).acked_sequence_number(), before.sequence_number() + 1);
  EXPECT_GT(s.observed->signals, 0);
}

TEST_F(Bookmarks, AnswerAfterStopIsNotAConfirmation) {
  auto& s = *first;
  s.Start();
  s.Wait();
  PauseAt(*s.observed, Cut::kBeforeConfirmation);
  s.observed->reached = base::DoNothing();
  auto id = s.model->AddFolder(s.bar(), 0, u"pending")->uuid();
  s.Paused();
  const auto before = s.Row(s.Find(id));
  tangent_sync_stop(sync_test_port(account.get()));
  EXPECT_FALSE(s.observed->Active());
  auto reply = std::move(s.observed->paused);
  s.observed = nullptr;
  std::move(reply).Run();
  // Let the processor handle any incorrectly forwarded confirmation before
  // reopening can invalidate its weak pointers and hide the error.
  tasks.RunUntilIdle();
  ASSERT_TRUE(s.Find(id));
  EXPECT_EQ(s.Row(s.Find(id)).acked_sequence_number(),
            before.acked_sequence_number());
  Reopen();
  ASSERT_TRUE(s.Find(id));
  EXPECT_EQ(s.Row(s.Find(id)).acked_sequence_number(),
            before.acked_sequence_number());
  EXPECT_GT(before.sequence_number(), before.acked_sequence_number());
}

TEST_F(Bookmarks, LimitErrorIsIsolatedToOneProfile) {
  auto& s = *first;
  s.client().local.SetLocalBookmarksLimitForTesting(1);
  s.model->AddFolder(s.bar(), 0, u"a");
  s.model->AddFolder(s.bar(), 1, u"b");
  second =
      std::make_unique<Store>(File("work"), account.get(), kSecond, spaces);
  second->model->AddFolder(second->bar(), 0, u"work");
  s.Start();
  second->Start();
  ASSERT_TRUE(base::test::RunUntil([&] { return s.failed; }));
  EXPECT_FALSE(s.failure.empty());
  EXPECT_EQ(s.bar()->children().size(), 2u);
  second->Wait();
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
  EXPECT_EQ(second->bar()->children().size(), 1u);
}

void RejectedPage(Store& s, bool fresh) {
  auto* parent = s.model->AddFolder(s.bar(), 0, u"parent");
  auto* last = s.model->AddFolder(parent, 0, u"last");
  const auto id = last->uuid();
  s.Start(Cut::kBeforeCommit);
  s.Paused();
  ASSERT_EQ(s.observed->commits.size(), 2u);
  s.observed->paused.Reset();
  s.observed->commits.clear();
  // Tracker traversal is parent first, then children in model order.
  // Acknowledging the original page would silently skip the last child.
  for (int i = 0; i < 127; ++i) {
    s.model->AddFolder(parent, i, base::NumberToString16(i));
  }
  if (fresh) {
    // Ask Rust for the real First payload, including the permanent folders.
    ASSERT_TRUE(s.observed->Send(SyncChannel::Request::kStart, -1, {}));
  } else {
    s.observed->Signal(SyncChannel::Reply::kWaiting);
    s.observed->Signal();
  }
  s.Wait();
  ASSERT_EQ(s.observed->commits.size(), 129u);
  EXPECT_EQ(s.observed->commits.back().specifics().bookmark().guid(),
            id.AsLowercaseString());
  EXPECT_EQ(sync_test_count(s.engine, "item"), 129u);
  // Join assigns account IDs independently of the local UUIDs on the wire.
  std::string shared_parent(36, '\0');
  std::string shared_last(36, '\0');
  ASSERT_TRUE(sync_test_catalog_id(s.engine, "item", "parent",
                                   shared_parent.data(), shared_parent.size()));
  ASSERT_TRUE(sync_test_catalog_id(s.engine, "item", "last", shared_last.data(),
                                   shared_last.size()));
  const auto fields = R"({"parent":"item:)" + shared_parent + R"("})";
  EXPECT_TRUE(sync_test_entry(s.engine, "item", shared_last.c_str(),
                              fields.c_str()));
}

TEST_F(Bookmarks, WaitingDoesNotConfirmTheNextPage) {
  RejectedPage(*first, false);
}

TEST_F(Bookmarks, FreshStartDoesNotConfirmTheNextPage) {
  RejectedPage(*first, true);
}

TEST_F(Bookmarks, StopAndRestartWithAnOutstandingIcon) {
  auto& s = *first;
  auto* folder = s.model->AddFolder(s.bar(), 0, u"ready");
  auto* link = s.model->AddURL(folder, 0, u"unloaded", GURL(kPage));
  s.Start();
  ASSERT_TRUE(base::test::RunUntil([&] {
    if (s.observed->commits.empty()) {
      return false;
    }
    auto row = s.Row(folder);
    return row.acked_sequence_number() == row.sequence_number();
  }));
  tasks.RunUntilIdle();
  ASSERT_EQ(s.observed->commits.size(), 1u);
  EXPECT_EQ(s.observed->updates, 0);
  EXPECT_FALSE(s.connection->IsSettled());
  s.Stop();
  tasks.RunUntilIdle();
  s.model->SetTitle(link, u"offline", kEdit);
  ASSERT_TRUE(s.client().SimulateEmptyFaviconLoaded(link->url()));
  s.Start();
  s.Wait();
  // The folder was staged, but the join never finished. Reoffer both.
  ASSERT_EQ(s.observed->commits.size(), 2u);
  EXPECT_EQ(s.observed->commits.front().specifics().bookmark().guid(),
            folder->uuid().AsLowercaseString());
  const auto& saved = s.observed->commits.back().specifics().bookmark();
  EXPECT_EQ(saved.guid(), link->uuid().AsLowercaseString());
  EXPECT_EQ(saved.full_title(), "offline");
  EXPECT_EQ(sync_test_count(account.get(), "item"), 2u);
}

TEST_F(Bookmarks, ColdRenameWaitsForIconAndRecoversAfterStop) {
  auto& s = *first;
  s.Start();
  s.Wait();
  auto* link = s.model->AddURL(s.bar(), 0, u"before", GURL(kPage));
  const auto id = link->uuid();
  ASSERT_TRUE(s.client().SimulateEmptyFaviconLoaded(link->url()));
  s.Wait(s.delivered);
  const auto original_version = s.Row(link).server_version();
  s.Stop();
  s.model->SetTitle(link, u"unsent", kEdit);
  Reopen();
  s.Start();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return s.client().HasFaviconLoadTasks(); }));
  tasks.RunUntilIdle();
  EXPECT_EQ(s.observed->updates, 0);
  EXPECT_TRUE(s.observed->commits.empty());
  EXPECT_FALSE(s.connection->IsSettled());
  Reopen();
  ASSERT_TRUE(s.Find(id));
  EXPECT_EQ(s.Find(id)->GetTitle(), u"unsent");
  s.Start();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return s.client().HasFaviconLoadTasks(); }));
  ASSERT_TRUE(s.client().SimulateFaviconLoaded(
      GURL(kPage), GURL("https://reading.example/i"),
      gfx::test::CreateImage(16, SK_ColorBLUE)));
  s.Wait();
  ASSERT_EQ(s.observed->commits.size(), 1u);
  EXPECT_EQ(s.observed->commits.front().version(), original_version);
  EXPECT_FALSE(
      s.observed->commits.front().specifics().bookmark().favicon().empty());
  EXPECT_TRUE(sync_test_entry(account.get(), "item",
                              id.AsLowercaseString().c_str(),
                              R"({"title":"unsent"})"));
}

class FolderRotation : public Bookmarks,
                       public testing::WithParamInterface<bool> {};

TEST_P(FolderRotation, MoveBelowFormerDescendant) {
  auto& s = *first;
  s.Start();
  s.Wait();
  const auto low = base::Uuid::ParseLowercase("10000000-0000-4000-8000-00000007a001");
  const auto high = base::Uuid::ParseLowercase("90000000-0000-4000-8000-00000007a002");
  const auto c = GetParam() ? low : high;
  const auto p = GetParam() ? high : low;
  const auto a = s.model->AddFolder(s.bar(), 0, u"A")->uuid();
  const auto b = s.model->AddFolder(s.Find(a), 0, u"B")->uuid();
  s.model->AddFolder(s.Find(b), 0, u"C", nullptr, std::nullopt, c);
  s.model->AddFolder(s.bar(), 1, u"P", nullptr, std::nullopt, p);
  s.Wait(s.delivered);
  const auto before = s.Row(s.Find(c)).server_version();
  Peer();
  auto& remote = *second;
  remote.Start();
  remote.Wait();
  ASSERT_TRUE(remote.Find(a) && remote.Find(b) && remote.Find(c) && remote.Find(p));
  remote.model->Move(remote.Find(b), remote.Find(p), 0);
  remote.model->Move(remote.Find(a), remote.Find(c), 0);
  remote.Wait(remote.delivered);
  Exchange(remote, s);
  ASSERT_TRUE(s.Find(a) && s.Find(b) && s.Find(c) && s.Find(p));
  EXPECT_EQ(s.Find(a)->parent(), s.Find(c));
  EXPECT_EQ(s.Find(c)->parent(), s.Find(b));
  EXPECT_EQ(s.Find(b)->parent(), s.Find(p));
  EXPECT_GT(s.Row(s.Find(c)).server_version(), before);
  EXPECT_EQ(s.Row(s.Find(c)).server_version(), s.Row(s.Find(a)).server_version());
}

INSTANTIATE_TEST_SUITE_P(Replay, FolderRotation, testing::Bool());

enum class Race { kRename, kDelete, kNewChild, kMissingParent, kCycle };
class BookmarkRace
    : public Bookmarks,
      public testing::WithParamInterface<std::tuple<Race, bool>> {};

TEST_P(BookmarkRace, EditBetweenFetchAndGive) {
  const auto [race, restart] = GetParam();
  auto& s = *first;
  s.Start();
  s.Wait();
  const auto a = s.model->AddFolder(s.bar(), 0, u"A")->uuid();
  const auto b = s.model->AddFolder(s.bar(), 1, u"B")->uuid();
  s.Wait(s.delivered);
  const auto older = s.Row(s.Find(a)).server_version();
  Peer();
  auto& remote = *second;
  remote.Start();
  remote.Wait();
  ASSERT_TRUE(remote.Find(a));
  ASSERT_TRUE(remote.Find(b));
  switch (race) {
    case Race::kRename:
    case Race::kDelete:
      remote.model->SetTitle(remote.Find(a), u"elsewhere", kEdit);
      break;
    case Race::kNewChild:
      remote.model->Remove(remote.Find(a), kEdit, FROM_HERE);
      break;
    case Race::kMissingParent:
    case Race::kCycle:
      remote.model->Move(remote.Find(a), remote.Find(b), 0);
      break;
  }
  remote.Wait(remote.delivered);
  base::Uuid child;
  s.observed->incoming = base::BindLambdaForTesting([&] {
    PauseAt(*s.observed, Cut::kBeforeCommit);
    s.observed->reached = base::DoNothing();
    switch (race) {
      case Race::kRename:
        s.model->SetTitle(s.Find(a), u"here", kEdit);
        break;
      case Race::kDelete:
        s.model->Remove(s.Find(a), kEdit, FROM_HERE);
        break;
      case Race::kNewChild:
        child = s.model->AddFolder(s.Find(a), 0, u"new")->uuid();
        break;
      case Race::kMissingParent:
        s.model->Remove(s.Find(b), kEdit, FROM_HERE);
        break;
      case Race::kCycle:
        s.model->Move(s.Find(b), s.Find(a), 0);
        break;
    }
  });
  sync_test_flush(peer.get());
  sync_test_flush(account.get());
  s.observed->Signal();
  s.Paused();
  ASSERT_TRUE(s.observed->paused);
  if (restart) {
    Reopen();
  }
  if (race != Race::kDelete) {
    ASSERT_TRUE(s.Find(a));
    EXPECT_EQ(s.Row(s.Find(a)).server_version(), older);
    EXPECT_EQ(s.Find(a)->parent(), s.bar());
  }
  if (race == Race::kNewChild) {
    ASSERT_TRUE(s.Find(child));
    EXPECT_EQ(s.Find(child)->parent(), s.Find(a));
  }
  if (restart) {
    s.Start();
    s.Wait();
  } else {
    int before = s.delivered;
    std::move(s.observed->paused).Run();
    s.Wait(before);
  }
  ASSERT_FALSE(s.observed->commits.empty());
  if (race == Race::kRename || race == Race::kDelete) {
    EXPECT_EQ(s.observed->commits.back().version(), older);
  }
  Exchange(s, remote);
  for (auto* device : {&s, &remote}) {
    switch (race) {
      case Race::kRename:
        ASSERT_TRUE(device->Find(a));
        EXPECT_EQ(device->Find(a)->GetTitle(), u"here");
        break;
      case Race::kDelete:
        EXPECT_FALSE(device->Find(a));
        ASSERT_TRUE(device->Find(b));
        break;
      case Race::kNewChild:
        EXPECT_FALSE(device->Find(a));
        ASSERT_TRUE(device->Find(child));
        EXPECT_EQ(device->Find(child)->parent(), device->bar());
        break;
      case Race::kMissingParent:
        EXPECT_FALSE(device->Find(b));
        ASSERT_TRUE(device->Find(a));
        EXPECT_EQ(device->Find(a)->parent(), device->bar());
        break;
      case Race::kCycle:
        ASSERT_TRUE(device->Find(a));
        ASSERT_TRUE(device->Find(b));
        EXPECT_EQ(device->Find(std::max(a, b))->parent(), device->other());
        EXPECT_EQ(device->Find(std::min(a, b))->parent(),
                  device->Find(std::max(a, b)));
        break;
    }
  }
}

INSTANTIATE_TEST_SUITE_P(Replay,
                         BookmarkRace,
                         testing::Combine(testing::Values(Race::kRename,
                                                          Race::kDelete,
                                                          Race::kNewChild,
                                                          Race::kMissingParent,
                                                          Race::kCycle),
                                          testing::Bool()));

enum class RemoveChild { kOnly, kFirst, kSecond, kBoth, kUndo };
class PendingBookmarkChild : public Bookmarks,
                             public testing::WithParamInterface<RemoveChild> {};

TEST_P(PendingBookmarkChild, RemoveBeforeFirstFetch) {
  auto& s = *first;
  s.Start();
  s.Wait();
  const auto folder = s.model->AddFolder(s.Ensure(true), 0, u"Old")->uuid();
  s.Wait(s.delivered);
  Peer();
  auto& remote = *second;
  remote.Start();
  remote.Wait();
  ASSERT_TRUE(remote.Find(folder));
  remote.model->Remove(remote.Find(folder), kEdit, FROM_HERE);
  remote.Wait(remote.delivered);

  const auto how = GetParam();
  const bool pair = how != RemoveChild::kOnly && how != RemoveChild::kUndo;
  base::Uuid one, two;
  const auto marker = [&] {
    return s.Metadata().data_type_state().progress_marker().token();
  };
  const auto before = marker();
  s.observed->incoming = base::BindLambdaForTesting([&] {
    // Hold the next fetch at the existing move barrier. The deletion
    // already on its way still reaches Chromium.
    spaces.phase = Spaces::kMoving;
    one = s.model->AddFolder(s.Find(folder), 0, u"One")->uuid();
    if (pair) {
      two = s.model->AddFolder(s.Find(folder), 1, u"Two")->uuid();
    }
  });
  sync_test_flush(peer.get());
  sync_test_flush(account.get());
  s.observed->Signal();
  ASSERT_TRUE(base::test::RunUntil([&] { return marker() != before; }));
  ASSERT_TRUE(s.Find(folder));
  ASSERT_TRUE(s.Find(one));
  ASSERT_EQ(s.Find(one)->parent(), s.Find(folder));
  if (pair) {
    ASSERT_TRUE(s.Find(two));
  }

  if (how == RemoveChild::kUndo) {
    std::unique_ptr<Node> removed;
    s.client().on_remove = base::BindLambdaForTesting(
        [&](std::unique_ptr<Node> node) { removed = std::move(node); });
    s.model->Remove(s.Find(one), kEdit, FROM_HERE);
    ASSERT_TRUE(removed);
    bookmarks::BookmarkUndoProvider& undo = *s.model;
    undo.RestoreRemovedNode(s.Find(folder), 0, std::move(removed));
    ASSERT_TRUE(s.Find(one));
  } else {
    if (how != RemoveChild::kSecond) {
      s.model->Remove(s.Find(one), kEdit, FROM_HERE);
    }
    if (how == RemoveChild::kSecond || how == RemoveChild::kBoth) {
      s.model->Remove(s.Find(two), kEdit, FROM_HERE);
    }
  }
  const int delivered = s.delivered;
  spaces.phase = Spaces::kIdle;
  spaces.finished.Notify();
  s.Wait(delivered);
  Exchange(s, remote);

  for (auto* device : {&s, &remote}) {
    EXPECT_FALSE(device->Find(folder));
    // A surviving child moves up to Favorites (8.1).
    const auto check = [&](const base::Uuid& id, bool stays) {
      const auto* child = device->Find(id);
      ASSERT_EQ(child != nullptr, stays);
      if (stays) {
        EXPECT_EQ(child->parent(), device->favorites());
      }
    };
    check(one, how == RemoveChild::kSecond || how == RemoveChild::kUndo);
    if (pair) {
      check(two, how == RemoveChild::kFirst);
    }
  }
}

INSTANTIATE_TEST_SUITE_P(Replay,
                         PendingBookmarkChild,
                         testing::Values(RemoveChild::kOnly,
                                         RemoveChild::kFirst,
                                         RemoveChild::kSecond,
                                         RemoveChild::kBoth,
                                         RemoveChild::kUndo));

TEST_F(Bookmarks, MissingContainersDoNotBlockOtherUpdates) {
  auto& s = *first;
  s.Start();
  s.Wait();
  auto a = s.model->AddFolder(s.Ensure(true), 0, u"fav")->uuid();
  auto b = s.model->AddFolder(s.Ensure(false), 0, u"saved")->uuid();
  auto c = s.model->AddFolder(s.bar(), 0, u"ordinary")->uuid();
  s.Wait(s.delivered);
  Peer();
  auto& other = *second;
  other.allow_favorites = false;
  other.Start();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return other.failed || (other.Find(b) && other.connection->IsSettled());
  }));
  ASSERT_FALSE(other.failed);
  ASSERT_TRUE(other.space());
  EXPECT_EQ(other.Find(b)->parent(), other.space());
  ASSERT_TRUE(other.Find(c));
  EXPECT_EQ(other.Find(c)->parent(), other.bar());
  EXPECT_FALSE(other.Find(a));
  EXPECT_FALSE(other.favorites());
  EXPECT_TRUE(other.connection->WaitingForBookmarkFolders());
  other.allow_favorites = true;
  other.Ensure(true);
  other.Wait(other.delivered);
  ASSERT_TRUE(other.Find(a));
  EXPECT_FALSE(other.connection->WaitingForBookmarkFolders());
  EXPECT_EQ(other.Find(a)->parent(), other.favorites());
  EXPECT_EQ(sync_test_count(peer.get(), "item"), 3u);
  for (const Node* destination : {s.space(), s.bar(), s.favorites()}) {
    s.model->Move(s.Find(a), destination, 0);
    s.Wait(s.delivered);
    Exchange(s, other);
    ASSERT_TRUE(other.Find(a));
    EXPECT_EQ(other.Find(a)->parent(), destination == s.space() ? other.space()
                                       : destination == s.bar()
                                           ? other.bar()
                                           : other.favorites());
  }
}

TEST_F(Bookmarks, SplitAndLiveBinding) {
  auto& s = *first;
  s.Start();
  s.Wait();
  Node::MetaInfoMap layout{{"tangent.split.layout", "side_by_side"},
                           {"tangent.split.ratio", "0.33"}};
  auto* split = s.model->AddFolder(s.Ensure(false), 0, u"pair", &layout);
  auto split_id = split->uuid();
  Node::MetaInfoMap binding{
      {"tangent.tab_uuid", base::Uuid::GenerateRandomV4().AsLowercaseString()}};
  auto* left = s.model->AddURL(split, 0, u"left", GURL(kPage), &binding);
  auto* right =
      s.model->AddURL(split, 1, u"right", GURL("https://other.example/"));
  const auto left_id = left->uuid();
  const auto right_id = right->uuid();
  ASSERT_TRUE(s.client().SimulateEmptyFaviconLoaded(left->url()));
  ASSERT_TRUE(s.client().SimulateEmptyFaviconLoaded(right->url()));
  s.Wait(s.delivered);
  Peer();
  auto& r = *second;
  r.Start();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return r.Find(right_id) && r.connection->IsSettled(); }));
  auto* pair = r.Find(split_id);
  ASSERT_TRUE(pair);
  ASSERT_EQ(pair->children().size(), 2u);
  EXPECT_EQ(pair->children()[0]->uuid(), left_id);
  std::string value;
  EXPECT_TRUE(pair->GetMetaInfo("tangent.split.ratio", &value));
  EXPECT_EQ(value, "0.33");
  EXPECT_FALSE(r.Find(left_id)->GetMetaInfo("tangent.tab_uuid", &value));
  r.model->Move(r.Find(right_id), pair, 0);
  r.model->SetNodeMetaInfo(pair, "tangent.split.layout", "stacked");
  ASSERT_TRUE(r.client().SimulateEmptyFaviconLoaded(right->url()));
  r.Wait(r.delivered);
  Exchange(r, s);
  ASSERT_EQ(split->children()[1]->uuid(), left_id);
  EXPECT_TRUE(left->GetMetaInfo("tangent.tab_uuid", &value));
  EXPECT_EQ(value, binding["tangent.tab_uuid"]);
  EXPECT_TRUE(split->GetMetaInfo("tangent.split.layout", &value));
  EXPECT_EQ(value, "stacked");
  s.model->Move(left, s.space(), 0);
  s.model->DeleteNodeMetaInfo(split, "tangent.split.layout");
  s.Wait(s.delivered);
  Exchange(s, r);
  ASSERT_TRUE(r.Find(left_id));
  EXPECT_EQ(r.Find(left_id)->parent(), r.space());
  EXPECT_FALSE(pair->GetMetaInfo("tangent.split.layout", &value));
  r.model->Move(r.Find(right_id), r.space(), 1);
  r.model->Remove(pair, kEdit, FROM_HERE);
  r.Wait(r.delivered);
  Exchange(r, s);
  EXPECT_FALSE(s.Find(split_id));
  ASSERT_EQ(s.space()->children().size(), 2u);
  EXPECT_EQ(s.space()->children()[0]->uuid(), left_id);
  EXPECT_EQ(s.space()->children()[1]->uuid(), right_id);
}

TEST_F(Bookmarks, NumberOnlyUpdateSurvivesACompletedFileWrite) {
  auto& s = *first;
  s.Start(Cut::kBeforeGive);
  s.Paused();
  s.model->CommitPendingWriteForTest();
  tasks.RunUntilIdle();
  EXPECT_FALSE(s.model->LocalOrSyncableStorageHasPendingWriteForTest());
  std::move(s.observed->paused).Run();
  s.Wait();
  auto token = s.Metadata().data_type_state().progress_marker().token();
  ASSERT_FALSE(token.empty());
  EXPECT_NE(token, "0");
  Reopen();
  EXPECT_EQ(s.Metadata().data_type_state().progress_marker().token(), token);
}

TEST_F(Bookmarks, LocallyBoundIncomingTabSurvivesRename) {
  class BindOnAdd final : public bookmarks::BaseBookmarkModelObserver {
   public:
    explicit BindOnAdd(Model& owner) : model(owner) {
      model->AddObserver(this);
    }
    ~BindOnAdd() override { model->RemoveObserver(this); }
    void BookmarkModelChanged() override {}
    void BookmarkNodeAdded(const Node* parent, size_t index, bool) override {
      auto* node = parent->children()[index].get();
      if (node->is_url()) {
        model->SetNodeMetaInfo(node, "tangent.tab_uuid", id);
      }
    }
    const raw_ref<Model> model;
    const std::string id = base::Uuid::GenerateRandomV4().AsLowercaseString();
  };
  auto& s = *first;
  s.Start();
  s.Wait();
  auto* link = s.model->AddURL(s.Ensure(true), 0, u"first", GURL(kPage));
  ASSERT_TRUE(s.client().SimulateEmptyFaviconLoaded(link->url()));
  s.Wait(s.delivered);
  Peer();
  auto& r = *second;
  BindOnAdd bind(*r.model);
  r.Start();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return r.Find(link->uuid()) && r.connection->IsSettled(); }));
  auto* local = r.Find(link->uuid());
  std::string tab;
  ASSERT_TRUE(local->GetMetaInfo("tangent.tab_uuid", &tab));
  EXPECT_EQ(tab, bind.id);
  s.model->SetTitle(link, u"second", kEdit);
  s.Wait(s.delivered);
  Exchange(s, r);
  ASSERT_EQ(r.Find(link->uuid()), local);
  EXPECT_EQ(local->GetTitle(), u"second");
  EXPECT_TRUE(local->GetMetaInfo("tangent.tab_uuid", &tab));
  EXPECT_EQ(tab, bind.id);
  EXPECT_EQ(local->parent(), r.favorites());
  EXPECT_EQ(r.Row(local).sequence_number(), 0);
}

TEST_F(Bookmarks, ReturnToProfileWithOldFolderAfterRestart) {
  MoveStore home(File("home"), account.get(), kProfile, spaces);
  MoveStore work(File("work"), account.get(), kSecond, spaces);
  auto source = home.Bridge();
  auto target = work.Bridge();
  workspace::WorkspaceState state;
  auto registry = SpaceRegistry::CreateForTesting(File("catalog"), {});
  auto move = registry->BeginSpaceMove();
  const auto id = base::Uuid::ParseLowercase(kSpace);
  const auto row = home.model->AddFolder(home.Ensure(false), 0, u"old")->uuid();
  const auto kept = home.model->AddFolder(home.Ensure(true), 0, u"keep")->uuid();
  ASSERT_TRUE(source->CopySpaceFolderTo(*target, id, state, *registry));
  // Work saved the copy and the catalog committed. Home's last file still
  // contains the original. Reopen it with the same encryption key.
  source.reset();
  home.model.reset();
  tasks.RunUntilIdle();
  home.Open();
  source = home.Bridge();
  ASSERT_TRUE(home.Find(row));
  ASSERT_TRUE(work.Find(row));
  work.model->SetTitle(work.Find(row), u"current", kEdit);

  EXPECT_FALSE(target->CopySpaceFolderTo(*source, id, state, *registry));
  ASSERT_EQ(state.AddSpaceForTesting(workspace::SpaceId(kSpace),
                                     workspace::ProfileKey(kSecond)),
            workspace::Status::kOk);
  EXPECT_FALSE(source->CopySpaceFolderTo(*target, id, state, *registry));
  ASSERT_TRUE(target->CanCopySpaceFolderTo(*source, id, state));
  ASSERT_TRUE(home.Find(row));
  EXPECT_EQ(home.Find(row)->GetTitle(), u"old");
  ASSERT_TRUE(target->CopySpaceFolderTo(*source, id, state, *registry));
  ASSERT_TRUE(home.Find(row));
  EXPECT_EQ(home.Find(row)->GetTitle(), u"current");
  EXPECT_EQ(home.Find(row)->parent(), home.space());
  ASSERT_TRUE(home.Find(kept));
  EXPECT_EQ(home.Find(kept)->parent(), home.favorites());
  ASSERT_TRUE(work.Find(row));
  EXPECT_EQ(work.Find(row)->GetTitle(), u"current");
}

TEST_F(Bookmarks, MoveBlocksBothProfilesUntilFinished) {
  auto& home = *first;
  Store work(File("work"), account.get(), kSecond, spaces);
  home.Start();
  work.Start();
  home.Wait();
  work.Wait();
  const int home_updates = home.observed->updates;
  const int work_updates = work.observed->updates;
  spaces.phase = Spaces::kMoving;
  auto* row = home.model->AddFolder(home.bar(), 0, u"held");
  const int checks = spaces.checks;
  home.observed->Signal();
  work.observed->Signal();
  EXPECT_EQ(spaces.checks, checks + 2);
  tasks.RunUntilIdle();
  ASSERT_TRUE(home.observed->commits.empty());
  EXPECT_EQ(home_updates, home.observed->updates);
  EXPECT_EQ(work_updates, work.observed->updates);
  EXPECT_FALSE(home.connection->IsSettled());
  EXPECT_FALSE(work.connection->IsSettled());
  EXPECT_GT(home.Row(row).sequence_number(),
            home.Row(row).acked_sequence_number());

  // A pending deletion question must not keep either profile blocked.
  const int home_before = home.delivered;
  const int work_before = work.delivered;
  spaces.phase = Spaces::kAsking;
  spaces.finished.Notify();
  home.Wait(home_before);
  work.Wait(work_before);
  EXPECT_EQ(home.Row(row).sequence_number(),
            home.Row(row).acked_sequence_number());
  EXPECT_TRUE(work.bar()->children().empty());
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
}

TEST_F(Bookmarks, MoveStartsDuringPostedFetch) {
  auto& s = *first;
  s.Start();
  s.Wait();
  auto* row = s.model->AddFolder(s.bar(), 0, u"before");
  s.observed->Signal();
  spaces.phase = Spaces::kMoving;
  tasks.RunUntilIdle();
  ASSERT_TRUE(s.observed->commits.empty());
  s.model->SetTitle(row, u"after", kEdit);
  spaces.phase = Spaces::kIdle;
  spaces.finished.Notify();
  s.Wait(s.delivered);
  ASSERT_EQ(s.observed->commits.size(), 1u);
  EXPECT_EQ(s.observed->commits.front().specifics().bookmark().full_title(),
            "after");
}

TEST_F(Bookmarks, MoveFinishesBeforePostedPageArrives) {
  auto& s = *first;
  s.Start();
  s.Wait();
  auto* row = s.model->AddFolder(s.bar(), 0, u"before");
  s.observed->Signal();
  // Queue between GetLocalChanges and delivery of its result.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindLambdaForTesting([&] {
        spaces.phase = Spaces::kMoving;
        s.model->SetTitle(row, u"after", kEdit);
        spaces.phase = Spaces::kIdle;
        spaces.finished.Notify();
      }));
  s.Wait(s.delivered);
  ASSERT_EQ(s.observed->commits.size(), 1u);
  EXPECT_EQ(s.observed->commits.front().specifics().bookmark().full_title(),
            "after");
}

TEST_F(Bookmarks, FolderRequestOutlivesBinding) {
  auto& s = *first;
  s.model->AddFolder(s.Ensure(false), 0, u"saved");
  s.model->AddFolder(s.Ensure(true), 0, u"fav");
  s.Start();
  s.Wait();
  Peer();
  auto& r = *second;
  r.Start();
  r.observed->pause_reply = SyncChannel::Reply::kFolders;
  r.observed->reached = base::DoNothing();
  r.Paused();
  ASSERT_TRUE(r.observed->paused);
  peer_spaces.profile = kSecond;
  std::move(r.observed->paused).Run();
  EXPECT_FALSE(r.space());
  EXPECT_TRUE(r.favorites());
  ASSERT_TRUE(s.space());
  EXPECT_EQ(s.space()->children().size(), 1u);
}

TEST_F(Bookmarks, SpaceMovesWhilePeerRenamesSavedTab) {
  auto& s = *first;
  s.Start();
  s.Wait();
  auto* link = s.model->AddURL(s.Ensure(false), 0, u"before", GURL(kPage));
  const auto id = link->uuid();
  ASSERT_TRUE(s.client().SimulateEmptyFaviconLoaded(link->url()));
  s.Wait(s.delivered);
  Peer();
  auto& r = *second;
  r.Start();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return r.Find(id) && r.connection->IsSettled(); }));
  Store work(File("work"), account.get(), kSecond, spaces);
  work.Start();
  work.Wait();
  ASSERT_FALSE(work.Find(id));
  const int home_signals = s.observed->signals;
  const int work_signals = work.observed->signals;

  // The peer hasn't heard of the move. Keep its rename out of the account
  // until the catalog change alone has woken both bookmark subscriptions.
  PauseAt(*r.observed, Cut::kBeforeCommit);
  r.observed->reached = base::DoNothing();
  spaces.profile = kSecond;
  sync_test_space(account.get(), kSpace, true);
  r.model->SetTitle(r.Find(id), u"after", kEdit);
  ASSERT_TRUE(r.client().SimulateEmptyFaviconLoaded(GURL(kPage)));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !s.Find(id) && work.Find(id) && s.connection->IsSettled() &&
           work.connection->IsSettled();
  }));
  EXPECT_GT(s.observed->signals, home_signals);
  EXPECT_GT(work.observed->signals, work_signals);
  EXPECT_EQ(work.Find(id)->GetTitle(), u"before");
  r.Paused();
  int before = r.delivered;
  std::move(r.observed->paused).Run();
  r.Wait(before);
  sync_test_flush(peer.get());
  // The test server has no socket. Let Live download and announce the
  // peer edit. A direct fixture flush bypasses its arrival notification.
  ASSERT_TRUE(WakeSyncPort(sync_test_port(account.get())));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return work.Find(id) && work.Find(id)->GetTitle() == u"after" &&
           work.connection->IsSettled();
  }));
  ASSERT_TRUE(work.space());
  EXPECT_EQ(work.Find(id)->parent(), work.space());
  EXPECT_EQ(work.Find(id)->GetTitle(), u"after");
  EXPECT_FALSE(s.Find(id));
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
}

using workspace::SpaceId;
using workspace::ProfileKey;
using workspace::Status;
using workspace::WorkspaceState;
using Edit = workspace::CatalogEdit;
using Done = SpaceRecorder::Done;
constexpr char kRight[] = "https://right.example/";
extern "C" size_t sync_test_device(const Account*, char*, size_t);

// One workspace and two independent, encrypted bookmark files per device.
class MoveDevice : public SpaceRecorder::Host {
 public:
  MoveDevice(base::FilePath dir, Account* engine)
      : root(std::move(dir)),
        account(engine),
        home(root.AppendASCII("home"), account, kProfile, space),
        work(root.AppendASCII("work"), account, kSecond, space) {}
  ~MoveDevice() override { Close(); }

  void LoadCatalog() {
    registry = SpaceRegistry::CreateForTesting(
        root.AppendASCII("TangentSpaces.json"),
        base::BindLambdaForTesting([this](const base::FilePath& path,
                                          std::string_view bytes) {
          if (reject_catalog)
            return false;
          return base::ImportantFileWriter::WriteFileAtomically(path, bytes);
        }));
    auto loaded = registry->TakeLoadedCatalogForHydration();
    ASSERT_NE(loaded.outcome, SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
    std::vector<workspace::SpaceSeed> seeds;
    for (const auto& s : loaded.spaces) {
      seeds.push_back({SpaceId(SpaceRegistry::IdToString(s.id)),
                       s.profile_key.runtime_key(), s.name, s.icon,
                       s.theme_colors, s.theme_grain, s.theme_appearance,
                       s.theme_translucency});
    }
    state = std::make_unique<WorkspaceState>();
    ASSERT_EQ(state->InitializeCatalog(std::move(seeds)), Status::kOk);
    if (loaded.spaces.empty()) {
      auto next = Candidate();
      ASSERT_EQ(next->CreateDetachedSpace({SpaceId(kSpace), ProfileKey(kProfile),
                                           "Reading", "phosphor:star",
                                           {"#123456"}, .25, 1, .5}, true),
                Status::kOk);
      ASSERT_TRUE(Commit(std::move(next), {Edit::kCreate, SpaceId(kSpace)}));
    }
  }

  void StartCatalog() {
    ASSERT_NO_FATAL_FAILURE(LoadCatalog());
    recorder = std::make_unique<SpaceRecorder>(*registry, *this);
    ASSERT_FALSE(recorder->change_processor()->GetError());
    recorder->Resume();
    auto controller = std::make_unique<syncer::DataTypeController>(
        syncer::PREFERENCES,
        std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            base::SequencedTaskRunner::GetCurrentDefault(),
            base::BindRepeating(
                &syncer::DataTypeLocalChangeProcessor::GetControllerDelegate,
                base::Unretained(recorder->change_processor()))),
        nullptr);
    std::string device(128, '\0');
    device.resize(sync_test_device(account, device.data(), device.size()));
    catalog = std::make_unique<SyncConnection>(
        std::move(controller),
        SyncChannel::Create(*sync_test_port(account), "", syncer::PREFERENCES,
                            SpaceRecorder::kStore),
        device, base::BindLambdaForTesting([](Result result, std::string error) {
          EXPECT_EQ(result, Result::kDelivered) << error;
        }));
    catalog->Start();
  }

  void Start() {
    ASSERT_NO_FATAL_FAILURE(StartCatalog());
    home_bridge = home.Bridge();
    work_bridge = work.Bridge();
    Connect(home, *home_bridge);
    Connect(work, *work_bridge);
  }

  void Connect(MoveStore& store, TangentSavedTabBridge& bridge) {
    if (!port)
      port = std::shared_ptr<const SyncPort>(sync_test_port(account), [](const SyncPort*) {});
    bridge.SetBookmarkSync(port);
    store.StartWith({
        base::BindLambdaForTesting(
            [&store] { return ReadBookmarkFolders(*store.other()); }),
        store.profile_id,
        base::BindLambdaForTesting([this](const std::string& id)
                                       -> std::optional<workspace::SpaceRecord> {
          if (const auto* row = state->FindSpace(SpaceId(id)))
            return *row;
          return std::nullopt;
        }),
        base::BindRepeating(&TangentSavedTabBridge::EnsureSyncFolder,
                            base::Unretained(&bridge)),
        base::BindRepeating(&SpaceRecorder::IsMoving,
                            base::Unretained(recorder.get())),
        base::BindOnce(&SpaceRecorder::OnMovesFinished,
                       base::Unretained(recorder.get())),
        base::BindRepeating(&BookmarkSpace, base::Unretained(store.model.get()))});
  }

  void Close() {
    home.Stop();
    work.Stop();
    catalog.reset();
    base::RunLoop().RunUntilIdle();
    recorder.reset();
    registry.reset();
    port.reset();
    home_bridge.reset();
    work_bridge.reset();
    home.model.reset();
    work.model.reset();
  }

  std::unique_ptr<WorkspaceState> Candidate() const {
    auto next = std::make_unique<WorkspaceState>();
    auto snapshot = workspace::ProjectDurableCatalogSnapshot(Current());
    EXPECT_EQ(next->InitializeCatalog(std::move(snapshot.contents.spaces)),
              Status::kOk);
    return next;
  }

  bool Commit(std::unique_ptr<WorkspaceState> next, Edit edit) {
    auto snapshot = workspace::ProjectDurableCatalogSnapshot(next->Snapshot());
    std::string error;
    if (!registry->PersistSnapshotNow(snapshot, &error, &edit)) {
      ADD_FAILURE() << error;
      return false;
    }
    state = std::move(next);
    registry->ProjectSnapshot(snapshot);
    return true;
  }

  workspace::WorkspaceSnapshot Current() const override {
    return state->Snapshot();
  }
  bool Ready(const std::string& id) const override {
    return id == kProfile || id == kSecond;
  }
  std::optional<std::string> ReplacementFor(
      const std::string&) const override {
    return std::nullopt;
  }
  std::optional<uint32_t> Tabs(const std::string&) const override { return 0; }
  bool Ask(std::string, uint32_t, Done) override { return false; }
  void Remove(std::string, uint64_t, Done) override { ADD_FAILURE(); }
  void Select(std::string, std::string) override { ADD_FAILURE(); }

  void Install(workspace::SpaceSeed seed,
               std::optional<SpaceId> before,
               uint64_t request,
               Done done) override {
    auto next = Candidate();
    auto id = seed.id;
    ASSERT_EQ(next->InstallSpace(std::move(seed), before), Status::kOk);
    std::move(done).Run(Commit(std::move(next), {Edit::kInstall, id, request}));
  }

  void Rebind(std::string id, std::string profile, uint64_t request,
              Done done) override {
    auto hold = registry->BeginSpaceMove();
    const auto uuid = base::Uuid::ParseLowercase(id);
    auto& from = profile == kSecond ? *home_bridge : *work_bridge;
    auto& to = profile == kSecond ? *work_bridge : *home_bridge;
    auto next = Candidate();
    ASSERT_EQ(next->CommitRebindSpaceProfile(SpaceId(id), ProfileKey(profile),
                                             std::nullopt, {}, {}),
              Status::kOk);
    ASSERT_TRUE(from.CanCopySpaceFolderTo(to, uuid, *state));
    auto copy = from.CopySpaceFolderTo(to, uuid, *state, *registry);
    ASSERT_TRUE(copy);
    ASSERT_EQ(copy->copied_nodes, copy->source_nodes);
    Done finish = base::BindLambdaForTesting(
        [this, &from, &to, uuid, id, request, next = std::move(next),
         source = profile == kSecond ? kProfile : kSecond,
         folder = copy->folder_uuid, hold = std::move(hold),
         done = std::move(done)](bool ok) mutable {
          if (!ok) {
            EXPECT_TRUE(to.RemoveSpaceFolder(uuid));
            return std::move(done).Run(false);
          }
          EXPECT_TRUE(Commit(std::move(next),
                             {Edit::kRebind, SpaceId(id), request, source,
                              legacy ? std::string() : folder}));
          EXPECT_TRUE(from.RemoveSpaceFolder(uuid));
          std::move(done).Run(true);
        });
    from.SaveSpaceCopy(to, uuid, base::BindLambdaForTesting(
        [this, finish = std::move(finish)](bool saved, bool unchanged) mutable {
          if (hold_write)
            held_write = base::BindOnce(std::move(finish), saved && unchanged);
          else
            std::move(finish).Run(saved && unchanged);
        }));
  }

  void Move(const char* profile) {
    base::test::TestFuture<bool> moved;
    Rebind(kSpace, profile, 0, moved.GetCallback());
    ASSERT_TRUE(moved.Get());
  }

  bool Settled() {
    for (auto* store : {&home, &work}) {
      for (const char* page : {kPage, kRight})
        store->client().SimulateEmptyFaviconLoaded(GURL(page));
    }
    return catalog->IsSettled() && !recorder->IsMoving() &&
           home.connection->IsSettled() && work.connection->IsSettled();
  }

  std::shared_ptr<const SyncPort> port;
  bool reject_catalog = false;
  bool legacy = false;
  bool hold_write = false;
  base::OnceClosure held_write;
  const base::FilePath root;
  const raw_ptr<Account> account;
  Spaces space{kSpace};
  MoveStore home;
  MoveStore work;
  std::unique_ptr<TangentSavedTabBridge> home_bridge, work_bridge;
  std::unique_ptr<WorkspaceState> state;
  std::unique_ptr<SpaceRegistry> registry;
  std::unique_ptr<SpaceRecorder> recorder;
  std::unique_ptr<SyncConnection> catalog;
};

extern "C" bool sync_test_copy_base(const Account*, const char*, const char*,
                                    size_t, const char*);

TEST_F(Bookmarks, BookmarkMoveCarriesTitleAndNewPositionBeforeBinding) {
  AccountPtr engine(sync_test_new(File("db").value().c_str()), sync_test_drop);
  MoveDevice a(File("copy"), engine.get());
  ASSERT_NO_FATAL_FAILURE(a.Start());
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  const auto tab = a.home.model->AddFolder(a.home.Ensure(false), 0,
                                           u"Original")->uuid();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return a.Settled() && sync_test_count(engine.get(), "item") == 1;
  }));
  a.home.Stop();
  a.work.Stop();
  auto has_base = [&](MoveStore& store) {
    const auto bytes = store.Row(store.Find(tab)).SerializeAsString();
    return sync_test_copy_base(engine.get(), store.profile_id.c_str(),
                               bytes.data(), bytes.size(), "Original");
  };
  const auto old = a.home.Row(a.home.Find(tab)).server_version();
  ASSERT_GT(old, 0);
  ASSERT_TRUE(has_base(a.home));
  a.home.model->SetTitle(a.home.Find(tab), u"Unsent", kEdit);
  a.hold_write = true;
  base::test::TestFuture<bool> moved;
  a.Rebind(kSpace, kSecond, 0, moved.GetCallback());
  ASSERT_TRUE(base::test::RunUntil([&] { return !!a.held_write; }));
  ASSERT_TRUE(a.work.Find(tab));
  EXPECT_EQ(a.work.Row(a.work.Find(tab)).server_version(), -1);
  EXPECT_EQ(a.state->FindSpace(SpaceId(kSpace))->profile_key.value(), kProfile);
  EXPECT_TRUE(has_base(a.work));
  std::move(a.held_write).Run();
  ASSERT_TRUE(moved.Get());
  a.hold_write = false;
  ASSERT_NO_FATAL_FAILURE(a.Move(kProfile));
  ASSERT_TRUE(a.home.Find(tab));
  EXPECT_EQ(a.home.Find(tab)->GetTitle(), u"Unsent");
  EXPECT_EQ(a.home.Row(a.home.Find(tab)).server_version(), old);
  EXPECT_TRUE(has_base(a.home));
}

TEST_F(Bookmarks, BookmarkMoveReturnReplacesTheRevivedBase) {
  AccountPtr engine(sync_test_new(File("db").value().c_str()), sync_test_drop);
  MoveDevice a(File("return"), engine.get());
  ASSERT_NO_FATAL_FAILURE(a.Start());
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  const auto tab = a.home.model->AddFolder(a.home.Ensure(false), 0,
                                           u"Old")->uuid();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return a.Settled() && sync_test_count(engine.get(), "item") == 1;
  }));
  a.home.Stop();
  const auto old = a.home.Row(a.home.Find(tab)).server_version();
  ASSERT_NO_FATAL_FAILURE(a.Move(kSecond));
  ASSERT_TRUE(a.work.Find(tab));
  a.work.model->SetTitle(a.work.Find(tab), u"New", kEdit);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return a.work.connection->IsSettled() &&
           sync_test_entry(engine.get(), "item", tab.AsLowercaseString().c_str(),
                           R"({"title":"New"})");
  }));
  a.work.Stop();
  ASSERT_NO_FATAL_FAILURE(a.Move(kProfile));
  ASSERT_TRUE(a.home.Find(tab));
  const auto row = a.home.Row(a.home.Find(tab));
  ASSERT_EQ(row.server_version(), old);
  const auto bytes = row.SerializeAsString();
  EXPECT_TRUE(sync_test_copy_base(engine.get(), kProfile, bytes.data(),
                                  bytes.size(), "New"));
}

TEST_F(Bookmarks, BookmarkMoveCrashWithCopiedBaseBeforeBinding) {
  AccountPtr engine(sync_test_new(File("db").value().c_str()), sync_test_drop);
  MoveDevice a(File("copy"), engine.get());
  ASSERT_NO_FATAL_FAILURE(a.Start());
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  const auto tab = a.home.model->AddFolder(a.home.Ensure(false), 0,
                                           u"Original")->uuid();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return a.Settled() && sync_test_count(engine.get(), "item") == 1;
  }));
  a.home.Stop();
  a.work.Stop();
  a.hold_write = true;
  a.Rebind(kSpace, kSecond, 0, base::BindOnce([](bool) { ADD_FAILURE(); }));
  ASSERT_TRUE(base::test::RunUntil([&] { return !!a.held_write; }));
  const auto bytes = a.work.Row(a.work.Find(tab)).SerializeAsString();
  ASSERT_TRUE(sync_test_copy_base(engine.get(), kSecond, bytes.data(),
                                  bytes.size(), "Original"));
  a.held_write.Reset();
  a.Close();
  tasks.RunUntilIdle();
  sync_test_restart(engine.get(), false);
  a.home.Open();
  a.work.Open();
  ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  a.home_bridge = a.home.Bridge();
  a.work_bridge = a.work.Bridge();
  ASSERT_TRUE(a.work.Find(tab));
  a.registry->RecoverFolderMoves(*a.state, kSecond, [&](const std::string& key) {
    return key == kProfile ? a.home_bridge.get() : a.work_bridge.get();
  });
  EXPECT_TRUE(a.home.Find(tab));
  EXPECT_FALSE(a.work.Find(tab));
  EXPECT_EQ(sync_test_count(engine.get(), "item"), 1u);
}

TEST_F(Bookmarks, BookmarkMoveRecordsBeforeReplacingAndGuardsRecovery) {
  MoveDevice a(File("attempt"), account.get());
  ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  a.home_bridge = a.home.Bridge();
  a.work_bridge = a.work.Bridge();
  const auto space = base::Uuid::ParseLowercase(kSpace);
  const auto tab = a.home.model->AddURL(a.home.Ensure(false), 0, u"Book",
                                        GURL(kPage))->uuid();
  const auto old = a.work.Ensure(false)->uuid();
  auto copy = [&] {
    return a.home_bridge->CopySpaceFolderTo(*a.work_bridge, space, *a.state,
                                            *a.registry);
  };
  EXPECT_FALSE(copy());  // No move barrier.
  auto move = a.registry->BeginSpaceMove();
  a.reject_catalog = true;
  EXPECT_FALSE(copy());
  EXPECT_TRUE(a.work.Find(old));
  EXPECT_FALSE(a.work.Find(tab));
  EXPECT_FALSE(a.registry->recording().contains("folder_moves"));
  a.reject_catalog = false;
  ASSERT_TRUE(copy());
  auto recover = [&] {
    a.registry->RecoverFolderMoves(*a.state, kSecond, [&](const std::string& key) {
      return key == kProfile ? a.home_bridge.get() : a.work_bridge.get();
    });
  };
  recover();
  EXPECT_TRUE(a.work.Find(tab));
  move.RunAndReset();
  recover();
  EXPECT_FALSE(a.work.Find(tab));
  EXPECT_TRUE(a.home.Find(tab));
  EXPECT_TRUE(a.registry->recording().contains("folder_moves"));
}

TEST_F(Bookmarks, BookmarkMoveTrackerRetiresOnlyWholeFolders) {
  AccountPtr engine(sync_test_new(File("db").value().c_str()), sync_test_drop);
  MoveDevice a(File("origins"), engine.get());
  ASSERT_NO_FATAL_FAILURE(a.Start());
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  const auto space = base::Uuid::ParseLowercase(kSpace);
  ASSERT_TRUE(a.home.Ensure(false));
  const auto child = a.home.model->AddFolder(a.home.space(), 0, u"nested")->uuid();
  const auto tab = a.home.model->AddFolder(a.home.Find(child), 0, u"link")->uuid();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return a.Settled() && sync_test_count(engine.get(), "item") == 2;
  }));
  a.home.Stop();
  a.work.Stop();
  const auto row = a.home.Row(a.home.Find(tab));
  auto check = [&](bool retired) {
    auto data = a.home.Metadata();
    for (const auto& entry : data.bookmarks_metadata()) {
      const auto& metadata = entry.metadata();
      if (metadata.client_tag_hash() != row.client_tag_hash())
        continue;
      ASSERT_TRUE(metadata.is_deleted());
      ASSERT_TRUE(metadata.has_deletion_origin());
      auto origin = metadata.deletion_origin();
      EXPECT_EQ(IsSpaceFolderRetirement(origin), retired);
      origin.set_file_line_number(origin.file_line_number() + 10);
      origin.set_chromium_version("older-build");
      EXPECT_EQ(IsSpaceFolderRetirement(origin), retired);
      return;
    }
    ADD_FAILURE() << "missing removal";
  };
  ASSERT_NO_FATAL_FAILURE(a.Move(kSecond));
  check(true);
  a.home_bridge.reset();
  a.home.model.reset();
  tasks.RunUntilIdle();
  a.home.Open();
  a.home_bridge = a.home.Bridge();
  check(true);
  ASSERT_NO_FATAL_FAILURE(a.Move(kProfile));
  ASSERT_TRUE(a.home.Find(tab));
  a.home.model->Remove(a.home.Find(tab), kEdit, FROM_HERE);
  check(false);
  // Revive the same UUID, then exercise rollback, replacement and recovery.
  auto restore = [&] {
    a.home.model->AddFolder(a.home.Ensure(false), 0, u"link", nullptr,
                            std::nullopt, tab);
  };
  restore();
  ASSERT_TRUE(a.home_bridge->RemoveSpaceFolder(space));
  check(true);
  restore();
  auto candidate = a.Candidate();
  ASSERT_EQ(candidate->CommitRebindSpaceProfile(SpaceId(kSpace),
             ProfileKey(kSecond), std::nullopt, {}, {}), Status::kOk);
  // Work has an empty authoritative folder. Replacing the stale Home copy
  // must retire its children even though none will be copied back.
  ASSERT_TRUE(a.work.Ensure(false));
  auto hold = a.registry->BeginSpaceMove();
  ASSERT_TRUE(a.work_bridge->CopySpaceFolderTo(*a.home_bridge, space,
                                              *candidate, *a.registry));
  check(true);
  hold.RunAndReset();
  restore();
  const auto current = a.home.space()->uuid();
  auto recording = a.registry->recording().Clone();
  recording.EnsureDict("folder_moves")->EnsureDict(kSpace)->EnsureDict("sources")
      ->Set(kProfile, current.AsLowercaseString());
  ASSERT_TRUE(a.registry->PersistRecording(
      workspace::ProjectDurableCatalogSnapshot(candidate->Snapshot()),
      std::move(recording)));
  a.registry->RecoverFolderMoves(*candidate, kProfile, [&](const std::string& key) {
    return key == kProfile ? a.home_bridge.get() : a.work_bridge.get();
  });
  check(true);
  restore();
  ASSERT_TRUE(a.home_bridge->RemoveSpaceFolder(space));  // Catalog deletion.
  check(true);
}

TEST_F(Bookmarks, BookmarkMoveFullCatalogWrite) {
  MoveDevice a(File("large"), account.get());
  ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  auto next = a.Candidate();
  for (int i = 1; i < 512; ++i) {
    ASSERT_EQ(next->CreateDetachedSpace(
                  {SpaceId(base::Uuid::GenerateRandomV4().AsLowercaseString()),
                   ProfileKey(kProfile), "Reading", "phosphor:star",
                   {"#123456"}, .25, 1, .5}, true), Status::kOk);
  }
  auto move = a.registry->BeginSpaceMove();
  const auto folder = a.home.Ensure(false)->uuid().AsLowercaseString();
  const auto start = base::TimeTicks::Now();
  for (int i = 0; i < 10; ++i)
    ASSERT_TRUE(a.registry->RecordFolderCopy(*next, kSpace, kSecond, folder));
  LOG(INFO) << "512 spaces, mean attempt write "
            << (base::TimeTicks::Now() - start).InMillisecondsF() / 10 << " ms";
}

class OfflineBookmarkMove : public Bookmarks,
    public testing::WithParamInterface<std::tuple<int, bool>> {};

TEST_P(OfflineBookmarkMove, ReopenAfterEachWrite) {
  const auto [cut, erase] = GetParam();
  MoveDevice a(File("offline"), account.get());
  const auto space = base::Uuid::ParseLowercase(kSpace);
  auto open = [&] {
    a.LoadCatalog();
    a.home_bridge = a.home.Bridge();
    a.work_bridge = a.work.Bridge();
  };
  auto restart = [&] {
    a.Close();
    tasks.RunUntilIdle();
    a.home.Open();
    a.work.Open();
    open();
  };
  ASSERT_NO_FATAL_FAILURE(open());
  auto next = a.Candidate();
  ASSERT_EQ(next->CreateDetachedSpace({SpaceId(kPeerSpace), ProfileKey(kProfile),
                                       "Home", "phosphor:star", {"#123456"}, .25, 1, .5},
                                      true), Status::kOk);
  ASSERT_TRUE(a.Commit(std::move(next), {Edit::kCreate, SpaceId(kPeerSpace)}));
  const auto tab = a.home.model->AddURL(a.home.Ensure(false), 0, u"Book",
                                        GURL(kPage))->uuid();
  a.home.model->CommitPendingWriteForTest();
  tasks.RunUntilIdle();
  auto move = a.registry->BeginSpaceMove();
  auto copy = a.home_bridge->CopySpaceFolderTo(*a.work_bridge, space, *a.state,
                                              *a.registry);
  ASSERT_TRUE(copy);
  base::test::TestFuture<bool, bool> saved;
  a.home_bridge->SaveSpaceCopy(*a.work_bridge, space, saved.GetCallback());
  ASSERT_EQ(saved.Get(), std::make_tuple(true, true));
  if (cut >= 1) {
    next = a.Candidate();
    ASSERT_EQ(next->CommitRebindSpaceProfile(SpaceId(kSpace), ProfileKey(kSecond),
                                             std::nullopt, {}, {}), Status::kOk);
    ASSERT_TRUE(a.Commit(std::move(next), {Edit::kRebind, SpaceId(kSpace), 0,
                                           kProfile, copy->folder_uuid}));
  }
  if (cut == 2)
    ASSERT_TRUE(a.home_bridge->RemoveSpaceFolder(space));
  move.RunAndReset();
  ASSERT_NO_FATAL_FAILURE(restart());
  ASSERT_EQ(a.state->FindSpace(SpaceId(kSpace))->profile_key.value(),
            cut ? kSecond : kProfile);
  ASSERT_TRUE(a.work.Find(tab));
  ASSERT_EQ(!!a.home.Find(tab), cut < 2);
  ASSERT_TRUE(a.registry->recording().contains("folder_moves"));
  if (erase) {
    next = a.Candidate();
    ASSERT_EQ(next->RemoveSpace(SpaceId(kSpace)), Status::kOk);
    ASSERT_TRUE(a.Commit(std::move(next), {Edit::kRemove, SpaceId(kSpace)}));
    ASSERT_TRUE((cut ? a.work_bridge : a.home_bridge)->RemoveSpaceFolder(space));
    ASSERT_NO_FATAL_FAILURE(restart());
  }
  auto loaded = [&](const std::string& key) {
    return key == kProfile ? a.home_bridge.get() : a.work_bridge.get();
  };
  if (cut == 1 && !erase) {
    a.registry->RecoverFolderMoves(*a.state, kProfile,
        [&](const std::string& key) {
          return key == kProfile ? a.home_bridge.get() : nullptr;
        });
    EXPECT_TRUE(a.home.Find(tab));
    EXPECT_TRUE(a.registry->recording().contains("folder_moves"));
  }
  a.registry->RecoverFolderMoves(*a.state, kProfile, loaded);
  EXPECT_EQ(!!a.home.Find(tab), !cut && !erase);
  EXPECT_EQ(!!a.work.Find(tab), cut && !erase);
  EXPECT_EQ(a.registry->recording().contains("folder_moves"), cut < 2);
  ASSERT_NO_FATAL_FAILURE(restart());
  a.registry->RecoverFolderMoves(*a.state, cut ? kProfile : kSecond, loaded);
  EXPECT_FALSE(a.registry->recording().contains("folder_moves"));
  EXPECT_EQ(!!a.home.Find(tab), !cut && !erase);
  EXPECT_EQ(!!a.work.Find(tab), cut && !erase);
}

INSTANTIATE_TEST_SUITE_P(Recovery, OfflineBookmarkMove,
                         testing::Combine(testing::Range(0, 3), testing::Bool()));

TEST_F(Bookmarks, BookmarkMoveKeepsSourceWhenDestinationRestoresOlderFile) {
  MoveDevice a(File("offline"), account.get());
  ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  a.home_bridge = a.home.Bridge();
  a.work_bridge = a.work.Bridge();
  const auto tab = a.home.model->AddURL(a.home.Ensure(false), 0, u"Book",
                                        GURL(kPage))->uuid();
  const auto other = a.work.model->AddFolder(a.work.bar(), 0, u"Other")->uuid();
  for (auto* store : {&a.home, &a.work})
    store->model->CommitPendingWriteForTest();
  tasks.RunUntilIdle();
  for (auto* store : {&a.home, &a.work})
    ASSERT_TRUE(base::CopyDirectory(store->path, store->path.AddExtension("old"),
                                    true));
  ASSERT_NO_FATAL_FAILURE(a.Move(kSecond));
  a.Close();
  tasks.RunUntilIdle();
  // Home never saved its removal. Work was restored from a pre-move backup.
  for (auto* store : {&a.home, &a.work}) {
    ASSERT_TRUE(base::DeletePathRecursively(store->path));
    ASSERT_TRUE(base::Move(store->path.AddExtension("old"), store->path));
    store->Open();
  }
  ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  a.home_bridge = a.home.Bridge();
  a.work_bridge = a.work.Bridge();
  ASSERT_EQ(a.state->FindSpace(SpaceId(kSpace))->profile_key.value(), kSecond);
  ASSERT_FALSE(a.work.space());
  ASSERT_TRUE(a.home.Find(tab));
  a.registry->RecoverFolderMoves(*a.state, kProfile,
      [&](const std::string& id) {
        return id == kProfile ? a.home_bridge.get() : a.work_bridge.get();
      });
  EXPECT_TRUE(a.home.Find(tab));
  EXPECT_TRUE(a.work.Find(other));
  EXPECT_FALSE(a.work.space());
  EXPECT_TRUE(a.registry->recording().contains("folder_moves"));
}

TEST_F(Bookmarks, BookmarkMoveRecoveryAfterLoadPreservesObserverWrite) {
  AccountPtr engine(sync_test_new(File("db").value().c_str()), sync_test_drop);
  MoveDevice a(File("a"), engine.get());
  ASSERT_NO_FATAL_FAILURE(a.Start());
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  a.home.Stop();
  a.work.Stop();
  const auto tab = a.home.model->AddFolder(a.home.Ensure(false), 0,
                                            u"Projects")->uuid();
  auto row = a.home.Row(a.home.Find(tab));
  ASSERT_GT(row.sequence_number(), row.acked_sequence_number());
  a.home.model->CommitPendingWriteForTest();
  tasks.RunUntilIdle();
  ASSERT_TRUE(base::CopyDirectory(a.home.path, File("before"), true));
  ASSERT_NO_FATAL_FAILURE(a.Move(kSecond));
  a.Close();
  tasks.RunUntilIdle();
  ASSERT_TRUE(base::DeletePathRecursively(a.home.path));
  ASSERT_TRUE(base::Move(File("before"), a.home.path));
  sync_test_restart(engine.get(), false);
  a.work.Open();
  ASSERT_NO_FATAL_FAILURE(a.StartCatalog());
  a.work_bridge = a.work.Bridge();
  ASSERT_TRUE(a.work.Find(tab));
  // Retire a missing profile during the same pass as the real removal.
  const std::string gone = "10000000-0000-4000-8000-000000000003";
  auto dict = a.registry->recording().Clone();
  dict.EnsureDict("folder_moves")->EnsureDict(kSpace)->EnsureDict("sources")
      ->Set(gone, base::Uuid::GenerateRandomV4().AsLowercaseString());
  ASSERT_TRUE(a.registry->PersistRecording(
      workspace::ProjectDurableCatalogSnapshot(a.Current()), std::move(dict)));
  class Observer final : public bookmarks::BaseBookmarkModelObserver {
   public:
    void BookmarkModelLoaded(bool) override { loaded = true; }
    void BookmarkModelChanged() override {
      EXPECT_TRUE(loaded);
      if (changed)
        std::move(changed).Run();
    }
    bool loaded = false;
    base::OnceClosure changed;
  } observer;
  observer.changed = base::BindLambdaForTesting([&] {
    auto current = a.registry->recording().Clone();
    current.Set("observer", true);
    EXPECT_TRUE(a.registry->PersistRecording(
        workspace::ProjectDurableCatalogSnapshot(a.Current()), std::move(current)));
  });
  bool replayed = false;
  a.home_bridge = a.home.ObserveLoad(base::BindLambdaForTesting(
      [&](std::string key) {
        EXPECT_TRUE(observer.loaded);
        EXPECT_TRUE(a.home.Find(tab));
        EXPECT_TRUE(a.home.client().local.IsTrackingMetadata());
        a.registry->RecoverFolderMoves(*a.state, key,
            [&](const std::string& id) {
              return id == kProfile ? a.home_bridge.get() : a.work_bridge.get();
            }, [&](const std::string& id) { return id == gone; });
        replayed = true;
      }));
  a.home.model->AddObserver(&observer);
  const bool ran = base::test::RunUntil([&] { return replayed; });
  a.home.model->RemoveObserver(&observer);
  ASSERT_TRUE(ran);
  EXPECT_FALSE(a.home.Find(tab));
  EXPECT_TRUE(a.registry->recording().FindBool("observer").value_or(false));
  const auto* sources = a.registry->recording().FindDict("folder_moves")
                            ->FindDict(kSpace)->FindDict("sources");
  EXPECT_FALSE(sources->contains(gone));
  EXPECT_TRUE(sources->contains(kProfile));
  a.Connect(a.home, *a.home_bridge);
  a.Connect(a.work, *a.work_bridge);
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  auto delegate = a.home.client().local.GetBookmarkSyncControllerDelegate(
      &a.home.icons);
  base::test::TestFuture<size_t> count;
  delegate->GetUnsyncedDataCount(count.GetCallback());
  EXPECT_EQ(count.Get(), 0u);
  EXPECT_TRUE(a.work.Find(tab));
  EXPECT_EQ(sync_test_count(engine.get(), "item"), 1u);
}

TEST_F(Bookmarks, BookmarkMove500Tabs) {
  for (bool ordered : {false, true}) {
    MoveDevice a(File(ordered ? "ordered" : "old"), account.get());
    ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
    a.home_bridge = a.home.Bridge();
    a.work_bridge = a.work.Bridge();
    const auto* folder = a.home.Ensure(false);
    for (int i = 0; i < 500; ++i)
      a.home.model->AddURL(folder, i, u"Book", GURL(kPage));
    a.home.model->CommitPendingWriteForTest();
    tasks.RunUntilIdle();
    const auto space = base::Uuid::ParseLowercase(kSpace);
    auto next = a.Candidate();
    const auto start = base::TimeTicks::Now();
    auto move = a.registry->BeginSpaceMove();
    auto copy = a.home_bridge->CopySpaceFolderTo(*a.work_bridge, space, *a.state,
                                                *a.registry);
    ASSERT_TRUE(copy);
    if (ordered) {
      base::test::TestFuture<bool, bool> saved;
      a.home_bridge->SaveSpaceCopy(*a.work_bridge, space, saved.GetCallback());
      ASSERT_EQ(saved.Get(), std::make_tuple(true, true));
    }
    ASSERT_EQ(next->CommitRebindSpaceProfile(SpaceId(kSpace), ProfileKey(kSecond),
                                             std::nullopt, {}, {}), Status::kOk);
    ASSERT_TRUE(a.Commit(std::move(next), {Edit::kRebind, SpaceId(kSpace), 0,
                     kProfile, ordered ? copy->folder_uuid : std::string()}));
    ASSERT_TRUE(a.home_bridge->RemoveSpaceFolder(space));
    LOG(INFO) << "500 tabs " << (ordered ? "ordered " : "old ")
              << (base::TimeTicks::Now() - start).InMillisecondsF() << " ms";
    EXPECT_EQ(a.work.space()->children().size(), 500u);
    a.Close();
    tasks.RunUntilIdle();
  }
}

class HeldBookmarkMove : public Bookmarks,
                         public testing::WithParamInterface<bool> {};

TEST_P(HeldBookmarkMove, BothProfilesWaitForDestinationWrite) {
  AccountPtr engine(sync_test_new(File("db").value().c_str()), sync_test_drop);
  MoveDevice a(File("a"), engine.get());
  ASSERT_NO_FATAL_FAILURE(a.Start());
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  const auto tab = a.home.model->AddURL(a.home.Ensure(false), 0, u"Book",
                                        GURL(kPage))->uuid();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return a.Settled() && sync_test_count(engine.get(), "item") == 1;
  }));
  sync_test_flush(engine.get());
  AccountPtr remote(sync_test_peer(engine.get(), File("peer").value().c_str()),
                    sync_test_drop);
  MoveDevice b(File("b"), remote.get());
  ASSERT_NO_FATAL_FAILURE(b.Start());
  ASSERT_TRUE(base::test::RunUntil([&] { return b.Settled() && b.home.Find(tab); }));
  // A file in place of the directory makes the real atomic write fail.
  auto block_write = [&](MoveDevice& device) {
    device.work.model->CommitPendingWriteForTest();
    tasks.RunUntilIdle();
    const auto& path = device.work.path;
    ASSERT_TRUE(base::Move(path, path.AddExtension("held")));
    ASSERT_TRUE(base::WriteFile(path, "blocked"));
  };
  auto unblock = [&](MoveDevice& device) {
    const auto& path = device.work.path;
    ASSERT_TRUE(base::DeleteFile(path));
    ASSERT_TRUE(base::Move(path.AddExtension("held"), path));
  };
  if (!GetParam())
    ASSERT_NO_FATAL_FAILURE(block_write(a));
  a.hold_write = true;
  base::test::TestFuture<bool> moved;
  a.Rebind(kSpace, kSecond, 0, moved.GetCallback());
  ASSERT_TRUE(base::test::RunUntil([&] { return a.held_write || moved.IsReady(); }));
  ASSERT_TRUE(a.held_write);
  EXPECT_TRUE(a.home.Find(tab));
  EXPECT_TRUE(a.work.Find(tab));
  EXPECT_TRUE(a.recorder->IsMoving());
  for (auto* store : {&a.home, &a.work}) {
    store->observed->commits.clear();
    store->observed->Signal();
  }
  tasks.RunUntilIdle();
  for (auto* store : {&a.home, &a.work}) {
    EXPECT_TRUE(store->observed->commits.empty());
    EXPECT_TRUE(store->connection->WaitingForBookmarkFolders());
    EXPECT_FALSE(store->connection->IsSettled());
  }
  sync_test_flush(engine.get());
  ASSERT_TRUE(WakeSyncPort(sync_test_port(remote.get())));
  tasks.RunUntilIdle();
  EXPECT_TRUE(b.home.Find(tab));
  EXPECT_FALSE(b.work.Find(tab));
  EXPECT_EQ(sync_test_count(engine.get(), "item"), 1u);
  if (!GetParam())
    ASSERT_NO_FATAL_FAILURE(unblock(a));
  // TestBookmarkClient ignores cancellation. Complete its queued request
  // while the copied node still exists, before rollback can remove it.
  a.work.client().SimulateEmptyFaviconLoaded(GURL(kPage));
  std::move(a.held_write).Run();
  EXPECT_EQ(moved.Get(), GetParam());
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  if (GetParam()) {
    ASSERT_NO_FATAL_FAILURE(block_write(b));
    b.hold_write = true;
  }
  sync_test_flush(engine.get());
  ASSERT_TRUE(WakeSyncPort(sync_test_port(remote.get())));
  if (GetParam()) {
    ASSERT_TRUE(base::test::RunUntil([&] { return !!b.held_write; }));
    ASSERT_NO_FATAL_FAILURE(unblock(b));
    b.hold_write = false;
    b.work.client().SimulateEmptyFaviconLoaded(GURL(kPage));
    std::move(b.held_write).Run();
    tasks.RunUntilIdle();
    EXPECT_TRUE(b.home.Find(tab));
    EXPECT_FALSE(b.work.Find(tab));
    EXPECT_FALSE(b.Settled());
    EXPECT_TRUE(b.recorder->IsMoving());
    EXPECT_TRUE(b.home.connection->WaitingForBookmarkFolders());
    EXPECT_TRUE(b.work.connection->WaitingForBookmarkFolders());
    // Same wake as StoresChanged(), with the original pending delivery.
    b.recorder->Resume();
  }
  ASSERT_TRUE(base::test::RunUntil([&] {
    return b.Settled() && !!b.work.Find(tab) == GetParam();
  }));
  for (auto* device : {&a, &b}) {
    EXPECT_EQ(!!device->home.Find(tab), !GetParam());
    EXPECT_EQ(!!device->work.Find(tab), GetParam());
    EXPECT_EQ(sync_test_count(device->account, "item"), 1u);
  }
}

INSTANTIATE_TEST_SUITE_P(Recovery, HeldBookmarkMove, testing::Bool());

TEST_F(Bookmarks, EditDuringDestinationWriteKeepsSource) {
  MoveDevice a(File("offline"), account.get());
  ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  a.home_bridge = a.home.Bridge();
  a.work_bridge = a.work.Bridge();
  const auto book = a.home.model->AddFolder(a.home.Ensure(false), 0,
                                            u"Book")->uuid();
  base::test::TestFuture<bool> moved;
  a.Rebind(kSpace, kSecond, 0, moved.GetCallback());
  ASSERT_FALSE(moved.IsReady());
  const auto added = a.home.model->AddFolder(a.home.space(), 1, u"New")->uuid();
  EXPECT_FALSE(moved.Get());
  EXPECT_EQ(a.state->FindSpace(SpaceId(kSpace))->profile_key.value(), kProfile);
  EXPECT_TRUE(a.home.Find(book));
  EXPECT_TRUE(a.home.Find(added));
  EXPECT_FALSE(a.work.space());
}

TEST_F(Bookmarks, BookmarkMoveWithoutSyncSurvivesSourceWrite) {
  MoveDevice a(File("offline"), account.get());
  ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  a.home_bridge = a.home.Bridge();
  a.work_bridge = a.work.Bridge();
  const auto tab = a.home.model->AddURL(a.home.Ensure(false), 0, u"Book",
                                        GURL(kPage))->uuid();
  a.home.model->CommitPendingWriteForTest();
  tasks.RunUntilIdle();
  ASSERT_NO_FATAL_FAILURE(a.Move(kSecond));
  ASSERT_TRUE(a.work.Find(tab));
  ASSERT_FALSE(a.home.Find(tab));
  // Let Home's scheduled write win. Capture the real files before shutdown
  // can flush Work's delayed write.
  a.home.model->CommitPendingWriteForTest();
  tasks.RunUntilIdle();
  for (auto* store : {&a.home, &a.work})
    ASSERT_TRUE(base::CopyDirectory(store->path, store->path.AddExtension("cut"),
                                    true));
  a.Close();
  tasks.RunUntilIdle();
  for (auto* store : {&a.home, &a.work}) {
    ASSERT_TRUE(base::DeletePathRecursively(store->path));
    ASSERT_TRUE(base::Move(store->path.AddExtension("cut"), store->path));
    store->Open();
  }
  ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  ASSERT_EQ(a.state->FindSpace(SpaceId(kSpace))->profile_key.value(), kSecond);
  EXPECT_FALSE(a.home.Find(tab));
  EXPECT_TRUE(a.work.Find(tab));
}

class LegacyBookmarkMove : public Bookmarks,
                           public testing::WithParamInterface<bool> {};

TEST_P(LegacyBookmarkMove, DeletedSpaceAfterCrashDoesNotHoldHomeOpen) {
  AccountPtr engine(sync_test_new(File("db").value().c_str()), sync_test_drop);
  MoveDevice a(File("device"), engine.get());
  a.legacy = true;
  if (GetParam()) {
    ASSERT_NO_FATAL_FAILURE(a.Start());
    ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  } else {
    ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
    a.home_bridge = a.home.Bridge();
    a.work_bridge = a.work.Bridge();
  }
  auto next = a.Candidate();
  ASSERT_EQ(next->CreateDetachedSpace({SpaceId(kPeerSpace), ProfileKey(kProfile),
                                       "Home", "phosphor:star", {"#123456"}, .25, 1, .5},
                                      true), Status::kOk);
  ASSERT_TRUE(a.Commit(std::move(next), {Edit::kCreate, SpaceId(kPeerSpace)}));
  a.home.Stop();
  a.work.Stop();
  const auto child = a.home.model->AddFolder(a.home.Ensure(false), 0,
                                             u"Projects")->uuid();
  a.home.model->CommitPendingWriteForTest();
  tasks.RunUntilIdle();
  ASSERT_NO_FATAL_FAILURE(a.Move(kSecond));
  // Lose Home's write. Work and the catalog survive.
  ASSERT_TRUE(base::CopyDirectory(a.home.path, File("before"), true));
  a.Close();
  tasks.RunUntilIdle();
  ASSERT_TRUE(base::DeletePathRecursively(a.home.path));
  ASSERT_TRUE(base::Move(File("before"), a.home.path));
  sync_test_restart(engine.get(), false);
  a.work.Open();
  if (GetParam()) {
    ASSERT_NO_FATAL_FAILURE(a.StartCatalog());
  } else {
    ASSERT_NO_FATAL_FAILURE(a.LoadCatalog());
  }
  a.work_bridge = a.work.Bridge();
  ASSERT_TRUE(a.work.Find(child));
  next = a.Candidate();
  ASSERT_EQ(next->RemoveSpace(SpaceId(kSpace)), Status::kOk);
  ASSERT_TRUE(a.Commit(std::move(next), {Edit::kRemove, SpaceId(kSpace)}));
  ASSERT_TRUE(a.work_bridge->RemoveSpaceFolder(base::Uuid::ParseLowercase(kSpace)));
  if (GetParam()) {
    a.home.Open();
    a.home_bridge = a.home.Bridge();
    a.Connect(a.home, *a.home_bridge);
    a.Connect(a.work, *a.work_bridge);
  } else {
    a.Close();
    tasks.RunUntilIdle();
    a.home.Open();
    a.work.Open();
    ASSERT_NO_FATAL_FAILURE(a.Start());
  }
  ASSERT_TRUE(a.home.Find(child));
  ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
  auto delegate = a.home.client().local.GetBookmarkSyncControllerDelegate(
      &a.home.icons);
  base::test::TestFuture<size_t> count;
  delegate->GetUnsyncedDataCount(count.GetCallback());
  EXPECT_FALSE(a.home.connection->HasOpenChanges(count.Get()));
  ASSERT_TRUE(a.home.Find(child));
  auto row = a.home.Row(a.home.Find(child));
  if (GetParam()) {
    // An old account mapping still resolves. This is a real addition to a
    // deleted space (protocol 8.1), so the engine owns the change.
    std::string item(36, '\0');
    EXPECT_TRUE(sync_test_catalog_id(engine.get(), "item", "Projects",
                                     item.data(), item.size()));
    EXPECT_EQ(count.Get(), 0u);
    EXPECT_EQ(row.sequence_number(), row.acked_sequence_number());
    return;
  }
  EXPECT_GT(count.Get(), 0u);
  EXPECT_EQ(sync_test_count(engine.get(), "item"), 0u);
  EXPECT_GT(row.sequence_number(), row.acked_sequence_number());

  // The same local space can return after catalog recovery. No new edit
  // to Projects should be needed to offer its original sequence again.
  next = a.Candidate();
  ASSERT_EQ(next->CreateDetachedSpace({SpaceId(kSpace), ProfileKey(kProfile),
                                       "Reading", "phosphor:star",
                                       {"#123456"}, .25, 1, .5}, true),
            Status::kOk);
  ASSERT_TRUE(a.Commit(std::move(next), {Edit::kCreate, SpaceId(kSpace)}));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return a.Settled() && sync_test_count(engine.get(), "item") == 1;
  }));
  ASSERT_TRUE(a.home.Find(child));
  EXPECT_EQ(a.home.Row(a.home.Find(child)).acked_sequence_number(),
            row.sequence_number());
}

INSTANTIATE_TEST_SUITE_P(Recovery, LegacyBookmarkMove, testing::Bool());

TEST(BookmarkProfile, SendsEditsThroughChromiumService) {
  ProfileTestProcess process;
  content::BrowserTaskEnvironment tasks;
  TestingProfileManager profiles(TestingBrowserProcess::GetGlobal());
  ASSERT_TRUE(profiles.SetUp());
  TestingProfile::TestingFactories factories;
  factories.emplace_back(HistoryServiceFactory::GetInstance(),
                         HistoryServiceFactory::GetDefaultFactory());
  factories.emplace_back(FaviconServiceFactory::GetInstance(),
                         FaviconServiceFactory::GetDefaultFactory());
  factories.emplace_back(BookmarkModelFactory::GetInstance(),
                         BookmarkModelFactory::GetDefaultFactory());
  Profile* profile = profiles.CreateTestingProfile(kProfile, std::move(factories));
  ASSERT_TRUE(profile);
  auto* model = BookmarkModelFactory::GetForBrowserContext(profile);
  ASSERT_TRUE(model);
  auto* service = LocalOrSyncableBookmarkSyncServiceFactory::GetForProfile(profile);
  ASSERT_TRUE(service);
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  const auto root = dir.GetPath();
  std::shared_ptr<Account> account(
      sync_test_new(root.AppendASCII("db").value().c_str()), sync_test_drop);
  MoveDevice device(root.AppendASCII("catalog"), account.get());
  ASSERT_NO_FATAL_FAILURE(device.StartCatalog());
  StoreSync store(syncer::BOOKMARKS, "Bookmarks", base::DoNothing());
  std::shared_ptr<const SyncPort> port(account, sync_test_port(account.get()));
  store.StartBookmarks(profile, port, "bookmark-test", *device.recorder);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return store.Seen() || store.result() == Result::kFailed;
  }));
  ASSERT_TRUE(store.Seen());
  model->AddFolder(model->bookmark_bar_node(), 0, u"Reading list");
  EXPECT_FALSE(store.Seen());
  ASSERT_TRUE(base::test::RunUntil([&] { return store.Seen(); }));
  EXPECT_TRUE(service->IsTrackingMetadata());
  EXPECT_TRUE(store.Seen());
  EXPECT_EQ(sync_test_count(account.get(), "item"), 1u);
}

enum class StopAt { kCatalog, kHomeFile, kWorkFile, kBothFiles,
                    kHomeSent, kWorkSent, kBothSent };

class BookmarkMove : public testing::TestWithParam<StopAt> {
 protected:
  void SetUp() override {
    ui::ResourceBundle::InitSharedInstanceWithPakPath(
        base::PathService::CheckedGet(base::DIR_EXE)
            .AppendASCII("components_tests_resources.pak"));
    ASSERT_TRUE(dir.CreateUniqueTempDir());
  }

  void TearDown() override {
    tasks.RunUntilIdle();
    ui::ResourceBundle::CleanupSharedInstance();
  }

  void Check(MoveDevice& device, bool in_work, const std::u16string& title) {
    auto& owner = in_work ? device.work : device.home;
    auto& other = in_work ? device.home : device.work;
    ASSERT_TRUE(device.state->FindSpace(SpaceId(kSpace)));
    EXPECT_EQ(device.state->FindSpace(SpaceId(kSpace))->profile_key.value(),
              owner.profile_id);
    ASSERT_TRUE(owner.space());
    ASSERT_EQ(owner.space()->children().size(), 1u);
    const auto* folder = owner.space()->children().front().get();
    EXPECT_EQ(folder->uuid(), folder_id);
    EXPECT_EQ(folder->GetTitle(), u"Projects");
    ASSERT_EQ(folder->children().size(), 1u);
    const auto* pair = folder->children().front().get();
    EXPECT_EQ(pair->uuid(), split_id);
    std::string value;
    ASSERT_TRUE(pair->GetMetaInfo(kSavedSplitLayoutKey, &value));
    EXPECT_EQ(value, "side_by_side");
    ASSERT_TRUE(pair->GetMetaInfo(kSavedSplitRatioKey, &value));
    EXPECT_EQ(value, "0.33");
    ASSERT_EQ(pair->children().size(), 2u);
    EXPECT_EQ(pair->children()[0]->uuid(), left);
    EXPECT_EQ(pair->children()[0]->GetTitle(), title);
    EXPECT_EQ(pair->children()[0]->url(), GURL(kPage));
    EXPECT_EQ(pair->children()[1]->uuid(), right);
    EXPECT_EQ(pair->children()[1]->GetTitle(), u"right");
    EXPECT_EQ(pair->children()[1]->url(), GURL(kRight));
    for (const auto& id : {folder_id, split_id, left, right})
      EXPECT_FALSE(other.Find(id));
    EXPECT_EQ(sync_test_count(device.account, "item"), 4u);
  }

  void RunMove(bool rename) {
    auto root = dir.GetPath();
    AccountPtr account(sync_test_new(root.AppendASCII("db").value().c_str()),
                       sync_test_drop);
    MoveDevice a(root.AppendASCII("a"), account.get());
    ASSERT_NO_FATAL_FAILURE(a.Start());
    ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
    a.home_bridge->EnsureSyncFolder(base::Uuid::ParseLowercase(kSpace),
                                    "Reading");
    ASSERT_TRUE(a.home.space());
    auto* folder = a.home.model->AddFolder(a.home.space(), 0, u"Projects");
    folder_id = folder->uuid();
    Node::MetaInfoMap layout{{kSavedSplitLayoutKey, "side_by_side"},
                             {kSavedSplitRatioKey, "0.33"}};
    auto* pair = a.home.model->AddFolder(folder, 0, u"pair", &layout);
    split_id = pair->uuid();
    left = a.home.model->AddURL(pair, 0, u"left", GURL(kPage))->uuid();
    right = a.home.model->AddURL(pair, 1, u"right", GURL(kRight))->uuid();
    int before = a.home.delivered;
    ASSERT_TRUE(base::test::RunUntil([&] {
      return a.Settled() && a.home.delivered > before;
    }));
    // Destruction flushes scheduled writes. Preserve each pre-move file
    // independently so a crash can lose either write or both.
    a.Close();
    tasks.RunUntilIdle();
    for (auto* store : {&a.home, &a.work}) {
      ASSERT_TRUE(base::CopyDirectory(store->path,
                                      store->path.AddExtension("old"), true));
      store->Open();
    }
    ASSERT_NO_FATAL_FAILURE(a.Start());
    ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
    sync_test_flush(account.get());
    AccountPtr peer(sync_test_peer(account.get(),
                                   root.AppendASCII("peer").value().c_str()),
                    sync_test_drop);
    MoveDevice b(root.AppendASCII("b"), peer.get());
    ASSERT_NO_FATAL_FAILURE(b.Start());
    ASSERT_TRUE(base::test::RunUntil([&] {
      return b.Settled() && b.home.Find(right);
    }));
    ASSERT_NO_FATAL_FAILURE(Check(b, false, u"left"));
    std::string item(36, '\0');
    ASSERT_TRUE(sync_test_catalog_id(peer.get(), "item", "left", item.data(),
                                     item.size()));

    const auto cut = GetParam();
    if (cut == StopAt::kHomeSent || cut == StopAt::kWorkSent) {
      auto& held = cut == StopAt::kHomeSent ? a.work : a.home;
      PauseAt(*held.observed, Cut::kBeforeCommit);
      held.observed->reached = base::DoNothing();
    }
    if (rename) {
      PauseAt(*b.home.observed, Cut::kBeforeCommit);
      b.home.observed->reached = base::DoNothing();
      b.home.model->SetTitle(b.home.Find(left), u"renamed", kEdit);
      ASSERT_TRUE(b.home.client().SimulateEmptyFaviconLoaded(GURL(kPage)));
      b.home.Paused();
      ASSERT_TRUE(b.home.observed->paused);
    }
    ASSERT_NO_FATAL_FAILURE(a.Move(kSecond));
    if (cut == StopAt::kHomeSent || cut == StopAt::kWorkSent ||
        cut == StopAt::kBothSent) {
      ASSERT_TRUE(base::test::RunUntil([&] {
        const bool settled = a.Settled();
        if (cut == StopAt::kBothSent)
          return settled && !a.home.observed->commits.empty() &&
                 !a.work.observed->commits.empty();
        auto& sent = cut == StopAt::kHomeSent ? a.home : a.work;
        auto& held = cut == StopAt::kHomeSent ? a.work : a.home;
        return held.observed->paused && !sent.observed->commits.empty() &&
               sent.connection->IsSettled();
      }));
    }
    a.Close();
    tasks.RunUntilIdle();
    for (auto* store : {&a.home, &a.work}) {
      if (cut != StopAt::kBothFiles &&
          cut != (store == &a.home ? StopAt::kHomeFile : StopAt::kWorkFile)) {
        ASSERT_TRUE(base::DeletePathRecursively(store->path));
        ASSERT_TRUE(base::Move(store->path.AddExtension("old"), store->path));
      }
      store->Open();
    }
    sync_test_restart(account.get(), false);
    ASSERT_NO_FATAL_FAILURE(a.Start());
    ASSERT_TRUE(base::test::RunUntil([&] {
      return a.Settled() && a.work.Find(right) && !a.home.Find(right);
    }));
    ASSERT_NO_FATAL_FAILURE(Check(a, true, u"left"));
    sync_test_flush(account.get());
    if (rename) {
      const int prior = b.home.delivered;
      std::move(b.home.observed->paused).Run();
      b.home.Wait(prior);
      sync_test_flush(peer.get());
      // Moving the space did not edit the title. Check the merged account
      // record before waiting for either bookmark model to display it.
      ASSERT_TRUE(sync_test_entry(peer.get(), "item", item.c_str(),
                                  R"({"title":"renamed"})"))
          << "The merged account kept the old title: "
          << sync_test_entry(peer.get(), "item", item.c_str(),
                             R"({"title":"left"})");
      ASSERT_TRUE(WakeSyncPort(sync_test_port(account.get())));
    }
    ASSERT_TRUE(WakeSyncPort(sync_test_port(peer.get())));
    const std::u16string title = rename ? u"renamed" : u"left";
    ASSERT_TRUE(base::test::RunUntil([&] {
      return a.Settled() && b.Settled() && b.work.Find(right) &&
             a.work.Find(left) && a.work.Find(left)->GetTitle() == title;
    }));
    ASSERT_NO_FATAL_FAILURE(Check(a, true, title));
    ASSERT_NO_FATAL_FAILURE(Check(b, true, title));

    ASSERT_NO_FATAL_FAILURE(a.Move(kProfile));
    ASSERT_TRUE(base::test::RunUntil([&] { return a.Settled(); }));
    sync_test_flush(account.get());
    ASSERT_TRUE(WakeSyncPort(sync_test_port(peer.get())));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return b.Settled() && b.home.Find(right);
    }));
    Check(a, false, title);
    Check(b, false, title);
  }

  base::test::TaskEnvironment tasks;
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(15)};
  base::ScopedTempDir dir;
  base::Uuid folder_id, split_id, left, right;
};

TEST_P(BookmarkMove, Restart) {
  RunMove(false);
}

TEST_P(BookmarkMove, RestartWhilePeerRenames) {
  RunMove(true);
}

INSTANTIATE_TEST_SUITE_P(Recovery, BookmarkMove,
                         testing::Values(StopAt::kCatalog, StopAt::kHomeFile,
                                         StopAt::kWorkFile, StopAt::kBothFiles,
                                         StopAt::kHomeSent, StopAt::kWorkSent,
                                         StopAt::kBothSent));

GURL Address(int index) {
  return GURL("https://reading.example/" + base::NumberToString(index));
}

void Populate(Store& store, int count) {
  auto* folder = store.model->AddFolder(store.bar(), 0, u"saved");
  for (int i = 0; i < count; ++i) {
    store.model->AddURL(folder, i, base::NumberToString16(i), Address(i));
  }
}

void LoadIcons(Store& store, int count) {
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return store.client().HasFaviconLoadTasks(); }));
  for (int i = 0; i < count; ++i) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindLambdaForTesting([&store, i] {
          EXPECT_TRUE(store.client().SimulateEmptyFaviconLoaded(Address(i)))
              << i;
        }));
  }
}

TEST_F(Bookmarks, IndependentlyNamedCopiesJoinOnceInOrder) {
  Populate(*first, 1000);
  first->Start();
  LoadIcons(*first, 1000);
  first->Wait();
  Peer();
  Populate(*second, 1000);
  second->Start();
  LoadIcons(*second, 1000);
  second->Wait();
  Exchange(*second, *first);
  for (auto* s : {first.get(), second.get()}) {
    EXPECT_EQ(sync_test_count(s->engine, "item"), 1001u);
    ASSERT_EQ(s->bar()->children().size(), 1u);
    const auto& links = s->bar()->children().front()->children();
    ASSERT_EQ(links.size(), 1000u);
    for (int i = 0; i < 1000; ++i) {
      ASSERT_EQ(links[i]->url(), Address(i));
    }
  }
}

// A profile that receives an account's bookmarks through Chromium's own code
// for remote changes, with the bridge attached. It writes down every
// notification of the model and of the bridge.
class Receiver final : public bookmarks::BaseBookmarkModelObserver,
                       public TangentSavedTabBridge::Observer {
 public:
  Receiver(base::FilePath path,
           Account* account,
           Spaces& spaces,
           const base::Uuid& space_id,
           const base::Uuid& favorites_id,
           const std::vector<base::Uuid>& here)
      : store_(std::move(path), account, kProfile, spaces) {
    Model* const model = store_.model.get();
    model->AddObserver(this);
    const Node::MetaInfoMap root_tag{{"tangent.root", "1"}};
    const Node::MetaInfoMap favorites_tag{{"tangent.favorites", "1"}};
    const Node::MetaInfoMap space_tag{{"tangent.space_uuid", kSpace}};
    const Node* root =
        model->AddFolder(store_.other(), 0, u"Tangent", &root_tag);
    model->AddFolder(root, 0, u"Favorites", &favorites_tag, std::nullopt,
                     favorites_id);
    const Node* space = model->AddFolder(root, 1, u"Reading", &space_tag,
                                         std::nullopt, space_id);
    // The same UUIDs in every receiver, since Chromium orders by them.
    for (size_t i = 0; i < here.size(); ++i) {
      model->AddURL(space, i, u"here", GURL(kPage), nullptr, std::nullopt,
                    here[i]);
    }
    bridge_ = store_.Bridge();
    bridge_->AddObserver(this);
    view_ = std::make_unique<
        sync_bookmarks::BookmarkModelViewUsingLocalOrSyncableNodes>(model);
    tracker_ = sync_bookmarks::SyncedBookmarkTracker::CreateEmpty(
        sync_pb::DataTypeState());
    syncer::UpdateResponseDataList roots;
    for (auto name : {syncer::kBookmarkBarTag, syncer::kOtherBookmarksTag,
                      syncer::kSyncedBookmarksTag}) {
      auto& entity = roots.emplace_back().entity;
      entity.server_defined_unique_tag = name;
      entity.id = name;
      entity.specifics.mutable_bookmark();
    }
    sync_bookmarks::BookmarkModelMerger(std::move(roots), view_.get(),
                                        &store_.icons, tracker_.get())
        .Merge();
  }
  ~Receiver() override {
    bridge_->RemoveObserver(this);
    store_.model->RemoveObserver(this);
  }

  // As BookmarkDataTypeProcessor applies one delivery.
  void Receive(const syncer::UpdateResponseDataList& updates) {
    store_.model->BeginExtensiveChanges();
    sync_bookmarks::BookmarkRemoteUpdatesHandler(view_.get(), &store_.icons,
                                                 tracker_.get())
        .Process(updates, false);
    store_.model->EndExtensiveChanges();
  }

  // Every row of the tree has a tab id of its own, and keeps it for good.
  void ExpectOneTabIdPerRow() {
    std::set<std::string> seen;
    ui::TreeNodeIterator<const Node> nodes(store_.root());
    while (nodes.has_next()) {
      const Node* node = nodes.Next();
      if (node->is_url()) {
        const std::string tab_id = TabId(node);
        EXPECT_TRUE(base::Uuid::ParseLowercase(tab_id).is_valid());
        EXPECT_TRUE(seen.insert(tab_id).second);
        EXPECT_EQ(tab_ids_.emplace(node->uuid(), tab_id).first->second, tab_id);
      }
    }
  }

  std::string Tree() {
    std::string text;
    Write(store_.other(), text);
    return text;
  }
  size_t Rows() {
    return bridge_->RowsForSpace(base::Uuid::ParseLowercase(kSpace)).size() +
           bridge_->FavoriteRows().size();
  }
  TangentSavedTabBridge& bridge() { return *bridge_; }

  // bookmarks::BaseBookmarkModelObserver:
  void BookmarkNodeAdded(const Node* parent, size_t index, bool) override {
    Note("added", parent->children()[index].get());
  }
  void BookmarkNodeRemoved(const Node*,
                           size_t,
                           const Node* node,
                           const std::set<GURL>&,
                           const base::Location&) override {
    Note("removed", node);
  }
  void BookmarkNodeMoved(const Node*,
                         size_t,
                         const Node* parent,
                         size_t index) override {
    Note("moved", parent->children()[index].get());
  }
  void BookmarkNodeChanged(const Node* node) override { Note("changed", node); }
  void BookmarkMetaInfoChanged(const Node* node) override {
    Note("meta", node);
  }
  void BookmarkModelChanged() override { notices.push_back("other"); }

  // TangentSavedTabBridge::Observer:
  void OnTangentSavedTabsChanged(TangentSavedTabBridge*) override {
    notices.push_back("saved tabs");
  }
  void OnTangentSavedTabsDestroyed(TangentSavedTabBridge*) override {}

  std::vector<std::string> notices;

 private:
  static std::string TabId(const Node* node) {
    std::string value;
    node->GetMetaInfo("tangent.tab_uuid", &value);
    return value;
  }
  void Note(const std::string& what, const Node* node) {
    notices.push_back(what + " " + Name(node));
  }
  // Tab ids made here are random. They count as the same if they came up in
  // the same order and belong to the same rows.
  std::string Name(const Node* node) {
    std::string tab_id = TabId(node);
    if (base::Uuid::ParseLowercase(tab_id).is_valid() &&
        !tab_id.starts_with("30000000-")) {
      tab_id = "new " + base::NumberToString(
                            new_ids_.emplace(tab_id, new_ids_.size())
                                .first->second);
    }
    std::string icon;
    node->GetMetaInfo("tangent.icon", &icon);
    return base::UTF16ToUTF8(node->GetTitle()) + " " + node->url().spec() +
           " " + icon + " " + tab_id;
  }
  void Write(const Node* node, std::string& text) {
    text += Name(node) + "(\n";
    for (const auto& child : node->children()) {
      Write(child.get(), text);
    }
    text += ")\n";
  }

  MoveStore store_;
  std::unique_ptr<TangentSavedTabBridge> bridge_;
  std::unique_ptr<sync_bookmarks::BookmarkModelView> view_;
  std::unique_ptr<sync_bookmarks::SyncedBookmarkTracker> tracker_;
  std::map<std::string, size_t> new_ids_;
  std::map<base::Uuid, std::string> tab_ids_;
};

// The account that the receivers follow. Everything in it is in one space or
// in Favorites.
class RandomAccount {
 public:
  RandomAccount(const base::Uuid& space_id, const base::Uuid& favorites_id)
      : space_id_(space_id), favorites_id_(favorites_id) {
    positions_.push_back(syncer::UniquePosition::InitialPosition(
        syncer::UniquePosition::RandomSuffix()));
    while (positions_.size() < 500) {
      positions_.push_back(syncer::UniquePosition::After(
          positions_.back(), syncer::UniquePosition::RandomSuffix()));
    }
  }

  // Many rows at once, all of them new.
  syncer::UpdateResponseDataList First(size_t count) {
    for (size_t i = 0; i < count; ++i) {
      if (i % 25 == 0) {
        Add(/*folder=*/true, Parent());
      } else {
        Add(/*folder=*/false, i % 100 == 1 ? favorites_id_ : Parent());
      }
    }
    return Deliver();
  }

  syncer::UpdateResponseDataList Next() {
    // The folder whose rows came without it in the last delivery.
    for (size_t row : std::exchange(late_, {})) {
      changed_.insert(row);
      (rows_[row].folder ? folders_ : links_).push_back(row);
    }
    std::optional<size_t> held_back;
    for (size_t left = 1 + Roll(25); left > 0; --left) {
      const size_t action = Roll(100);
      if (action < 35) {
        Add(/*folder=*/false, Parent());
      } else if (action < 40) {
        rows_[Add(/*folder=*/false, Parent())].tab_id =
            Roll(4) ? "30000000-0000-4000-8000-00000000000" +
                          base::NumberToString(Roll(5))
                    : "not an id";
      } else if (action < 43) {
        Add(/*folder=*/false, favorites_id_);
      } else if (action < 50) {
        Add(/*folder=*/true, Parent());
      } else if (action < 65 && !links_.empty()) {
        Row& row = Change(links_[Roll(links_.size())]);
        row.parent = Parent();
        row.position = Roll(positions_.size());
      } else if (action < 78 && !links_.empty()) {
        Row& row = Change(links_[Roll(links_.size())]);
        row.title += "*";
        row.address = Roll(10);
        row.icon = "phosphor:" + base::NumberToString(Roll(3));
      } else if (action < 82 && !folders_.empty()) {
        // Straight into the space, so that no folder ends up in itself.
        Row& row = Change(folders_[Roll(folders_.size())]);
        row.parent = space_id_;
        row.position = Roll(positions_.size());
      } else if (action < 93 && !links_.empty()) {
        Delete(links_[Roll(links_.size())]);
      } else if (action < 96 && !folders_.empty()) {
        Delete(folders_[Roll(folders_.size())]);
      } else if (!held_back) {
        held_back = Add(/*folder=*/true, space_id_);
        folders_.pop_back();
        late_ = {*held_back, Add(/*folder=*/false, rows_[*held_back].id)};
        links_.pop_back();
      }
    }
    if (held_back) {
      changed_.erase(*held_back);
    }
    return Deliver();
  }

 private:
  struct Row {
    base::Uuid id;
    base::Uuid parent;
    bool folder = false;
    bool deleted = false;
    size_t position = 0;
    size_t address = 0;
    std::string title;
    std::string icon;
    std::string tab_id;
  };

  // The same numbers in every run.
  size_t Roll(size_t sides) {
    dice_ = dice_ * 1664525u + 1013904223u;
    return (dice_ >> 16) % sides;
  }
  base::Uuid Parent() {
    const size_t at = Roll(folders_.size() + 1);
    return at == folders_.size() ? space_id_ : rows_[folders_[at]].id;
  }
  size_t Add(bool folder, const base::Uuid& parent) {
    const size_t row = rows_.size();
    rows_.push_back({.id = base::Uuid::GenerateRandomV4(),
                     .parent = parent,
                     .folder = folder,
                     .position = Roll(positions_.size()),
                     .address = Roll(10),
                     .title = "row " + base::NumberToString(row)});
    if (parent != favorites_id_) {
      (folder ? folders_ : links_).push_back(row);
    }
    changed_.insert(row);
    return row;
  }
  Row& Change(size_t row) {
    changed_.insert(row);
    return rows_[row];
  }
  void Delete(size_t row) {
    Change(row).deleted = true;
    std::erase(links_, row);
    std::erase(folders_, row);
    for (size_t child = 0; child < rows_.size(); ++child) {
      if (rows_[child].parent == rows_[row].id && !rows_[child].deleted) {
        Delete(child);
      }
    }
  }

  // In no order at all: rows come before their folders, and folders are deleted
  // before what is in them.
  syncer::UpdateResponseDataList Deliver() {
    std::vector<size_t> order(changed_.begin(), changed_.end());
    changed_.clear();
    for (size_t i = order.size(); i > 1; --i) {
      std::swap(order[i - 1], order[Roll(i)]);
    }
    syncer::UpdateResponseDataList updates(order.size());
    for (size_t i = 0; i < order.size(); ++i) {
      const Row& row = rows_[order[i]];
      updates[i].response_version = ++version_;
      auto& entity = updates[i].entity;
      entity.id = row.id.AsLowercaseString();
      if (row.deleted) {
        continue;
      }
      entity.originator_client_item_id = entity.id;
      auto* bookmark = entity.specifics.mutable_bookmark();
      bookmark->set_guid(entity.id);
      bookmark->set_parent_guid(row.parent.AsLowercaseString());
      bookmark->set_full_title(row.title);
      bookmark->set_legacy_canonicalized_title(row.title);
      *bookmark->mutable_unique_position() =
          positions_[row.position].ToProto();
      bookmark->set_type(row.folder ? sync_pb::BookmarkSpecifics::FOLDER
                                    : sync_pb::BookmarkSpecifics::URL);
      if (!row.folder) {
        // Many rows have the same address.
        bookmark->set_url("https://reading.example/" +
                          base::NumberToString(row.address));
      }
      for (const auto& [key, value] :
           {std::pair{"tangent.icon", row.icon},
            std::pair{"tangent.tab_uuid", row.tab_id}}) {
        if (!value.empty()) {
          auto* meta = bookmark->add_meta_info();
          meta->set_key(key);
          meta->set_value(value);
        }
      }
    }
    return updates;
  }

  const base::Uuid space_id_;
  const base::Uuid favorites_id_;
  uint32_t dice_ = 11;
  int64_t version_ = 0;
  std::vector<syncer::UniquePosition> positions_;
  std::vector<Row> rows_;
  // What can still change. A row in Favorites stays as it is.
  std::vector<size_t> links_;
  std::vector<size_t> folders_;
  std::set<size_t> changed_;
  std::vector<size_t> late_;
};

// The bridge gives a new row its tab id without reading the other rows. That
// must not differ from reading them all, in the bookmarks or in what anybody is
// told and when.
TEST_F(Bookmarks, RandomDeliveriesMatchReadingTheWholeTree) {
  const auto space_id = base::Uuid::GenerateRandomV4();
  const auto favorites_id = base::Uuid::GenerateRandomV4();
  std::vector<base::Uuid> here(20);
  std::ranges::generate(here, &base::Uuid::GenerateRandomV4);
  Receiver now(File("now"), account.get(), spaces, space_id, favorites_id,
               here);
  Receiver old(File("old"), account.get(), spaces, space_id, favorites_id,
               here);
  old.bridge().ReadWholeTreePerRowForTesting();
  RandomAccount remote(space_id, favorites_id);

  for (int delivery = 0; delivery <= 200; ++delivery) {
    SCOPED_TRACE(delivery);
    const size_t now_read = now.bridge().tab_id_nodes_read_for_testing();
    const size_t old_read = old.bridge().tab_id_nodes_read_for_testing();
    const auto updates = delivery ? remote.Next() : remote.First(1000);
    now.Receive(updates);
    old.Receive(updates);
    ASSERT_TRUE(now.notices == old.notices);
    ASSERT_TRUE(now.Tree() == old.Tree());
    now.ExpectOneTabIdPerRow();
    old.ExpectOneTabIdPerRow();
    if (delivery == 0) {
      EXPECT_EQ(now.Rows(), 1020u);
      EXPECT_EQ(now.bridge().tab_id_nodes_read_for_testing() - now_read, 1000u);
      EXPECT_GT(old.bridge().tab_id_nodes_read_for_testing() - old_read,
                500'000u);
    }
    now.notices.clear();
    old.notices.clear();
  }
}

class ControllerTime final : public base::TaskObserver {
 public:
  ControllerTime() { base::CurrentThread::Get()->AddTaskObserver(this); }
  ~ControllerTime() override {
    base::CurrentThread::Get()->RemoveTaskObserver(this);
  }
  void WillProcessTask(const base::PendingTask&, bool) override {
    start = base::TimeTicks::Now();
  }
  void DidProcessTask(const base::PendingTask&) override {
    const auto elapsed = base::TimeTicks::Now() - start;
    longest = std::max(longest, elapsed);
    total += elapsed;
  }
  base::TimeTicks start;
  base::TimeDelta longest;
  base::TimeDelta total;
};

class BookmarkScale : public Bookmarks,
                      public testing::WithParamInterface<int> {};

TEST_P(BookmarkScale, ColdJoinAndOneRename) {
  const int count = GetParam();
  auto& s = *first;
  Populate(s, count);
  Reopen();
  ControllerTime busy;
  const auto start = base::TimeTicks::Now();
  s.Start();
  base::TimeTicks sent;
  s.observed->on_commit =
      base::BindLambdaForTesting([&] { sent = base::TimeTicks::Now(); });
  LoadIcons(s, count);
  s.Wait();
  ASSERT_FALSE(sent.is_null());
  auto joined = base::TimeTicks::Now();
  LOG(INFO) << count << " links, last page sent in " << sent - start
            << ", joined in " << joined - start
            << ", longest controller task " << busy.longest;
  EXPECT_EQ(sync_test_count(account.get(), "item"),
            static_cast<size_t>(count + 1));
  ASSERT_EQ(s.observed->commits.size(), static_cast<size_t>(count + 1));
  ASSERT_EQ(s.bar()->children().size(), 1u);
  auto* folder = s.bar()->children()[0].get();
  ASSERT_EQ(folder->children().size(), static_cast<size_t>(count));
  std::string shared(36, '\0');
  ASSERT_TRUE(sync_test_catalog_id(s.engine, "item",
                                   base::NumberToString(count - 1).c_str(),
                                   shared.data(), shared.size()));
  busy.longest = {};
  busy.total = {};
  s.observed->commits.clear();
  auto* link = folder->children().back().get();
  sent = {};
  const auto rename = base::TimeTicks::Now();
  s.model->SetTitle(link, u"only one", kEdit);
  const auto edit = base::TimeTicks::Now() - rename;
  s.Wait(s.delivered);
  const auto settled = base::TimeTicks::Now() - rename;
  s.observed->on_commit.Reset();
  ASSERT_FALSE(sent.is_null());
  LOG(INFO) << count << " links, rename sent in " << sent - rename
            << ", settled in " << settled << ", SetTitle " << edit
            << ", controller tasks " << busy.total
            << ", longest controller task " << busy.longest;
  ASSERT_EQ(s.observed->commits.size(), 1u);
  EXPECT_EQ(s.observed->commits.front().specifics().bookmark().guid(),
            link->uuid().AsLowercaseString());
  EXPECT_TRUE(sync_test_entry(s.engine, "item", shared.c_str(),
                              R"({"title":"only one"})"));
}

INSTANTIATE_TEST_SUITE_P(Measure, BookmarkScale, testing::Values(5000, 10000));

}  // namespace
}  // namespace tangent::sync_test
