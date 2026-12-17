// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/service_recorder.h"

#include <deque>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/memory/weak_ptr.h"
#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/bind_post_task.h"
#include "base/task/thread_pool.h"
#include "base/test/bind.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/test_future.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "chrome/browser/extensions/api/storage/sync_storage_backend.h"
#include "chrome/browser/extensions/api/storage/sync_value_store_cache.h"
#include "chrome/browser/extensions/extension_service.h"
#include "chrome/browser/extensions/extension_service_test_base.h"
#include "chrome/browser/extensions/sync/extension_sync_service.h"
#include "chrome/browser/extensions/sync/extension_sync_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/search_engines/template_url_service_factory.h"
#include "chrome/browser/spellchecker/spellcheck_custom_dictionary.h"
#include "chrome/browser/sync/sync_service_factory.h"
#include "chrome/browser/ui/zoom/chrome_zoom_level_prefs.h"
#include "chrome/browser/webdata_services/web_data_service_factory.h"
#include "chrome/common/chrome_constants.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/os_crypt/async/browser/test_utils.h"
#include "components/pref_registry/pref_registry_syncable.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/testing_pref_service.h"
#include "components/search_engines/choice_made_location.h"
#include "components/search_engines/default_search_manager.h"
#include "components/search_engines/keyword_table.h"
#include "components/search_engines/search_engines_pref_names.h"
#include "components/search_engines/search_terms_data.h"
#include "components/search_engines/template_url_data_util.h"
#include "components/search_engines/template_url_service_client.h"
#include "components/search_engines/template_url_service_test_util.h"
#include "components/sync/base/client_tag_hash.h"
#include "components/sync/base/features.h"
#include "components/sync/base/pref_names.h"
#include "components/sync/model/data_type_store_service_impl.h"
#include "components/sync/model/metadata_batch.h"
#include "components/sync/model/string_ordinal.h"
#include "components/sync/test/test_sync_service.h"
#include "components/translate/core/browser/translate_prefs.h"
#include "components/value_store/leveldb_value_store.h"
#include "components/value_store/value_store_factory_impl.h"
#include "components/webdata/common/web_database_service.h"
#include "content/browser/host_zoom_map_impl.h"
#include "content/public/test/browser_task_environment.h"
#include "content/public/test/test_content_client_initializer.h"
#include "extensions/browser/api/storage/backend_task_runner.h"
#include "extensions/browser/api/storage/storage_frontend.h"
#include "extensions/browser/api/storage/value_store_util.h"
#include "extensions/browser/disable_reason.h"
#include "extensions/browser/extension_prefs.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/pending_extension_manager.h"
#include "extensions/browser/permissions/permissions_updater.h"
#include "extensions/browser/permissions/scripting_permissions_modifier.h"
#include "extensions/browser/uninstall_reason.h"
#include "extensions/browser/unloaded_extension_reason.h"
#include "extensions/common/constants.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_builder.h"
#include "extensions/common/extension_urls.h"
#include "tangent/browser/sync/preference_recorder.h"
#include "tangent/browser/sync/sync_profile_test_process.h"
#include "tangent/browser/sync/sync_test_support.h"
#include "ui/base/resource/resource_bundle.h"

namespace tangent::sync_test {
namespace {

using Result = SyncConnection::Result;
using Type = syncer::DataType;
using Backend = extensions::SyncStorageBackend;
using Storage = value_store::ValueStore;
using syncer::DICTIONARY;
using syncer::EXTENSION_SETTINGS;

extern "C" bool sync_test_entry(const Account*,
                                const char*,
                                const char*,
                                const char*);
extern "C" size_t sync_test_device(const Account*, char*, size_t);

constexpr char kExtension[] = "abcdefghijklmnopabcdefghijklmnop";
constexpr char kData[] = "extension-data";
constexpr char kWord[] = "word";

std::string DataName(std::string key) {
  return std::string(kExtension) + "\n" + key;
}

// Waiting for a channel reply alone says nothing about a posted model task.
// Every inspection below either runs on that sequence or drains it first.
struct ServiceStream {
  void Start(ServiceRecorder& recorder,
             Account* account,
             Type type,
             const char* profile = kProfile) {
    Open(recorder.Delegate(), recorder.Delegate(), account, type, profile, 0);
  }

  void Open(std::unique_ptr<syncer::DataTypeControllerDelegate> full,
            std::unique_ptr<syncer::DataTypeControllerDelegate> transport,
            Account* account,
            Type type,
            const char* profile,
            uint32_t store) {
    Stop();
    auto controller = std::make_unique<syncer::DataTypeController>(
        type, std::move(full), std::move(transport));
    control = controller.get();
    auto channel = std::make_unique<Observed>(
        SyncChannel::Create(*sync_test_port(account), profile, type, store));
    trace = channel.get();
    std::string id(128, '\0');
    size_t size = sync_test_device(account, id.data(), id.size());
    ASSERT_LE(size, id.size());
    connection = std::make_unique<SyncConnection>(
        std::move(controller), std::move(channel), id.substr(0, size),
        base::BindLambdaForTesting([this](Result result, std::string error) {
          replies.emplace_back(result, error);
          if (waiting) {
            std::move(waiting).Run();
          }
        }));
    connection->Start();
  }

  void Wait(Result expected = Result::kDelivered) {
    if (replies.empty()) {
      base::RunLoop loop;
      waiting = loop.QuitClosure();
      loop.Run();
    }
    ASSERT_FALSE(replies.empty());
    EXPECT_EQ(replies.front().first, expected) << replies.front().second;
    replies.pop_front();
  }

  void CutAt(Cut cut) {
    Interrupt(cut, [] {});
  }

  template <typename Operation>
  void Interrupt(Cut cut, Operation edit) {
    if (cut == Cut::kAfterGive) {
      edit();
      Wait();
      return;
    }
    base::RunLoop loop;
    trace->reached = loop.QuitClosure();
    PauseAt(*trace, cut);
    edit();
    loop.Run();
    ASSERT_TRUE(trace->paused);
  }

  template <typename Operation>
  void Retry(Account* account, Operation edit) {
    const int before = trace->updates;
    const int signals = trace->signals;
    trace->commits.clear();
    sync_test_fault(account, true);
    edit();
    Wait(Result::kRetry);
    sync_test_fault(account, false);
    ASSERT_EQ(trace->updates, before);
    Wait();
    ASSERT_EQ(trace->commits.size(), 2u);
    EXPECT_GT(trace->signals, signals);
    const auto& first = trace->commits.front();
    const auto& again = trace->commits.back();
    EXPECT_EQ(first.client_tag_hash(), again.client_tag_hash());
    EXPECT_EQ(first.version(), again.version());
    EXPECT_EQ(first.specifics().SerializeAsString(),
              again.specifics().SerializeAsString());
  }

  void Stop() {
    control = nullptr;
    trace = nullptr;
    connection.reset();
    replies.clear();
  }
  ~ServiceStream() { Stop(); }

  std::unique_ptr<SyncConnection> connection;
  raw_ptr<Observed> trace = nullptr;
  raw_ptr<syncer::DataTypeController> control = nullptr;
  base::OnceClosure waiting;
  std::deque<std::pair<Result, std::string>> replies;
};

// Read the copy through a second handle, after the owner sequence has
// drained. The account's version can already be different at this point.
sync_pb::EntityMetadata Saved(syncer::DataTypeStoreServiceImpl& copy,
                              Type type,
                              const std::string& tag) {
  std::unique_ptr<syncer::DataTypeStore> store;
  base::RunLoop open;
  copy.GetStoreFactory().Run(
      type, base::BindLambdaForTesting(
                [&](const std::optional<syncer::ModelError>& error,
                    std::unique_ptr<syncer::DataTypeStore> result) {
                  EXPECT_FALSE(error);
                  store = std::move(result);
                  open.Quit();
                }));
  open.Run();
  if (!store)
    return {};
  sync_pb::EntityMetadata data;
  base::RunLoop read;
  store->ReadAllMetadata(base::BindLambdaForTesting(
      [&](const std::optional<syncer::ModelError>& error,
          std::unique_ptr<syncer::MetadataBatch> batch) {
        EXPECT_FALSE(error);
        auto hash = syncer::ClientTagHash::FromUnhashed(type, tag).value();
        if (batch && batch->GetAllMetadata().contains(hash))
          data = *batch->GetAllMetadata().at(hash);
        else
          ADD_FAILURE() << "No metadata for " << tag;
        read.Quit();
      }));
  read.Run();
  return data;
}

void VerifyFailureIsolation(ServiceStream& failing,
                            Account* account,
                            base::test::TaskEnvironment& tasks) {
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  TestingPrefServiceSimple prefs;
  prefs.registry()->RegisterBooleanPref(
      syncer::prefs::internal::kMigrateReadingListFromLocalToAccount, false);
  prefs.registry()->RegisterBooleanPref(
      syncer::prefs::internal::kWipedAppsAndAppSettingsData, true);
  // Search's TaskEnvironment has a UI pump but no BrowserThread. Use
  // the real extensions file runner as the independent model sequence.
  auto backend = extensions::GetBackendTaskRunner();
  std::unique_ptr<Backend> storage;
  auto on_backend = [&](auto task) {
    base::RunLoop loop;
    backend->PostTaskAndReply(FROM_HERE, base::BindLambdaForTesting(task),
                              loop.QuitClosure());
    loop.Run();
  };
  on_backend([&] {
    storage = std::make_unique<Backend>(
        base::MakeRefCounted<value_store::ValueStoreFactoryImpl>(dir.GetPath()),
        value_store::QuotaEnforcer::Limits{102400, 8192, 512},
        extensions::SequenceBoundSettingsChangedCallback(base::DoNothing()),
        EXTENSION_SETTINGS, base::DoNothing(), dir.GetPath());
  });
  syncer::DataTypeStoreServiceImpl copy(dir.GetPath(), &prefs);
  {
    ServiceRecorder recorder(
        EXTENSION_SETTINGS, copy.GetStoreFactory(), backend,
        base::BindOnce(&Backend::AsWeakPtr, base::Unretained(storage.get())));
    ServiceStream other;
    other.Start(recorder, account, EXTENSION_SETTINGS, kSecond);
    other.Wait();
    failing.control->ReportBridgeErrorForTest();
    failing.Wait(Result::kFailed);
    on_backend([&] {
      EXPECT_TRUE(storage->GetStorage(kExtension)
                      ->Set(Storage::DEFAULTS, "independent", base::Value(7))
                      .status()
                      .ok());
    });
    other.Wait();
    auto key = DataName("independent");
    EXPECT_TRUE(
        sync_test_record(account, true, kData, key.c_str(), R"({"data":7})"));
    EXPECT_TRUE(sync_test_entry(account, kData, key.c_str(), nullptr));
    other.Stop();
    tasks.RunUntilIdle();
  }
  on_backend([&] { storage.reset(); });
}

class ServiceSync : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    profile = dir.GetPath().AppendASCII("profile");
    ASSERT_TRUE(base::CreateDirectory(profile));
    prefs.registry()->RegisterBooleanPref(
        syncer::prefs::internal::kMigrateReadingListFromLocalToAccount, false);
    prefs.registry()->RegisterBooleanPref(
        syncer::prefs::internal::kWipedAppsAndAppSettingsData, true);
    account.reset(
        sync_test_new(dir.GetPath().AppendASCII("sync").value().c_str()));
  }

  void Open(Type type, bool record = true) {
    current = type;
    if (type == EXTENSION_SETTINGS) {
      OnBackend([&] {
        storage = std::make_unique<Backend>(
            base::MakeRefCounted<value_store::ValueStoreFactoryImpl>(profile),
            value_store::QuotaEnforcer::Limits{102400, 8192, 512},
            extensions::SequenceBoundSettingsChangedCallback(base::DoNothing()),
            EXTENSION_SETTINGS, base::DoNothing(), profile);
      });
    } else {
      dictionary = std::make_unique<SpellcheckCustomDictionary>(profile);
      dictionary->Load();
      tasks.RunUntilIdle();
      ASSERT_TRUE(dictionary->IsLoaded());
    }
    if (record) {
      Record();
    }
  }

  void Record() {
    copy = std::make_unique<syncer::DataTypeStoreServiceImpl>(profile, &prefs);
    auto sequence = current == EXTENSION_SETTINGS
                        ? extensions::GetBackendTaskRunner()
                        : base::SequencedTaskRunner::GetCurrentDefault();
    recorder = std::make_unique<ServiceRecorder>(
        current, copy->GetStoreFactory(), sequence,
        base::BindOnce(
            [](syncer::SyncableService* service) {
              return service->AsWeakPtr();
            },
            base::Unretained(
                current == EXTENSION_SETTINGS
                    ? static_cast<syncer::SyncableService*>(storage.get())
                    : static_cast<syncer::SyncableService*>(
                          dictionary.get()))));
    tasks.RunUntilIdle();
  }

  void Close() {
    stream.Stop();
    tasks.RunUntilIdle();
    recorder.reset();
    tasks.RunUntilIdle();
    copy.reset();
    if (storage) {
      OnBackend([&] { storage.reset(); });
    }
    dictionary.reset();
    tasks.RunUntilIdle();
  }

  void TearDown() override { Close(); }

  void Restart(bool empty = false, bool record = true) {
    Close();
    sync_test_restart(account.get(), empty);
    Open(current, record);
  }

  void Connect() {
    stream.Start(*recorder, account.get(), current);
    stream.Wait();
    tasks.RunUntilIdle();
  }

  template <class F>
  void OnBackend(F operation) {
    base::RunLoop loop;
    extensions::GetBackendTaskRunner()->PostTaskAndReply(
        FROM_HERE, base::BindLambdaForTesting(operation), loop.QuitClosure());
    loop.Run();
  }

  void Write(const std::string& key, int value) {
    OnBackend([&] {
      auto result = storage->GetStorage(kExtension)
                        ->Set(Storage::DEFAULTS, key, base::Value(value));
      ASSERT_TRUE(result.status().ok()) << result.status().message;
    });
  }

  base::DictValue Read() {
    base::DictValue values;
    OnBackend([&] {
      auto result = storage->GetStorage(kExtension)->Get();
      ASSERT_TRUE(result.status().ok());
      values = result.PassSettings();
    });
    return values;
  }

  base::FilePath StoragePath() const {
    return profile.Append(extensions::kSyncExtensionSettingsDirectoryName)
        .AppendASCII(kExtension);
  }

  std::vector<std::string> Pending() {
    std::vector<std::string> keys;
    OnBackend([&] {
      value_store::LeveldbValueStore db(
          extensions::kSettingsDatabaseUMAClientName, StoragePath());
      ASSERT_TRUE(db.ReadPendingKeys(&keys).ok());
    });
    return keys;
  }

  bool Entry(const char* kind, const std::string& name, const char* expected) {
    return sync_test_entry(account.get(), kind, name.c_str(), expected);
  }
  void Remote(const char* kind, const std::string& name, const char* data) {
    sync_test_change(account.get(), kind, name.c_str(), data);
    sync_test_flush(account.get());
  }

  content::BrowserTaskEnvironment tasks;
  content::TestContentClientInitializer clients;
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(20)};
  base::ScopedTempDir dir;
  base::FilePath profile;
  TestingPrefServiceSimple prefs;
  AccountPtr account{nullptr, sync_test_drop};
  Type current = syncer::UNSPECIFIED;
  std::unique_ptr<Backend> storage;
  std::unique_ptr<SpellcheckCustomDictionary> dictionary;
  std::unique_ptr<syncer::DataTypeStoreServiceImpl> copy;
  std::unique_ptr<ServiceRecorder> recorder;
  ServiceStream stream;
};

TEST_F(ServiceSync, ProfileClosesWhileExtensionStorageLoads) {
  Open(EXTENSION_SETTINGS, false);
  syncer::DataTypeStore::InitCallback pending;
  recorder = std::make_unique<ServiceRecorder>(
      current,
      base::BindLambdaForTesting(
          [&](Type, syncer::DataTypeStore::InitCallback callback) {
            pending = std::move(callback);
          }),
      extensions::GetBackendTaskRunner(),
      base::BindOnce(&Backend::AsWeakPtr, base::Unretained(storage.get())));
  stream.Start(*recorder, account.get(), current);
  tasks.RunUntilIdle();
  ASSERT_EQ(stream.control->state(), syncer::DataTypeController::MODEL_STARTING);
  auto delegate = stream.control->GetDelegateForTesting(syncer::SyncMode::kFull)
                      ->GetWeakPtr();
  auto counts = recorder->Delegate();

  // ProfileImpl destroys its recorders before StorageFrontend posts cache
  // deletion on this same backend. The controller still owns its delegates.
  recorder.reset();
  extensions::GetBackendTaskRunner()->PostTask(
      FROM_HERE, base::BindLambdaForTesting([&] {
        ASSERT_TRUE(pending);
        EXPECT_TRUE(pending.IsCancelled());
        pending.Reset();
        storage.reset();
      }));
  counts->GetUnsyncedDataCount(
      base::BindOnce([](size_t) { ADD_FAILURE() << "closed model"; }));
  stream.Stop();
  tasks.RunUntilIdle();
  EXPECT_FALSE(delegate);
}

TEST_F(ServiceSync, ExtensionDataJoinUnopenedStore) {
  Remote(kData, DataName("remote"), R"({"data":{"nested":[null,false,7]}})");
  Open(EXTENSION_SETTINGS, false);
  Write("local", 5);
  Close();
  Open(EXTENSION_SETTINGS);
  Connect();
  ASSERT_TRUE(Entry(kData, DataName("local"), R"({"data":5})"));
  ASSERT_EQ(sync_test_count(account.get(), kData), 2u);
  Restart();
  auto values = Read();
  EXPECT_EQ(values.FindInt("local"), 5);
  auto* list = values.FindListByDottedPath("remote.nested");
  ASSERT_TRUE(list);
  ASSERT_EQ(list->size(), 3u);
  EXPECT_TRUE((*list)[0].is_none());
  EXPECT_FALSE((*list)[1].GetBool());
  EXPECT_EQ((*list)[2].GetInt(), 7);
  Connect();
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_F(ServiceSync, PendingSetClearAndReplaceSurviveOwnerFirst) {
  Open(EXTENSION_SETTINGS);
  Write("edit", 1);
  Write("gone", 2);
  Connect();
  ASSERT_EQ(sync_test_count(account.get(), kData), 2u);
  Restart(false, false);
  OnBackend([&] {
    auto* db = storage->GetStorage(kExtension);
    ASSERT_TRUE(db->Clear().status().ok());
    EXPECT_EQ(db->GetBytesInUse(), 0u);
    EXPECT_TRUE(db->GetKeys().settings().empty());
  });
  Write("edit", 3);
  Write("new", 4);
  Close();
  EXPECT_EQ(Pending(), (std::vector<std::string>{"edit", "gone", "new"}));
  Open(EXTENSION_SETTINGS);
  Connect();
  EXPECT_EQ(Read().size(), 2u);
  EXPECT_TRUE(Entry(kData, DataName("edit"), R"({"data":3})"));
  EXPECT_TRUE(Entry(kData, DataName("new"), R"({"data":4})"));
  EXPECT_TRUE(Entry(kData, DataName("gone"), nullptr));
  Close();
  EXPECT_TRUE(Pending().empty());
}

TEST_F(ServiceSync, PendingFirstKeyAndLastRemoval) {
  Open(EXTENSION_SETTINGS);
  Connect();
  Restart(false, false);
  Write("one", 9);
  Restart();
  Connect();
  ASSERT_TRUE(Entry(kData, DataName("one"), R"({"data":9})"));
  Restart(false, false);
  OnBackend([&] {
    EXPECT_TRUE(storage->GetStorage(kExtension)->Remove("one").status().ok());
  });
  Restart();
  Connect();
  ASSERT_TRUE(Entry(kData, DataName("one"), nullptr));
  Restart();
  EXPECT_TRUE(Read().empty());
}

TEST_F(ServiceSync, UninstallConfirmsLastKeys) {
  Open(EXTENSION_SETTINGS);
  Write("gone", 3);
  Connect();
  ASSERT_TRUE(Entry(kData, DataName("gone"), R"({"data":3})"));
  ASSERT_TRUE(base::DirectoryExists(StoragePath()));
  OnBackend([&] { storage->DeleteStorage(kExtension); });
  stream.Wait();
  tasks.RunUntilIdle();
  EXPECT_TRUE(Entry(kData, DataName("gone"), nullptr));
  EXPECT_FALSE(base::PathExists(StoragePath()));
}

TEST_F(ServiceSync, ImmediateReinstallKeepsNewStorage) {
  Open(EXTENSION_SETTINGS);
  Write("gone", 3);
  Connect();
  ASSERT_TRUE(Entry(kData, DataName("gone"), R"({"data":3})"));
  OnBackend([&] {
    storage->DeleteStorage(kExtension);
    // Reinstall before the backend can run the uninstall confirmation.
    auto* db = storage->GetStorage(kExtension);
    ASSERT_TRUE(db->Set(Storage::DEFAULTS, "new", base::Value(4)).status().ok());
  });
  stream.Wait();
  tasks.RunUntilIdle();
  EXPECT_TRUE(Entry(kData, DataName("gone"), nullptr));
  EXPECT_TRUE(Entry(kData, DataName("new"), R"({"data":4})"));
  Restart();
  auto values = Read();
  EXPECT_FALSE(values.contains("gone"));
  EXPECT_EQ(values.FindInt("new"), 4);
}

TEST_F(ServiceSync, StorageNeverExposesMarksOrChargesQuota) {
  Open(EXTENSION_SETTINGS, false);
  Write("", 4);
  Write(std::string("a\0b", 3), 8);
  Restart(false, false);
  OnBackend([&] {
    auto* db = storage->GetStorage(kExtension);
    EXPECT_EQ(db->GetKeys().settings().size(), 2u);
    EXPECT_EQ(db->GetBytesInUse(), 5u);
    EXPECT_EQ(db->Get().settings().FindInt(""), 4);
    EXPECT_EQ(db->Get().settings().FindInt(std::string("a\0b", 3)), 8);
  });
  Close();
  EXPECT_EQ(Pending(), (std::vector<std::string>{"", std::string("a\0b", 3)}));
}

TEST_F(ServiceSync, LocalWriteWhileGiveIsInFlight) {
  Open(EXTENSION_SETTINGS);
  Write("key", 1);
  Connect();
  stream.Stop();
  tasks.RunUntilIdle();
  auto version =
      Saved(*copy, current, std::string(kExtension) + "/key").server_version();
  ASSERT_GT(version, 0);
  Remote(kData, DataName("key"), R"({"data":2})");
  stream.Start(*recorder, account.get(), current);
  stream.CutAt(Cut::kBeforeGive);
  Write("key", 3);
  std::move(stream.trace->paused).Run();
  stream.Wait();
  tasks.RunUntilIdle();
  ASSERT_FALSE(stream.trace->commits.empty());
  const auto& edit = stream.trace->commits.front();
  EXPECT_EQ(edit.specifics().extension_setting().value(), "3");
  EXPECT_EQ(edit.version(), version);
  Restart();
  Connect();
  EXPECT_TRUE(Entry(kData, DataName("key"), R"({"data":3})"));
  EXPECT_EQ(Read().FindInt("key"), 3);
}

TEST_F(ServiceSync, IncomingDeleteDoesNotReappearFromEmptyCopy) {
  Open(EXTENSION_SETTINGS);
  Write("last", 1);
  Connect();
  stream.Stop();
  tasks.RunUntilIdle();
  Remote(kData, DataName("last"), nullptr);
  Connect();
  EXPECT_TRUE(Read().empty());
  EXPECT_TRUE(stream.trace->commits.empty());
  Restart();
  Connect();
  EXPECT_TRUE(Read().empty());
  EXPECT_TRUE(Entry(kData, DataName("last"), nullptr));
}

TEST_F(ServiceSync, WordRemovedBeforeFirstSignIn) {
  Open(DICTIONARY, false);
  ASSERT_TRUE(dictionary->AddWord("tangentword"));
  ASSERT_TRUE(dictionary->RemoveWord("tangentword"));
  ASSERT_FALSE(dictionary->HasWord("tangentword"));
  Remote(kWord, "tangentword", "true");
  Record();
  Connect();
  EXPECT_TRUE(dictionary->HasWord("tangentword"));
  EXPECT_TRUE(Entry(kWord, "tangentword", "true"));
}

TEST_F(ServiceSync, DictionaryJoinAndKeepWithoutTransport) {
  EXPECT_FALSE(base::FeatureList::IsEnabled(
      syncer::kSpellcheckSeparateLocalAndAccountDictionaries));
  Open(DICTIONARY);
  ASSERT_TRUE(dictionary->AddWord("locally"));
  Remote(kWord, "remotely", "true");
  Connect();
  ASSERT_TRUE(Entry(kWord, "locally", "true"));
  EXPECT_TRUE(dictionary->HasWord("remotely"));
  stream.Stop();
  tasks.RunUntilIdle();
  ASSERT_TRUE(dictionary->AddWord("paused"));
  Restart();
  Connect();
  EXPECT_TRUE(Entry(kWord, "paused", "true"));
  ASSERT_TRUE(dictionary->RemoveWord("locally"));
  stream.Wait();
  EXPECT_TRUE(Entry(kWord, "locally", nullptr));
  Restart();
  EXPECT_EQ(dictionary->GetWords(),
            (std::set<std::string>{"paused", "remotely"}));
}

TEST_F(ServiceSync, DictionaryMoreThanThirteenHundred) {
  std::string words;
  for (int i = 0; i < 1301; ++i) {
    words += "tangent" + base::NumberToString(i) + "\n";
  }
  ASSERT_TRUE(base::WriteFile(profile.Append(chrome::kCustomDictionaryFileName),
                              words));
  Open(DICTIONARY);
  ASSERT_EQ(dictionary->GetWords().size(), 1301u);
  Connect();
  ASSERT_EQ(sync_test_count(account.get(), kWord), 1301u);
  ASSERT_TRUE(dictionary->IsSyncing());
  ASSERT_TRUE(dictionary->AddWord("afterlimit"));
  stream.Wait();
  EXPECT_TRUE(Entry(kWord, "afterlimit", "true"));
}

TEST_F(ServiceSync, DictionaryRemovalBeforeStartAndClear) {
  Open(DICTIONARY);
  ASSERT_TRUE(dictionary->AddWord("remove"));
  ASSERT_TRUE(dictionary->AddWord("stay"));
  Connect();
  Restart(false, false);
  ASSERT_TRUE(dictionary->RemoveWord("remove"));
  Record();
  Connect();
  EXPECT_FALSE(dictionary->HasWord("remove"));
  EXPECT_TRUE(Entry(kWord, "remove", nullptr));
  ASSERT_TRUE(Entry(kWord, "stay", "true"));
  dictionary->Clear();
  stream.Wait();
  EXPECT_TRUE(Entry(kWord, "stay", nullptr));
}

class ServiceCut : public ServiceSync,
                   public testing::WithParamInterface<std::tuple<Type, Cut>> {};

TEST_P(ServiceCut, RecoverJoin) {
  const auto [type, cut] = GetParam();
  Open(type);
  if (type == EXTENSION_SETTINGS) {
    Write("first", 1);
  } else {
    ASSERT_TRUE(dictionary->AddWord("first"));
  }
  stream.Start(*recorder, account.get(), current);
  stream.CutAt(cut);
  ASSERT_FALSE(stream.trace->commits.empty());
  Restart();
  Connect();
  if (type == EXTENSION_SETTINGS) {
    EXPECT_TRUE(Entry(kData, DataName("first"), R"({"data":1})"));
    EXPECT_EQ(Read().FindInt("first"), 1);
  } else {
    EXPECT_TRUE(Entry(kWord, "first", "true"));
    EXPECT_TRUE(dictionary->HasWord("first"));
  }
}

TEST_P(ServiceCut, RecoverEdit) {
  const auto [type, cut] = GetParam();
  Open(type);
  Connect();
  stream.Interrupt(cut, [&] {
    if (type == EXTENSION_SETTINGS)
      Write("second", 2);
    else
      ASSERT_TRUE(dictionary->AddWord("second"));
  });
  ASSERT_FALSE(stream.trace->commits.empty());
  Restart();
  Connect();
  if (type == EXTENSION_SETTINGS) {
    EXPECT_TRUE(Entry(kData, DataName("second"), R"({"data":2})"));
    EXPECT_EQ(Read().FindInt("second"), 2);
  } else {
    EXPECT_TRUE(Entry(kWord, "second", "true"));
    EXPECT_TRUE(dictionary->HasWord("second"));
  }
}

// Take a checkpoint only after the owner and the copy have closed their
// databases. Restoring one side models independent persistence, with no
// dependence on shutdown timing or a particular LevelDB log layout.
class EarlierFile {
 public:
  void Save(base::FilePath original) {
    source_ = std::move(original);
    ASSERT_TRUE(dir_.CreateUniqueTempDir());
    image_ = dir_.GetPath().AppendASCII("before");
    directory_ = base::DirectoryExists(source_);
    ASSERT_TRUE(Copy(source_, image_));
  }
  void Restore() {
    ASSERT_TRUE(base::DeletePathRecursively(source_));
    ASSERT_TRUE(Copy(image_, source_));
  }

 private:
  bool Copy(const base::FilePath& from, const base::FilePath& to) {
    return directory_ ? base::CopyDirectory(from, to, true)
                      : base::CopyFile(from, to);
  }
  base::ScopedTempDir dir_;
  base::FilePath source_;
  base::FilePath image_;
  bool directory_ = false;
};

class ServiceRecovery : public ServiceSync,
                        public testing::WithParamInterface<Type> {
 protected:
  void Add() {
    if (current == EXTENSION_SETTINGS)
      Write("value", 7);
    else
      ASSERT_TRUE(dictionary->AddWord("value"));
  }
  void Remove() {
    if (current == EXTENSION_SETTINGS) {
      OnBackend([&] {
        EXPECT_TRUE(
            storage->GetStorage(kExtension)->Remove("value").status().ok());
      });
    } else {
      ASSERT_TRUE(dictionary->RemoveWord("value"));
    }
  }
  void Verify(bool exists) {
    if (current == EXTENSION_SETTINGS) {
      EXPECT_TRUE(
          Entry(kData, DataName("value"), exists ? R"({"data":7})" : nullptr));
      EXPECT_EQ(Read().contains("value"), exists);
    } else {
      EXPECT_TRUE(Entry(kWord, "value", exists ? "true" : nullptr));
      EXPECT_EQ(dictionary->HasWord("value"), exists);
    }
  }
};

TEST_P(ServiceRecovery, FailedProcessorLeavesOtherProfileRunning) {
  Open(GetParam());
  Connect();
  VerifyFailureIsolation(stream, account.get(), tasks);
}

TEST_P(ServiceRecovery, IncomingOwnerAheadOfCopyReplays) {
  Open(GetParam());
  Connect();
  auto path = copy->GetSyncDataPath();
  Close();
  EarlierFile before;
  before.Save(path);
  if (current == EXTENSION_SETTINGS)
    Remote(kData, DataName("value"), R"({"data":7})");
  else
    Remote(kWord, "value", "true");
  Open(current);
  Connect();
  Verify(true);
  Close();
  before.Restore();
  sync_test_restart(account.get(), false);
  Open(current);
  Connect();
  Verify(true);
  Restart();
  Verify(true);
}

TEST_P(ServiceRecovery, CopyAheadOfOwnerRepairsMissingAddition) {
  Open(GetParam());
  if (current == EXTENSION_SETTINGS)
    Write("baseline", 1);
  else
    ASSERT_TRUE(dictionary->AddWord("baseline"));
  Connect();
  Close();
  EarlierFile before;
  before.Save(
      current == EXTENSION_SETTINGS
          ? profile.Append(extensions::kSyncExtensionSettingsDirectoryName)
          : profile.Append(chrome::kCustomDictionaryFileName));
  Open(current);
  Connect();
  Add();
  stream.Wait();
  Verify(true);
  Close();
  before.Restore();
  Open(current, false);
  if (current == EXTENSION_SETTINGS)
    ASSERT_FALSE(Read().contains("value"));
  else
    ASSERT_FALSE(dictionary->HasWord("value"));
  Record();
  Verify(true);
  Connect();
  Verify(true);
}

TEST_P(ServiceRecovery, DeletionAfterLostCreationAnswer) {
  Open(GetParam());
  Connect();
  stream.Interrupt(Cut::kBeforeConfirmation, [&] { Add(); });
  Restart();
  Verify(true);
  Remove();
  Connect();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  Verify(false);
}

TEST_P(ServiceRecovery, StopWhileLoadingThenRetryWithoutEdit) {
  Open(GetParam());
  stream.Start(*recorder, account.get(), current);
  stream.Stop();
  tasks.RunUntilIdle();
  Connect();
  stream.Retry(account.get(), [&] { Add(); });
  Verify(true);
}

TEST_P(ServiceRecovery, DeleteWhileGivingKeepsThePreviousBase) {
  Open(GetParam());
  Add();
  Connect();
  Verify(true);
  stream.Stop();
  tasks.RunUntilIdle();
  const bool data = current == EXTENSION_SETTINGS;
  const auto tag = data ? std::string(kExtension) + "/value" : "value";
  const auto version = Saved(*copy, current, tag).server_version();
  ASSERT_GT(version, 0);
  if (data) {
    Remote(kData, DataName("value"), R"({"data":9})");
  } else {
    // A word has no editable fields. Fetch a different word on the same page.
    Remote(kWord, "incoming", "true");
  }
  stream.Start(*recorder, account.get(), current);
  stream.CutAt(Cut::kBeforeGive);
  Remove();
  std::move(stream.trace->paused).Run();
  Restart();
  const auto pending = Saved(*copy, current, tag);
  EXPECT_TRUE(pending.is_deleted());
  EXPECT_GT(pending.sequence_number(), pending.acked_sequence_number());
  EXPECT_EQ(pending.server_version(), version);
  Connect();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_EQ(stream.trace->commits.front().version(), version);
  if (!data)
    EXPECT_TRUE(dictionary->HasWord("incoming"));
}

TEST_P(ServiceRecovery, EmptyOwnerIsNotDeletion) {
  Open(GetParam());
  Add();
  Connect();
  Verify(true);
  Close();
  if (current == EXTENSION_SETTINGS) {
    ASSERT_TRUE(base::DeletePathRecursively(
        profile.Append(extensions::kSyncExtensionSettingsDirectoryName)));
  } else {
    ASSERT_TRUE(
        base::WriteFile(profile.Append(chrome::kCustomDictionaryFileName), ""));
  }
  Open(current, false);
  if (current == EXTENSION_SETTINGS) {
    EXPECT_TRUE(Read().empty());
  } else {
    EXPECT_TRUE(dictionary->GetWords().empty());
  }
  Record();
  Connect();
  Verify(true);
}

TEST_P(ServiceRecovery, EmptyAccountRejoins) {
  Open(GetParam());
  Add();
  Connect();
  Verify(true);
  Restart(true);
  Connect();
  EXPECT_FALSE(stream.trace->commits.empty());
  Verify(true);
}

TEST_P(ServiceRecovery, LateAnswerLeavesEditUnconfirmed) {
  Open(GetParam());
  Connect();
  stream.Interrupt(Cut::kBeforeConfirmation, [&] { Add(); });
  auto late = std::move(stream.trace->paused);
  tangent_sync_stop(sync_test_port(account.get()));
  std::move(late).Run();
  Restart();
  Connect();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  Verify(true);
}

INSTANTIATE_TEST_SUITE_P(Services,
                         ServiceRecovery,
                         testing::Values(EXTENSION_SETTINGS, DICTIONARY));

INSTANTIATE_TEST_SUITE_P(
    Services,
    ServiceCut,
    testing::Combine(testing::Values(EXTENSION_SETTINGS, DICTIONARY),
                     testing::Values(Cut::kBeforeCommit,
                                     Cut::kBeforeConfirmation,
                                     Cut::kAfterConfirmation,
                                     Cut::kBeforeGive,
                                     Cut::kAfterGive)));

extern "C" bool sync_test_search_name(const Account*,
                                      const char*,
                                      const char*,
                                      char*,
                                      size_t);
constexpr char kSearch[] = "search";
constexpr char kUrl[] = "http://engine.example/find?q={searchTerms}";
constexpr char kGuid[] = "20000000-0000-4000-8000-000000000002";
constexpr char kRemoteEngine[] =
    R"({"title":"Remote","keyword":"site","url":"http://engine.example/find?q={searchTerms}","suggest_url":"https://engine.example/s?q={searchTerms}"})";

// Chromium's loaded fixture uses :memory:. Keep the same collaborators but
// actually close the keyword database between browser sessions.
class ServiceSearch : public TemplateURLServiceUnitTestBase {
 protected:
  void SetUp() override {
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    ui::ResourceBundle::InitSharedInstanceWithPakPath(
        base::PathService::CheckedGet(base::DIR_EXE)
            .AppendASCII("components_tests_resources.pak"));
    prefs.registry()->RegisterBooleanPref(
        syncer::prefs::internal::kMigrateReadingListFromLocalToAccount, false);
    prefs.registry()->RegisterBooleanPref(
        syncer::prefs::internal::kWipedAppsAndAppSettingsData, true);
    account.reset(
        sync_test_new(dir.GetPath().AppendASCII("sync").value().c_str()));
    TemplateURLServiceUnitTestBase::SetUp();
    Load();
  }
  std::unique_ptr<TemplateURLService> CreateService() override {
    auto ui = task_environment.GetMainThreadTaskRunner();
    database = base::MakeRefCounted<WebDatabaseService>(
        dir.GetPath().AppendASCII("Web Data"), ui,
        base::ThreadPool::CreateSequencedTaskRunner({base::MayBlock()}));
    database->AddTable(std::make_unique<KeywordTable>());
    database->LoadDatabase(crypt.get());
    keywords = base::MakeRefCounted<KeywordWebDataService>(database, ui);
    keywords->Init(base::DoNothing());
    return std::make_unique<TemplateURLService>(
        pref_service(), search_engine_choice_service(),
        prepopulate_data_resolver(), regional_capabilities_service(),
        profile_metrics_service(), std::make_unique<SearchTermsData>(),
        keywords, nullptr, base::RepeatingClosure());
  }
  TemplateURLService& engines() { return template_url_service(); }
  void Load() {
    engines().Load();
    TemplateURLServiceLoadWaiter().WaitForLoadComplete(engines());
    ASSERT_TRUE(engines().loaded());
  }
  void Close() {
    stream.Stop();
    task_environment.RunUntilIdle();
    recorder.reset();
    copy.reset();
    engines().Shutdown();
    keywords->ShutdownOnUISequence();
    keywords.reset();
    database->ShutdownDatabase();
    database.reset();
    task_environment.RunUntilIdle();
  }
  void Restart() {
    Close();
    sync_test_restart(account.get(), false);
    ResetTemplateURLService();
    Load();
  }
  void TearDown() override {
    Close();
    ui::ResourceBundle::CleanupSharedInstance();
  }
  TemplateURL* Add(std::u16string keyword = u"site",
                   const char* address = kUrl) {
    TemplateURLData data;
    data.SetShortName(u"Local");
    data.SetKeyword(keyword);
    data.SetURL(address);
    data.safe_for_autoreplace = false;
    data.is_active = TemplateURLData::ActiveStatus::kTrue;
    data.suggestions_url = "https://engine.example/s?q={searchTerms}";
    return engines().Add(std::make_unique<TemplateURL>(data));
  }
  void Start() {
    if (!recorder) {
      copy = std::make_unique<syncer::DataTypeStoreServiceImpl>(dir.GetPath(),
                                                                &prefs);
      recorder = std::make_unique<ServiceRecorder>(
          syncer::SEARCH_ENGINES, copy->GetStoreFactory(),
          base::SequencedTaskRunner::GetCurrentDefault(),
          base::BindOnce(&TemplateURLService::AsWeakPtr,
                         base::Unretained(&engines())));
    }
    stream.Start(*recorder, account.get(), syncer::SEARCH_ENGINES);
  }
  void Sync() {
    Start();
    stream.Wait();
    task_environment.RunUntilIdle();
  }
  void Remote(const char* id, const char* json) {
    sync_test_change(account.get(), kSearch, id, json);
    sync_test_flush(account.get());
  }
  std::string Find(const char* keyword, const char* url = kUrl) {
    std::string id(36, '\0');
    return sync_test_search_name(account.get(), keyword, url, id.data(),
                                 id.size())
               ? id
               : std::string();
  }
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(20)};
  base::ScopedTempDir dir;
  TestingPrefServiceSimple prefs;
  std::unique_ptr<os_crypt_async::OSCryptAsync> crypt =
      os_crypt_async::GetTestOSCryptAsyncForTesting();
  scoped_refptr<WebDatabaseService> database;
  scoped_refptr<KeywordWebDataService> keywords;
  AccountPtr account{nullptr, sync_test_drop};
  std::unique_ptr<syncer::DataTypeStoreServiceImpl> copy;
  std::unique_ptr<ServiceRecorder> recorder;
  ServiceStream stream;
};

TEST_F(ServiceSearch, FailedProcessorLeavesOtherProfileRunning) {
  Sync();
  VerifyFailureIsolation(stream, account.get(), task_environment);
}

TEST_F(ServiceSearch, JoinLocalEditAndDeletionBeforeStart) {
  auto* engine = Add();
  ASSERT_TRUE(engine);
  const auto guid = engine->sync_guid();
  Sync();
  auto id = Find("site");
  ASSERT_FALSE(id.empty());
  EXPECT_NE(id, guid);
  ASSERT_TRUE(sync_test_entry(
      account.get(), kSearch, id.c_str(),
      R"({"title":"Local","suggest_url":"https://engine.example/s?q={searchTerms}"})"));
  ASSERT_TRUE(engine->GetAccountData());
  stream.Stop();
  task_environment.RunUntilIdle();
  engines().ResetTemplateURL(engine, u"Edited", u"newkey", kUrl);
  Restart();
  Sync();
  EXPECT_EQ(Find("newkey"), id);
  Restart();
  auto* local = engines().GetTemplateURLForGUID(guid);
  ASSERT_TRUE(local);
  engines().Remove(local);
  Sync();
  EXPECT_TRUE(sync_test_entry(account.get(), kSearch, id.c_str(), nullptr));
  EXPECT_FALSE(engines().GetTemplateURLForGUID(guid));
}

TEST_F(ServiceSearch, LateAnswerLeavesEditUnconfirmed) {
  Sync();
  stream.trace->commits.clear();
  stream.Interrupt(Cut::kBeforeConfirmation, [&] { ASSERT_TRUE(Add()); });
  auto late = std::move(stream.trace->paused);
  tangent_sync_stop(sync_test_port(account.get()));
  std::move(late).Run();
  Restart();
  Sync();
  EXPECT_TRUE(std::ranges::any_of(stream.trace->commits, [](const auto& wire) {
    return wire.specifics().search_engine().keyword() == "site";
  }));
  EXPECT_FALSE(Find("site").empty());
}

TEST_F(ServiceSearch, IncomingEnginePersistsAndWaitingDefaultResolves) {
  Sync();
  pref_service().SetString(prefs::kDefaultSearchProviderGUID, kGuid);
  ASSERT_FALSE(engines().GetTemplateURLForGUID(kGuid));
  stream.Stop();
  task_environment.RunUntilIdle();
  Remote(kGuid, kRemoteEngine);
  Sync();
  auto* received = engines().GetTemplateURLForGUID(kGuid);
  ASSERT_TRUE(received);
  EXPECT_EQ(engines().GetDefaultSearchProvider(), received);
  EXPECT_EQ(received->suggestions_url(),
            "https://engine.example/s?q={searchTerms}");
  stream.Stop();
  task_environment.RunUntilIdle();
  recorder->Delegate()->ClearMetadataIfStopped();
  task_environment.RunUntilIdle();
  EXPECT_FALSE(received->GetAccountData());
  Restart();
  ASSERT_TRUE(engines().GetTemplateURLForGUID(kGuid));
  EXPECT_EQ(engines().GetTemplateURLForGUID(kGuid)->url(), kUrl);
}

TEST_F(ServiceSearch, FaviconDoesNotChooseFallback) {
  auto* fallback = engines().GetDefaultSearchProvider();
  ASSERT_TRUE(fallback);
  ASSERT_EQ(engines().default_search_provider_source(),
            DefaultSearchManager::FROM_FALLBACK);
  const GURL icon("https://icon.example/favicon.ico");
  engines().UpdateProviderFavicons(
      engines().GenerateSearchURLForDefaultSearchProvider(u"query"), icon);
  ASSERT_EQ(fallback->favicon_url(), icon);
  EXPECT_FALSE(pref_service().GetUserPrefValue(
      DefaultSearchManager::kDefaultSearchProviderDataPrefName));
  Restart();
  EXPECT_EQ(engines().default_search_provider_source(),
            DefaultSearchManager::FROM_FALLBACK);
  EXPECT_FALSE(
      pref_service().GetUserPrefValue(prefs::kDefaultSearchProviderGUID));
}

TEST_F(ServiceSearch, RenameBuiltInDefaultSurvivesRestart) {
  auto* fallback = engines().GetDefaultSearchProvider();
  ASSERT_TRUE(fallback);
  auto* engine = engines().GetTemplateURLForGUID(fallback->sync_guid());
  ASSERT_TRUE(engine);
  engines().ResetTemplateURL(engine, u"My search", engine->keyword(),
                             engine->url());
  Restart();
  ASSERT_TRUE(engines().GetDefaultSearchProvider());
  EXPECT_EQ(engines().GetDefaultSearchProvider()->short_name(), u"My search");
}

TEST_F(ServiceSearch, PolicyDefaultStaysLocal) {
  auto* chosen = Add();
  ASSERT_TRUE(chosen);
  engines().SetUserSelectedDefaultSearchProvider(
      chosen, search_engines::ChoiceMadeLocation::kOther);
  auto guid = chosen->sync_guid();
  ASSERT_EQ(pref_service().GetString(prefs::kDefaultSearchProviderGUID), guid);
  TemplateURLData policy;
  policy.SetShortName(u"Managed");
  policy.SetKeyword(u"managed");
  policy.SetURL("https://managed.example?q={searchTerms}");
  auto& service = static_cast<sync_preferences::TestingPrefServiceSyncable&>(
      pref_service());
  service.SetManagedPref(
      DefaultSearchManager::kDefaultSearchProviderDataPrefName,
      TemplateURLDataToDictionary(policy));
  ASSERT_TRUE(engines().is_default_search_managed());
  Sync();
  EXPECT_EQ(engines().GetDefaultSearchProvider()->keyword(), u"managed");
  EXPECT_TRUE(Find("managed", policy.url().c_str()).empty());
  EXPECT_FALSE(Find("site").empty());
  EXPECT_EQ(pref_service().GetString(prefs::kDefaultSearchProviderGUID), guid);
  service.RemoveManagedPref(
      DefaultSearchManager::kDefaultSearchProviderDataPrefName);
  EXPECT_EQ(engines().GetDefaultSearchProvider()->sync_guid(), guid);
}

TEST_F(ServiceSearch, GiveCannotRebaseUnseenLocalEdit) {
  auto* engine = Add();
  ASSERT_TRUE(engine);
  auto guid = engine->sync_guid();
  Sync();
  auto id = Find("site");
  ASSERT_FALSE(id.empty());
  auto version = Saved(*copy, syncer::SEARCH_ENGINES, guid).server_version();
  ASSERT_GT(version, 0);
  stream.Stop();
  task_environment.RunUntilIdle();
  Remote(id.c_str(), kRemoteEngine);
  Start();
  stream.CutAt(Cut::kBeforeGive);
  engines().ResetTemplateURL(engine, u"Mine", u"mine", kUrl);
  std::move(stream.trace->paused).Run();
  Restart();
  Sync();
  auto it = std::ranges::find_if(stream.trace->commits, [&](const auto& wire) {
    return wire.specifics().search_engine().sync_guid() == guid;
  });
  ASSERT_NE(it, stream.trace->commits.end());
  EXPECT_EQ(it->version(), version);
  EXPECT_EQ(it->specifics().search_engine().keyword(), "mine");
}

TEST_F(ServiceSearch, EngineRemovedBeforeFirstSignIn) {
  auto* local = Add();
  ASSERT_TRUE(local);
  const auto guid = local->sync_guid();
  engines().Remove(local);
  ASSERT_FALSE(engines().GetTemplateURLForGUID(guid));
  Remote(guid.c_str(), kRemoteEngine);
  Sync();
  auto* restored = engines().GetTemplateURLForGUID(guid);
  ASSERT_TRUE(restored);
  EXPECT_EQ(restored->short_name(), u"Remote");
  EXPECT_EQ(Find("site"), guid);
}

TEST_F(ServiceSearch, SameKeywordAndUrlJoinOnlyOnce) {
  auto* existing = Add();
  ASSERT_TRUE(existing);
  auto guid = existing->sync_guid();
  Remote(kGuid, kRemoteEngine);
  Sync();
  EXPECT_EQ(Find("site"), kGuid);
  EXPECT_EQ(engines().GetTemplateURLForGUID(guid), existing);
  EXPECT_EQ(existing->short_name(), u"Remote");
  EXPECT_EQ(std::ranges::count_if(
                engines().GetTemplateURLs(),
                [](const TemplateURL* t) { return t->url() == kUrl; }),
            1);
}

TEST_F(ServiceSearch, DifferentKeywordOrUrlIsDistinct) {
  ASSERT_TRUE(Add(u"other"));
  constexpr char other_url[] = "https://different.example/?q={searchTerms}";
  ASSERT_TRUE(Add(u"site", other_url));
  Remote(kGuid, kRemoteEngine);
  Sync();
  EXPECT_EQ(Find("site"), kGuid);
  EXPECT_FALSE(Find("other").empty());
  EXPECT_FALSE(Find("site", other_url).empty());
  Restart();
  EXPECT_EQ(std::ranges::count_if(
                engines().GetTemplateURLs(),
                [](const TemplateURL* t) { return t->url() == kUrl; }),
            2);
}

TEST_F(ServiceSearch, CopyRestoresEarlierWebData) {
  ASSERT_TRUE(Add());
  Sync();
  const auto guid = Find("site");
  ASSERT_FALSE(guid.empty());
  Close();
  EarlierFile before;
  before.Save(dir.GetPath().AppendASCII("Web Data"));
  ResetTemplateURLService();
  Load();
  Sync();
  auto* engine = engines().GetTemplateURLForKeyword(u"site");
  ASSERT_TRUE(engine);
  engines().ResetTemplateURL(engine, u"Newer", u"newer", kUrl);
  stream.Wait();
  ASSERT_EQ(Find("newer"), guid);
  Close();
  before.Restore();
  ResetTemplateURLService();
  Load();
  ASSERT_TRUE(engines().GetTemplateURLForKeyword(u"site"));
  Sync();
  EXPECT_TRUE(engines().GetTemplateURLForKeyword(u"newer"));
  EXPECT_EQ(Find("newer"), guid);
}

TEST_F(ServiceSearch, IncomingWebDataAheadOfCopyReplays) {
  Sync();
  auto path = copy->GetSyncDataPath();
  Close();
  EarlierFile before;
  before.Save(path);
  ResetTemplateURLService();
  Load();
  Remote(kGuid, kRemoteEngine);
  Sync();
  ASSERT_TRUE(engines().GetTemplateURLForGUID(kGuid));
  Close();
  before.Restore();
  sync_test_restart(account.get(), false);
  ResetTemplateURLService();
  Load();
  ASSERT_TRUE(engines().GetTemplateURLForGUID(kGuid));
  Sync();
  EXPECT_EQ(Find("site"), kGuid);
  EXPECT_EQ(std::ranges::count_if(
                engines().GetTemplateURLs(),
                [](const TemplateURL* t) { return t->url() == kUrl; }),
            1);
}

TEST_F(ServiceSearch, OwnerFirstNewerEditBeatsOldCopy) {
  auto* engine = Add();
  ASSERT_TRUE(engine);
  const auto guid = engine->sync_guid();
  Sync();
  auto id = Find("site");
  ASSERT_FALSE(id.empty());
  Restart();
  engine = engines().GetTemplateURLForGUID(guid);
  ASSERT_TRUE(engine);
  engines().ResetTemplateURL(engine, u"Changed", u"changed", kUrl);
  Restart();
  Sync();
  EXPECT_EQ(Find("changed"), id);
  ASSERT_TRUE(engines().GetTemplateURLForGUID(guid));
  EXPECT_EQ(engines().GetTemplateURLForGUID(guid)->keyword(), u"changed");
}

TEST_F(ServiceSearch, BuiltInKeywordAndTombstoneOnJoin) {
  TemplateURL* chosen = nullptr;
  TemplateURL* removed = nullptr;
  for (TemplateURL* engine : engines().GetTemplateURLs()) {
    if (engine->prepopulate_id() &&
        engine != engines().GetDefaultSearchProvider()) {
      if (!chosen)
        chosen = engine;
      else {
        removed = engine;
        break;
      }
    }
  }
  ASSERT_TRUE(chosen);
  ASSERT_TRUE(removed);
  const auto guid = chosen->sync_guid();
  const auto gone = removed->sync_guid();
  engines().ResetTemplateURL(chosen, chosen->short_name(), u"customkeyword",
                             chosen->url());
  Remote(gone.c_str(), kRemoteEngine);
  Remote(gone.c_str(), nullptr);
  Sync();
  EXPECT_TRUE(sync_test_entry(account.get(), kSearch, guid.c_str(),
                              R"({"keyword":"customkeyword"})"));
  EXPECT_FALSE(engines().GetTemplateURLForGUID(gone));
  EXPECT_TRUE(sync_test_entry(account.get(), kSearch, gone.c_str(), nullptr));
}

TEST_F(ServiceSearch, DefaultDeletionWaitsForReplacement) {
  auto* previous = engines().GetDefaultSearchProvider();
  ASSERT_TRUE(previous);
  auto old_id = previous->sync_guid();
  auto* replacement = Add();
  ASSERT_TRUE(replacement);
  Remote(old_id.c_str(), kRemoteEngine);
  Remote(old_id.c_str(), nullptr);
  Sync();
  EXPECT_EQ(engines().GetDefaultSearchProvider(), previous);
  engines().SetUserSelectedDefaultSearchProvider(
      replacement, search_engines::ChoiceMadeLocation::kOther);
  task_environment.RunUntilIdle();
  EXPECT_EQ(engines().GetDefaultSearchProvider(), replacement);
  EXPECT_FALSE(engines().GetTemplateURLForGUID(old_id));
  EXPECT_TRUE(sync_test_entry(account.get(), kSearch, old_id.c_str(), nullptr));
}

struct WorkWatch;
extern "C" WorkWatch* sync_test_watch_work(const Account*,
                                          uintptr_t,
                                          void (*)(uintptr_t, bool),
                                          void (*)(uintptr_t));
extern "C" void sync_test_drop_watch(WorkWatch*);

TEST_F(ServiceSearch, SearchArrivalWakesWaitingSettings) {
  Remote(kGuid, kRemoteEngine);
  sync_test_change(account.get(), "setting", "default-search",
                   R"("20000000-0000-4000-8000-000000000002")");
  sync_test_flush(account.get());
  using Reply = SyncChannel::Reply;
  using Request = SyncChannel::Request;
  // Rust invokes listeners in registration order. This observer posts the
  // event first, followed by any Ready reply on the same task runner. Count
  // only WorkFinished, never an unrelated Arrived from a network step.
  using Event = base::RepeatingCallback<void(bool)>;
  struct Inbox {
    void EventStarted(bool finished) { work = finished; }
    void Receive(Reply reply, int64_t marker, SyncChannel::Batch batch) {
      if (reply != Reply::kReady) {
        future.SetValue(reply, marker, std::move(batch));
      } else if (work) {
        ++signals;
      }
    }
    bool work = false;
    size_t signals = 0;
    base::test::TestFuture<Reply, int64_t, SyncChannel::Batch> future;
    base::WeakPtrFactory<Inbox> weak{this};
  } inbox;
  auto* observer = new Event(base::BindPostTaskToCurrentDefault(
      base::BindRepeating(&Inbox::EventStarted, inbox.weak.GetWeakPtr())));
  std::unique_ptr<WorkWatch, decltype(&sync_test_drop_watch)> watch(
      sync_test_watch_work(
          account.get(), reinterpret_cast<uintptr_t>(observer),
          [](uintptr_t address, bool finished) {
            reinterpret_cast<Event*>(address)->Run(finished);
          },
          [](uintptr_t address) { delete reinterpret_cast<Event*>(address); }),
      sync_test_drop_watch);
  auto channel = SyncChannel::Create(*sync_test_port(account.get()), kProfile,
                                     syncer::PREFERENCES, 1);
  ASSERT_TRUE(channel->Listen(
      base::BindRepeating(&Inbox::Receive, inbox.weak.GetWeakPtr())));
  ASSERT_TRUE(channel->Send(Request::kStart, -1, {}));
  EXPECT_EQ(std::get<0>(inbox.future.Take()), Reply::kFirst);
  ASSERT_TRUE(channel->Send(Request::kUpdates, 0, {}));
  auto [reply, marker, batch] = inbox.future.Take();
  ASSERT_EQ(reply, Reply::kUpdates);
  ASSERT_TRUE(batch.empty());
  // Barrier on the Rust worker, then drain initial notifications. Measure
  // only signals after the settings stream has run out of eligible rows.
  ASSERT_EQ(sync_test_count(account.get(), kSearch), 1u);
  task_environment.RunUntilIdle();
  const size_t before = inbox.signals;
  Sync();
  ASSERT_FALSE(Find("site").empty());
  task_environment.RunUntilIdle();
  ASSERT_GT(inbox.signals, before);
  ASSERT_TRUE(channel->Send(Request::kUpdates, marker, {}));
  auto [next, number, updates] = inbox.future.Take();
  ASSERT_EQ(next, Reply::kUpdates);
  ASSERT_EQ(updates.size(), 1u);
  sync_pb::SyncEntity entity;
  ASSERT_TRUE(entity.ParseFromString(updates[0]));
  EXPECT_EQ(entity.specifics().preference().name(),
            "setting\ndefault_search_provider.guid");
  EXPECT_EQ(entity.specifics().preference().value(),
            R"("20000000-0000-4000-8000-000000000002")");
}

class SearchCut : public ServiceSearch,
                  public testing::WithParamInterface<Cut> {};
TEST_P(SearchCut, RecoverJoin) {
  ASSERT_TRUE(Add());
  Start();
  stream.CutAt(GetParam());
  Restart();
  Sync();
  ASSERT_FALSE(Find("site").empty());
  EXPECT_TRUE(engines().GetTemplateURLForKeyword(u"site"));
}
TEST_P(SearchCut, RecoverEdit) {
  auto* local = Add();
  ASSERT_TRUE(local);
  Sync();
  const auto id = Find("site");
  ASSERT_FALSE(id.empty());
  stream.trace->commits.clear();
  stream.Interrupt(GetParam(), [&] {
    engines().ResetTemplateURL(local, u"Edited", u"edited", kUrl);
  });
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  Restart();
  Sync();
  EXPECT_EQ(Find("edited"), id);
  EXPECT_TRUE(engines().GetTemplateURLForKeyword(u"edited"));
}

TEST_F(ServiceSearch, RetryAndDeleteAfterLostCreationAnswer) {
  Start();
  stream.Stop();
  task_environment.RunUntilIdle();
  Sync();
  stream.Retry(account.get(), [&] { ASSERT_TRUE(Add()); });
  ASSERT_FALSE(Find("site").empty());
  stream.Interrupt(Cut::kBeforeConfirmation,
                   [&] { ASSERT_TRUE(Add(u"second")); });
  Restart();
  auto id = Find("second");
  ASSERT_FALSE(id.empty());
  auto* engine = engines().GetTemplateURLForKeyword(u"second");
  ASSERT_TRUE(engine);
  engines().Remove(engine);
  Sync();
  EXPECT_TRUE(sync_test_entry(account.get(), kSearch, id.c_str(), nullptr));
  EXPECT_FALSE(Find("site").empty());
}

INSTANTIATE_TEST_SUITE_P(Services,
                         SearchCut,
                         testing::Values(Cut::kBeforeCommit,
                                         Cut::kBeforeConfirmation,
                                         Cut::kAfterConfirmation,
                                         Cut::kBeforeGive,
                                         Cut::kAfterGive));

constexpr char kOther[] = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
constexpr char kInstalled[] = "extension";
constexpr char kRemovals[] = "tangent.extension_removals";
constexpr char kInstall[] =
    R"({"store":"chrome","version":"2.0","enabled":true,"sites":"click"})";

class ServiceExtensions : private ProfileTestProcess,
                          public extensions::ExtensionServiceTestBase {
 protected:
  using Extension = extensions::Extension;
  void SetUp() override {
    ExtensionServiceTestBase::SetUp();
    ASSERT_TRUE(sync_dir.CreateUniqueTempDir());
    account.reset(
        sync_test_new(sync_dir.GetPath().AppendASCII("sync").value().c_str()));
    ExtensionServiceInitParams params;
    params.autoupdate_enabled = false;
    params.prefs_content = "{}";
    params.use_test_sync_service = true;
    InitializeExtensionService(std::move(params));
    // The test factory normally starts signed in with every type enabled.
    // Tangent's connection must work without any Google sync selection.
    if (auto* sync = SyncServiceFactory::GetForProfile(profile())) {
      auto* test = static_cast<syncer::TestSyncService*>(sync);
      test->SetSignedOut();
      test->GetUserSettings()->SetSelectedTypes(false, {});
    }
    ASSERT_FALSE(extensions::sync_util::IsSyncingExtensionsEnabled(profile()));
    service()->Init();
    Drain();
    ASSERT_TRUE(owner());
    owner()->SetSyncStartFlareForTesting({});
  }

  ExtensionSyncService* owner() { return ExtensionSyncService::Get(profile()); }
  extensions::ExtensionPrefs* prefs() {
    return extensions::ExtensionPrefs::Get(profile());
  }
  extensions::PendingExtensionManager* pending() {
    return extensions::PendingExtensionManager::Get(profile());
  }
  void Drain() { task_environment()->RunUntilIdle(); }
  void Start() {
    if (!recorder) {
      copy = std::make_unique<syncer::DataTypeStoreServiceImpl>(
          sync_dir.GetPath(), profile()->GetPrefs());
      recorder = std::make_unique<ServiceRecorder>(
          syncer::EXTENSIONS, copy->GetStoreFactory(),
          base::SequencedTaskRunner::GetCurrentDefault(),
          base::BindOnce(&ExtensionSyncService::AsWeakPtr,
                         base::Unretained(owner())));
    }
    stream.Start(*recorder, account.get(), syncer::EXTENSIONS);
  }
  void Sync() {
    Start();
    stream.Wait();
    Drain();
  }
  void Close() {
    stream.Stop();
    Drain();
    recorder.reset();
    Drain();
    copy.reset();
    Drain();
  }
  void TearDown() override {
    Close();
    ExtensionServiceTestBase::TearDown();
  }
  void Remote(const char* id, const char* value = kInstall) {
    sync_test_change(account.get(), kInstalled, id, value);
    sync_test_flush(account.get());
  }
  bool Has(const char* id, const char* json) {
    return sync_test_entry(account.get(), kInstalled, id, json);
  }
  scoped_refptr<const Extension> Make(
      const char* id,
      const char* version,
      bool store = true,
      const std::vector<std::string>& permissions = {}) {
    extensions::ExtensionBuilder builder("Test");
    builder.SetID(id)
        .SetVersion(version)
        .SetLocation(extensions::mojom::ManifestLocation::kInternal)
        .SetPath(profile()
                     ->GetPath()
                     .AppendASCII("Extensions")
                     .AppendASCII(id)
                     .AppendASCII(version))
        .AddAPIPermissions(permissions)
        .AddHostPermission("https://*/*");
    if (store) {
      builder.AddFlags(Extension::FROM_WEBSTORE)
          .SetManifestKey("update_url",
                          extension_urls::GetWebstoreUpdateUrl().spec());
    }
    return builder.Build();
  }
  void Install(const Extension& extension) {
    // Match CrxInstaller::ReportSuccessFromUIThread for an approved install.
    extensions::PermissionsUpdater updater(profile());
    updater.InitializePermissions(&extension);
    updater.GrantActivePermissions(&extension);
    Register(extension);
  }
  void Register(const Extension& extension) {
    ASSERT_TRUE(base::CreateDirectory(extension.path()));
    registrar()->OnExtensionInstalled(&extension, syncer::StringOrdinal());
    ASSERT_TRUE(registry()->GetInstalledExtension(extension.id()));
  }
  void Answer(const char* id) {
    auto* request = pending()->GetById(id);
    ASSERT_TRUE(request);
    ASSERT_TRUE(request->is_from_sync());
    EXPECT_EQ(request->version().GetString(), "2.0");
    EXPECT_EQ(request->update_url(), extension_urls::GetWebstoreUpdateUrl());
    auto response = Make(id, "2.0");
    ASSERT_TRUE(request->ShouldAllowInstall(response.get(), profile()));
    EXPECT_FALSE(
        request->ShouldAllowInstall(Make(id, "2.0", false).get(), profile()));
    ASSERT_TRUE(pending()->Remove(id));
    Install(*response);
  }
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(20)};
  base::ScopedTempDir sync_dir;
  AccountPtr account{nullptr, sync_test_drop};
  std::unique_ptr<syncer::DataTypeStoreServiceImpl> copy;
  std::unique_ptr<ServiceRecorder> recorder;
  ServiceStream stream;
};

// Use a profile here so the engine and preference processors see the same
// PrefService, including changes made while the keyword database loads.
class ServiceProfileSearch : public ServiceExtensions {};

TEST_F(ServiceProfileSearch, RestartKeepsOtherMacsDefault) {
  WebDataServiceFactory::GetInstance()->SetTestingFactory(
      profile(), WebDataServiceFactory::GetDefaultFactory());
  auto* service_prefs = profile()->GetPrefs();
  constexpr auto store = PreferenceRecorder::kPreferences;
  if (!service_prefs->FindPreference(PreferenceRecorder::MetadataPath(store))) {
    PreferenceRecorder::RegisterPrefs(
        *static_cast<user_prefs::PrefRegistrySyncable*>(
            service_prefs->DeprecatedGetPrefRegistry()));
  }
  auto* permissions = HostContentSettingsMapFactory::GetForProfile(profile());
  ASSERT_TRUE(permissions);
  translate::TranslatePrefs translate(service_prefs);
  content::HostZoomMapImpl zoom;
  ChromeZoomLevelPrefs defaults(service_prefs, profile()->GetPath(),
                                profile()->GetPath(), nullptr);
  defaults.InitHostZoomMap(&zoom);
  auto* factory = TemplateURLServiceFactory::GetInstance();
  std::string choice;
  auto run = [&](bool first) {
    PreferenceRecorder settings(store, *service_prefs, *permissions, defaults,
                                zoom, translate);
    auto* engines =
        static_cast<TemplateURLService*>(factory->SetTestingFactoryAndUse(
            profile(),
            base::BindRepeating(&TemplateURLServiceFactory::BuildInstanceFor)));
    engines->Load();
    TemplateURLServiceLoadWaiter().WaitForLoadComplete(*engines);
    ASSERT_TRUE(engines->GetDefaultSearchProvider());
    EXPECT_EQ(engines->default_search_provider_source(),
              DefaultSearchManager::FROM_FALLBACK);
    syncer::DataTypeStoreServiceImpl data(sync_dir.GetPath(), service_prefs);
    ServiceRecorder search(syncer::SEARCH_ENGINES, data.GetStoreFactory(),
                           base::SequencedTaskRunner::GetCurrentDefault(),
                           base::BindOnce(&TemplateURLService::AsWeakPtr,
                                          base::Unretained(engines)));
    ServiceStream searches;
    searches.Start(search, account.get(), syncer::SEARCH_ENGINES);
    searches.Wait();
    Drain();
    EXPECT_FALSE(
        service_prefs->GetUserPrefValue(prefs::kDefaultSearchProviderGUID));
    EXPECT_FALSE(service_prefs->GetUserPrefValue(
        DefaultSearchManager::kDefaultSearchProviderDataPrefName));
    ServiceStream preferences;
    preferences.Open(
        std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            base::SequencedTaskRunner::GetCurrentDefault(),
            base::BindLambdaForTesting(
                [delegate =
                     settings.change_processor()->GetControllerDelegate()] {
                  return delegate;
                })),
        nullptr, account.get(), syncer::PREFERENCES, kProfile, store);
    preferences.Wait();
    Drain();
    auto* duck = engines->GetTemplateURLForKeyword(u"duckduckgo.com");
    ASSERT_TRUE(duck);
    if (first) {
      ASSERT_NE(engines->GetDefaultSearchProvider(), duck);
      std::string id(36, '\0');
      ASSERT_TRUE(sync_test_search_name(account.get(), "duckduckgo.com",
                                        duck->url().c_str(), id.data(),
                                        id.size()));
      choice = "\"" + id + "\"";
    } else {
      EXPECT_EQ(engines->GetDefaultSearchProvider(), duck);
      EXPECT_TRUE(sync_test_entry(account.get(), "setting", "default-search",
                                  choice.c_str()));
    }
  };
  ASSERT_NO_FATAL_FAILURE(run(true));
  Drain();
  factory->SetTestingFactory(profile(), {});
  sync_test_change(account.get(), "setting", "default-search", choice.c_str());
  sync_test_restart(account.get(), false);
  run(false);
}

TEST_F(ServiceExtensions, OldNeedsSyncKeepsOtherMacsDisable) {
  auto extension = Make(kExtension, "2.0");
  Install(*extension);
  ASSERT_TRUE(prefs()->NeedsSync(kExtension));
  Remote(kExtension, R"({"store":"chrome","version":"2.0","enabled":true})");
  Sync();
  ASSERT_TRUE(Has(kExtension, R"({"enabled":true})"));
  Close();
  registrar()->RemoveExtension(
      kExtension, extensions::UnloadedExtensionReason::PROFILE_SHUTDOWN);
  // Secure Preferences still contains the pre-join bit on disk.
  prefs()->SetNeedsSync(kExtension, true);
  Remote(kExtension, R"({"store":"chrome","version":"2.0","enabled":false})");
  sync_test_restart(account.get(), false);
  ASSERT_TRUE(prefs()->NeedsSync(kExtension));
  registrar()->AddExtension(extension);
  ASSERT_TRUE(registry()->enabled_extensions().Contains(kExtension));
  Sync();
  EXPECT_TRUE(registry()->disabled_extensions().Contains(kExtension));
  EXPECT_TRUE(Has(kExtension, R"({"enabled":false})"));
}

TEST_F(ServiceExtensions, FailedProcessorLeavesOtherProfileRunning) {
  Sync();
  VerifyFailureIsolation(stream, account.get(), *task_environment());
}

TEST_F(ServiceExtensions, UninstalledBeforeFirstSignIn) {
  Install(*Make(kExtension, "1.0"));
  std::u16string error;
  ASSERT_TRUE(registrar()->UninstallExtension(
      kExtension, extensions::UNINSTALL_REASON_USER_INITIATED, &error));
  Drain();
  ASSERT_FALSE(registry()->GetInstalledExtension(kExtension));
  Remote(kExtension);
  Sync();
  Answer(kExtension);
  Drain();
  EXPECT_TRUE(registry()->enabled_extensions().Contains(kExtension));
  EXPECT_TRUE(Has(kExtension, kInstall));
}

TEST_F(ServiceExtensions, JoinBeforeInstallAndKeepAfterStop) {
  auto local = Make(kOther, "1.0");
  Install(*local);
  Remote(kExtension);
  Sync();
  ASSERT_TRUE(Has(kOther, R"({"version":"1.0","enabled":true})"));
  ASSERT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
  Answer(kExtension);
  Drain();
  ASSERT_TRUE(registry()->enabled_extensions().Contains(kExtension));
  EXPECT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
  EXPECT_TRUE(Has(kExtension, kInstall));
  Close();
  EXPECT_TRUE(registry()->enabled_extensions().Contains(kOther));
  EXPECT_TRUE(registry()->enabled_extensions().Contains(kExtension));
  registrar()->DisableExtension(
      kExtension, {extensions::disable_reason::DISABLE_USER_ACTION});
  Sync();
  EXPECT_TRUE(Has(kExtension, R"({"enabled":false,"sites":"click"})"));
}

TEST_F(ServiceExtensions, IncomingEnableReplacesUserDisable) {
  Install(*Make(kExtension, "2.0"));
  registrar()->DisableExtension(
      kExtension, {extensions::disable_reason::DISABLE_USER_ACTION});
  Sync();
  ASSERT_TRUE(registry()->disabled_extensions().Contains(kExtension));
  ASSERT_TRUE(Has(kExtension, R"({"enabled":false})"));
  stream.Stop();
  Drain();
  Remote(kExtension);
  Sync();
  EXPECT_TRUE(registry()->enabled_extensions().Contains(kExtension));
  EXPECT_FALSE(prefs()->HasDisableReason(
      kExtension, extensions::disable_reason::DISABLE_USER_ACTION));
  EXPECT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
}

TEST_F(ServiceExtensions, PermissionsAndVersionMismatch) {
  Install(*Make(kExtension, "1.0"));
  Install(*Make(kOther, "3.0"));
  Sync();
  stream.Stop();
  Drain();
  // Withholding hosts cannot resolve an unapproved history permission.
  Register(*Make(kExtension, "1.1", true, {"history"}));
  Drain();
  ASSERT_TRUE(prefs()->HasDisableReason(
      kExtension, extensions::disable_reason::DISABLE_PERMISSIONS_INCREASE));
  Sync();
  Close();
  Remote(kExtension);
  Remote(kOther);
  Sync();
  EXPECT_TRUE(registry()->disabled_extensions().Contains(kExtension));
  EXPECT_TRUE(prefs()->HasDisableReason(
      kExtension, extensions::disable_reason::DISABLE_PERMISSIONS_INCREASE));
  EXPECT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
  EXPECT_TRUE(prefs()->GetWithholdingPermissions(kOther));
  EXPECT_EQ(registry()->GetInstalledExtension(kOther)->VersionString(), "3.0");
  EXPECT_FALSE(pending()->GetById(kOther));
  Install(*Make(kExtension, "2.0"));
  Drain();
  EXPECT_EQ(registry()->GetInstalledExtension(kExtension)->VersionString(),
            "2.0");
  EXPECT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
}

TEST_F(ServiceExtensions, UninstallBeforeStartAndReinstall) {
  for (auto reason : {extensions::UNINSTALL_REASON_USER_INITIATED,
                      extensions::UNINSTALL_REASON_CHROME_WEBSTORE,
                      extensions::UNINSTALL_REASON_MANAGEMENT_API}) {
    Install(*Make(kExtension, "1.0"));
    Sync();
    ASSERT_TRUE(Has(kExtension, R"({"version":"1.0"})"));
    Close();
    std::u16string error;
    ASSERT_TRUE(registrar()->UninstallExtension(kExtension, reason, &error));
    Drain();
    auto* service_prefs = profile()->GetPrefs();
    ASSERT_TRUE(service_prefs->GetDict(kRemovals).contains(kExtension));
    base::test::TestFuture<void> written;
    service_prefs->CommitPendingWrite(written.GetCallback());
    ASSERT_TRUE(written.Wait());
    std::string bytes;
    ASSERT_TRUE(base::ReadFileToString(
        profile()->GetPath().Append(chrome::kPreferencesFilename), &bytes));
    auto file = base::JSONReader::ReadDict(bytes, base::JSON_PARSE_RFC);
    ASSERT_TRUE(file);
    ASSERT_TRUE(
        file->FindBoolByDottedPath(std::string(kRemovals) + "." + kExtension)
            .value_or(false));
    EXPECT_FALSE(file->FindByDottedPath(std::string("extensions.settings.") +
                                        kExtension));
    Sync();
    EXPECT_TRUE(Has(kExtension, nullptr));
    EXPECT_FALSE(pending()->GetById(kExtension));
    EXPECT_FALSE(service_prefs->GetDict(kRemovals).contains(kExtension));
    Close();
  }
}

TEST_F(ServiceExtensions, ExcludeOffStoreAndPolicyRemoval) {
  Install(*Make(kOther, "1.0", false));
  Install(*Make(kExtension, "1.0"));
  Sync();
  EXPECT_TRUE(Has(kOther, nullptr));
  ASSERT_TRUE(Has(kExtension, R"({"version":"1.0"})"));
  std::u16string error;
  ASSERT_TRUE(registrar()->UninstallExtension(
      kExtension, extensions::UNINSTALL_REASON_INTERNAL_MANAGEMENT, &error));
  Drain();
  EXPECT_FALSE(profile()->GetPrefs()->GetDict(kRemovals).contains(kExtension));
  EXPECT_TRUE(Has(kExtension, R"({"version":"1.0"})"));
}

TEST_F(ServiceExtensions, CopyAheadOfPreferencesAndIncomingReplay) {
  Install(*Make(kExtension, "2.0"));
  Sync();
  auto path = copy->GetSyncDataPath();
  Close();
  EarlierFile before;
  before.Save(path);
  Remote(kExtension);
  Sync();
  ASSERT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
  Close();
  // Restore only the older owner fields, as on a lost pref flush.
  prefs()->SetWithholdingPermissions(kExtension, false);
  prefs()->SetNeedsSync(kExtension, false);
  ASSERT_FALSE(prefs()->GetWithholdingPermissions(kExtension));
  Sync();
  ASSERT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
  Close();
  before.Restore();
  sync_test_restart(account.get(), false);
  Sync();
  EXPECT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
  EXPECT_TRUE(Has(kExtension, kInstall));
}

TEST_F(ServiceExtensions, LateAnswerLeavesEditUnconfirmed) {
  Sync();
  stream.Interrupt(Cut::kBeforeConfirmation,
                   [&] { Install(*Make(kExtension, "1.0")); });
  auto late = std::move(stream.trace->paused);
  tangent_sync_stop(sync_test_port(account.get()));
  std::move(late).Run();
  Close();
  sync_test_restart(account.get(), false);
  Sync();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().specifics().extension().id(),
            kExtension);
  EXPECT_TRUE(Has(kExtension, R"({"version":"1.0"})"));
}

TEST_F(ServiceExtensions, GiveCannotRebaseUnseenUserDisable) {
  Install(*Make(kExtension, "2.0"));
  Sync();
  ASSERT_TRUE(Has(kExtension, R"({"version":"2.0","enabled":true})"));
  auto version = Saved(*copy, syncer::EXTENSIONS, kExtension).server_version();
  ASSERT_GT(version, 0);
  stream.Stop();
  Drain();
  Remote(kExtension);
  Start();
  // An empty reply also reaches kBeforeGive. Require the competing update.
  base::test::TestFuture<void> incoming;
  stream.trace->incoming = incoming.GetCallback();
  stream.CutAt(Cut::kBeforeGive);
  ASSERT_TRUE(incoming.IsReady());
  registrar()->DisableExtension(
      kExtension, {extensions::disable_reason::DISABLE_USER_ACTION});
  std::move(stream.trace->paused).Run();
  Close();
  sync_test_restart(account.get(), false);
  Sync();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().version(), version);
  EXPECT_FALSE(stream.trace->commits.front().specifics().extension().enabled());
}

TEST_F(ServiceExtensions, WithdrawPendingInstall) {
  Remote(kExtension);
  Sync();
  ASSERT_TRUE(pending()->GetById(kExtension));
  stream.Stop();
  Drain();
  Remote(kExtension, nullptr);
  Sync();
  EXPECT_FALSE(pending()->GetById(kExtension));
  EXPECT_FALSE(registry()->GetInstalledExtension(kExtension));
}

TEST_F(ServiceExtensions, SingleSitesBeforeAndAfterInstall) {
  auto* service_prefs = profile()->GetPrefs();
  if (!service_prefs->FindPreference(
          PreferenceRecorder::MetadataPath(PreferenceRecorder::kSecure))) {
    PreferenceRecorder::RegisterPrefs(
        *static_cast<user_prefs::PrefRegistrySyncable*>(
            service_prefs->DeprecatedGetPrefRegistry()));
  }
  auto* permissions = HostContentSettingsMapFactory::GetForProfile(profile());
  ASSERT_TRUE(permissions);
  translate::TranslatePrefs translate(service_prefs);
  content::HostZoomMapImpl zoom;
  ChromeZoomLevelPrefs defaults(service_prefs, profile()->GetPath(),
                                profile()->GetPath(), nullptr);
  defaults.InitHostZoomMap(&zoom);
  PreferenceRecorder secure(PreferenceRecorder::kSecure, *service_prefs,
                            *permissions, defaults, zoom, translate, owner());
  ServiceStream sites;
  auto connect = [&] {
    auto* processor = secure.change_processor();
    sites.Open(
        std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            base::SequencedTaskRunner::GetCurrentDefault(),
            base::BindLambdaForTesting(
                [delegate = processor->GetControllerDelegate()] {
                  return delegate;
                })),
        nullptr, account.get(), syncer::PREFERENCES, kProfile,
        PreferenceRecorder::kSecure);
    sites.Wait();
    Drain();
  };
  constexpr char before[] = R"(["https://one.example/*"])";
  constexpr char after[] = R"(["https://two.example/*"])";
  sync_test_change(account.get(), "extension-sites", kExtension, before);
  Remote(kExtension);
  connect();
  auto kept = [&] {
    const auto* saved = service_prefs
                            ->GetDict(PreferenceRecorder::MetadataPath(
                                PreferenceRecorder::kSecure))
                            .FindDict("kept");
    return saved &&
           saved->contains(std::string("extension-sites\n") + kExtension);
  };
  ASSERT_TRUE(kept());
  Sync();
  Answer(kExtension);
  Drain();
  ASSERT_FALSE(kept());
  auto initial = owner()->GetExtensionSites();
  ASSERT_TRUE(initial.FindList(kExtension));
  ASSERT_EQ(initial.FindList(kExtension)->size(), 1u);
  EXPECT_EQ(initial.FindList(kExtension)->front().GetString(),
            "https://one.example/*");
  sites.Stop();
  Drain();
  sync_test_change(account.get(), "extension-sites", kExtension, after);
  sync_test_flush(account.get());
  connect();
  auto rows = owner()->GetExtensionSites();
  auto* row = rows.FindList(kExtension);
  ASSERT_TRUE(row);
  ASSERT_EQ(row->size(), 1u);
  EXPECT_EQ(row->front().GetString(), "https://two.example/*");
  EXPECT_TRUE(sites.trace->commits.empty());
  owner()->SetExtensionSites(kExtension,
                             base::ListValue().Append("<all_urls>"));
  EXPECT_EQ(rows, owner()->GetExtensionSites());
  extensions::ScriptingPermissionsModifier(
      profile(), registry()->GetInstalledExtension(kExtension))
      .GrantHostPermission(GURL("https://one.example"));
  sites.Wait();
  EXPECT_TRUE(
      sync_test_entry(account.get(), "extension-sites", kExtension,
                      R"(["https://one.example/*","https://two.example/*"])"));
  sites.Stop();
  Drain();
  sync_test_change(account.get(), "extension-sites", kExtension, nullptr);
  sync_test_flush(account.get());
  connect();
  EXPECT_TRUE(owner()->GetExtensionSites().empty());
  EXPECT_TRUE(prefs()->GetWithholdingPermissions(kExtension));
}

TEST_F(ServiceExtensions, OnlyWebStoreSettingsJoinAndUpload) {
  using Location = extensions::mojom::ManifestLocation;
  using extensions::settings_namespace::SYNC;
  const auto make = [&](const char* id, Location location, bool from_store) {
    extensions::ExtensionBuilder builder("Settings");
    builder.SetID(id)
        .SetPath(profile()->GetPath().AppendASCII("Extensions").AppendASCII(id))
        .SetLocation(location)
        .AddAPIPermission("storage");
    if (from_store) {
      builder.AddFlags(Extension::FROM_WEBSTORE);
    }
    return builder.Build();
  };
  const auto local = {
      make(kExtension, Location::kUnpacked, false),
      make(kOther, Location::kExternalPolicyDownload, true),
      make("cccccccccccccccccccccccccccccccc", Location::kInternal, false)};
  for (const auto& extension : local) {
    Install(*extension);
  }

  auto open = [&] {
    return extensions::StorageFrontend::CreateForTesting(
        base::MakeRefCounted<value_store::ValueStoreFactoryImpl>(
            profile()->GetPath()),
        profile());
  };
  auto frontend = open();
  auto access = [&](const auto& extension, auto operation) {
    base::RunLoop loop;
    frontend->RunWithStorage(extension, SYNC,
                             base::BindLambdaForTesting([&](Storage* db) {
                               operation(db);
                               loop.Quit();
                             }));
    loop.Run();
  };
  for (const auto& extension : local) {
    access(extension, [](Storage* db) {
      ASSERT_TRUE(
          db->Set(Storage::DEFAULTS, "before", base::Value(7)).status().ok());
    });
  }
  // On a cold join no extension has requested its store yet.
  frontend.reset();
  Drain();
  frontend = open();
  auto* cache = static_cast<extensions::SyncValueStoreCache*>(
      frontend->GetValueStoreCache(SYNC));
  ASSERT_TRUE(cache);
  syncer::DataTypeStoreServiceImpl files(sync_dir.GetPath(),
                                         profile()->GetPrefs());
  ServiceRecorder data(
      EXTENSION_SETTINGS, files.GetStoreFactory(),
      extensions::GetBackendTaskRunner(),
      base::BindOnce(
          [](extensions::SyncValueStoreCache* cache) {
            return cache->GetSyncableService(EXTENSION_SETTINGS)->AsWeakPtr();
          },
          base::Unretained(cache)));
  ServiceStream values;
  values.Start(data, account.get(), EXTENSION_SETTINGS);
  values.Wait();
  Drain();
  EXPECT_EQ(sync_test_count(account.get(), kData), 0u);
  for (const auto& extension : local) {
    access(extension, [](Storage* db) {
      EXPECT_EQ(db->Get().settings().FindInt("before"), 7);
      ASSERT_TRUE(
          db->Set(Storage::DEFAULTS, "after", base::Value(8)).status().ok());
      EXPECT_EQ(db->Get().settings().FindInt("after"), 8);
    });
  }
  Drain();
  EXPECT_EQ(sync_test_count(account.get(), kData), 0u);

  // Uninstall clears the unpacked store. The same ID now belongs to an
  // ordinary Web Store install, whose new settings must reach the account.
  std::u16string error;
  ASSERT_TRUE(registrar()->UninstallExtension(
      kExtension, extensions::UNINSTALL_REASON_USER_INITIATED, &error));
  base::test::TestFuture<void> cleared;
  frontend->DeleteStorageSoon(kExtension, cleared.GetCallback());
  ASSERT_TRUE(cleared.Wait());
  auto installed = Make(kExtension, "2.0");
  Install(*installed);
  access(installed, [](Storage* db) {
    EXPECT_TRUE(db->Get().settings().empty());
    ASSERT_TRUE(
        db->Set(Storage::DEFAULTS, "store", base::Value(9)).status().ok());
  });
  values.Wait();
  Drain();
  EXPECT_TRUE(sync_test_entry(account.get(), kData, DataName("store").c_str(),
                              R"({"data":9})"));
  EXPECT_EQ(sync_test_count(account.get(), kData), 1u);
}

TEST_F(ServiceExtensions, ExtensionDataBeforeAndAfterInstall) {
  auto dir = profile()->GetPath();
  auto backend = extensions::GetBackendTaskRunner();
  std::unique_ptr<Backend> storage;
  auto on_backend = [&](auto task) {
    base::RunLoop loop;
    backend->PostTaskAndReply(FROM_HERE, base::BindLambdaForTesting(task),
                              loop.QuitClosure());
    loop.Run();
  };
  on_backend([&] {
    storage = std::make_unique<Backend>(
        base::MakeRefCounted<value_store::ValueStoreFactoryImpl>(dir),
        value_store::QuotaEnforcer::Limits{102400, 8192, 512},
        extensions::SequenceBoundSettingsChangedCallback(base::DoNothing()),
        EXTENSION_SETTINGS, base::DoNothing(), dir);
  });
  Install(*Make(kOther, "1.0"));
  Remote(kExtension);
  for (auto* id : {kOther, kExtension})
    sync_test_change(account.get(), kData, (std::string(id) + "\nkey").c_str(),
                     R"({"data":9})");
  sync_test_flush(account.get());
  Sync();
  {
    ServiceRecorder data(
        EXTENSION_SETTINGS, copy->GetStoreFactory(), backend,
        base::BindOnce(&Backend::AsWeakPtr, base::Unretained(storage.get())));
    ServiceStream values;
    values.Start(data, account.get(), EXTENSION_SETTINGS);
    values.Wait();
    Drain();
    auto verify = [&] {
      for (auto* id : {kOther, kExtension})
        EXPECT_EQ(storage->GetStorage(id)->Get().settings().FindInt("key"), 9);
    };
    EXPECT_FALSE(registry()->GetInstalledExtension(kExtension));
    on_backend(verify);
    Answer(kExtension);
    Drain();
    on_backend(verify);
    values.Stop();
    Drain();
  }
  Drain();
  on_backend([&] { storage.reset(); });
}

class ExtensionCut : public ServiceExtensions,
                     public testing::WithParamInterface<Cut> {};

TEST_P(ExtensionCut, RecoverJoin) {
  Install(*Make(kExtension, "1.0"));
  Start();
  stream.CutAt(GetParam());
  ASSERT_FALSE(stream.trace->commits.empty());
  Close();
  sync_test_restart(account.get(), false);
  Sync();
  EXPECT_TRUE(Has(kExtension, R"({"version":"1.0","enabled":true})"));
  EXPECT_TRUE(registry()->GetInstalledExtension(kExtension));
}

TEST_P(ExtensionCut, RecoverEdit) {
  Install(*Make(kExtension, "1.0"));
  Sync();
  stream.trace->commits.clear();
  stream.Interrupt(GetParam(), [&] {
    registrar()->DisableExtension(
        kExtension, {extensions::disable_reason::DISABLE_USER_ACTION});
  });
  ASSERT_FALSE(stream.trace->commits.empty());
  Close();
  sync_test_restart(account.get(), false);
  Sync();
  EXPECT_TRUE(Has(kExtension, R"({"enabled":false})"));
  EXPECT_TRUE(registry()->disabled_extensions().Contains(kExtension));
}

TEST_F(ServiceExtensions, RetryAndDeleteAfterLostCreationAnswer) {
  Start();
  stream.Stop();
  Drain();
  Sync();
  stream.Retry(account.get(), [&] { Install(*Make(kOther, "1.0")); });
  ASSERT_TRUE(Has(kOther, R"({"version":"1.0"})"));
  stream.Interrupt(Cut::kBeforeConfirmation,
                   [&] { Install(*Make(kExtension, "1.0")); });
  Close();
  sync_test_restart(account.get(), false);
  ASSERT_TRUE(Has(kExtension, R"({"version":"1.0"})"));
  std::u16string error;
  ASSERT_TRUE(registrar()->UninstallExtension(
      kExtension, extensions::UNINSTALL_REASON_USER_INITIATED, &error));
  Sync();
  EXPECT_TRUE(Has(kExtension, nullptr));
  EXPECT_TRUE(Has(kOther, R"({"version":"1.0"})"));
}

INSTANTIATE_TEST_SUITE_P(Services,
                         ExtensionCut,
                         testing::Values(Cut::kBeforeCommit,
                                         Cut::kBeforeConfirmation,
                                         Cut::kAfterConfirmation,
                                         Cut::kBeforeGive,
                                         Cut::kAfterGive));

}  // namespace
}  // namespace tangent::sync_test
