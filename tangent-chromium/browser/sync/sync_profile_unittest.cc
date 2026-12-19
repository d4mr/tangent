// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/profile_recorder.h"

#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/thread_pool.h"
#include "chrome/browser/profiles/delete_profile_helper.h"
#include "chrome/browser/profiles/nuke_profile_directory_utils.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_init_params.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/signin/signin_util.h"
#include "chrome/common/pref_names.h"
#include "chrome/grit/branded_strings.h"
#include "chrome/grit/generated_resources.h"
#include "chrome/test/base/testing_browser_process.h"
#include "chrome/test/base/testing_profile_manager.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/test/test_bookmark_client.h"
#include "components/os_crypt/async/browser/test_utils.h"
#include "components/password_manager/core/browser/password_store/login_database.h"
#include "components/password_manager/core/browser/password_store/login_database_async_helper.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/pref_service_factory.h"
#include "components/sync/base/client_tag_hash.h"
#include "components/sync/model/metadata_batch.h"
#include "tangent/browser/sync/sync_catalog_test.h"
#include "tangent/browser/sync/sync_profile_test_process.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "ui/base/resource/resource_bundle.h"

namespace tangent::sync_test {
namespace {
extern "C" bool sync_test_profile_joined(const Account*, const char*);
extern "C" bool sync_test_profile_password(const Account*,
                                           const char*,
                                           const char*);
extern "C" bool sync_test_lost_password(const Account*,
                                        const char*,
                                        const char*);

TEST(ProfileRemoval, ChromiumCancelsBeforeMarking) {
  ProfileTestProcess process;
  content::BrowserTaskEnvironment tasks;
  TestingProfileManager profiles(TestingBrowserProcess::GetGlobal());
  ASSERT_TRUE(profiles.SetUp());
  Profile* home = profiles.CreateTestingProfile(kOne);
  Profile* work = profiles.CreateTestingProfile(kTwo);
  ASSERT_TRUE(home && work);
  auto* manager = profiles.profile_manager();
  manager->SetProfileAsLastUsed(home);
  const auto path = work->GetPath();
  bool checked = false;
  manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
      path, base::DoNothing(), ProfileMetrics::DELETE_PROFILE_USER_MANAGER,
      base::BindLambdaForTesting([&] {
        checked = true;
        EXPECT_FALSE(IsProfileDirectoryMarkedForDeletion(path));
        EXPECT_FALSE(ScheduleProfileDirectoryForDeletion(path));
        return false;
      }));
  tasks.RunUntilIdle();
  EXPECT_TRUE(checked);
  EXPECT_FALSE(IsProfileDirectoryMarkedForDeletion(path));
  EXPECT_EQ(manager->GetProfileByPath(path), work);
  EXPECT_EQ(manager->GetProfileByPath(home->GetPath()), home);
  ASSERT_TRUE(ScheduleProfileDirectoryForDeletion(path));
  CancelProfileDeletion(path);
}

class ProfileSync : public CatalogTest, public ProfileRecorder::Host {
 public:
  ProfileSync() : CatalogTest("profile", ProfileRecorder::kStore) {}

 protected:
  void SetUp() override {
    ui::ResourceBundle::InitSharedInstanceWithPakPath(
        base::PathService::CheckedGet(base::DIR_EXE)
            .AppendASCII("components_tests_resources.pak"));
    auto& bundle = ui::ResourceBundle::GetSharedInstance();
    bundle.OverrideLocaleStringResource(
        IDS_PROFILE_MENU_PLACEHOLDER_PROFILE_NAME, u"Your browser");
    bundle.OverrideLocaleStringResource(IDS_NEW_NUMBERED_PROFILE_NAME,
                                        u"Person $1");
    CatalogTest::SetUp();
  }
  void TearDown() override {
    CatalogTest::TearDown();
    ui::ResourceBundle::CleanupSharedInstance();
  }
  int profile_reads = 0;
  void Open() override {
    auto registry = base::MakeRefCounted<PrefRegistrySimple>();
    ProfileAttributesStorage::RegisterPrefs(registry.get());
    ProfileRecorder::RegisterPrefs(*registry);
    registry->RegisterListPref(prefs::kProfilesDeleted);
    PrefServiceFactory factory;
    factory.SetUserPrefsFile(
        File(),
        base::ThreadPool::CreateSequencedTaskRunner({base::MayBlock()}).get());
    prefs = factory.Create(registry);
    ASSERT_FALSE(prefs->ReadOnly());
    prefs->SetTime("profile.profile_counts_reported", base::Time::Now());
    storage = std::make_unique<ProfileAttributesStorage>(prefs.get(), root);
    storage->set_disable_avatar_download_for_testing(true);
    recorder = std::make_unique<ProfileRecorder>(
        *prefs, *storage, *this,
        base::BindLambdaForTesting([this](const std::string& id) {
          return password_check ? password_check.Run(id) : ready;
        }),
        base::BindLambdaForTesting([this]() -> const SyncPort* {
          return sync_test_port(account.get());
        }));
    profiles = base::BindLambdaForTesting([this] {
      ++profile_reads;
      return recorder->StoreProfiles();
    });
    ASSERT_FALSE(recorder->change_processor()->GetError());
    recorder->SetSignedIn(base::BindRepeating([] { return true; }));
    if (resume)
      recorder->Resume();
  }
  void Flush() {
    base::RunLoop loop;
    prefs->CommitPendingWrite(loop.QuitClosure());
    loop.Run();
  }
  void Close() override {
    recorder.reset();
    storage.reset();
    if (prefs)
      Flush();
    prefs.reset();
    complete.Reset();
    authorize.Reset();
  }
  base::FilePath File() override { return root.AppendASCII("Local State"); }
  base::DictValue Disk() override {
    Flush();
    auto file = ReadFile();
    auto* meta = file.FindDictByDottedPath(ProfileRecorder::kMetadata);
    EXPECT_TRUE(meta);
    return meta ? meta->Clone() : base::DictValue();
  }
  CatalogRecorder& Recorder() override { return *recorder; }
  void Put(std::string id, std::string name) override {
    auto path = root.AppendASCII(id);
    if (auto* entry = storage->GetProfileAttributesWithPath(path)) {
      entry->SetLocalProfileName(base::UTF8ToUTF16(name), false);
    } else {
      ProfileAttributesInitParams params;
      params.profile_name = base::UTF8ToUTF16(name);
      params.profile_path = path;
      storage->AddProfile(std::move(params));
    }
  }
  void Erase(std::string id) override {
    storage->RemoveProfile(root.AppendASCII(id));
  }
  std::vector<std::string> Titles() override {
    std::vector<std::string> result;
    for (auto* entry : storage->GetAllProfilesAttributesSortedForDisplay())
      result.push_back(base::UTF16ToUTF8(entry->GetName()));
    return result;
  }
  std::string LocalId(std::string title) override {
    for (auto* entry : storage->GetAllProfilesAttributes())
      if (entry->GetName() == base::UTF8ToUTF16(title))
        return entry->GetPath().BaseName().value();
    return {};
  }
  std::string RemoteValue(std::string name) override {
    return "{\"title\":\"" + name + "\",\"order\":\"e\"}";
  }
  base::FilePath UserDataDir() const override { return root; }
  bool Allowed(const std::string&) const override { return allowed; }
  bool CanCreate() const override { return can_create; }
  void Create(const std::string& id,
              std::u16string name,
              base::OnceCallback<void(bool)> done) override {
    ++attempts;
    if (name == u"Fails")
      return std::move(done).Run(false);
    if (stage == Stage::kCreating) {
      creating_id = id;
      complete = std::move(done);
      return;
    }
    Put(id, base::UTF16ToUTF8(name));
    ++created;
    if (stage == Stage::kRegistered)
      complete = std::move(done);
    else
      std::move(done).Run(true);
  }
  bool MoveOneSpace(const std::string& from,
                    const std::string& to,
                    base::OnceCallback<void(bool)> done) override {
    if (!spaces)
      return false;
    const auto* row = spaces->FindSpace(workspace::SpaceId(kThree));
    if (row->profile_key.value() != from)
      return false;
    EXPECT_TRUE(storage->GetProfileAttributesWithPath(root.AppendASCII(to)));
    EXPECT_FALSE(complete);
    EXPECT_FALSE(move);
    move = base::BindLambdaForTesting([this, to,
                                       done = std::move(done)]() mutable {
      auto status = spaces->CommitRebindSpaceProfile(workspace::SpaceId(kThree),
                                                     workspace::ProfileKey(to),
                                                     std::nullopt, {}, {});
      std::move(done).Run(status == workspace::Status::kOk);
    });
    return true;
  }
  void Remove(const std::string& id,
              base::RepeatingCallback<bool()> check) override {
    if (spaces)
      EXPECT_NE(
          spaces->FindSpace(workspace::SpaceId(kThree))->profile_key.value(),
          id);
    ++scheduled;
    if (stage == Stage::kClosing) {
      authorize = check;
      return;
    }
    if (check.Run())
      Erase(id);
  }
  enum class Stage { kNormal, kCreating, kRegistered, kClosing };
  Stage stage = Stage::kNormal;
  bool ready = true;
  ProfileRecorder::Settled password_check;
  std::string creating_id;
  bool allowed = true, can_create = true, resume = true;
  int created = 0, attempts = 0, scheduled = 0;
  base::OnceCallback<void(bool)> complete;
  base::RepeatingCallback<bool()> authorize;
  base::OnceClosure move;
  std::unique_ptr<workspace::WorkspaceState> spaces;
  // ProfileAttributesEntry reads this process policy during initialization.
  // The catalog fixture has Local State but no global browser process.
  signin_util::ScopedForceSigninSetterForTesting force_signin{false};
  std::unique_ptr<PrefService> prefs;
  std::unique_ptr<ProfileAttributesStorage> storage;
  std::unique_ptr<bookmarks::BookmarkModel> model_;
  base::OnceClosure loaded;
  const bookmarks::BookmarkModel* Bookmarks(const std::string&) const override {
    return model_.get();
  }
  void LoadBookmarks(const std::string&, base::OnceClosure done) override {
    ASSERT_FALSE(loaded);
    loaded = std::move(done);
  }
  void RequestRemoval(int& calls) {
    auto remove = base::BindLambdaForTesting([&] {
      ++calls;
      Erase(kTwo);
    });
    if (recorder->NeedsBookmarks(kTwo))
      recorder->WaitForBookmarks(kTwo, std::move(remove));
    else
      std::move(remove).Run();
  }
  std::unique_ptr<ProfileRecorder> recorder;
};

TEST_F(ProfileSync, RemovalWaitsOnceForBookmarksAndForgetsThemOnCommit) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  recorder->Pause();  // Signed in, but still starting up.
  int calls = 0;
  RequestRemoval(calls);
  RequestRemoval(calls);
  ASSERT_TRUE(loaded);
  EXPECT_EQ(calls, 0);
  model_ = bookmarks::TestBookmarkClient::CreateModel();
  auto* link = model_->AddURL(model_->bookmark_bar_node(), 0, u"A",
                              GURL("https://a.example/"));
  auto* mobile = model_->AddURL(model_->mobile_node(), 0, u"B", GURL("https://b.example/"));
  const auto hash = syncer::ClientTagHash::FromUnhashed(
                        syncer::PREFERENCES, std::string("profile\n") + kTwo)
                        .value();
  Stop();
  std::move(loaded).Run();
  EXPECT_EQ(calls, 1);
  const std::vector<std::string> removed = {
      kTwo, link->uuid().AsLowercaseString(), mobile->uuid().AsLowercaseString()};
  EXPECT_EQ(recorder->DeletedLinks(hash), removed);
  Restart();
  EXPECT_EQ(recorder->DeletedLinks(hash), removed);
  Sync();
  EXPECT_TRUE(recorder->DeletedLinks(hash).empty());
}

TEST_F(ProfileSync, SignedOutRemovalDoesNotLoadOrRecordBookmarks) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  Stop();
  recorder->SetSignedIn(base::BindRepeating([] { return false; }));
  int calls = 0;
  RequestRemoval(calls);
  EXPECT_EQ(calls, 1);
  EXPECT_FALSE(loaded);
  EXPECT_FALSE(Disk().contains("removed_links"));
}

TEST_F(ProfileSync, UnreadableBookmarksDoNotPreventProfileDeletion) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  int calls = 0;
  RequestRemoval(calls);
  ASSERT_TRUE(loaded);
  std::move(loaded).Run();
  EXPECT_EQ(calls, 1);
  EXPECT_TRUE(LocalId("Work").empty());
  EXPECT_FALSE(Disk().contains("removed_links"));
}

TEST_F(ProfileSync, QuittingDuringBookmarkLoadLeavesProfileAlone) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  int calls = 0;
  RequestRemoval(calls);
  ASSERT_TRUE(loaded);
  auto late = std::move(loaded);
  Restart();
  std::move(late).Run();
  Sync();
  EXPECT_EQ(calls, 0);
  EXPECT_EQ(LocalId("Work"), kTwo);
  EXPECT_TRUE(trace->commits.empty());
}

TEST_F(ProfileSync, RemoteRemovalTakesOverDuringBookmarkLoad) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  stage = Stage::kClosing;
  int calls = 0;
  RequestRemoval(calls);
  ASSERT_TRUE(loaded);
  Remote(Shared("Work"), "");
  Wait();
  EXPECT_FALSE(recorder->NeedsBookmarks(kTwo));
  std::move(loaded).Run();
  EXPECT_EQ(calls, 0);
  EXPECT_EQ(scheduled, 1);
}

TEST_F(ProfileSync, TenThousandBookmarksLeaveWithTheirProfile) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  Stop();
  model_ = bookmarks::TestBookmarkClient::CreateModel();
  for (size_t i = 0; i < 10000; ++i)
    model_->AddURL(model_->other_node(), i, u"A", GURL("https://a.example/"));
  const auto start = base::TimeTicks::Now();
  Erase(kTwo);
  Flush();
  LOG(INFO) << "Removed profile with 10000 bookmarks in "
            << (base::TimeTicks::Now() - start).InMilliseconds() << " ms";
  auto data = Disk();
  const auto* saved = data.FindDict("removed_links");
  ASSERT_TRUE(saved && saved->size() == 1u);
  EXPECT_EQ((*saved->begin()).second.GetList().size(), 10001u);
  Sync();
  EXPECT_FALSE(Disk().contains("removed_links"));
}

TEST_F(ProfileSync, BrokenProgressCannotAuthorizeDeletion) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  stage = Stage::kClosing;
  Remote(Shared("Work"), "");
  Wait();
  ASSERT_TRUE(authorize);
  stage = Stage::kNormal;
  CorruptMarker(ProfileRecorder::kMetadata);
  EXPECT_EQ(scheduled, 1);
}

TEST_F(ProfileSync, SameFile) {
  Put(kOne, "Home");
  Sync();
  Stop();
  Put(kOne, "Edited");
  Flush();
  auto file = ReadFile();
  auto* cache = file.FindDictByDottedPath(prefs::kProfileAttributes);
  ASSERT_TRUE(cache && cache->FindDict(kOne));
  ASSERT_TRUE(cache->FindDict(kOne)->FindString("name"));
  EXPECT_EQ(*cache->FindDict(kOne)->FindString("name"), "Edited");
  EXPECT_TRUE(file.FindDictByDottedPath(ProfileRecorder::kMetadata));
  auto entry = Entry(kOne);
  EXPECT_EQ(entry.sequence_number(), entry.acked_sequence_number() + 1);
}

TEST_F(ProfileSync, UnsettledProfileStaysUntilReady) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  ready = false;
  Remote(Shared("Work"), "");
  Wait();
  Restart();
  EXPECT_EQ(LocalId("Work"), kTwo);
  EXPECT_TRUE(recorder->PendingDeletion(kTwo));
  EXPECT_EQ(scheduled, 0);
  ready = true;
  recorder->Resume();
  EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
  EXPECT_EQ(scheduled, 1);
}

class ProfileCreation : public ProfileSync,
                        public testing::WithParamInterface<int> {};
TEST_P(ProfileCreation, Restart) {
  Put(kOne, "Home");
  Sync();
  stage = GetParam() == 1 ? Stage::kCreating : Stage::kRegistered;
  can_create = GetParam() != 0;
  Remote(kThree, "Work");
  Wait();
  auto disk = Disk();
  ASSERT_TRUE(disk.FindDict("pending"));
  ASSERT_EQ(disk.FindDict("pending")->size(), 1u);
  EXPECT_EQ(attempts, GetParam() != 0);
  EXPECT_EQ(created, GetParam() == 2);
  auto token = Token();
  can_create = true;
  stage = Stage::kNormal;
  Restart();
  Sync();
  EXPECT_EQ(created, 1);
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Home", "Work"}));
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_FALSE(token.empty());
  auto finished = Disk();
  ASSERT_TRUE(finished.FindDict("pending"));
  EXPECT_TRUE(finished.FindDict("pending")->empty());
}
INSTANTIATE_TEST_SUITE_P(Crash, ProfileCreation, testing::Range(0, 3));

TEST_F(ProfileSync, FailedCreationDoesNotBlockOtherProfiles) {
  Put(kOne, "Home");
  Sync();
  Remote(kTwo, "Fails");
  Wait();
  EXPECT_TRUE(LocalId("Fails").empty());
  Remote(kThree, "Other");
  Wait();
  EXPECT_FALSE(LocalId("Other").empty());
  Remote(kTwo, "Retry");
  Wait();
  EXPECT_TRUE(LocalId("Fails").empty());
  EXPECT_FALSE(LocalId("Retry").empty());
  EXPECT_EQ(created, 2);
}

TEST_F(ProfileSync, RedirectOnlyKnownDeletionsToFirstSurvivor) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Put(kThree, "Other");
  Sync();
  Stop();
  EXPECT_FALSE(recorder->ReplacementFor(kSecond));
  Erase(kTwo);
  EXPECT_EQ(recorder->ReplacementFor(kTwo), kOne);
  EXPECT_FALSE(recorder->ReplacementFor(kThree));
}

TEST_F(ProfileSync, ManualAndRemoteDeleteOnlyOnce) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  stage = Stage::kClosing;
  trace->commits.clear();
  Remote(Shared("Work"), "");
  Wait();
  ASSERT_TRUE(authorize);
  recorder->Resume();
  EXPECT_EQ(scheduled, 1);
  Erase(kTwo);
  EXPECT_FALSE(authorize.Run());
  tasks.RunUntilIdle();
  EXPECT_FALSE(recorder->PendingDeletion(kTwo));
  Restart();
  Sync();
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_EQ(scheduled, 1);
}

TEST_F(ProfileSync, CancelledBrowserCloseLeavesDeletionRetryable) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  stage = Stage::kClosing;
  Remote(Shared("Work"), "");
  Wait();
  ASSERT_TRUE(authorize);
  // Beforeunload can discard the entire success continuation.
  authorize.Reset();
  EXPECT_EQ(LocalId("Work"), kTwo);
  EXPECT_TRUE(recorder->PendingDeletion(kTwo));
  stage = Stage::kNormal;
  recorder->Resume();
  EXPECT_EQ(scheduled, 2);
  EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
}

TEST_F(ProfileSync, SignOutWithdrawsInFlightRemoval) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  stage = Stage::kClosing;
  Remote(Shared("Work"), "");
  Wait();
  ASSERT_TRUE(authorize);
  ASSERT_TRUE(authorize.Run());
  Stop();
  recorder->SignOut();
  EXPECT_FALSE(authorize.Run());
  tasks.RunUntilIdle();
  EXPECT_FALSE(recorder->PendingDeletion(kTwo));
  Restart();
  EXPECT_EQ(LocalId("Work"), kTwo);
  EXPECT_EQ(scheduled, 1);
}

TEST_F(ProfileSync, RenamePreservesPeerAppearance) {
  Put(kOne, "Home");
  Sync();
  const auto shared = Shared("Home");
  trace->commits.clear();
  sync_test_change(
      account.get(), kind, shared.c_str(),
      R"({"title":"Work","order":"e","icon":"phosphor:star","color":"#12ab45"})");
  Wait();
  ASSERT_EQ(LocalId("Work"), kOne);
  EXPECT_TRUE(trace->commits.empty());
  Put(kOne, "Office");
  Wait();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_TRUE(sync_test_entry(
      account.get(), kind, shared.c_str(),
      R"({"title":"Office","order":"e","icon":"phosphor:star","color":"#12ab45"})"));
  Restart();
  Sync();
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_EQ(LocalId("Office"), kOne);
}

TEST_F(ProfileSync, ReorderOnlyOne) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Put(kThree, "Family");
  Sync();
  trace->commits.clear();
  storage->UpdateProfilesOrderPref(2, 0, ProfileOrderUpdateType::kDragAndDrop);
  Wait();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_EQ(trace->commits.front().specifics().preference().name(),
            Key(kThree));
  Switch();
  Sync();
  EXPECT_EQ(Titles(), (std::vector<std::string>{"Family", "Home", "Work"}));
  EXPECT_TRUE(trace->commits.empty());
}

TEST_F(ProfileSync, OnlyThePromotedReplacementIsRecorded) {
  Put(kOne, "Home");
  Sync();
  trace->commits.clear();
  for (const auto* id : {kTwo, kThree}) {
    ProfileAttributesInitParams params;
    params.profile_name = id == kTwo ? u"Staged" : u"Replacement";
    params.profile_path = root.AppendASCII(id);
    params.is_ephemeral = true;
    params.is_omitted = true;
    storage->AddProfile(std::move(params));
  }
  Erase(kTwo);
  tasks.RunUntilIdle();
  EXPECT_TRUE(trace->commits.empty());
  auto* entry = storage->GetProfileAttributesWithPath(root.AppendASCII(kThree));
  ASSERT_TRUE(entry);
  entry->SetIsOmitted(false);
  entry->SetIsEphemeral(false);
  Wait();
  ASSERT_EQ(trace->commits.size(), 1u);
  EXPECT_EQ(trace->commits.front().specifics().preference().name(),
            Key(kThree));
}

TEST_F(ProfileSync, OmittedProfileKeepsItsJoinedStore) {
  Put(kOne, "Home");
  Put(kSecond, "Work");
  Sync();
  auto passwords = SyncChannel::Create(*sync_test_port(account.get()), kSecond,
                                       syncer::PASSWORDS);
  ASSERT_TRUE(passwords->Listen(base::DoNothing()));
  ASSERT_TRUE(passwords->Send(SyncChannel::Request::kStart, -1, {}));
  ASSERT_TRUE(passwords->Send(SyncChannel::Request::kUpdates, 0, {}));
  // The inspection is queued on the same worker after both requests.
  ASSERT_TRUE(sync_test_profile_joined(account.get(), kSecond));

  auto* work = storage->GetProfileAttributesWithPath(root.AppendASCII(kSecond));
  ASSERT_TRUE(work);
  work->SetIsEphemeral(true);
  work->SetIsOmitted(true);
  const int before = profile_reads;
  Put(kOne, "Personal");
  Wait();
  EXPECT_GT(profile_reads, before);
  EXPECT_TRUE(work->IsOmitted());
  EXPECT_TRUE(sync_test_profile_joined(account.get(), kSecond));
}

TEST_F(ProfileSync, UnsentPassword) {
  namespace pm = password_manager;
  Put(kOne, "Home");
  Put(kSecond, "Work");
  Sync();
  const auto shared = Shared("Work");
  const auto folder = root.AppendASCII(kSecond);
  ASSERT_TRUE(base::CreateDirectory(folder));
  auto db = std::make_unique<pm::LoginDatabase>(
      folder.AppendASCII("Login Data"), pm::IsAccountStore(false));
  auto* database = db.get();
  pm::LoginDatabaseAsyncHelper passwords(
      std::move(db), base::SequencedTaskRunner::GetCurrentDefault(),
      syncer::WipeModelUponSyncDisabledBehavior::kNever);
  passwords.CreateSyncBackend();
  ASSERT_TRUE(passwords.Initialize(
      base::DoNothing(), base::DoNothing(), base::DoNothing(),
      os_crypt_async::GetTestEncryptorForTesting()));
  auto controller = std::make_unique<syncer::DataTypeController>(
      syncer::PASSWORDS,
      std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
          base::SequencedTaskRunner::GetCurrentDefault(),
          base::BindRepeating(
              &pm::LoginDatabaseAsyncHelper::GetSyncControllerDelegate,
              base::Unretained(&passwords))),
      nullptr);
  auto channel = std::make_unique<Observed>(SyncChannel::Create(
      *sync_test_port(account.get()), kSecond, syncer::PASSWORDS));
  auto* stream = channel.get();
  base::RunLoop joined, delivered;
  int reports = 0;
  SyncConnection writer(
      std::move(controller), std::move(channel), "device",
      base::BindLambdaForTesting([&](Result result, std::string error) {
        EXPECT_EQ(result, Result::kDelivered) << error;
        if (++reports == 1)
          joined.Quit();
        else
          delivered.Quit();
      }));
  writer.Start();
  joined.Run();
  tasks.RunUntilIdle();
  password_check = base::BindLambdaForTesting([&](const std::string& id) {
    EXPECT_EQ(id, kSecond);
    auto batch = database->password_sync_metadata_store().GetAllSyncMetadata(
        syncer::PASSWORDS);
    if (batch && batch->GetAllMetadata().empty())
      return writer.IsSettled();
    if (!batch || batch->GetAllMetadata().size() != 1)
      return false;
    const auto& row = *batch->GetAllMetadata().begin()->second;
    return writer.IsSettled() &&
           row.sequence_number() == row.acked_sequence_number();
  });
  stage = Stage::kClosing;
  Remote(shared, "");
  Wait();
  ASSERT_TRUE(authorize);
  ASSERT_TRUE(authorize.Run());
  base::RunLoop held;
  PauseAt(*stream, Cut::kBeforeCommit);
  stream->reached = held.QuitClosure();
  pm::StoredCredential login;
  login.url = GURL("https://a.example/login");
  login.signon_realm = "https://a.example/";
  login.username_value = u"user";
  login.password_value = pm::PasswordString(u"first");
  login.date_created = base::Time::FromSecondsSinceUnixEpoch(1500000000);
  ASSERT_TRUE(passwords.AddLogin(std::move(login)).has_value());
  // The proxy nudge hasn't run. The file already says this is unsent.
  EXPECT_FALSE(writer.IsSettled());
  EXPECT_FALSE(password_check.Run(kSecond));
  EXPECT_FALSE(authorize.Run());
  authorize.Reset();
  held.Run();
  ASSERT_TRUE(stream->paused);
  Put(kSecond, "Renamed");
  EXPECT_TRUE(recorder->PendingDeletion(kSecond));
  EXPECT_EQ(LocalId("Renamed"), kSecond);
  EXPECT_EQ(scheduled, 1);
  ASSERT_EQ(passwords.GetAllLogins()->size(), 1u);
  EXPECT_FALSE(
      sync_test_profile_password(account.get(), shared.c_str(), "first"));
  EXPECT_FALSE(sync_test_lost_password(account.get(), shared.c_str(), "first"));
  std::move(stream->paused).Run();
  delivered.Run();
  tasks.RunUntilIdle();
  // A deleted profile cannot receive new records. Its unsent edits have
  // to be recoverable on this device before removal is authorized.
  EXPECT_FALSE(
      sync_test_profile_password(account.get(), shared.c_str(), "first"));
  ASSERT_TRUE(sync_test_lost_password(account.get(), shared.c_str(), "first"));
  EXPECT_TRUE(password_check.Run(kSecond));
  stage = Stage::kNormal;
  recorder->Resume();
  EXPECT_EQ(scheduled, 2);
  EXPECT_TRUE(LocalId("Renamed").empty());
  EXPECT_TRUE(sync_test_profile_joined(account.get(), kSecond));
  password_check.Reset();
  writer.Stop();
  tasks.RunUntilIdle();
  Restart();
  EXPECT_TRUE(LocalId("Renamed").empty());
  tasks.RunUntilIdle();
  EXPECT_TRUE(sync_test_profile_joined(account.get(), kSecond));
  ASSERT_TRUE(base::DeletePathRecursively(folder));
  Restart();
  tasks.RunUntilIdle();
  EXPECT_FALSE(sync_test_profile_joined(account.get(), kSecond));
  EXPECT_FALSE(recorder->PendingDeletion(kSecond));
  EXPECT_TRUE(sync_test_lost_password(account.get(), shared.c_str(), "first"));
  EXPECT_FALSE(
      sync_test_profile_password(account.get(), shared.c_str(), "first"));
}

TEST_F(ProfileSync, DeleteWhileCreating) {
  Put(kOne, "Home");
  Sync();
  trace->commits.clear();
  stage = Stage::kCreating;
  Remote(kThree, "Work");
  Wait();
  ASSERT_TRUE(complete);
  ASSERT_FALSE(creating_id.empty());
  Remote(kThree, "Updated");
  Wait();
  EXPECT_EQ(attempts, 1);
  Remote(kThree, "");
  Wait();
  ASSERT_TRUE(recorder->PendingDeletion(creating_id));
  EXPECT_EQ(scheduled, 0);
  Put(creating_id, "Work");
  std::move(complete).Run(true);
  tasks.RunUntilIdle();
  EXPECT_EQ(scheduled, 1);
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
  Restart();
  Sync();
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_EQ(sync_test_count(account.get(), kind), 1u);
}

TEST_F(ProfileSync, RecorderFailureRevokesRemoval) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  stage = Stage::kClosing;
  Remote(Shared("Work"), "");
  Wait();
  ASSERT_TRUE(authorize);
  ASSERT_TRUE(authorize.Run());
  recorder->change_processor()->ReportError(
      {FROM_HERE, syncer::ModelError::Type::kPrefFailedToDeserializeValue});
  EXPECT_FALSE(authorize.Run());
  EXPECT_TRUE(recorder->PendingDeletion(kTwo));
  EXPECT_EQ(LocalId("Work"), kTwo);
}

TEST_F(ProfileSync, RestartBeforeMarking) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  stage = Stage::kClosing;
  Remote(Shared("Work"), "");
  Wait();
  ASSERT_TRUE(authorize);
  EXPECT_TRUE(authorize.Run());
  allowed = false;
  EXPECT_FALSE(authorize.Run());
  Restart();
  EXPECT_EQ(LocalId("Work"), kTwo);
  ASSERT_TRUE(recorder->PendingDeletion(kTwo));
  stage = Stage::kNormal;
  allowed = true;
  recorder->Resume();
  tasks.RunUntilIdle();
  EXPECT_FALSE(recorder->PendingDeletion(kTwo));
  EXPECT_EQ(Titles(), std::vector<std::string>{"Home"});
  Restart();
  Sync();
  EXPECT_EQ(scheduled, 2);
  EXPECT_TRUE(trace->commits.empty());
}

// Delivery through the real processor, Rust bridge and two devices.
class ProfileCut : public ProfileSync,
                   public testing::WithParamInterface<Cut> {};
TEST_P(ProfileCut, Join) {
  Interrupt(Op::kJoin, GetParam());
}
TEST_P(ProfileCut, Add) {
  Interrupt(Op::kAdd, GetParam());
}
TEST_P(ProfileCut, Change) {
  Interrupt(Op::kChange, GetParam());
}
TEST_P(ProfileCut, Erase) {
  Interrupt(Op::kErase, GetParam());
}
INSTANTIATE_TEST_SUITE_P(Crash, ProfileCut, testing::ValuesIn(kCuts));
TEST_F(ProfileSync, Offline) {
  Offline();
}
TEST_F(ProfileSync, EditConflict) {
  Conflict(false);
}
TEST_F(ProfileSync, DeleteConflict) {
  Conflict(true);
}
TEST_F(ProfileSync, LostCreation) {
  LostCreation();
}
TEST_F(ProfileSync, Late) {
  Late();
}
TEST_F(ProfileSync, Retry) {
  Retry();
}
TEST_F(ProfileSync, LostFile) {
  Loss(false);
}
TEST_F(ProfileSync, DamagedFile) {
  Loss(true);
}
TEST_F(ProfileSync, EmptyAccount) {
  EmptyAccount();
}
TEST_F(ProfileSync, Incoming) {
  Incoming();
}
TEST_F(ProfileSync, DeletedBeforeEdit) {
  DeletedBeforeEdit();
}
TEST_F(ProfileSync, FirstDropsUnsentDeletion) {
  FirstDropsUnsentDeletion();
}
TEST_F(ProfileSync, RejectPartialBatch) {
  RejectPartialBatch();
}
TEST_F(ProfileSync, ReplacementAndMovePrecedeLastRemoval) {
  Put(kOne, "Home");
  Sync();
  const auto old = Shared("Home");
  Switch();
  Sync();
  Stop();
  Put(kTwo, "Other");
  Erase(LocalId("Home"));
  Sync();
  const auto replacement = Shared("Other");
  Switch();
  spaces = std::make_unique<workspace::WorkspaceState>();
  ASSERT_EQ(
      spaces->InitializeCatalog({{workspace::SpaceId(kThree),
                                  workspace::ProfileKey(kOne), "Office"}}),
      workspace::Status::kOk);
  stage = Stage::kCreating;
  Sync();
  ASSERT_TRUE(complete);
  EXPECT_TRUE(recorder->PendingDeletion(kOne));
  EXPECT_EQ(LocalId("Home"), kOne);
  EXPECT_NE(creating_id, kOne);
  Put(creating_id, "Other");
  tasks.RunUntilIdle();
  EXPECT_FALSE(move);
  EXPECT_EQ(scheduled, 0);
  std::move(complete).Run(true);
  tasks.RunUntilIdle();
  ASSERT_TRUE(move);
  EXPECT_EQ(scheduled, 0);
  EXPECT_EQ(LocalId("Home"), kOne);
  std::move(move).Run();
  tasks.RunUntilIdle();
  EXPECT_EQ(scheduled, 1);
  EXPECT_EQ(spaces->FindSpace(workspace::SpaceId(kThree))->profile_key.value(),
            creating_id);
  EXPECT_EQ(Titles(), std::vector<std::string>{"Other"});
  Restart();
  Sync();
  EXPECT_EQ(LocalId("Other"), creating_id);
  EXPECT_EQ(Shared("Other"), replacement);
  EXPECT_TRUE(sync_test_entry(account.get(), kind, old.c_str(), nullptr));
  EXPECT_TRUE(trace->commits.empty());
}

TEST_F(ProfileSync, OppositeDeletionsCreateAFreshProfile) {
  Put(kOne, "Home");
  Put(kTwo, "Work");
  Sync();
  Switch();
  Sync();
  Stop();
  Erase(LocalId("Home"));
  Sync();
  Switch();
  created = 0;
  Erase(kTwo);
  Sync();
  tasks.RunUntilIdle();
  ASSERT_EQ(created, 1);
  ASSERT_EQ(Titles(), std::vector<std::string>{"Personal"});
  auto fresh = LocalId("Personal");
  EXPECT_NE(fresh, kOne);
  EXPECT_NE(fresh, kTwo);
  EXPECT_EQ(scheduled, 1);
  Restart();
  Sync();
  EXPECT_EQ(LocalId("Personal"), fresh);
  EXPECT_EQ(sync_test_count(account.get(), kind), 1u);
}
TEST_F(ProfileSync, StopDuringLoad) {
  StopWhileLoading();
}
TEST_F(ProfileSync, BeforeIncomingDeletion) {
  IncomingDeletion(true);
}
TEST_F(ProfileSync, AfterIncomingDeletion) {
  IncomingDeletion(false);
}
TEST_F(ProfileSync, FailedController) {
  Put(kOne, "Home");
  Sync();
  control->ReportBridgeErrorForTest();
  Wait(Result::kFailed);
  EXPECT_FALSE(connection->IsSettled());
  Restart();
  Sync();
  EXPECT_TRUE(trace->commits.empty());
  EXPECT_EQ(LocalId("Home"), kOne);
}
}  // namespace
}  // namespace tangent::sync_test
