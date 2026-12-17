// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/sync_test_support.h"

#include <deque>
#include <tuple>

#include "base/feature_list.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/i18n/language_tag.h"
#include "base/memory/raw_ref.h"
#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/strings/string_number_conversions.h"
#include "base/task/thread_pool.h"
#include "base/test/bind.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/task_environment.h"
#include "base/uuid.h"
#include "components/autofill/core/browser/data_manager/addresses/address_data_manager.h"
#include "components/autofill/core/browser/webdata/addresses/address_autofill_table.h"
#include "components/autofill/core/browser/webdata/addresses/autofill_profile_sync_bridge.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_sync_bridge.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_table.h"
#include "components/autofill/core/browser/webdata/autofill_sync_metadata_table.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/common/autofill_features.h"
#include "components/autofill/core/common/autofill_prefs.h"
#include "components/autofill/core/common/form_field_data.h"
#include "components/os_crypt/async/browser/test_utils.h"
#include "components/sync/model/metadata_batch.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "components/sync_preferences/testing_pref_service_syncable.h"
#include "components/webdata/common/web_database_service.h"
#include "ui/base/resource/resource_bundle.h"

namespace tangent::sync_test {
namespace {

using autofill::AutofillProfile;
using autofill::AutofillWebDataBackend;
using autofill::AutofillWebDataService;
using syncer::AUTOFILL;
using syncer::AUTOFILL_PROFILE;
using Result = SyncConnection::Result;

constexpr char kGuid[] = "30000000-0000-4000-8000-000000000003";
constexpr char kOther[] = "10000000-0000-4000-8000-000000000003";
constexpr char kSuggestion[] = "project|code\nMünchen #7";

AutofillProfile Address(std::u16string name = u"Ada M. Lovelace") {
  AutofillProfile address(kGuid, AutofillProfile::RecordType::kLocalOrSyncable,
                          autofill::AddressCountryCode("US"));
  address.SetRawInfoWithVerificationStatus(
      autofill::NAME_FULL, name, autofill::VerificationStatus::kUserVerified);
  address.SetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS, u"10 Main Street");
  address.SetRawInfo(autofill::ADDRESS_HOME_CITY, u"Boston");
  address.SetRawInfo(autofill::ADDRESS_HOME_ZIP, u"02108");
  EXPECT_TRUE(address.FinalizeAfterImport());
  return address;
}

struct Rows {
  std::vector<autofill::AutocompleteEntry> forms;
  std::vector<AutofillProfile> addresses;
  syncer::MetadataBatch metadata;
};

// The service and controllers live on the main sequence. Even assertions about
// the stored rows use the database sequence, behind any posted processor work.
class WebStore {
 public:
  WebStore(base::test::TaskEnvironment& tasks, base::FilePath path)
      : tasks_(tasks), path_(std::move(path)) {
    Open();
  }
  ~WebStore() { Close(); }

  void Reopen(bool lost = false) {
    Close();
    if (lost) {
      ASSERT_TRUE(base::DeleteFile(path_));
    }
    Open();
  }

  std::unique_ptr<syncer::DataTypeController> Controller(
      syncer::DataType type) {
    auto delegate = base::BindRepeating(
        [](scoped_refptr<AutofillWebDataService> service,
           syncer::DataType type) {
          auto* bridge =
              type == AUTOFILL
                  ? autofill::AutocompleteSyncBridge::FromWebDataService(
                        service.get())
                  : autofill::AutofillProfileSyncBridge::FromWebDataService(
                        service.get());
          return bridge->change_processor()->GetControllerDelegate();
        },
        service, type);
    return std::make_unique<syncer::DataTypeController>(
        type,
        std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            service->GetDBTaskRunner(), delegate),
        nullptr);
  }

  std::unique_ptr<Rows> Read(syncer::DataType type) {
    auto rows = std::make_unique<Rows>();
    service->GetAutofillBackend(
        base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
          auto* db = backend->GetDatabase();
          ASSERT_TRUE(db);
          EXPECT_TRUE(autofill::AutocompleteTable::FromWebDatabase(db)
                          ->GetAllAutocompleteEntries(&rows->forms));
          EXPECT_TRUE(autofill::AddressAutofillTable::FromWebDatabase(db)
                          ->GetAutofillProfiles(
                              {AutofillProfile::RecordType::kLocalOrSyncable},
                              rows->addresses));
          EXPECT_TRUE(autofill::AutofillSyncMetadataTable::FromWebDatabase(db)
                          ->GetAllSyncMetadata(type, &rows->metadata));
        }));
    tasks_->RunUntilIdle();
    return rows;
  }

  scoped_refptr<AutofillWebDataService> service;

 private:
  void Open() {
    auto ui = base::SequencedTaskRunner::GetCurrentDefault();
    database_ = base::MakeRefCounted<WebDatabaseService>(
        path_, ui,
        base::ThreadPool::CreateSequencedTaskRunner({base::MayBlock()}));
    database_->AddTable(std::make_unique<autofill::AutocompleteTable>());
    database_->AddTable(std::make_unique<autofill::AddressAutofillTable>());
    database_->AddTable(
        std::make_unique<autofill::AutofillSyncMetadataTable>());
    database_->LoadDatabase(crypt_.get());
    service = base::MakeRefCounted<AutofillWebDataService>(database_, ui);
    service->Init(base::NullCallback());
    service->GetAutofillBackend(base::BindOnce(
        [](scoped_refptr<AutofillWebDataService> service,
           scoped_refptr<base::SequencedTaskRunner> ui,
           AutofillWebDataBackend* backend) {
          EXPECT_FALSE(ui->RunsTasksInCurrentSequence());
          ASSERT_TRUE(backend->GetDatabase());
          autofill::AutocompleteSyncBridge::CreateForWebDataServiceAndBackend(
              service.get(), backend);
          autofill::AutofillProfileSyncBridge::
              CreateForWebDataServiceAndBackend(
                  base::i18n::GetKnownLanguageTag("en-US"), backend,
                  service.get());
        },
        service, ui));
    tasks_->RunUntilIdle();
  }

  void Close() {
    tasks_->RunUntilIdle();
    service->ShutdownOnUISequence();
    database_->ShutdownDatabase();
    service.reset();
    database_.reset();
    tasks_->RunUntilIdle();
  }

  const raw_ref<base::test::TaskEnvironment> tasks_;
  const base::FilePath path_;
  std::unique_ptr<os_crypt_async::OSCryptAsync> crypt_ =
      os_crypt_async::GetTestOSCryptAsyncForTesting(true);
  scoped_refptr<WebDatabaseService> database_;
};

class Stream {
 public:
  explicit Stream(base::test::TaskEnvironment& tasks) : tasks_(tasks) {}
  ~Stream() { Stop(); }

  void Start(WebStore& store,
             Account* account,
             syncer::DataType type,
             const char* profile = kProfile) {
    auto channel = std::make_unique<Observed>(
        SyncChannel::Create(*sync_test_port(account), profile, type));
    trace = channel.get();
    auto model = store.Controller(type);
    controller = model.get();
    connection_ = std::make_unique<SyncConnection>(
        std::move(model), std::move(channel), "device",
        base::BindLambdaForTesting([this](Result result, std::string error) {
          if (result == Result::kFailed) {
            controller = nullptr;
            trace = nullptr;
            EXPECT_FALSE(error.empty());
          }
          results_.push_back(result);
          if (waiting_) {
            std::move(waiting_).Run();
          }
        }));
    connection_->Start();
  }

  void Stop() {
    trace = nullptr;
    controller = nullptr;
    connection_.reset();
    tasks_->RunUntilIdle();
    results_.clear();
  }

  void Wait(Result expected = Result::kDelivered) {
    if (results_.empty()) {
      base::RunLoop loop;
      waiting_ = loop.QuitClosure();
      loop.Run();
    }
    ASSERT_FALSE(results_.empty());
    EXPECT_EQ(results_.front(), expected);
    results_.pop_front();
    tasks_->RunUntilIdle();
  }

  raw_ptr<Observed> trace = nullptr;
  raw_ptr<syncer::DataTypeController> controller = nullptr;

 private:
  const raw_ref<base::test::TaskEnvironment> tasks_;
  std::deque<Result> results_;
  base::OnceClosure waiting_;
  std::unique_ptr<SyncConnection> connection_;
};

class WebDataSync : public testing::Test {
 protected:
  void SetUp() override {
    ASSERT_FALSE(base::FeatureList::IsEnabled(
        autofill::features::kAutofillLabelSensitiveAutocomplete));
    ASSERT_TRUE(dir.CreateUniqueTempDir());
    ui::ResourceBundle::InitSharedInstanceWithPakPath(
        base::PathService::CheckedGet(base::DIR_EXE)
            .AppendASCII("components_tests_resources.pak"));
    store = std::make_unique<WebStore>(tasks, Path("Web Data"));
    account.reset(sync_test_new(Path("sync").value().c_str()));
  }

  void TearDown() override {
    stream.Stop();
    store.reset();
    account.reset();
    ui::ResourceBundle::CleanupSharedInstance();
  }

  base::FilePath Path(const char* leaf) {
    return dir.GetPath().AppendASCII(leaf);
  }
  void Start() { stream.Start(*store, account.get(), type); }
  void Join() {
    Start();
    stream.Wait();
  }
  void Restart() {
    stream.Stop();
    store->Reopen();
    sync_test_restart(account.get(), false);
  }

  std::unique_ptr<Rows> Read() { return store->Read(type); }

  sync_pb::EntityMetadata Entry() {
    auto rows = Read();
    const auto& entries = rows->metadata.GetAllMetadata();
    EXPECT_EQ(entries.size(), 1u);
    return entries.empty() ? sync_pb::EntityMetadata()
                           : *entries.begin()->second;
  }

  std::string Marker() {
    return Read()->metadata.GetDataTypeState().progress_marker().token();
  }

  // Seed an existing row before activation. Later uses must go through the
  // normal form submission path, which notifies the recorder in the write.
  void Seed() {
    if (type == AUTOFILL) {
      store->service->UpdateAutocompleteEntries(
          {{{u"project|code", u"München #7"}, first, first}});
    } else {
      store->service->AddAutofillProfile(Address(), base::DoNothing());
    }
    tasks.RunUntilIdle();
  }

  void Submit(WebStore& db) {
    autofill::FormFieldData field;
    field.set_name(u"project|code");
    field.set_value(u"München #7");
    db.service->AddFormFields({field});
  }

  void Edit() {
    if (type == AUTOFILL) {
      Submit(*store);
    } else {
      auto profile = Address();
      profile.SetRawInfo(autofill::COMPANY_NAME, u"Local");
      store->service->UpdateAutofillProfile(profile, base::DoNothing());
    }
  }

  void Remove() {
    if (type == AUTOFILL) {
      store->service->RemoveFormValueForElementNameAndLabel(u"project|code",
                                                            u"", u"München #7");
    } else {
      store->service->RemoveAutofillProfile(
          kGuid, autofill::AutofillProfileChange::REMOVE, base::DoNothing());
    }
  }

  const char* Kind() const { return type == AUTOFILL ? "form" : "address"; }
  const char* Key() const { return type == AUTOFILL ? kSuggestion : kGuid; }
  bool Has(const char* fields = "{}", bool second = false) {
    return sync_test_record(account.get(), second, Kind(), Key(), fields);
  }

  void Remote(bool remove = false) {
    std::string fields =
        type == AUTOFILL
            ? R"({"x-future":"kept","count":8,"used":)" +
                  base::NumberToString((first + base::Minutes(5))
                                           .InMillisecondsSinceUnixEpoch() +
                                       123) +
                  "}"
            : R"({"x-future":"kept","name":"Ada M. Lovelace","organization":"Remote","country":"US"})";
    sync_test_change(account.get(), Kind(), Key(),
                     remove ? nullptr : fields.c_str());
  }

  void CheckLocal(bool edited = false) {
    auto rows = Read();
    if (type == AUTOFILL) {
      ASSERT_EQ(rows->forms.size(), 1u);
      const auto& entry = rows->forms.front();
      EXPECT_EQ(entry.key().name(), u"project|code");
      EXPECT_EQ(entry.key().value(), u"München #7");
      EXPECT_EQ(entry.date_created(), first);
      if (edited) {
        EXPECT_GT(entry.date_last_used(), first);
      } else {
        EXPECT_EQ(entry.date_last_used(), first);
      }
    } else {
      ASSERT_EQ(rows->addresses.size(), 1u);
      EXPECT_EQ(rows->addresses.front().guid(), kGuid);
      EXPECT_EQ(rows->addresses.front().GetRawInfo(autofill::COMPANY_NAME),
                edited ? u"Local" : u"");
    }
  }

  void CheckEmpty() {
    auto rows = Read();
    EXPECT_TRUE(rows->forms.empty());
    EXPECT_TRUE(rows->addresses.empty());
  }

  base::test::TaskEnvironment tasks;
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(10)};
  base::ScopedTempDir dir;
  std::unique_ptr<WebStore> store;
  AccountPtr account{nullptr, sync_test_drop};
  Stream stream{tasks};
  syncer::DataType type = AUTOFILL_PROFILE;
  const base::Time first =
      base::Time::FromTimeT(base::Time::Now().ToTimeT()) - base::Hours(1);
};

class RecordedWebData : public WebDataSync,
                        public testing::WithParamInterface<syncer::DataType> {
 protected:
  void SetUp() override {
    type = GetParam();
    WebDataSync::SetUp();
  }
};

TEST_P(RecordedWebData, JoinFetchesTheLastPage) {
  for (int i = 0; i < 129; ++i) {
    auto value = base::NumberToString16(i);
    if (type == AUTOFILL) {
      store->service->UpdateAutocompleteEntries(
          {{{u"project|code", value}, first, first}});
    } else {
      auto profile = Address();
      profile.set_guid(base::Uuid::GenerateRandomV4().AsLowercaseString());
      profile.SetRawInfo(autofill::COMPANY_NAME, value);
      store->service->AddAutofillProfile(profile, base::DoNothing());
    }
  }
  tasks.RunUntilIdle();
  Join();
  ASSERT_EQ(stream.trace->commits.size(), 129u);
  EXPECT_EQ(sync_test_count(account.get(), Kind()), 129u);
  Restart();
  Join();
  EXPECT_TRUE(stream.trace->commits.empty());
  auto rows = Read();
  EXPECT_EQ(type == AUTOFILL ? rows->forms.size() : rows->addresses.size(),
            129u);
  EXPECT_EQ(rows->metadata.GetAllMetadata().size(), 129u);
}

TEST_P(RecordedWebData, JoinReopenEditAndDelete) {
  Seed();
  Join();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(Has());
  Restart();
  Join();
  CheckLocal();
  EXPECT_TRUE(stream.trace->commits.empty());
  Edit();
  stream.Wait();
  CheckLocal(true);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  if (type == AUTOFILL) {
    auto rows = Read();
    ASSERT_EQ(rows->forms.size(), 1u);
    auto expected = R"({"x-chromium-first":)" +
                    base::NumberToString(first.InMillisecondsSinceUnixEpoch()) +
                    R"(,"used":)" +
                    base::NumberToString(rows->forms.front()
                                             .date_last_used()
                                             .InMillisecondsSinceUnixEpoch()) +
                    "}";
    EXPECT_TRUE(Has(expected.c_str()));
  } else {
    EXPECT_TRUE(Has(R"({"organization":"Local"})"));
  }
  Remove();
  stream.Wait();
  EXPECT_TRUE(stream.trace->commits.back().deleted());
  EXPECT_TRUE(Has(nullptr));
  CheckEmpty();
}

TEST_P(RecordedWebData, IncomingFieldsSurviveLocalEdit) {
  Join();
  Remote();
  stream.Wait();
  EXPECT_EQ(Entry().sequence_number(), 0);
  auto rows = Read();
  if (type == AUTOFILL) {
    ASSERT_EQ(rows->forms.size(), 1u);
    EXPECT_EQ(rows->forms.front().date_last_used(), first + base::Minutes(5));
    EXPECT_EQ(rows->forms.front().key().value(), u"München #7");
  } else {
    ASSERT_EQ(rows->addresses.size(), 1u);
    EXPECT_EQ(rows->addresses.front().GetRawInfo(autofill::COMPANY_NAME),
              u"Remote");
  }
  Edit();
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(Has(type == AUTOFILL
                      ? R"({"x-future":"kept","count":8})"
                      : R"({"x-future":"kept","organization":"Local"})"));
  Remote(true);
  stream.Wait();
  CheckEmpty();
  EXPECT_TRUE(Read()->metadata.GetAllMetadata().empty());
}

TEST_P(RecordedWebData, StopWhileLoadingAndRecordWhileDisconnected) {
  Start();
  stream.Stop();
  Seed();
  Join();
  stream.Stop();
  Edit();
  Join();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  CheckLocal(true);
  stream.Stop();
  Remove();
  Join();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_TRUE(Has(nullptr));
}

TEST_P(RecordedWebData, LostCreationAnswerThenDeletion) {
  Join();
  base::RunLoop held;
  stream.trace->reached = held.QuitClosure();
  stream.trace->pause_reply = SyncChannel::Reply::kCommitted;
  if (type == AUTOFILL) {
    Submit(*store);
  } else {
    store->service->AddAutofillProfile(Address(), base::DoNothing());
  }
  held.Run();
  EXPECT_TRUE(Has());
  Restart();
  Remove();
  Join();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_TRUE(Has(nullptr));
  CheckEmpty();
}

TEST_P(RecordedWebData, LostSyncFileRejoinsFromWebData) {
  Seed();
  Join();
  sync_test_flush(account.get());
  stream.Stop();
  sync_test_restart(account.get(), true);
  Join();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().version(), -1);
  CheckLocal();
  EXPECT_TRUE(Has());
}

TEST_P(RecordedWebData, FailureReoffersSameChangeBeforeGiving) {
  Seed();
  Join();
  auto prior = Entry();
  int given = stream.trace->updates;
  int signals = stream.trace->signals;
  stream.trace->commits.clear();
  sync_test_fault(account.get(), true);
  Edit();
  stream.Wait(Result::kRetry);
  sync_test_fault(account.get(), false);
  EXPECT_EQ(stream.trace->updates, given);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  EXPECT_GT(stream.trace->signals, signals);
  EXPECT_EQ(stream.trace->commits.front().version(), prior.server_version());
  EXPECT_EQ(stream.trace->commits.front().SerializeAsString(),
            stream.trace->commits.back().SerializeAsString());
  auto after = Entry();
  EXPECT_EQ(after.sequence_number(), prior.sequence_number() + 1);
  EXPECT_EQ(after.sequence_number(), after.acked_sequence_number());
}

TEST_P(RecordedWebData, LateConfirmationAfterStop) {
  Seed();
  Join();
  auto prior = Marker();
  base::RunLoop held;
  stream.trace->reached = held.QuitClosure();
  stream.trace->pause_reply = SyncChannel::Reply::kCommitted;
  Edit();
  held.Run();
  auto late = std::move(stream.trace->paused);
  tangent_sync_stop(sync_test_port(account.get()));
  std::move(late).Run();
  stream.Stop();
  store->Reopen();
  EXPECT_EQ(Marker(), prior);
  auto entry = Entry();
  EXPECT_GT(entry.sequence_number(), entry.acked_sequence_number());
}

TEST_P(RecordedWebData, FailedProcessorLeavesOtherProfileRunning) {
  Seed();
  Join();
  WebStore other(tasks, Path("Other Web Data"));
  if (type == AUTOFILL) {
    Submit(other);
  } else {
    other.service->AddAutofillProfile(Address(u"Grace Hopper"),
                                      base::DoNothing());
  }
  Stream second(tasks);
  second.Start(other, account.get(), type, kSecond);
  second.Wait();
  EXPECT_TRUE(Has("{}", true));
  second.controller->ReportBridgeErrorForTest();
  second.Wait(Result::kFailed);
  Remove();
  stream.Wait();
  EXPECT_TRUE(Has(nullptr));
  EXPECT_TRUE(Has("{}", true));
  auto rows = other.Read(type);
  if (type == AUTOFILL) {
    ASSERT_EQ(rows->forms.size(), 1u);
    EXPECT_GT(rows->forms.front().date_created(), first);
  } else {
    ASSERT_EQ(rows->addresses.size(), 1u);
    EXPECT_EQ(rows->addresses.front().GetRawInfo(autofill::NAME_FULL),
              u"Grace Hopper");
  }
}

INSTANTIATE_TEST_SUITE_P(Chromium,
                         RecordedWebData,
                         testing::Values(AUTOFILL, AUTOFILL_PROFILE));

class WebDataCut
    : public WebDataSync,
      public testing::WithParamInterface<std::tuple<syncer::DataType, Cut>> {
 protected:
  void Interrupt(bool edit) {
    auto [kind, cut] = GetParam();
    type = kind;
    Seed();
    Start();
    if (edit) {
      stream.Wait();
    }
    base::RunLoop held;
    stream.trace->reached = held.QuitClosure();
    PauseAt(*stream.trace, cut);
    if (edit) {
      Edit();
    }
    if (cut == Cut::kAfterGive) {
      stream.Wait();
    } else {
      held.Run();
      ASSERT_TRUE(stream.trace->paused);
    }
    Restart();
    Join();
    CheckLocal(edit);
    EXPECT_TRUE(Has());
    bool replay =
        edit ? (cut == Cut::kBeforeCommit || cut == Cut::kBeforeConfirmation)
             : cut != Cut::kAfterGive;
    EXPECT_EQ(stream.trace->commits.size(), replay ? 1u : 0u);
  }
};

TEST_P(WebDataCut, Join) {
  Interrupt(false);
}
TEST_P(WebDataCut, Edit) {
  Interrupt(true);
}

INSTANTIATE_TEST_SUITE_P(
    Recovery,
    WebDataCut,
    testing::Combine(testing::Values(AUTOFILL, AUTOFILL_PROFILE),
                     testing::Values(Cut::kBeforeCommit,
                                     Cut::kBeforeConfirmation,
                                     Cut::kAfterConfirmation,
                                     Cut::kBeforeGive,
                                     Cut::kAfterGive)));

class WebDataRace
    : public WebDataSync,
      public testing::WithParamInterface<std::tuple<syncer::DataType, bool>> {};

TEST_P(WebDataRace, PreservePendingBase) {
  auto [kind, remove] = GetParam();
  type = kind;
  Seed();
  Join();
  auto prior = Entry();
  auto marker = Marker();
  base::RunLoop held;
  stream.trace->pause_reply = SyncChannel::Reply::kUpdates;
  stream.trace->reached = held.QuitClosure();
  Remote();
  held.Run();
  ASSERT_TRUE(stream.trace->paused);
  if (remove) {
    Remove();
  } else {
    Edit();
  }
  // Post the give after the local write, disconnect before the nudge.
  std::move(stream.trace->paused).Run();
  Restart();
  EXPECT_NE(marker, Marker());
  auto pending = Entry();
  EXPECT_EQ(pending.server_version(), prior.server_version());
  EXPECT_GT(pending.sequence_number(), pending.acked_sequence_number());
  if (remove) {
    CheckEmpty();
  } else {
    CheckLocal(true);
  }
  Join();
  ASSERT_FALSE(stream.trace->commits.empty());
  EXPECT_EQ(stream.trace->commits.front().version(), prior.server_version());
  EXPECT_EQ(stream.trace->commits.front().deleted(), remove);
}

TEST_P(WebDataRace, ReopenAroundRemoteDeletion) {
  auto [kind, before] = GetParam();
  type = kind;
  Seed();
  Join();
  base::RunLoop held;
  if (before) {
    stream.trace->pause_reply = SyncChannel::Reply::kUpdates;
    stream.trace->reached = held.QuitClosure();
  }
  Remote(true);
  if (before) {
    held.Run();
    CheckLocal();
  } else {
    stream.Wait();
    CheckEmpty();
  }
  Restart();
  Join();
  CheckEmpty();
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_TRUE(Has(nullptr));
}

INSTANTIATE_TEST_SUITE_P(Recovery,
                         WebDataRace,
                         testing::Combine(testing::Values(AUTOFILL,
                                                          AUTOFILL_PROFILE),
                                          testing::Bool()));

TEST_F(WebDataSync, LossOfSharedDatabaseRestoresBothKinds) {
  Seed();
  type = AUTOFILL;
  Seed();
  Stream addresses(tasks);
  addresses.Start(*store, account.get(), AUTOFILL_PROFILE);
  Join();
  addresses.Wait();
  EXPECT_TRUE(Has());
  type = AUTOFILL_PROFILE;
  EXPECT_TRUE(Has());
  addresses.Stop();
  stream.Stop();
  store->Reopen(true);
  CheckEmpty();
  addresses.Start(*store, account.get(), AUTOFILL_PROFILE);
  type = AUTOFILL;
  Join();
  addresses.Wait();
  CheckLocal();
  EXPECT_TRUE(Has());
  type = AUTOFILL_PROFILE;
  CheckLocal();
  EXPECT_TRUE(Has());
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_TRUE(addresses.trace->commits.empty());
}

TEST_F(WebDataSync, FutureUseAndFractionalSecondConverge) {
  type = AUTOFILL;
  auto future = first + base::Days(4);
  store->service->UpdateAutocompleteEntries(
      {{{u"project|code", u"München #7"}, first, future}});
  Join();
  Remote();
  stream.Wait();
  // The tracker can offer the merged range. A further round must be quiet.
  stream.trace->Signal();
  stream.Wait();
  auto rows = Read();
  ASSERT_EQ(rows->forms.size(), 1u);
  EXPECT_EQ(rows->forms.front().date_created(), first);
  EXPECT_EQ(rows->forms.front().date_last_used(), future);
  EXPECT_LE(stream.trace->commits.size(), 2u);
  Restart();
  Join();
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_TRUE(Has());
}

TEST_F(WebDataSync, RemoteReuseKeepsFirstAndLastAcrossReopen) {
  type = AUTOFILL;
  Seed();
  Join();
  Remote();
  stream.Wait();
  auto rows = Read();
  ASSERT_EQ(rows->forms.size(), 1u);
  EXPECT_EQ(rows->forms.front().date_created(), first);
  EXPECT_EQ(rows->forms.front().date_last_used(), first + base::Minutes(5));
  stream.trace->Signal();
  stream.Wait();
  Restart();
  Join();
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_EQ(Read()->forms, rows->forms);
}

TEST_F(WebDataSync, ExpiryUntracksWithoutSendingDeletion) {
  type = AUTOFILL;
  auto old = first - base::Days(500);
  store->service->UpdateAutocompleteEntries(
      {{{u"project|code", u"München #7"}, old, old}});
  Join();
  ASSERT_EQ(Read()->metadata.GetAllMetadata().size(), 1u);
  stream.trace->commits.clear();
  store->service->RemoveExpiredAutocompleteEntries(base::DoNothing());
  tasks.RunUntilIdle();
  CheckEmpty();
  EXPECT_TRUE(Read()->metadata.GetAllMetadata().empty());
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_F(WebDataSync, StartupPreservesOldAndSimilarAddresses) {
  auto old = Address(u"Grace Hopper");
  old.usage_history().set_use_date(first - base::Days(430));
  old.SetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS, u"32 Oak Street");
  store->service->AddAutofillProfile(old, base::DoNothing());
  auto similar = Address();
  similar.set_guid(kOther);
  similar.SetRawInfo(autofill::EMAIL_ADDRESS, u"ada@example.org");
  store->service->AddAutofillProfile(similar, base::DoNothing());
  similar.set_guid("20000000-0000-4000-8000-000000000003");
  similar.SetRawInfo(autofill::EMAIL_ADDRESS, u"");
  similar.SetRawInfo(autofill::COMPANY_NAME, u"Analytical Engines");
  store->service->AddAutofillProfile(similar, base::DoNothing());
  Join();
  ASSERT_EQ(Read()->addresses.size(), 3u);
  stream.Stop();
  store->Reopen();
  {
    sync_preferences::TestingPrefServiceSyncable prefs;
    autofill::prefs::RegisterProfilePrefs(prefs.registry());
    autofill::AddressDataManager manager(
        store->service, &prefs, nullptr, nullptr, nullptr,
        autofill::GeoIpCountryCode("US"),
        base::i18n::GetKnownLanguageTag("en-US"));
    manager.LoadProfiles();
    tasks.RunUntilIdle();
    EXPECT_TRUE(manager.GetProfileByGUID(kGuid));
    EXPECT_TRUE(manager.GetProfileByGUID(kOther));
    EXPECT_TRUE(manager.GetProfileByGUID(similar.guid()));
    manager.Shutdown();
  }
  store->Reopen();
  EXPECT_EQ(Read()->addresses.size(), 3u);
  Join();
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_F(WebDataSync, ShorterNameSurvivesPhoneEdit) {
  Seed();
  Join();
  sync_test_change(
      account.get(), Kind(), Key(),
      R"({"name":"Ada Lovelace","given-name":"Ada","family-name":"Lovelace","country":"US","street-address":"10 Main Street","address-level2":"Boston","postal-code":"02108"})");
  stream.Wait();
  auto rows = Read();
  ASSERT_EQ(rows->addresses.size(), 1u);
  auto& profile = rows->addresses.front();
  EXPECT_EQ(profile.GetRawInfo(autofill::NAME_FULL), u"Ada Lovelace");
  EXPECT_TRUE(profile.GetRawInfo(autofill::NAME_MIDDLE).empty());
  profile.SetRawInfo(autofill::PHONE_HOME_WHOLE_NUMBER, u"6175550180");
  store->service->UpdateAutofillProfile(profile, base::DoNothing());
  stream.Wait();
  EXPECT_TRUE(Has(R"({"name":"Ada Lovelace","tel":"6175550180"})"));
}

TEST_F(WebDataSync, NameRemovalPreservesTheAddress) {
  Seed();
  Join();
  sync_test_change(
      account.get(), Kind(), Key(),
      R"({"country":"US","street-address":"10 Main Street","address-level2":"Boston","postal-code":"02108"})");
  stream.Wait();
  Restart();
  Join();
  auto rows = Read();
  ASSERT_EQ(rows->addresses.size(), 1u);
  const auto& profile = rows->addresses.front();
  EXPECT_EQ(profile.guid(), kGuid);
  EXPECT_TRUE(profile.GetRawInfo(autofill::NAME_FULL).empty());
  EXPECT_TRUE(profile.GetRawInfo(autofill::NAME_FIRST).empty());
  EXPECT_EQ(profile.GetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS),
            u"10 Main Street");
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_F(WebDataSync, EqualAddressesKeepSameAccountIdentity) {
  Seed();
  Join();
  sync_test_flush(account.get());
  AccountPtr peer(sync_test_peer(account.get(), Path("peer").value().c_str()),
                  sync_test_drop);
  WebStore other(tasks, Path("Other Web Data"));
  auto address = Address();
  address.set_guid(kOther);
  other.service->AddAutofillProfile(address, base::DoNothing());
  Stream second(tasks);
  second.Start(other, peer.get(), type);
  second.Wait();
  sync_test_flush(peer.get());
  ASSERT_TRUE(sync_test_record(peer.get(), false, Kind(), kGuid, "{}"));
  auto joined = other.Read(type);
  ASSERT_EQ(joined->addresses.size(), 1u);
  EXPECT_EQ(joined->addresses.front().guid(), kOther);

  // This GUID sorts above the peer's local name but below its shared name.
  // Deleting by the local order would erase the higher account record.
  address.set_guid("20000000-0000-4000-8000-000000000003");
  store->service->AddAutofillProfile(address, base::DoNothing());
  stream.Wait();
  sync_test_flush(account.get());
  sync_test_flush(peer.get());
  second.trace->Signal();
  second.Wait();
  second.trace->Signal();
  second.Wait();
  sync_test_flush(peer.get());
  sync_test_flush(account.get());
  stream.trace->Signal();
  stream.Wait();
  EXPECT_TRUE(Has());
  EXPECT_TRUE(sync_test_record(peer.get(), false, Kind(), kGuid, "{}"));
  auto local = Read();
  auto remote = other.Read(type);
  ASSERT_EQ(local->addresses.size(), 1u);
  ASSERT_EQ(remote->addresses.size(), 1u);
  EXPECT_EQ(local->addresses.front().Compare(remote->addresses.front()), 0);
  EXPECT_EQ(local->addresses.front().guid(), kGuid);
  EXPECT_EQ(remote->addresses.front().guid(), address.guid());
}

}  // namespace
}  // namespace tangent::sync_test
