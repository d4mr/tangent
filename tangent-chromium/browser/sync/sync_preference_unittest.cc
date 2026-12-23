// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/preference_recorder.h"

#include <deque>

#include "base/base64.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/task/thread_pool.h"
#include "base/test/bind.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/time/time_override.h"
#include "chrome/browser/prefs/chrome_pref_service_factory.h"
#include "chrome/browser/prefs/profile_pref_store_manager.h"
#include "chrome/browser/sync/prefs/chrome_syncable_prefs_database.h"
#include "chrome/browser/ui/zoom/chrome_zoom_level_prefs.h"
#include "chrome/common/pref_names.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/content_settings/core/browser/permission_settings_registry.h"
#include "components/language/core/browser/pref_names.h"
#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_service_factory.h"
#include "components/prefs/scoped_user_pref_update.h"
#include "components/prefs/testing_pref_store.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "components/translate/core/browser/translate_prefs.h"
#include "components/zoom/zoom_event_manager.h"
#include "content/browser/host_zoom_map_impl.h"
#include "content/public/test/browser_task_environment.h"
#include "content/public/test/test_content_client_initializer.h"
#include "services/preferences/public/mojom/preferences.mojom.h"
#include "services/preferences/public/mojom/tracked_preference_validation_delegate.mojom.h"
#include "tangent/browser/sync/sync_test_support.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"
#include "tangent/common/tangent_privacy_prefs.h"
#include "third_party/blink/public/common/page/page_zoom.h"
#include "ui/base/resource/resource_bundle.h"

namespace tangent::sync_test {
namespace {

using Store = PreferenceRecorder::Store;
using Result = SyncConnection::Result;
using Pattern = ContentSettingsPattern;
using Type = ContentSettingsType;
using enum PreferenceRecorder::Store;
extern "C" uint32_t sync_test_pref_store(const char*, const char*);
extern "C" size_t sync_test_device(const Account*, char*, size_t);

constexpr char kHost[] = "one.example";
constexpr char kSite[] = "https://one.example:443";
extern "C" bool sync_test_entry(const Account*,
                                const char*,
                                const char*,
                                const char*);
constexpr char kDefaultSearch[] = "default_search_provider.guid";
constexpr char kPins[] = "extensions.pinned_extensions";
constexpr char kSpell[] = "spellcheck.dictionaries";
constexpr const char* kPrivacy[] = {privacy::kFingerprintingProtectionPref,
                                    privacy::kStripTrackingParamsPref,
                                    privacy::kWebKitContentBlockingPref};

const char* Path(Store store) {
  return store == kSecure ? prefs::kShowHomeButton : prefs::kEnableDoNotTrack;
}
std::string Name(Store store) {
  return std::string("setting\n") + Path(store);
}
const char* Record(Store store) {
  return store == kSecure ? "x-chromium.browser.show_home_button"
                          : "do-not-track";
}
double Level(int percent) {
  return blink::ZoomFactorToZoomLevel(percent / 100.0);
}

struct Disk {
  base::DictValue file;
  sync_pb::DataTypeState state;
  std::map<std::string, sync_pb::EntityMetadata> entities;
  base::DictValue kept;

  std::string Token() const { return state.progress_marker().token(); }
  sync_pb::EntityMetadata Entry(const std::string& key) const {
    auto it = entities.find(key);
    EXPECT_NE(it, entities.end()) << key;
    return it == entities.end() ? sync_pb::EntityMetadata() : it->second;
  }
};

class ProfileFiles {
 public:
  explicit ProfileFiles(base::FilePath path) : dir(path) {}
  void Open(bool future = false) {
    ASSERT_TRUE(base::CreateDirectory(dir));
    auto registry = base::MakeRefCounted<user_prefs::PrefRegistrySyncable>();
    ProfilePrefStoreManager::RegisterProfilePrefs(registry.get());
    PreferenceRecorder::RegisterPrefs(*registry);
    HostContentSettingsMap::RegisterProfilePrefs(registry.get());
    webkit::RegisterWebKitProfilePrefs(registry.get());
    translate::TranslatePrefs::RegisterProfilePrefs(registry.get());
    registry->RegisterStringPref(language::prefs::kSelectedLanguages, "en-US");
    registry->RegisterStringPref(language::prefs::kAcceptLanguages, "en-US");
    registry->RegisterListPref(language::prefs::kForcedLanguages);
    registry->RegisterBooleanPref(prefs::kEnableDoNotTrack, false);
    registry->RegisterBooleanPref(prefs::kShowHomeButton, false);
    registry->RegisterStringPref(prefs::kHomePage, "");
    registry->RegisterBooleanPref(prefs::kHomePageIsNewTabPage, true);
    registry->RegisterIntegerPref(prefs::kRestoreOnStartup, 5);
    registry->RegisterListPref(prefs::kURLsToRestoreOnStartup);
    registry->RegisterDictionaryPref(prefs::kPartitionDefaultZoomLevel);
    registry->RegisterDictionaryPref(prefs::kPartitionPerHostZoomLevels);
    registry->RegisterListPref(kSpell);
    registry->RegisterIntegerPref(prefs::kUserColor, 0);
    registry->RegisterDictionaryPref(prefs::kExtensionCommands);
    registry->RegisterListPref(kPins);
    registry->RegisterDictionaryPref("extensions.settings");
    registry->RegisterDictionaryPref("tangent.extension_removals");
    registry->RegisterStringPref(kDefaultSearch, "");
    registry->RegisterStringPref("unrelated", "");
    for (const char* path : kPrivacy)
      registry->RegisterBooleanPref(path, true);
    if (future)
      registry->RegisterBooleanPref(prefs::kExtensionsUIDeveloperMode, false);

    auto config = chrome_prefs::GetProfileTrackingConfiguration();
    const auto count = config.back()->reporting_id + 1;
    PrefServiceFactory factory;
    factory.set_user_prefs(
        ProfilePrefStoreManager(dir, "test-seed")
            .CreateProfilePrefStore(
                std::move(config), count,
                base::ThreadPool::CreateSequencedTaskRunner({base::MayBlock()}),
                {}, {}, nullptr));
    factory.set_managed_prefs(policy);
    factory.set_command_line_prefs(command);
    factory.set_extension_prefs(extension);
    service = factory.Create(registry);
    ASSERT_FALSE(service->ReadOnly());
    permissions = base::MakeRefCounted<HostContentSettingsMap>(
        service.get(), false, true, false, false);
    translate = std::make_unique<translate::TranslatePrefs>(service.get());
    zoom = std::make_unique<content::HostZoomMapImpl>();
    defaults = std::make_unique<ChromeZoomLevelPrefs>(service.get(), dir, dir,
                                                      nullptr);
    defaults->InitHostZoomMap(zoom.get());
    for (auto store : {kPreferences, kSecure}) {
      recorders[store] = std::make_unique<PreferenceRecorder>(
          store, *service, *permissions, *defaults, *zoom, *translate);
      ASSERT_FALSE(recorders[store]->change_processor()->GetError());
    }
  }
  void Close() {
    recorders.clear();
    defaults.reset();
    zoom.reset();
    translate.reset();
    if (permissions)
      permissions->ShutdownOnUIThread();
    permissions.reset();
    if (service)
      Flush();
    service.reset();
  }
  ~ProfileFiles() { Close(); }
  void Flush() {
    base::RunLoop loop;
    service->CommitPendingWrite(loop.QuitClosure());
    loop.Run();
  }
  base::FilePath File(Store store) const {
    return dir.AppendASCII(store == kSecure ? "Secure Preferences"
                                            : "Preferences");
  }
  Disk Read(Store store) {
    Flush();
    Disk disk;
    std::string bytes;
    EXPECT_TRUE(base::ReadFileToString(File(store), &bytes));
    auto parsed = base::JSONReader::ReadDict(bytes, base::JSON_PARSE_RFC);
    EXPECT_TRUE(parsed);
    if (!parsed)
      return disk;
    disk.file = std::move(*parsed);
    EXPECT_FALSE(disk.file.FindByDottedPath(PreferenceRecorder::MetadataPath(
        store == kSecure ? kPreferences : kSecure)));
    auto* dict =
        disk.file.FindDictByDottedPath(PreferenceRecorder::MetadataPath(store));
    if (!dict)
      return disk;
    if (auto* state = dict->FindString("state")) {
      EXPECT_TRUE(base::Base64Decode(*state, &bytes));
      EXPECT_TRUE(disk.state.ParseFromString(bytes));
    }
    if (auto* entries = dict->FindDict("entities")) {
      for (auto [name, value] : *entries) {
        EXPECT_TRUE(base::Base64Decode(value.GetString(), &bytes));
        EXPECT_TRUE(disk.entities[name].ParseFromString(bytes));
      }
    }
    if (auto* kept = dict->FindDict("kept"))
      disk.kept = kept->Clone();
    return disk;
  }

  const base::FilePath dir;
  scoped_refptr<TestingPrefStore> policy =
      base::MakeRefCounted<TestingPrefStore>();
  scoped_refptr<TestingPrefStore> command =
      base::MakeRefCounted<TestingPrefStore>();
  scoped_refptr<TestingPrefStore> extension =
      base::MakeRefCounted<TestingPrefStore>();
  std::unique_ptr<PrefService> service;
  scoped_refptr<HostContentSettingsMap> permissions;
  std::unique_ptr<translate::TranslatePrefs> translate;
  std::unique_ptr<content::HostZoomMapImpl> zoom;
  std::unique_ptr<ChromeZoomLevelPrefs> defaults;
  std::map<Store, std::unique_ptr<PreferenceRecorder>> recorders;
};

struct Stream {
  void Start(ProfileFiles& files,
             Account* account,
             Store store,
             const char* profile = kProfile) {
    Stop();
    auto* processor = files.recorders.at(store)->change_processor();
    auto controller = std::make_unique<syncer::DataTypeController>(
        syncer::PREFERENCES,
        std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            base::SequencedTaskRunner::GetCurrentDefault(),
            base::BindLambdaForTesting(
                [delegate = processor->GetControllerDelegate()] {
                  return delegate;
                })),
        nullptr);
    control = controller.get();
    auto channel = std::make_unique<Observed>(SyncChannel::Create(
        *sync_test_port(account), profile, syncer::PREFERENCES, store));
    trace = channel.get();
    std::string id(128, '\0');
    size_t size = sync_test_device(account, id.data(), id.size());
    ASSERT_LE(size, id.size());
    connection = std::make_unique<SyncConnection>(
        std::move(controller), std::move(channel), id.substr(0, size),
        base::BindLambdaForTesting([this](Result result, std::string error) {
          results.emplace_back(result, error);
          if (waiting)
            std::move(waiting).Run();
        }));
    connection->Start();
  }
  void Wait(Result expected = Result::kDelivered) {
    if (results.empty()) {
      base::RunLoop loop;
      waiting = loop.QuitClosure();
      loop.Run();
    }
    ASSERT_FALSE(results.empty());
    EXPECT_EQ(results.front().first, expected) << results.front().second;
    if (expected == Result::kFailed)
      EXPECT_FALSE(results.front().second.empty());
    results.pop_front();
    base::RunLoop().RunUntilIdle();
  }
  void Stop() {
    control = nullptr;
    trace = nullptr;
    connection.reset();
    results.clear();
    base::RunLoop().RunUntilIdle();
  }
  ~Stream() { Stop(); }
  std::unique_ptr<SyncConnection> connection;
  raw_ptr<Observed> trace = nullptr;
  raw_ptr<syncer::DataTypeController> control = nullptr;
  base::OnceClosure waiting;
  std::deque<std::pair<Result, std::string>> results;
};

class PreferenceSync : public testing::Test {
 protected:
  void SetUp() override {
    ui::ResourceBundle::InitSharedInstanceWithPakPath(
        base::PathService::CheckedGet(base::DIR_EXE)
            .AppendASCII("components_tests_resources.pak"));
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    account.reset(
        sync_test_new(dir.GetPath().AppendASCII("sync").value().c_str()));
    files =
        std::make_unique<ProfileFiles>(dir.GetPath().AppendASCII("profile"));
    files->Open();
  }
  void TearDown() override {
    stream.Stop();
    files.reset();
    tasks.RunUntilIdle();
    ui::ResourceBundle::CleanupSharedInstance();
  }
  void Restart(bool empty = false, bool future = false) {
    stream.Stop();
    files->Close();
    tasks.RunUntilIdle();
    sync_test_restart(account.get(), empty);
    files->Open(future);
  }
  void Sync(Store store) {
    stream.Start(*files, account.get(), store);
    stream.Wait();
  }
  void Switch() {
    stream.Stop();
    files->Close();
    sync_test_flush(account.get());
    if (!peer) {
      peer.reset(sync_test_peer(
          account.get(), dir.GetPath().AppendASCII("peer").value().c_str()));
      other =
          std::make_unique<ProfileFiles>(dir.GetPath().AppendASCII("other"));
    } else {
      sync_test_restart(peer.get(), false);
    }
    files.swap(other);
    account.swap(peer);
    files->Open();
  }
  void CutAt(Cut cut) {
    if (cut == Cut::kAfterGive) {
      stream.Wait();
      return;
    }
    base::RunLoop loop;
    stream.trace->reached = loop.QuitClosure();
    PauseAt(*stream.trace, cut);
    loop.Run();
    ASSERT_TRUE(stream.trace->paused);
  }

  content::BrowserTaskEnvironment tasks;
  content::TestContentClientInitializer clients;
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(15)};
  base::ScopedTempDir dir;
  AccountPtr account{nullptr, sync_test_drop}, peer{nullptr, sync_test_drop};
  std::unique_ptr<ProfileFiles> files, other;
  Stream stream;
};

class PreferenceFile : public PreferenceSync,
                       public testing::WithParamInterface<Store> {};
INSTANTIATE_TEST_SUITE_P(Both,
                         PreferenceFile,
                         testing::Values(kPreferences, kSecure));

TEST_P(PreferenceFile, OfflineEditResetAndReopen) {
  auto store = GetParam();
  files->service->SetBoolean(Path(store), true);
  Sync(store);
  auto first = files->Read(store);
  ASSERT_FALSE(first.Token().empty());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits[0].specifics().preference().name(),
            Name(store));
  EXPECT_EQ(first.file.FindBoolByDottedPath(Path(store)), true);
  auto initial = first.Entry(Name(store));
  EXPECT_EQ(initial.sequence_number(), initial.acked_sequence_number());
  EXPECT_GT(initial.sequence_number(), 0);
  stream.Stop();
  files->service->SetBoolean(Path(store), false);
  auto edited = files->Read(store);
  EXPECT_EQ(edited.file.FindBoolByDottedPath(Path(store)), false);
  EXPECT_EQ(edited.Token(), first.Token());
  EXPECT_EQ(edited.Entry(Name(store)).sequence_number(),
            initial.sequence_number() + 1);
  Sync(store);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().specifics().preference().value(),
            "false");
  stream.Stop();
  files->service->ClearPref(Path(store));
  auto reset = files->Read(store);
  EXPECT_FALSE(reset.file.FindByDottedPath(Path(store)));
  EXPECT_TRUE(reset.Entry(Name(store)).is_deleted());
  Restart();
  Sync(store);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_EQ(sync_test_count(account.get(), "setting"), 0u);
  EXPECT_TRUE(files->Read(store).entities.empty());
  Restart();
  Sync(store);
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_P(PreferenceFile, PolicyAndIncomingChanges) {
  auto store = GetParam();
  auto* path = Path(store);
  files->command->SetBoolean(path, true);
  files->extension->SetBoolean(path, true);
  files->policy->SetBoolean(path, true);
  Sync(store);
  ASSERT_TRUE(stream.trace->commits.empty());
  EXPECT_FALSE(files->Read(store).file.FindByDottedPath(path));
  sync_test_change(account.get(), "setting", Record(store), "false");
  stream.Wait();
  EXPECT_TRUE(files->service->GetBoolean(path));
  auto disk = files->Read(store);
  EXPECT_EQ(disk.file.FindBoolByDottedPath(path), false);
  EXPECT_EQ(disk.Entry(Name(store)).sequence_number(), 0);
  Restart();
  Sync(store);
  EXPECT_TRUE(files->service->GetBoolean(path));
  for (auto layer : {files->policy, files->extension, files->command})
    layer->RemoveValue(path, 0);
  EXPECT_FALSE(files->service->GetBoolean(path));
  files->policy->SetBoolean(path, true);
  files->policy->RemoveValue(path, 0);
  EXPECT_FALSE(files->service->GetBoolean(path));
  sync_test_change(account.get(), "setting", Record(store), "true");
  stream.Wait();
  EXPECT_EQ(files->Read(store).file.FindBoolByDottedPath(path), true);
  sync_test_change(account.get(), "setting", Record(store), nullptr);
  stream.Wait();
  auto cleared = files->Read(store);
  EXPECT_FALSE(cleared.file.FindByDottedPath(path));
  EXPECT_TRUE(cleared.entities.empty());
  EXPECT_TRUE(stream.trace->commits.empty());
}

class PreferenceCut
    : public PreferenceSync,
      public testing::WithParamInterface<std::tuple<Store, Cut>> {
 protected:
  void Interrupt(bool join, bool erase) {
    auto [store, cut] = GetParam();
    auto* path = Path(store);
    files->service->SetBoolean(path, true);
    int64_t sequence = 0;
    int64_t version = -1;
    std::string token = "0";  // A fresh connection starts with Give(0).
    if (join) {
      stream.Start(*files, account.get(), store);
    } else {
      Sync(store);
      auto initial = files->Read(store);
      token = initial.Token();
      ASSERT_FALSE(token.empty());
      auto entry = initial.Entry(Name(store));
      sequence = entry.sequence_number();
      version = entry.server_version();
      ASSERT_EQ(entry.acked_sequence_number(), sequence);
      ASSERT_GT(version, 0);
      if (erase)
        files->service->ClearPref(path);
      else
        files->service->SetBoolean(path, false);
    }
    CutAt(cut);
    stream.Stop();
    auto disk = files->Read(store);
    EXPECT_EQ(disk.file.FindBoolByDottedPath(path),
              erase ? std::nullopt : std::optional(join));
    const bool pending =
        cut == Cut::kBeforeCommit || cut == Cut::kBeforeConfirmation;
    // Confirm advances progress before asking for updates.
    if (pending) {
      EXPECT_EQ(disk.Token(), token);
    } else {
      EXPECT_FALSE(disk.Token().empty());
      EXPECT_NE(disk.Token(), token);
    }
    if (!pending && erase)
      EXPECT_TRUE(disk.entities.empty());
    else {
      auto data = disk.Entry(Name(store));
      EXPECT_EQ(data.is_deleted(), erase);
      EXPECT_EQ(data.sequence_number(), sequence + 1);
      EXPECT_EQ(data.acked_sequence_number(),
                pending ? sequence : sequence + 1);
      if (pending)
        EXPECT_EQ(data.server_version(), version);
      else
        EXPECT_GT(data.server_version(), version);
    }
    Restart();
    Sync(store);
    EXPECT_EQ(stream.trace->commits.size(),
              (join ? cut != Cut::kAfterGive : pending) ? 1u : 0u);
    EXPECT_EQ(sync_test_count(account.get(), "setting"), erase ? 0u : 1u);
    Switch();
    Sync(store);
    auto remote = files->Read(store);
    EXPECT_EQ(remote.file.FindBoolByDottedPath(path),
              erase ? std::nullopt : std::optional(join));
    EXPECT_TRUE(stream.trace->commits.empty());
  }
};
TEST_P(PreferenceCut, Join) {
  Interrupt(true, false);
}
TEST_P(PreferenceCut, Change) {
  Interrupt(false, false);
}
TEST_P(PreferenceCut, Deletion) {
  Interrupt(false, true);
}
INSTANTIATE_TEST_SUITE_P(
    Recovery,
    PreferenceCut,
    testing::Combine(testing::Values(kPreferences, kSecure),
                     testing::Values(Cut::kBeforeCommit,
                                     Cut::kBeforeConfirmation,
                                     Cut::kAfterConfirmation,
                                     Cut::kBeforeGive,
                                     Cut::kAfterGive)));

TEST_P(PreferenceFile, LostCreationAnswerFollowedByReset) {
  auto store = GetParam();
  Sync(store);
  files->service->SetBoolean(Path(store), true);
  CutAt(Cut::kBeforeConfirmation);
  Restart();
  EXPECT_EQ(sync_test_count(account.get(), "setting"), 1u);
  files->service->ClearPref(Path(store));
  EXPECT_TRUE(files->Read(store).Entry(Name(store)).is_deleted());
  Sync(store);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_EQ(sync_test_count(account.get(), "setting"), 0u);
}

TEST_P(PreferenceFile, LateAnswerCannotConfirm) {
  auto store = GetParam();
  Sync(store);
  auto token = files->Read(store).Token();
  files->service->SetBoolean(Path(store), true);
  CutAt(Cut::kBeforeConfirmation);
  auto late = std::move(stream.trace->paused);
  tangent_sync_stop(sync_test_port(account.get()));
  std::move(late).Run();
  stream.Stop();
  auto disk = files->Read(store);
  EXPECT_EQ(disk.Token(), token);
  auto data = disk.Entry(Name(store));
  EXPECT_GT(data.sequence_number(), data.acked_sequence_number());
}

TEST_P(PreferenceFile, RetryKeepsSequence) {
  auto store = GetParam();
  files->service->SetBoolean(Path(store), true);
  Sync(store);
  const auto before = files->Read(store);
  const int given = stream.trace->updates;
  const int signals = stream.trace->signals;
  stream.trace->commits.clear();
  // Hold the retry before it reaches Rust. A file flush pumps this same
  // sequence, including the next Rust signal and the resulting fetch.
  base::RunLoop retry;
  stream.trace->on_commit = base::BindLambdaForTesting([&] {
    if (stream.trace->commits.size() == 2) {
      stream.trace->pause_request = SyncChannel::Request::kCommit;
      stream.trace->reached = retry.QuitClosure();
    }
  });
  sync_test_fault(account.get(), true);
  files->service->SetBoolean(Path(store), false);
  stream.Wait(Result::kRetry);
  sync_test_fault(account.get(), false);
  retry.Run();
  ASSERT_TRUE(stream.trace->paused);
  stream.trace->on_commit.Reset();
  auto failed = files->Read(store);
  EXPECT_EQ(failed.Token(), before.Token());
  EXPECT_EQ(stream.trace->updates, given);
  EXPECT_EQ(failed.Entry(Name(store)).sequence_number(),
            before.Entry(Name(store)).sequence_number() + 1);
  EXPECT_LT(failed.Entry(Name(store)).acked_sequence_number(),
            failed.Entry(Name(store)).sequence_number());
  std::move(stream.trace->paused).Run();
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  EXPECT_GT(stream.trace->signals, signals);
  for (const auto& wire : stream.trace->commits)
    EXPECT_EQ(wire.version(), before.Entry(Name(store)).server_version());
  const auto saved = files->Read(store).Entry(Name(store));
  EXPECT_EQ(saved.acked_sequence_number(),
            failed.Entry(Name(store)).sequence_number());
  EXPECT_GT(saved.server_version(), before.Entry(Name(store)).server_version());
}

TEST_P(PreferenceFile, FailedProfileLeavesOtherRunning) {
  auto store = GetParam();
  files->service->SetBoolean(Path(store), true);
  Sync(store);
  ProfileFiles second(dir.GetPath().AppendASCII("work"));
  second.Open();
  second.service->SetBoolean(Path(store), false);
  Stream work;
  work.Start(second, account.get(), store, kSecond);
  work.Wait();
  ASSERT_EQ(work.trace->commits.size(), 1u);
  EXPECT_EQ(work.trace->commits.front().specifics().preference().value(),
            "false");
  EXPECT_TRUE(
      sync_test_record(account.get(), true, "setting", Record(store), "{}"));
  EXPECT_EQ(second.Read(store).Entry(Name(store)).acked_sequence_number(), 1);
  work.control->ReportBridgeErrorForTest();
  work.Wait(Result::kFailed);
  files->service->ClearPref(Path(store));
  stream.Wait();
  EXPECT_TRUE(sync_test_record(account.get(), false, "setting", Record(store),
                               nullptr));
  EXPECT_TRUE(
      sync_test_record(account.get(), true, "setting", Record(store), "{}"));
  EXPECT_EQ(second.Read(store).file.FindBoolByDottedPath(Path(store)), false);
}

TEST_P(PreferenceFile, IndependentLossDamageAndBackup) {
  const auto store = GetParam();
  const auto other_store = store == kSecure ? kPreferences : kSecure;
  for (auto s : {store, other_store}) {
    files->service->SetBoolean(Path(s), true);
    Sync(s);
  }
  stream.Stop();
  auto baseline = files->Read(other_store);
  const auto file = files->File(store);
  const auto backup = dir.GetPath().AppendASCII("backup");
  ASSERT_TRUE(base::CopyFile(file, backup));
  sync_test_change(account.get(), "setting", Record(store), "false");
  Sync(store);
  EXPECT_EQ(files->Read(store).file.FindBoolByDottedPath(Path(store)), false);
  // Restore first within the same membership, then once more after losing
  // it. Only the second backup predates the account's latest join.
  for (int scenario : {2, 0, 1, 3}) {
    SCOPED_TRACE(scenario);
    stream.Stop();
    files->Close();
    tasks.RunUntilIdle();
    if (scenario == 0)
      ASSERT_TRUE(base::DeleteFile(file));
    if (scenario == 1)
      ASSERT_TRUE(base::WriteFile(file, "{bad"));
    if (scenario >= 2)
      ASSERT_TRUE(base::CopyFile(backup, file));
    sync_test_restart(account.get(), false);
    files->Open();
    EXPECT_EQ(files->service->GetUserPrefValue(Path(store)) != nullptr,
              scenario >= 2);
    if (scenario >= 2)
      EXPECT_TRUE(files->service->GetBoolean(Path(store)));
    Sync(store);
    if (scenario == 3) {
      ASSERT_EQ(stream.trace->commits.size(), 1u);
      EXPECT_EQ(stream.trace->commits.front().version(), -1);
      EXPECT_EQ(stream.trace->commits.front().specifics().preference().value(),
                "true");
    } else {
      EXPECT_TRUE(stream.trace->commits.empty());
    }
    auto recovered = files->Read(store);
    EXPECT_EQ(recovered.file.FindBoolByDottedPath(Path(store)), false);
    EXPECT_NE(recovered.Entry(Name(store)).server_version(), -1);
    auto untouched = files->Read(other_store);
    EXPECT_EQ(untouched.Token(), baseline.Token());
    EXPECT_EQ(untouched.Entry(Name(other_store)).SerializeAsString(),
              baseline.Entry(Name(other_store)).SerializeAsString());
    EXPECT_EQ(untouched.file.FindBoolByDottedPath(Path(other_store)), true);
    EXPECT_EQ(sync_test_count(account.get(), "setting"), 2u);
  }
}

TEST_P(PreferenceFile, EmptyAccountRejoins) {
  auto store = GetParam();
  files->service->SetBoolean(Path(store), true);
  Sync(store);
  stream.Stop();
  ASSERT_GT(files->Read(store).Entry(Name(store)).server_version(), 0);
  sync_test_flush(account.get());
  Restart(true);
  Sync(store);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().version(), -1);
  EXPECT_TRUE(files->service->GetBoolean(Path(store)));
  EXPECT_TRUE(
      sync_test_record(account.get(), false, "setting", Record(store), "{}"));
}

TEST_F(PreferenceSync, MissingValueAndTamperedSecureMetadata) {
  for (auto store : {kPreferences, kSecure}) {
    files->service->SetBoolean(Path(store), true);
    Sync(store);
    stream.Stop();
    auto disk = files->Read(store);
    ASSERT_FALSE(disk.Token().empty());
    files->Close();
    if (store == kPreferences)
      ASSERT_TRUE(disk.file.RemoveByDottedPath(Path(store)));
    else
      disk.file.SetByDottedPath(
          std::string(PreferenceRecorder::MetadataPath(store)) + ".extra",
          true);
    ASSERT_TRUE(base::WriteFile(files->File(store),
                                base::WriteJson(disk.file).value()));
    files->Open();
    EXPECT_TRUE(files->Read(store).Token().empty());
    Sync(store);
    EXPECT_EQ(files->Read(store).file.FindBoolByDottedPath(Path(store)), true);
    EXPECT_FALSE(files->Read(store).Token().empty());
  }
}

TEST_F(PreferenceSync, RefusedRetriedOrReplaced) {
  constexpr char key[] = "setting\nextensions.ui.developer_mode";
  sync_test_change(account.get(), "setting",
                   "x-chromium.extensions.ui.developer_mode", "true");
  Sync(kSecure);
  auto disk = files->Read(kSecure);
  ASSERT_TRUE(disk.kept.FindString(key));
  EXPECT_EQ(*disk.kept.FindString(key), "true");
  EXPECT_EQ(disk.Entry(key).sequence_number(), 0);
  Restart(false, true);
  Sync(kSecure);
  auto retried = files->Read(kSecure);
  EXPECT_TRUE(retried.kept.empty());
  EXPECT_EQ(
      retried.file.FindBoolByDottedPath(prefs::kExtensionsUIDeveloperMode),
      true);
  EXPECT_TRUE(stream.trace->commits.empty());
  sync_test_change(account.get(), "setting",
                   "x-chromium.extensions.ui.developer_mode", "123");
  stream.Wait();
  Restart(false, true);
  auto refused = files->Read(kSecure);
  ASSERT_TRUE(refused.kept.FindString(key));
  EXPECT_EQ(*refused.kept.FindString(key), "123");
  EXPECT_TRUE(files->service->GetBoolean(prefs::kExtensionsUIDeveloperMode));
  files->service->SetBoolean(prefs::kExtensionsUIDeveloperMode, false);
  EXPECT_TRUE(files->Read(kSecure).kept.empty());
  Sync(kSecure);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().specifics().preference().value(),
            "false");
}

// What an older Tangent does with a setting that a newer one added.
TEST_F(PreferenceSync, UnknownSettingIsKeptAndNotWritten) {
  sync_test_change(account.get(), "setting", "x-chromium.unrelated",
                   "\"new\"");
  Sync(kPreferences);
  EXPECT_EQ(files->service->GetString("unrelated"), "");
  EXPECT_TRUE(stream.trace->commits.empty());
  const auto disk = files->Read(kPreferences);
  const auto* kept = disk.kept.FindString("setting\nunrelated");
  ASSERT_TRUE(kept);
  EXPECT_EQ(*kept, "\"new\"");
}

TEST_F(PreferenceSync, TwoDevicesAllForms) {
  auto wildcard = Pattern::Wildcard();
  auto site = Pattern::FromString(kSite);
  auto children = Pattern::FromString("[*.]example.org");
  auto within = Pattern::FromString("https://two.example:443");
  files->service->SetInteger(prefs::kRestoreOnStartup, 1);
  files->service->SetInteger(prefs::kUserColor, 123);
  for (const char* path : kPrivacy)
    files->service->SetBoolean(path, false);
  files->service->SetList(kSpell, base::ListValue().Append("fr").Append("hi"));
  files->service->SetDict(prefs::kExtensionCommands,
                          base::DictValue().Set("old", 1).Set("other", 2));
  files->defaults->SetDefaultZoomLevelPref(Level(110));
  files->zoom->SetZoomLevelForHost(kHost, Level(125));
  files->translate->AddSiteToNeverPromptList(kHost);
  {
    ScopedListPrefUpdate update(*files->service, webkit::kWebKitOriginsPref);
    EXPECT_EQ(webkit::SetOriginRemembered(update.Get(), GURL(kSite), true),
              webkit::RememberResult::kChanged);
  }
  auto& map = *files->permissions;
  map.SetDefaultContentSetting(Type::NOTIFICATIONS, CONTENT_SETTING_BLOCK);
  map.SetContentSettingCustomScope(site, wildcard, Type::MEDIASTREAM_CAMERA,
                                   CONTENT_SETTING_ALLOW);
  map.SetContentSettingCustomScope(children, wildcard, Type::POPUPS,
                                   CONTENT_SETTING_ALLOW);
  map.SetContentSettingCustomScope(site, within, Type::STORAGE_ACCESS,
                                   CONTENT_SETTING_ALLOW);
  map.SetContentSettingCustomScope(
      site, wildcard, Type::FILE_SYSTEM_WRITE_GUARD, CONTENT_SETTING_BLOCK);
  map.SetContentSettingCustomScope(site, wildcard,
                                   Type::FILE_SYSTEM_ACCESS_RESTORE_PERMISSION,
                                   CONTENT_SETTING_BLOCK);
  map.SetPermissionSettingCustomScope(
      site, wildcard, Type::GEOLOCATION_WITH_OPTIONS,
      GeolocationSetting(PermissionOption::kAllowed,
                         PermissionOption::kDenied));
  Sync(kPreferences);
  Sync(kSecure);
  EXPECT_EQ(sync_test_count(account.get(), "site-setting"), 3u);
  EXPECT_EQ(sync_test_count(account.get(), "permission"), 7u);
  Switch();
  for (auto store : {kPreferences, kSecure}) {
    Sync(store);
    EXPECT_TRUE(stream.trace->commits.empty());
    auto disk = files->Read(store);
    EXPECT_TRUE(disk.kept.empty()) << disk.kept;
    EXPECT_EQ(disk.entities.size(), store == kPreferences ? 16u : 2u);
    for (const auto& [key, data] : disk.entities)
      EXPECT_EQ(data.sequence_number(), 0) << key;
  }
  EXPECT_EQ(files->service->GetInteger(prefs::kRestoreOnStartup), 1);
  EXPECT_EQ(files->service->GetInteger(prefs::kUserColor), 123);
  for (const char* path : kPrivacy)
    EXPECT_FALSE(files->service->GetBoolean(path)) << path;
  EXPECT_EQ(files->service->GetList(kSpell),
            base::ListValue().Append("fr").Append("hi"));
  EXPECT_EQ(files->service->GetDict(prefs::kExtensionCommands),
            base::DictValue().Set("old", 1).Set("other", 2));
  EXPECT_DOUBLE_EQ(files->zoom->GetDefaultZoomLevel(), Level(110));
  EXPECT_DOUBLE_EQ(files->zoom->GetZoomLevelForHostAndScheme("https", kHost),
                   Level(125));
  EXPECT_TRUE(files->translate->IsSiteOnNeverPromptList(kHost));
  EXPECT_TRUE(webkit::IsOriginRemembered(
      files->service->GetList(webkit::kWebKitOriginsPref), GURL(kSite)));
  auto& got = *files->permissions;
  EXPECT_EQ(got.GetDefaultContentSetting(Type::NOTIFICATIONS, nullptr),
            CONTENT_SETTING_BLOCK);
  for (auto type : {Type::MEDIASTREAM_CAMERA, Type::FILE_SYSTEM_WRITE_GUARD,
                    Type::FILE_SYSTEM_ACCESS_RESTORE_PERMISSION})
    EXPECT_EQ(got.GetContentSetting(GURL(kSite), GURL(kSite), type),
              type == Type::MEDIASTREAM_CAMERA ? CONTENT_SETTING_ALLOW
                                               : CONTENT_SETTING_BLOCK);
  EXPECT_EQ(got.GetContentSetting(GURL("https://child.example.org"), GURL(),
                                  Type::POPUPS),
            CONTENT_SETTING_ALLOW);
  EXPECT_EQ(got.GetContentSetting(GURL(kSite), GURL("https://two.example"),
                                  Type::STORAGE_ACCESS),
            CONTENT_SETTING_ALLOW);
  EXPECT_EQ(got.GetPermissionSetting(GURL(kSite), GURL(kSite),
                                     Type::GEOLOCATION_WITH_OPTIONS),
            PermissionSetting(GeolocationSetting(PermissionOption::kAllowed,
                                                 PermissionOption::kDenied)));
  files->service->SetDict(prefs::kExtensionCommands,
                          base::DictValue().Set("new", 3));
  files->service->SetList(kSpell, base::ListValue().Append("de"));
  files->defaults->SetDefaultZoomLevelPref(Level(150));
  files->zoom->SetZoomLevelForHost(kHost, Level(110));
  files->translate->RemoveSiteFromNeverPromptList(kHost);
  files->service->ClearPref(webkit::kWebKitOriginsPref);
  got.SetContentSettingCustomScope(children, wildcard, Type::POPUPS,
                                   CONTENT_SETTING_DEFAULT);
  Sync(kPreferences);
  Switch();
  Sync(kPreferences);
  EXPECT_EQ(files->service->GetDict(prefs::kExtensionCommands),
            base::DictValue().Set("new", 3));
  EXPECT_EQ(files->service->GetList(kSpell), base::ListValue().Append("de"));
  EXPECT_DOUBLE_EQ(files->zoom->GetDefaultZoomLevel(), Level(150));
  EXPECT_DOUBLE_EQ(files->zoom->GetZoomLevelForHostAndScheme("https", kHost),
                   Level(110));
  EXPECT_FALSE(files->translate->IsSiteOnNeverPromptList(kHost));
  EXPECT_FALSE(webkit::IsOriginRemembered(
      files->service->GetList(webkit::kWebKitOriginsPref), GURL(kSite)));
  EXPECT_EQ(files->permissions->GetContentSetting(
                GURL("https://child.example.org"), GURL(), Type::POPUPS),
            CONTENT_SETTING_BLOCK);
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_F(PreferenceSync, PinsPreserveOrderIncludingUninstalledExtensions) {
  constexpr char a[] = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
  constexpr char b[] = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
  files->service->SetDict(
      "extensions.settings",
      base::DictValue().Set(a, base::DictValue().Set("state", 1)));
  files->service->SetDict("tangent.extension_removals",
                          base::DictValue().Set(b, true));
  files->service->SetList(kPins, base::ListValue().Append(b).Append(a));
  auto secure = files->Read(kSecure);
  auto ordinary = files->Read(kPreferences);
  ASSERT_TRUE(secure.file.FindDictByDottedPath("extensions.settings"));
  EXPECT_TRUE(
      secure.file.FindDictByDottedPath("extensions.settings")->contains(a));
  ASSERT_TRUE(secure.file.FindDictByDottedPath("tangent.extension_removals"));
  EXPECT_TRUE(secure.file.FindDictByDottedPath("tangent.extension_removals")
                  ->contains(b));
  EXPECT_FALSE(ordinary.file.FindByDottedPath("extensions.settings"));
  EXPECT_FALSE(ordinary.file.FindByDottedPath("tangent.extension_removals"));
  EXPECT_TRUE(ordinary.file.FindByDottedPath(kPins));
  Sync(kPreferences);
  ASSERT_TRUE(sync_test_entry(
      account.get(), "setting", "pinned-extensions",
      R"(["bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"])"));
  ASSERT_EQ(files->Read(kPreferences)
                .Entry("setting\nextensions.pinned_extensions")
                .acked_sequence_number(),
            1);
  stream.Stop();
  sync_test_change(
      account.get(), "setting", "pinned-extensions",
      R"(["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"])");
  sync_test_flush(account.get());
  Sync(kPreferences);
  EXPECT_EQ(files->service->GetList(kPins),
            base::ListValue().Append(a).Append(b));
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_F(PreferenceSync, OnlyUserDefaultAndEmptySelectionDeletes) {
  constexpr char guid[] = "485bf7d3-0215-45af-87dc-538868000001";
  files->policy->SetValue(kDefaultSearch, base::Value("policy"), 0);
  files->extension->SetValue(kDefaultSearch, base::Value("extension"), 0);
  Sync(kPreferences);
  ASSERT_TRUE(stream.trace->commits.empty());
  files->extension->RemoveValue(kDefaultSearch, 0);
  files->policy->RemoveValue(kDefaultSearch, 0);
  files->service->SetString(kDefaultSearch, guid);
  stream.Wait();
  ASSERT_TRUE(sync_test_entry(account.get(), "setting", "default-search",
                              R"("485bf7d3-0215-45af-87dc-538868000001")"));
  files->service->SetString(kDefaultSearch, "");
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  EXPECT_TRUE(stream.trace->commits.back().deleted());
  EXPECT_TRUE(
      sync_test_entry(account.get(), "setting", "default-search", nullptr));
}

TEST_F(PreferenceSync, OnlyDurableUserChoices) {
  auto wildcard = Pattern::Wildcard();
  const auto site = Pattern::FromString(kSite);
  files->service->SetString(kDefaultSearch, "");
  files->service->SetString("unrelated", "private");
  ChromeZoomLevelPrefs isolated(files->service.get(), files->dir,
                                files->dir.AppendASCII("isolated"), nullptr);
  content::HostZoomMapImpl map;
  isolated.InitHostZoomMap(&map);
  isolated.SetDefaultZoomLevelPref(Level(125));
  map.SetZoomLevelForHost(kHost, Level(200));
  content_settings::ContentSettingConstraints expires;
  expires.set_lifetime(base::Hours(1));
  files->permissions->SetContentSettingCustomScope(
      site, wildcard, Type::NOTIFICATIONS, CONTENT_SETTING_ALLOW, expires);
  content_settings::ContentSettingConstraints once;
  once.set_session_model(content_settings::mojom::SessionModel::ONE_TIME);
  files->permissions->SetContentSettingCustomScope(
      site, wildcard, Type::MEDIASTREAM_CAMERA, CONTENT_SETTING_ALLOW, once);
  files->permissions->SetWebsiteSettingCustomScope(
      site, wildcard, Type::USB_CHOOSER_DATA,
      base::Value(base::DictValue().Set("device", "private")));
  files->permissions->SetWebsiteSettingCustomScope(
      site, wildcard, Type::PERMISSION_AUTOBLOCKER_DATA,
      base::Value(base::DictValue().Set("embargo", true)));
  files->permissions->SetContentSettingCustomScope(
      Pattern::FromString("file:///tmp/private"), wildcard, Type::IMAGES,
      CONTENT_SETTING_BLOCK);
  auto otr = base::MakeRefCounted<HostContentSettingsMap>(
      files->service.get(), true, true, false, false);
  otr->SetContentSettingCustomScope(site, wildcard, Type::POPUPS,
                                    CONTENT_SETTING_ALLOW);
  {
    PreferenceRecorder private_recorder(kPreferences, *files->service, *otr,
                                        *files->defaults, *files->zoom,
                                        *files->translate);
    EXPECT_TRUE(private_recorder.change_processor()->GetError());
  }
  otr->ShutdownOnUIThread();
  for (auto store : {kPreferences, kSecure}) {
    Sync(store);
    EXPECT_TRUE(stream.trace->commits.empty());
    EXPECT_TRUE(files->Read(store).entities.empty());
  }
  Sync(kPreferences);
  files->permissions->SetContentSettingCustomScope(site, wildcard, Type::POPUPS,
                                                   CONTENT_SETTING_ALLOW);
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().specifics().preference().name(),
            "permission\npopups\nhttps://one.example:443\n*");
}

TEST_F(PreferenceSync, RegisteredChoicesAgreeWithRust) {
  using LevelType = prefs::mojom::TrackedPreferenceMetadata::EnforcementLevel;
  std::set<std::string> secure;
  for (const auto& item : chrome_prefs::GetProfileTrackingConfiguration()) {
    if (item->enforcement_level == LevelType::ENFORCE_ON_LOAD)
      secure.insert(item->name);
  }
  ASSERT_TRUE(secure.contains(PreferenceRecorder::MetadataPath(kSecure)));
  ASSERT_FALSE(secure.contains(PreferenceRecorder::MetadataPath(kPreferences)));
  auto check = [&](const std::string& path, const std::string& key,
                   const char* sample) {
    EXPECT_EQ(sync_test_pref_store(key.c_str(), sample),
              secure.contains(path) ? kSecure : kPreferences)
        << path;
  };
  auto all = ChromeSyncablePrefsDatabase().GetAllSyncablePrefsForTest();
  size_t total = 0;
  for (const auto& [name, details] : all) {
    const std::string path(name);
    const bool include = PreferenceRecorder::IsSetting(name);
    LOG(INFO) << "Preference " << details.syncable_pref_id() << " "
              << (include ? "user " : "exclude ") << path;
    if (!include)
      continue;
    ++total;
    const char* sample = name == prefs::kRestoreOnStartup ||
                                 name == "profile.cookie_controls_mode"
                             ? "1"
                         : name == "intl.selected_languages" ? "\"en\""
                                                             : "true";
    check(path, "setting\n" + path, name == kPins ? "[]" : sample);
  }
  ASSERT_GT(total, 30u);
  for (auto path :
       {kSpell, prefs::kCurrentThemeID, prefs::kAutogeneratedThemeColor,
        prefs::kUserColor, prefs::kBrowserColorScheme,
        prefs::kBrowserColorVariant, prefs::kGrayscaleThemeEnabled,
        prefs::kBrowserFollowsSystemThemeColors}) {
    EXPECT_TRUE(PreferenceRecorder::IsSetting(path));
    check(path, std::string("setting\n") + path, "[]");
  }
  for (const char* path : kPrivacy) {
    EXPECT_TRUE(PreferenceRecorder::IsSetting(path));
    check(path, std::string("setting\n") + path, "false");
  }
  check(prefs::kPartitionDefaultZoomLevel, "setting\nzoom", "110");
  check(prefs::kPartitionPerHostZoomLevels, "site-setting\nzoom\none.example",
        "125");
  check(webkit::kWebKitOriginsPref, "site-setting\nengine\none.example",
        "\"webkit\"");
  check("translate_site_blocklist_with_time",
        "site-setting\ntranslate\none.example", "\"never\"");
  for (auto* permission :
       *content_settings::PermissionSettingsRegistry::GetInstance()) {
    auto* info = permission->website_settings_info();
    auto prefix = "permission\n" + info->name() + "\n";
    check(info->pref_name(), prefix + "https://one.example:443\n*",
          R"({"state":"block"})");
    check(info->default_value_pref_name(), prefix + "*\n*",
          R"({"state":"block"})");
    LOG(INFO) << "Permission " << info->name() << " " << info->pref_name()
              << " " << info->default_value_pref_name();
  }
}

TEST_F(PreferenceSync, NormalizedChoicesNeverEcho) {
  files->defaults->SetDefaultZoomLevelPref(Level(125));
  files->permissions->SetDefaultContentSetting(Type::NOTIFICATIONS,
                                               CONTENT_SETTING_BLOCK);
  files->service->SetList(webkit::kWebKitOriginsPref,
                          base::ListValue().Append("https://one.example"));
  Sync(kPreferences);
  ASSERT_EQ(stream.trace->commits.size(), 3u);
  stream.trace->commits.clear();
  sync_test_change(account.get(), "setting", "zoom", nullptr);
  stream.Wait();
  EXPECT_DOUBLE_EQ(files->zoom->GetDefaultZoomLevel(), 0);
  EXPECT_FALSE(files->Read(kPreferences).entities.contains("setting\nzoom"));
  sync_test_change(account.get(), "permission", "notifications\n*\n*",
                   R"({"state":"ask"})");
  stream.Wait();
  EXPECT_EQ(files->permissions->GetDefaultContentSetting(Type::NOTIFICATIONS),
            CONTENT_SETTING_ASK);
  sync_test_change(account.get(), "site-setting", "engine\none.example",
                   "\"chromium\"");
  stream.Wait();
  EXPECT_FALSE(webkit::IsOriginRemembered(
      files->service->GetList(webkit::kWebKitOriginsPref), GURL(kSite)));
  EXPECT_TRUE(stream.trace->commits.empty());
  Restart();
  Sync(kPreferences);
  EXPECT_TRUE(stream.trace->commits.empty());
  auto disk = files->Read(kPreferences);
  EXPECT_TRUE(disk.kept.contains("permission\nnotifications\n*\n*"));
  EXPECT_TRUE(disk.kept.contains("site-setting\nengine\none.example"));
}

TEST_F(PreferenceSync, ReentrantUserChangeSurvivesApply) {
  Sync(kPreferences);
  PrefChangeRegistrar listener;
  listener.Init(files->service.get());
  listener.Add(prefs::kEnableDoNotTrack, base::BindLambdaForTesting([&] {
                 files->service->SetInteger(prefs::kUserColor, 456);
               }));
  sync_test_change(account.get(), "setting", "do-not-track", "true");
  stream.Wait();
  auto disk = files->Read(kPreferences);
  EXPECT_EQ(disk.Entry(Name(kPreferences)).sequence_number(), 0);
  EXPECT_EQ(disk.Entry(std::string("setting\n") + prefs::kUserColor)
                .sequence_number(),
            1);
  EXPECT_EQ(disk.file.FindIntByDottedPath(prefs::kUserColor), 456);
  listener.Reset();
  Sync(kPreferences);
  EXPECT_EQ(sync_test_count(account.get(), "setting"), 2u);
}

class PreferenceRace : public PreferenceSync,
                       public testing::WithParamInterface<int> {};
TEST_P(PreferenceRace, UnseenUpdateKeepsOldBase) {
  const int test = GetParam();
  Store store = test == 3 || test == 4 ? kSecure : kPreferences;
  auto local = [&](bool before) {
    switch (test) {
      case 0:
      case 5:
        if (!before && test == 5)
          files->service->ClearPref(prefs::kUserColor);
        else
          files->service->SetInteger(prefs::kUserColor, before ? 10 : 20);
        break;
      case 1:
        files->zoom->SetZoomLevelForHost(kHost, Level(before ? 110 : 125));
        break;
      case 2:
        files->permissions->SetContentSettingCustomScope(
            Pattern::FromString(kSite), Pattern::Wildcard(),
            Type::NOTIFICATIONS,
            before ? CONTENT_SETTING_ALLOW : CONTENT_SETTING_BLOCK);
        break;
      default:
        if (before)
          files->service->SetString(prefs::kHomePage, "https://one.example/");
        else if (test == 3)
          files->service->SetString(prefs::kHomePage, "https://local.example/");
        else
          files->service->ClearPref(prefs::kHomePage);
    }
  };
  local(true);
  Sync(store);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  auto name = stream.trace->commits.front().specifics().preference().name();
  auto before = files->Read(store);
  auto version = before.Entry(name).server_version();
  ASSERT_GT(version, 0);
  base::RunLoop loop;
  stream.trace->pause_reply = SyncChannel::Reply::kUpdates;
  stream.trace->reached = loop.QuitClosure();
  if (test == 0 || test == 5)
    sync_test_change(account.get(), "setting",
                     "x-chromium.browser.theme.user_color2", "30");
  else if (test == 1)
    sync_test_change(account.get(), "site-setting", "zoom\none.example", "150");
  else if (test == 2)
    sync_test_change(account.get(), "permission",
                     "notifications\nhttps://one.example\n*",
                     R"({"state":"ask"})");
  else
    sync_test_change(account.get(), "setting", "x-chromium.homepage",
                     "\"https://remote.example/\"");
  loop.Run();
  ASSERT_TRUE(stream.trace->paused);
  local(false);
  std::move(stream.trace->paused).Run();
  Restart();
  auto after = files->Read(store);
  EXPECT_NE(after.Token(), before.Token());
  auto entry = after.Entry(name);
  EXPECT_EQ(entry.server_version(), version);
  EXPECT_EQ(entry.is_deleted(), test >= 4);
  EXPECT_GT(entry.sequence_number(), entry.acked_sequence_number());
  Sync(store);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  auto& wire = stream.trace->commits.front();
  EXPECT_EQ(wire.version(), version);
  EXPECT_EQ(wire.deleted(), test >= 4);
  if (test < 4) {
    auto expected = std::vector<std::string>{
        "20", "125", R"({"state":"block"})", "\"https://local.example/\""};
    EXPECT_EQ(wire.specifics().preference().value(), expected.at(test));
  }
}
INSTANTIATE_TEST_SUITE_P(Recovery, PreferenceRace, testing::Range(0, 6));

TEST_P(PreferenceFile, EqualMillisecondEditsConverge) {
  auto store = GetParam();
  Sync(store);
  Switch();
  Sync(store);
  stream.Stop();
  // Both profiles are joined and disconnected. Freeze only the two local
  // writes so no delivery can order the two edits by wall time.
  other->Open();
  static base::Time when;
  when = base::Time::Now();
  {
    base::subtle::ScopedTimeClockOverrides clock([] { return when; }, nullptr,
                                                 nullptr);
    files->service->SetBoolean(Path(store), true);
    other->service->SetBoolean(Path(store), false);
  }
  auto first = files->Read(store).Entry(Name(store));
  auto second = other->Read(store).Entry(Name(store));
  ASSERT_EQ(first.modification_time(), second.modification_time());
  ASSERT_GT(first.modification_time(), 0);
  other->Close();
  Sync(store);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  Switch();
  Sync(store);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().mtime(), first.modification_time());
  Switch();
  Sync(store);
  auto winner = files->Read(store).file.FindBoolByDottedPath(Path(store));
  ASSERT_TRUE(winner.has_value());
  Switch();
  Sync(store);
  EXPECT_EQ(files->Read(store).file.FindBoolByDottedPath(Path(store)), winner);
  EXPECT_TRUE(stream.trace->commits.empty());
}

}  // namespace
}  // namespace tangent::sync_test
