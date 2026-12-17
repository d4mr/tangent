// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/service_recorder.h"

#include <deque>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/strings/string_number_conversions.h"
#include "base/test/bind.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/test_future.h"
#include "chrome/browser/extensions/api/storage/sync_storage_backend.h"
#include "chrome/browser/spellchecker/spellcheck_custom_dictionary.h"
#include "chrome/common/chrome_constants.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/testing_pref_service.h"
#include "components/sync/base/features.h"
#include "components/sync/base/pref_names.h"
#include "components/sync/model/data_type_store_service_impl.h"
#include "components/value_store/leveldb_value_store.h"
#include "components/value_store/value_store_factory_impl.h"
#include "content/public/test/browser_task_environment.h"
#include "content/public/test/test_content_client_initializer.h"
#include "extensions/browser/api/storage/backend_task_runner.h"
#include "extensions/browser/api/storage/value_store_util.h"
#include "extensions/common/constants.h"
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
    Stop();
    auto controller = std::make_unique<syncer::DataTypeController>(
        type, recorder.Delegate(), nullptr);
    control = controller.get();
    auto channel = std::make_unique<Observed>(
        SyncChannel::Create(*sync_test_port(account), profile, type));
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
    if (cut == Cut::kAfterGive) {
      Wait();
      return;
    }
    base::RunLoop loop;
    trace->reached = loop.QuitClosure();
    PauseAt(*trace, cut);
    loop.Run();
    ASSERT_TRUE(trace->paused);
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

  std::vector<std::string> Pending() {
    std::vector<std::string> keys;
    OnBackend([&] {
      value_store::LeveldbValueStore db(
          extensions::kSettingsDatabaseUMAClientName,
          profile.Append(extensions::kSyncExtensionSettingsDirectoryName)
              .AppendASCII(kExtension));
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
  EXPECT_GT(edit.version(), 0);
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

INSTANTIATE_TEST_SUITE_P(
    Services,
    ServiceCut,
    testing::Combine(testing::Values(EXTENSION_SETTINGS, DICTIONARY),
                     testing::Values(Cut::kBeforeCommit,
                                     Cut::kBeforeConfirmation,
                                     Cut::kAfterConfirmation,
                                     Cut::kBeforeGive,
                                     Cut::kAfterGive)));

}  // namespace
}  // namespace tangent::sync_test
