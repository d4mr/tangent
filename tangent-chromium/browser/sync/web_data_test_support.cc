// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/web_data_test_support.h"

namespace tangent::sync_test::web_data {

WebStore::WebStore(base::test::TaskEnvironment& tasks, base::FilePath path)
    : tasks_(tasks), path_(std::move(path)) {
  Open(*crypt_);
}

WebStore::~WebStore() {
  Close();
}

void WebStore::Reopen(bool lost) {
  Close();
  if (lost) {
    ASSERT_TRUE(base::DeleteFile(path_));
  }
  Open(*crypt_);
}

std::unique_ptr<syncer::DataTypeController> WebStore::Controller(
    syncer::DataType type) {
  auto delegate = base::BindRepeating(
      [](scoped_refptr<AutofillWebDataService> service, syncer::DataType type) {
        if (type == syncer::PREFERENCES) {
          return PaymentRecorder::From(*service)
              ->change_processor()
              ->GetControllerDelegate();
        }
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

std::unique_ptr<Rows> WebStore::Read(syncer::DataType type) {
  auto rows = std::make_unique<Rows>();
  service->GetAutofillBackend(
      base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
        auto* db = backend->GetDatabase();
        ASSERT_TRUE(db);
        auto* payments = autofill::PaymentsAutofillTable::FromWebDatabase(db);
        EXPECT_TRUE(payments->GetCreditCards(&rows->cards));
        EXPECT_TRUE(payments->GetLocalIbans(&rows->ibans));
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

void WebStore::Backup(const base::FilePath& path, bool restore) {
  Close();
  EXPECT_TRUE(restore ? base::CopyFile(path, path_)
                      : base::CopyFile(path_, path));
  Open(*crypt_);
}

void WebStore::ReopenWithoutKeys() {
  Close();
  os_crypt_async::OSCryptAsync locked{std::vector<
      std::pair<size_t, std::unique_ptr<os_crypt_async::KeyProvider>>>()};
  Open(locked);
}

void WebStore::Open(os_crypt_async::OSCryptAsync& provider) {
  auto ui = base::SequencedTaskRunner::GetCurrentDefault();
  database_ = base::MakeRefCounted<WebDatabaseService>(
      path_, ui,
      base::ThreadPool::CreateSequencedTaskRunner({base::MayBlock()}));
  database_->AddTable(std::make_unique<autofill::AutocompleteTable>());
  database_->AddTable(std::make_unique<autofill::AddressAutofillTable>());
  database_->AddTable(std::make_unique<autofill::PaymentsAutofillTable>());
  database_->AddTable(std::make_unique<autofill::AutofillSyncMetadataTable>());
  database_->LoadDatabase(&provider);
  service = base::MakeRefCounted<AutofillWebDataService>(database_, ui);
  service->Init(base::NullCallback());
  service->GetAutofillBackend(base::BindOnce(
      [](scoped_refptr<AutofillWebDataService> service,
         scoped_refptr<base::SequencedTaskRunner> ui,
         AutofillWebDataBackend* backend) {
        EXPECT_FALSE(ui->RunsTasksInCurrentSequence());
        ASSERT_TRUE(backend->GetDatabase());
        PaymentRecorder::Create(*service, *backend);
        autofill::AutocompleteSyncBridge::CreateForWebDataServiceAndBackend(
            service.get(), backend);
        autofill::AutofillProfileSyncBridge::CreateForWebDataServiceAndBackend(
            base::i18n::GetKnownLanguageTag("en-US"), backend, service.get());
      },
      service, ui));
  tasks_->RunUntilIdle();
}

void WebStore::Close() {
  tasks_->RunUntilIdle();
  service->ShutdownOnUISequence();
  database_->ShutdownDatabase();
  service.reset();
  database_.reset();
  tasks_->RunUntilIdle();
}

Stream::Stream(base::test::TaskEnvironment& tasks) : tasks_(tasks) {}

Stream::~Stream() {
  Stop();
}

void Stream::Start(WebStore& store,
                   Account* account,
                   syncer::DataType type,
                   const char* profile) {
  auto channel = std::make_unique<Observed>(SyncChannel::Create(
      *sync_test_port(account), profile, type,
      type == syncer::PREFERENCES ? PaymentRecorder::kStore : 0));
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

void Stream::Stop() {
  trace = nullptr;
  controller = nullptr;
  connection_.reset();
  tasks_->RunUntilIdle();
  results_.clear();
}

void Stream::Wait(Result expected) {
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

void Stream::WaitForFailure() {
  while (results_.empty() || results_.front() == Result::kDelivered) {
    if (!results_.empty()) {
      results_.pop_front();
      continue;
    }
    base::RunLoop loop;
    waiting_ = loop.QuitClosure();
    loop.Run();
    ASSERT_FALSE(results_.empty());
  }
  Wait(Result::kFailed);
}

WebDataTest::WebDataTest() = default;
WebDataTest::~WebDataTest() = default;

void WebDataTest::SetUp() {
  ASSERT_FALSE(base::FeatureList::IsEnabled(
      autofill::features::kAutofillLabelSensitiveAutocomplete));
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  ui::ResourceBundle::InitSharedInstanceWithPakPath(
      base::PathService::CheckedGet(base::DIR_EXE)
          .AppendASCII("components_tests_resources.pak"));
  store = std::make_unique<WebStore>(tasks, Path("Web Data"));
  account.reset(sync_test_new(Path("sync").value().c_str()));
}

void WebDataTest::TearDown() {
  stream.Stop();
  store.reset();
  account.reset();
  ui::ResourceBundle::CleanupSharedInstance();
}

}  // namespace tangent::sync_test::web_data
