// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/space_recorder.h"

#include "base/files/important_file_writer.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/path_service.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/test/test_bookmark_client.h"
#include "components/sync/base/client_tag_hash.h"
#include "tangent/browser/sync/sync_catalog_test.h"
#include "ui/base/resource/resource_bundle.h"

namespace tangent::sync_test {
namespace {

using workspace::ProfileKey;
using workspace::SpaceId;
using workspace::SpaceSeed;
using workspace::Status;
using workspace::WorkspaceState;
using Edit = workspace::CatalogEdit;
using Done = SpaceRecorder::Done;

class SpaceSync : public CatalogTest, public SpaceRecorder::Host {
 public:
  SpaceSync() : CatalogTest("space", SpaceRecorder::kStore) {}

 protected:
  void Open() override {
    registry = SpaceRegistry::CreateForTesting(
        File(), base::BindLambdaForTesting([&](const base::FilePath& path,
                                               std::string_view bytes) {
          return !(fail && path == File()) &&
                 base::ImportantFileWriter::WriteFileAtomically(path, bytes);
        }));
    auto loaded = registry->TakeLoadedCatalogForHydration();
    ASSERT_NE(loaded.outcome,
              SpaceRegistry::LoadOutcome::kAuthorityUnestablished);
    auto fresh = std::make_unique<WorkspaceState>();
    std::vector<SpaceSeed> rows;
    for (const auto& space : loaded.spaces)
      rows.push_back({SpaceId(SpaceRegistry::IdToString(space.id)),
                      space.profile_key.runtime_key(), space.name, space.icon,
                      space.theme_colors, space.theme_grain,
                      space.theme_appearance, space.theme_translucency});
    ASSERT_EQ(fresh->InitializeCatalog(std::move(rows)), Status::kOk);
    state = std::move(fresh);
    recorder = std::make_unique<SpaceRecorder>(*registry, *this);
    recorder->SetSignedIn(base::BindRepeating([] { return true; }));
    ASSERT_FALSE(recorder->change_processor()->GetError());
    recorder->Resume();
  }
  void Close() override {
    recorder.reset();
    registry.reset();
    answer.Reset();
    finish.Reset();
    install.Reset();
  }
  std::unique_ptr<WorkspaceState> Candidate() {
    auto next = std::make_unique<WorkspaceState>();
    auto snapshot = workspace::ProjectDurableCatalogSnapshot(state->Snapshot());
    EXPECT_EQ(next->InitializeCatalog(std::move(snapshot.contents.spaces)),
              Status::kOk);
    return next;
  }
  bool Commit(std::unique_ptr<WorkspaceState> candidate, Edit edit) {
    auto snapshot =
        workspace::ProjectDurableCatalogSnapshot(candidate->Snapshot());
    std::string error;
    if (!registry->PersistSnapshotNow(snapshot, &error, &edit))
      return false;
    state = std::move(candidate);
    registry->ProjectSnapshot(snapshot);
    return true;
  }
  base::FilePath File() override {
    return root.AppendASCII("TangentSpaces.json");
  }
  base::DictValue Disk() override {
    auto file = ReadFile();
    auto* sync = file.FindDict("sync");
    EXPECT_TRUE(sync);
    return sync ? sync->Clone() : base::DictValue();
  }
  CatalogRecorder& Recorder() override { return *recorder; }
  void Put(std::string id, std::string name) override {
    auto next = Candidate();
    SpaceId key(id);
    bool add = !state->FindSpace(key);
    ASSERT_EQ(add ? next->CreateDetachedSpace({key,
                                               ProfileKey(kProfile),
                                               name,
                                               "phosphor:house",
                                               {"#123456"},
                                               .25,
                                               1,
                                               .5},
                                              true)
                  : next->RenameSpace(key, name),
              Status::kOk);
    ASSERT_TRUE(
        Commit(std::move(next), {add ? Edit::kCreate : Edit::kUpdate, key}));
  }
  void Erase(std::string id) override {
    auto next = Candidate();
    ASSERT_EQ(next->RemoveSpace(SpaceId(id)), Status::kOk);
    ASSERT_TRUE(Commit(std::move(next), {Edit::kRemove, SpaceId(id)}));
  }
  void Move(std::string title, size_t to) {
    SpaceId key(LocalId(title));
    auto next = Candidate();
    ASSERT_EQ(next->ReorderSpace(key, to), Status::kOk);
    ASSERT_TRUE(Commit(std::move(next), {Edit::kMove, key}));
  }
  std::vector<std::string> Titles() override {
    std::vector<std::string> names;
    for (const auto& row : state->Snapshot().spaces)
      names.push_back(row.name);
    return names;
  }
  std::string LocalId(std::string title) override {
    for (const auto& row : state->Snapshot().spaces)
      if (row.name == title)
        return row.id.value();
    return {};
  }
  std::string RemoteValue(std::string name) override {
    return "{\"title\":\"" + name + "\",\"order\":\"e\",\"profile\":\"" +
           remote_profile +
           R"(","icon":"phosphor:star","theme":{"colors":["#112233"],"grain":30,"appearance":"dark","translucency":45}})";
  }
  workspace::WorkspaceSnapshot Current() const override {
    auto snapshot = state->Snapshot();
    for (const auto& [window, key] : windows) {
      workspace::ViewportRecord view;
      view.id = workspace::ViewportId(window);
      view.committed_space_id = SpaceId(key);
      snapshot.viewports.push_back(std::move(view));
    }
    if (private_space) {
      workspace::SpaceRecord row;
      row.id = SpaceId(kThree);
      row.profile_key = ProfileKey(kSecond);
      row.lifetime = workspace::SpaceLifetime::kEphemeral;
      snapshot.spaces.push_back(std::move(row));
    }
    return snapshot;
  }
  bool Ready(const std::string& id) const override { return id != blocked; }
  std::optional<std::string> ReplacementFor(
      const std::string& id) const override {
    return id == blocked ? survivor : std::nullopt;
  }
  std::optional<uint32_t> Tabs(const std::string&) const override {
    return tabs;
  }
  bool Ask(std::string title, uint32_t count, Done callback) override {
    EXPECT_EQ(title, "Work");
    EXPECT_EQ(count, 2u);
    EXPECT_FALSE(answer);
    ++questions;
    answer = std::move(callback);
    return true;
  }
  void Install(SpaceSeed seed,
               std::optional<SpaceId> before,
               uint64_t request,
               Done done) override {
    if (hold_install) {
      ASSERT_FALSE(install);
      install = base::BindOnce(&SpaceSync::Install, base::Unretained(this),
                               std::move(seed), std::move(before), request,
                               std::move(done));
      return;
    }
    auto next = Candidate();
    auto id = seed.id;
    const bool missing = before && !state->FindSpace(*before);
    auto status = next->InstallSpace(std::move(seed), before);
    EXPECT_EQ(status, missing ? Status::kInvalidArgument : Status::kOk);
    bool ok = status == Status::kOk &&
              Commit(std::move(next), {Edit::kInstall, id, request});
    if (ok)
      ++installed;
    std::move(done).Run(ok);
  }
  void Rebind(std::string id,
              std::string profile,
              uint64_t request,
              Done done) override {
    auto next = Candidate();
    ASSERT_EQ(next->CommitRebindSpaceProfile(SpaceId(id), ProfileKey(profile),
                                             std::nullopt, {}, {}),
              Status::kOk);
    ++rebound;
    if (fail_rebind)
      return std::move(done).Run(false);
    std::move(done).Run(
        Commit(std::move(next), {Edit::kRebind, SpaceId(id), request}));
  }
  void Remove(std::string id, uint64_t request, Done done) override {
    auto remove =
        base::BindOnce(&SpaceSync::FinishRemoval, base::Unretained(this), id,
                       request, std::move(done));
    if (hold)
      finish = std::move(remove);
    else
      std::move(remove).Run();
  }
  void FinishRemoval(std::string id, uint64_t request, Done done) {
    auto next = Candidate();
    bool ok = next->RemoveSpace(SpaceId(id)) == Status::kOk &&
              Commit(std::move(next), {Edit::kRemove, SpaceId(id), request});
    if (ok)
      ++removed;
    std::move(done).Run(ok);
  }
  void Select(std::string window, std::string id) override {
    windows.at(window) = id;
  }
  void BeginDelete() {
    Put(kOne, "Home");
    Put(kTwo, "Work");
    Put(kThree, "Family");
    windows = {{"a", kTwo}, {"b", kTwo}, {"c", kThree}};
    Sync();
    trace->commits.clear();
    Remote(Shared("Work"), "");
    Wait();
  }
  std::string Order(const std::string& id) {
    auto file = ReadFile();
    const auto* rows = file.FindList("spaces");
    if (rows) {
      for (const auto& item : *rows) {
        const auto& row = item.GetDict();
        const auto* key = row.FindString("id");
        const auto* order = row.FindString("order");
        if (key && *key == id && order)
          return *order;
      }
    }
    ADD_FAILURE() << "Missing order for " << id;
    return {};
  }
  void Concurrent(bool same) {
    Put(kOne, "Home");
    Put(kTwo, "Work");
    Put(kThree, "Family");
    Sync();
    Switch();
    Sync();
    Stop();
    Move("Home", 2);
    Switch();
    const char* title = same ? "Home" : "Family";
    auto previous = Order(LocalId(title));
    Move(title, same ? 1 : 0);
    auto moved = Order(LocalId(title));
    EXPECT_NE(previous, moved);
    Sync();
    ASSERT_EQ(trace->commits.size(), 1u);
    EXPECT_EQ(trace->commits.front().specifics().preference().name(),
              Key(LocalId(title)));
    auto outgoing = base::JSONReader::ReadDict(
        trace->commits.front().specifics().preference().value(),
        base::JSON_PARSE_RFC);
    ASSERT_TRUE(outgoing && outgoing->FindString("order"));
    EXPECT_EQ(*outgoing->FindString("order"), moved);
    Switch();
    Sync();
    ASSERT_EQ(trace->commits.size(), 1u);
    EXPECT_EQ(trace->commits.front().specifics().preference().name(),
              Key(LocalId("Home")));
    auto result = Titles();
    EXPECT_EQ(result.size(), 3u);
    if (!same)
      EXPECT_EQ(result, (std::vector<std::string>{"Family", "Work", "Home"}));
    Switch();
    Sync();
    EXPECT_TRUE(trace->commits.empty());
    EXPECT_EQ(Titles(), result);
  }

  std::unique_ptr<bookmarks::BookmarkModel> model_;
  const bookmarks::BookmarkModel* Bookmarks(const std::string&) const override {
    return model_.get();
  }
  std::unique_ptr<WorkspaceState> state;
  std::unique_ptr<SpaceRegistry> registry;
  std::unique_ptr<SpaceRecorder> recorder;
  Done answer;
  base::OnceClosure finish, install;
  bool fail_rebind = false;
  bool hold_install = false;
  bool fail = false, hold = false, private_space = false;
  std::string blocked, remote_profile = kProfile;
  std::optional<std::string> survivor;
  std::optional<uint32_t> tabs = 0;
  std::map<std::string, std::string> windows;
  int questions = 0, removed = 0, installed = 0, rebound = 0;
};

TEST_F(SpaceSync, DeletedFolderAndItsLinksSurviveUntilTheirDistinctReceipts) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  Stop();
  ui::ResourceBundle::InitSharedInstanceWithPakPath(
      base::PathService::CheckedGet(base::DIR_EXE)
          .AppendASCII("components_tests_resources.pak"));
  base::ScopedClosureRunner cleanup(
      base::BindOnce(&ui::ResourceBundle::CleanupSharedInstance));
  model_ = bookmarks::TestBookmarkClient::CreateModel();
  auto* folder = model_->AddFolder(model_->other_node(), 0, u"Work");
  auto* link = model_->AddURL(folder, 0, u"A", GURL("https://a.example/"));
  auto* outside = model_->AddFolder(model_->other_node(), 1, u"Other");
  const auto id = folder->uuid().AsLowercaseString();
  const auto hash = syncer::ClientTagHash::FromUnhashed(
                        syncer::PREFERENCES, std::string("space\n") + kTwo)
                        .value();
  auto next = Candidate();
  ASSERT_EQ(next->RemoveSpace(SpaceId(kTwo)), Status::kOk);
  ASSERT_TRUE(
      Commit(std::move(next), {Edit::kRemove, SpaceId(kTwo), 0, kProfile, id}));
  Restart();
  EXPECT_EQ(
      recorder->DeletedLinks(hash),
      (std::vector<std::string>{kProfile, link->uuid().AsLowercaseString()}));
  Sync();
  EXPECT_TRUE(recorder->DeletedLinks(hash).empty());
  auto metadata = Disk();
  const auto* move =
      metadata.FindDictByDottedPath(std::string("folder_moves.") + kTwo);
  ASSERT_TRUE(move && move->FindBool("deleted").value_or(false));
  const auto* source =
      move->FindStringByDottedPath(std::string("sources.") + kProfile);
  ASSERT_TRUE(source);
  EXPECT_EQ(*source, id);
  EXPECT_EQ(outside->parent(), model_->other_node());
}

TEST_F(SpaceSync, BrokenProgressCannotAuthorizeDeletion) {
  hold = true;
  BeginDelete();
  ASSERT_TRUE(finish);
  hold = false;
  CorruptMarker("sync");
  EXPECT_EQ(removed, 0);
}

TEST_F(SpaceSync, SameFileOrNeither) {
  Put(kOne, "Home");
  Sync();
  Stop();
  Put(kOne, "Edited");
  auto before = ReadFile();
  auto entry = Entry(kOne);
  EXPECT_EQ(entry.sequence_number(), entry.acked_sequence_number() + 1);
  auto* rows = before.FindList("spaces");
  ASSERT_TRUE(rows && rows->size() == 1);
  auto& row = rows->front().GetDict();
  ASSERT_TRUE(row.FindString("name") && row.FindString("order"));
  EXPECT_EQ(*row.FindString("name"), "Edited");
  fail = true;
  auto next = Candidate();
  ASSERT_EQ(next->RenameSpace(SpaceId(kOne), "Lost"), Status::kOk);
  EXPECT_FALSE(Commit(std::move(next), {Edit::kUpdate, SpaceId(kOne)}));
  EXPECT_TRUE(recorder->change_processor()->GetError());
  EXPECT_EQ(ReadFile(), before);
  std::string backup;
  ASSERT_TRUE(base::ReadFileToString(File().AddExtensionASCII("bak"), &backup));
  auto recovered = base::JSONReader::ReadDict(backup, base::JSON_PARSE_RFC);
  ASSERT_TRUE(recovered);
  EXPECT_EQ(*recovered, before);
  fail = false;
  Restart();
  Sync();
  EXPECT_EQ(Titles(), std::vector<std::string>{"Edited"});
  EXPECT_FALSE(Shared("Edited").empty());
}

TEST_F(SpaceSync, LegacyOrder) {
  Put(kTwo, "Work");
  Put(kOne, "Home");
  Close();
  auto old = ReadFile();
  old.Remove("sync");
  for (auto& row : *old.FindList("spaces"))
    ASSERT_TRUE(row.GetDict().Remove("order"));
  ASSERT_TRUE(base::WriteFile(File(), *base::WriteJson(old)));
  Open();
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Work", "Home"}));
  auto file = ReadFile();
  for (auto& row : *file.FindList("spaces"))
    EXPECT_TRUE(row.GetDict().FindString("order"));
  Sync();
  Switch();
  Sync();
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Work", "Home"}));
}

TEST_F(SpaceSync, PrivateSpaceNeverRecorded) {
  Put(kOne, "Home");
  private_space = true;
  Sync();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_EQ(sync_test_count(account.get(), kind), 1u);
  EXPECT_FALSE(recorder->References(kSecond));
  EXPECT_TRUE(recorder->References(kProfile));
}

TEST_F(SpaceSync, WaitForProfileAndUseLatest) {
  Put(kOne, "Home");
  Sync();
  blocked = remote_profile = kSecond;
  Remote(kThree, "Work");
  Wait();
  EXPECT_TRUE(recorder->References(kSecond));
  EXPECT_EQ(installed, 0);
  EXPECT_TRUE(recorder->IsMoving());
  Restart();
  EXPECT_TRUE(recorder->IsMoving());
  Sync();
  Remote(kThree, "Update");
  Wait();
  EXPECT_EQ(installed, 0);
  blocked.clear();
  recorder->Resume();
  EXPECT_EQ(installed, 1);
  ASSERT_FALSE(LocalId("Update").empty());
  auto* row = state->FindSpace(SpaceId(LocalId("Update")));
  ASSERT_TRUE(row);
  EXPECT_EQ(row->profile_key, ProfileKey(kSecond));
  EXPECT_EQ(row->icon, "phosphor:star");
  EXPECT_EQ(row->theme_colors, std::vector<std::string>{"#112233"});
  EXPECT_EQ(row->theme_appearance, 0);
  EXPECT_DOUBLE_EQ(row->theme_grain, .3);
  EXPECT_DOUBLE_EQ(row->theme_translucency, .45);
  EXPECT_FALSE(recorder->IsMoving());
  remote_profile = kProfile;
  hold_install = true;
  Remote(kThree, "Rebound");
  Wait();
  ASSERT_TRUE(install);
  EXPECT_TRUE(recorder->IsMoving());
  int wakes = 0;
  auto subscription = recorder->OnMovesFinished(base::BindLambdaForTesting([&] {
    EXPECT_FALSE(LocalId("Rebound").empty());
    ++wakes;
  }));
  hold_install = false;
  std::move(install).Run();
  EXPECT_FALSE(recorder->IsMoving());
  EXPECT_GT(wakes, 0);
  EXPECT_EQ(rebound, 1);
  EXPECT_FALSE(recorder->References(kSecond));
  EXPECT_FALSE(LocalId("Rebound").empty());
  EXPECT_TRUE(trace->commits.empty());
}

TEST_F(SpaceSync, RejectedRebindStaysPendingUntilResume) {
  Put(kOne, "Home");
  Sync();
  fail_rebind = true;
  remote_profile = kSecond;
  Remote(Shared("Home"), "Work");
  Wait();
  ASSERT_GT(rebound, 0);
  EXPECT_TRUE(recorder->IsMoving());
  EXPECT_EQ(state->FindSpace(SpaceId(kOne))->profile_key, ProfileKey(kProfile));
  const int attempts = rebound;
  fail_rebind = false;
  recorder->Resume();
  EXPECT_GT(rebound, attempts);
  tasks.RunUntilIdle();  // The final install follows the rebind on a task.
  EXPECT_FALSE(recorder->IsMoving());
  EXPECT_EQ(state->FindSpace(SpaceId(kOne))->profile_key, ProfileKey(kSecond));
  EXPECT_EQ(LocalId("Work"), kOne);
}

TEST_F(SpaceSync, DisappearedBeforeCreation) {
  Put(kOne, "Home");
  Sync();
  blocked = remote_profile = kSecond;
  Remote(kThree, "Work");
  Wait();
  ASSERT_TRUE(recorder->References(kSecond));
  Remote(kThree, "");
  Wait();
  blocked.clear();
  Restart();
  Sync();
  EXPECT_FALSE(recorder->References(kSecond));
  EXPECT_EQ(installed, 0);
  EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
}

TEST_F(SpaceSync, LocalProfileDeletionRedirectsAnArrivalAndRecordsIt) {
  Put(kOne, "Home");
  Sync();
  trace->commits.clear();
  blocked = remote_profile = kSecond;
  Remote(kThree, "Work");
  Wait();
  EXPECT_TRUE(LocalId("Work").empty());
  EXPECT_TRUE(trace->commits.empty());
  Stop();
  survivor = kProfile;
  recorder->Resume();
  ASSERT_EQ(installed, 1);
  auto work = LocalId("Work");
  EXPECT_EQ(state->FindSpace(SpaceId(work))->profile_key, ProfileKey(kProfile));
  EXPECT_TRUE(recorder->change_processor()->IsEntityUnsynced(Key(work)));
  Restart();
  Sync();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_EQ(trace->commits.front().specifics().preference().name(), Key(work));
  EXPECT_TRUE(sync_test_entry(
      account.get(), kind, kThree,
      R"({"title":"Work","profile":"10000000-0000-4000-8000-000000000001"})"));
  EXPECT_EQ(LocalId("Home"), kOne);
}

TEST_F(SpaceSync, ProfileDeletedWhileWaiting) {
  Put(kOne, "Home");
  Sync();
  blocked = remote_profile = kSecond;
  Remote(kThree, "Work");
  Wait();
  ASSERT_TRUE(recorder->References(kSecond));
  EXPECT_EQ(installed, 0);
  Stop();
  sync_test_change(account.get(), "profile", kSecond, nullptr);
  sync_test_flush(account.get());
  ASSERT_TRUE(sync_test_entry(account.get(), "profile", kSecond, nullptr));
  // The next pull resolves the space to the first remaining profile.
  Sync();
  EXPECT_FALSE(recorder->References(kSecond));
  EXPECT_EQ(installed, 1);
  auto* row = state->FindSpace(SpaceId(LocalId("Work")));
  ASSERT_TRUE(row);
  EXPECT_EQ(row->profile_key, ProfileKey(kProfile));
  EXPECT_TRUE(trace->commits.empty());
}

TEST_F(SpaceSync, QueuedInstallAfterLocalMove) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  ASSERT_LT(Order(kTwo), "e");
  hold_install = true;
  Remote(kThree, "Family");
  Wait();
  ASSERT_TRUE(install);
  Stop();
  Move("Home", 1);
  const auto moved = Order(kOne);
  ASSERT_GT(moved, "e");
  hold_install = false;
  std::move(install).Run();
  tasks.RunUntilIdle();
  ASSERT_FALSE(recorder->change_processor()->GetError());
  EXPECT_EQ(installed, 1);
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Work", "Family", "Home"}));
  EXPECT_EQ(Order(kOne), moved);
  Restart();
  Sync();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_EQ(trace->commits.front().specifics().preference().name(), Key(kOne));
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Work", "Family", "Home"}));
}

TEST_F(SpaceSync, QueuedInstallAfterAnchorRemoval) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  hold_install = true;
  sync_test_change(
      account.get(), kind, kThree,
      R"({"title":"Family","order":"a","profile":"10000000-0000-4000-8000-000000000001"})");
  Wait();
  ASSERT_TRUE(install);
  Stop();
  Erase(kTwo);
  hold_install = false;
  std::move(install).Run();
  tasks.RunUntilIdle();
  ASSERT_FALSE(recorder->change_processor()->GetError());
  EXPECT_EQ(installed, 1);
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Home", "Family"}));
  Restart();
  Sync();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_TRUE(trace->commits.front().deleted());
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Home", "Family"}));
}

TEST_F(SpaceSync, MatchingSpaceOnJoinReleasesBookmarks) {
  Put(kOne, "Home");
  Sync();
  const auto shared = Shared("Home");
  Switch();
  Put(kTwo, "Home");
  ASSERT_TRUE(recorder->IsMoving());
  bool resumed = false;
  auto subscription = recorder->OnMovesFinished(base::BindLambdaForTesting([&] {
    EXPECT_FALSE(recorder->IsMoving());
    resumed = true;
  }));
  Sync();
  EXPECT_TRUE(resumed);
  EXPECT_FALSE(recorder->IsMoving());
  EXPECT_EQ(Shared("Home"), shared);
  EXPECT_EQ(LocalId("Home"), kTwo);
  EXPECT_EQ(sync_test_count(account.get(), kind), 1u);
}

TEST_F(SpaceSync, OnlyLastMoveWakesEverySubscriber) {
  EXPECT_TRUE(recorder->IsMoving());
  Put(kOne, "Home");
  Sync();
  ASSERT_FALSE(recorder->IsMoving());
  bool first = false, second = false;
  auto a = recorder->OnMovesFinished(base::BindLambdaForTesting([&] {
    EXPECT_FALSE(recorder->IsMoving());
    first = true;
  }));
  auto b = recorder->OnMovesFinished(base::BindLambdaForTesting([&] {
    EXPECT_FALSE(recorder->IsMoving());
    second = true;
  }));
  auto one = registry->BeginSpaceMove();
  auto two = registry->BeginSpaceMove();
  EXPECT_TRUE(recorder->IsMoving());
  one.RunAndReset();
  EXPECT_TRUE(recorder->IsMoving());
  EXPECT_FALSE(first || second);
  two.RunAndReset();
  EXPECT_TRUE(first && second);
  b = {};
  first = second = false;
  Put(kOne, "Renamed");
  EXPECT_TRUE(recorder->IsMoving());
  Wait();
  EXPECT_TRUE(first);
  EXPECT_FALSE(second);
  EXPECT_FALSE(recorder->IsMoving());
}

TEST_F(SpaceSync, NewBindingOutlivesOlderConfirmationAndRestart) {
  Put(kOne, "Home");
  Sync();
  int wakes = 0;
  auto subscription =
      recorder->OnMovesFinished(base::BindLambdaForTesting([&] { ++wakes; }));
  Rebind(kOne, kSecond, 0, base::BindOnce([](bool ok) { EXPECT_TRUE(ok); }));
  EXPECT_TRUE(recorder->IsMoving());
  Pause(Cut::kBeforeConfirmation);
  Rebind(kOne, kProfile, 0, base::BindOnce([](bool ok) { EXPECT_TRUE(ok); }));
  std::move(trace->paused).Run();
  Pause(Cut::kBeforeCommit);
  EXPECT_TRUE(recorder->IsMoving());
  EXPECT_EQ(wakes, 0);
  Restart();
  EXPECT_TRUE(recorder->IsMoving());
  Start();
  Pause(Cut::kBeforeConfirmation);
  Put(kOne, "Renamed");
  std::move(trace->paused).Run();
  Pause(Cut::kBeforeCommit);
  EXPECT_TRUE(recorder->IsMoving());
  EXPECT_TRUE(recorder->change_processor()->IsEntityUnsynced(Key(kOne)));
  std::move(trace->paused).Run();
  Wait();
  EXPECT_FALSE(recorder->IsMoving());
  EXPECT_TRUE(recorder->References(kProfile));
  EXPECT_FALSE(recorder->References(kSecond));
}

TEST_F(SpaceSync, LocalThemeIconAndRebind) {
  Put(kOne, "Home");
  Sync();
  auto shared = Shared("Home");
  trace->commits.clear();
  auto id = SpaceId(kOne);
  auto icon = Candidate();
  ASSERT_EQ(icon->SetSpaceIcon(id, "phosphor:star"), Status::kOk);
  ASSERT_TRUE(Commit(std::move(icon), {Edit::kUpdate, id}));
  Wait();
  EXPECT_TRUE(sync_test_entry(account.get(), kind, shared.c_str(),
                              R"({"icon":"phosphor:star"})"));
  auto theme = Candidate();
  ASSERT_EQ(theme->SetSpaceTheme(id, {"#123abc", "#ffffff"}, .33, 0, .12),
            Status::kOk);
  ASSERT_TRUE(Commit(std::move(theme), {Edit::kUpdate, id}));
  Wait();
  EXPECT_TRUE(sync_test_entry(
      account.get(), kind, shared.c_str(),
      R"({"theme":{"colors":["#123abc","#ffffff"],"grain":33,"appearance":"dark","translucency":12}})"));
  auto rebound_space = Candidate();
  ASSERT_EQ(rebound_space->CommitRebindSpaceProfile(id, ProfileKey(kSecond),
                                                    std::nullopt, {}, {}),
            Status::kOk);
  ASSERT_TRUE(Commit(std::move(rebound_space), {Edit::kRebind, id}));
  Wait();
  EXPECT_TRUE(
      sync_test_entry(account.get(), kind, shared.c_str(),
                      R"({"profile":"10000000-0000-4000-8000-000000000002"})"));
  EXPECT_EQ(trace->commits.size(), 3u);
  EXPECT_EQ(Entry(kOne).sequence_number(), 4);
  Restart();
  Sync();
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_FALSE(recorder->References(kProfile));
  EXPECT_TRUE(recorder->References(kSecond));
}

TEST_F(SpaceSync, OlderPeerLeavesAppearanceAndPosition) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  trace->commits.clear();
  const auto id = Shared("Work");
  sync_test_change(
      account.get(), kind, id.c_str(),
      R"({"title":"","profile":"10000000-0000-4000-8000-000000000001"})");
  Wait();
  ASSERT_EQ(Titles(), (std::vector<std::string>{"Home", ""}));
  auto* row = state->FindSpace(SpaceId(kTwo));
  ASSERT_TRUE(row);
  EXPECT_EQ(row->theme_colors, std::vector<std::string>{"#123456"});
  EXPECT_DOUBLE_EQ(row->theme_grain, .25);
  EXPECT_DOUBLE_EQ(row->theme_translucency, .5);
  EXPECT_EQ(row->theme_appearance, 1);
  EXPECT_TRUE(trace->commits.empty());
}

TEST_F(SpaceSync, NotNowUntilTabsClose) {
  tabs = 2;
  BeginDelete();
  ASSERT_TRUE(answer);
  EXPECT_FALSE(recorder->IsMoving());
  std::move(answer).Run(false);
  Put(kTwo, "Later");
  EXPECT_EQ(LocalId("Later"), kTwo);
  EXPECT_FALSE(recorder->IsMoving());
  tasks.RunUntilIdle();
  recorder->Resume();
  EXPECT_EQ(questions, 1);
  ASSERT_TRUE(recorder->PendingDeletion(kTwo));
  EXPECT_EQ(removed, 0);
  tabs = 0;
  recorder->Resume();
  EXPECT_EQ(removed, 1);
  EXPECT_EQ(questions, 1);
  EXPECT_FALSE(recorder->PendingDeletion(kTwo));
  EXPECT_EQ(windows.at("a"), kOne);
  EXPECT_EQ(windows.at("b"), kOne);
  EXPECT_EQ(windows.at("c"), kThree);
  EXPECT_TRUE(LocalId("Later").empty());
  EXPECT_TRUE(trace->commits.empty());
  Restart();
  Sync();
  EXPECT_EQ(sync_test_count(account.get(), kind), 2u);
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Home", "Family"}));
}

class SpaceDeletion : public SpaceSync,
                      public testing::WithParamInterface<int> {};
TEST_P(SpaceDeletion, Restart) {
  const int stage = GetParam();
  if (!stage)
    tabs.reset();
  else
    tabs = 2;
  hold = stage == 3;
  BeginDelete();
  if (stage >= 2) {
    ASSERT_TRUE(answer);
    std::move(answer).Run(stage != 2);
    tasks.RunUntilIdle();
  }
  EXPECT_EQ(removed, stage == 4);
  EXPECT_EQ(bool(finish), stage == 3);
  EXPECT_EQ(recorder->PendingDeletion(kTwo), stage != 4);
  hold = false;
  tabs = 2;
  Restart();
  if (stage != 4) {
    ASSERT_TRUE(answer);
    std::move(answer).Run(true);
    tasks.RunUntilIdle();
  }
  Sync();
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_EQ(removed, 1);
  EXPECT_EQ(windows.at("a"), kOne);
  EXPECT_EQ(windows.at("b"), kOne);
  EXPECT_EQ(windows.at("c"), kThree);
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Home", "Family"}));
  EXPECT_FALSE(recorder->PendingDeletion(kTwo));
}
INSTANTIATE_TEST_SUITE_P(Crash, SpaceDeletion, testing::Range(0, 5));

TEST_F(SpaceSync, SignOutInvalidatesClose) {
  hold = true;
  BeginDelete();
  ASSERT_TRUE(finish);
  Stop();
  recorder->SignOut();
  std::move(finish).Run();
  EXPECT_EQ(removed, 0);
  EXPECT_FALSE(recorder->PendingDeletion(kTwo));
  Restart();
  EXPECT_EQ(LocalId("Work"), kTwo);
}

TEST_F(SpaceSync, TabsOpenedDuringClose) {
  hold = true;
  BeginDelete();
  ASSERT_TRUE(finish);
  tabs = 2;
  std::move(finish).Run();
  EXPECT_EQ(removed, 0);
  EXPECT_TRUE(recorder->PendingDeletion(kTwo));
  recorder->Resume();
  EXPECT_TRUE(answer);
}
TEST_F(SpaceSync, DifferentMoves) {
  Concurrent(false);
}
TEST_F(SpaceSync, SameMove) {
  Concurrent(true);
}
// Delivery through the real processor, Rust bridge and two devices.
class SpaceCut : public SpaceSync, public testing::WithParamInterface<Cut> {};
TEST_P(SpaceCut, Join) {
  Interrupt(Op::kJoin, GetParam());
}
TEST_P(SpaceCut, Add) {
  Interrupt(Op::kAdd, GetParam());
}
TEST_P(SpaceCut, Change) {
  Interrupt(Op::kChange, GetParam());
}
TEST_P(SpaceCut, Erase) {
  Interrupt(Op::kErase, GetParam());
}
INSTANTIATE_TEST_SUITE_P(Crash, SpaceCut, testing::ValuesIn(kCuts));
TEST_F(SpaceSync, Offline) {
  Offline();
}
TEST_F(SpaceSync, EditConflict) {
  Conflict(false);
}
TEST_F(SpaceSync, DeleteConflict) {
  Conflict(true);
}
TEST_F(SpaceSync, LostCreation) {
  LostCreation();
}
TEST_F(SpaceSync, Late) {
  Late();
}
TEST_F(SpaceSync, Retry) {
  Retry();
}
TEST_F(SpaceSync, LostFile) {
  Loss(false);
}
TEST_F(SpaceSync, DamagedFile) {
  Loss(true);
}
TEST_F(SpaceSync, EmptyAccount) {
  EmptyAccount();
}
TEST_F(SpaceSync, Incoming) {
  Incoming();
}
TEST_F(SpaceSync, DeletedBeforeEdit) {
  DeletedBeforeEdit();
}
TEST_F(SpaceSync, FirstDropsUnsentDeletion) {
  FirstDropsUnsentDeletion();
}
TEST_F(SpaceSync, RejectPartialBatch) {
  RejectPartialBatch();
}
TEST_F(SpaceSync, LastSurvives) {
  Put(kOne, "Home");
  Sync();
  const auto old = Shared("Home");
  trace->commits.clear();
  Remote(old, "");
  Wait();
  EXPECT_EQ(LocalId("Home"), kOne);
  EXPECT_FALSE(Recorder().PendingDeletion(kOne));
  Restart();
  Sync();
  EXPECT_EQ(sync_test_count(account.get(), kind), 1u);
  EXPECT_NE(Shared("Home"), old);
  EXPECT_TRUE(sync_test_entry(account.get(), kind, old.c_str(), nullptr));
  EXPECT_EQ(LocalId("Home"), kOne);
}
TEST_F(SpaceSync, StopDuringLoad) {
  StopWhileLoading();
}
TEST_F(SpaceSync, BeforeIncomingDeletion) {
  IncomingDeletion(true);
}
TEST_F(SpaceSync, AfterIncomingDeletion) {
  IncomingDeletion(false);
}
TEST_F(SpaceSync, FailedController) {
  Put(kOne, "Home");
  Sync();
  control->ReportBridgeErrorForTest();
  Wait(Result::kFailed);
  EXPECT_FALSE(connection->IsSettled());
  EXPECT_TRUE(recorder->IsMoving());
  Restart();
  Sync();
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_EQ(LocalId("Home"), kOne);
}
}  // namespace
}  // namespace tangent::sync_test
