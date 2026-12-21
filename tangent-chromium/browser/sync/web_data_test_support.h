// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_WEB_DATA_TEST_SUPPORT_H_
#define TANGENT_BROWSER_SYNC_WEB_DATA_TEST_SUPPORT_H_

#include "tangent/browser/sync/payment_recorder.h"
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
#include "components/autofill/core/browser/webdata/payments/payments_autofill_table.h"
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
namespace web_data {

using autofill::AutofillProfile;
using autofill::AutofillWebDataBackend;
using autofill::AutofillWebDataService;
using syncer::AUTOFILL;
using syncer::AUTOFILL_PROFILE;
using Result = SyncConnection::Result;

constexpr char kGuid[] = "30000000-0000-4000-8000-000000000003";
constexpr char kOther[] = "10000000-0000-4000-8000-000000000003";
constexpr char kSuggestion[] = "project|code\nMünchen #7";

inline AutofillProfile Address(std::u16string name = u"Ada M. Lovelace") {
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
  std::vector<std::unique_ptr<autofill::CreditCard>> cards;
  std::vector<std::unique_ptr<autofill::Iban>> ibans;
  std::vector<autofill::AutocompleteEntry> forms;
  std::vector<AutofillProfile> addresses;
  syncer::MetadataBatch metadata;
};

// The service and controllers live on the main sequence. Even assertions about
// the stored rows use the database sequence, behind any posted processor work.
class WebStore {
 public:
  WebStore(base::test::TaskEnvironment& tasks, base::FilePath path);
  ~WebStore();

  void Reopen(bool lost = false);
  void ReopenWithoutKeys();

  std::unique_ptr<syncer::DataTypeController> Controller(syncer::DataType type);

  std::unique_ptr<Rows> Read(syncer::DataType type);

  scoped_refptr<AutofillWebDataService> service;

  void Backup(const base::FilePath& path, bool restore);

 private:
  void Open(os_crypt_async::OSCryptAsync& provider);

  void Close();

  const raw_ref<base::test::TaskEnvironment> tasks_;
  const base::FilePath path_;
  std::unique_ptr<os_crypt_async::OSCryptAsync> crypt_ =
      os_crypt_async::GetTestOSCryptAsyncForTesting(true);
  scoped_refptr<WebDatabaseService> database_;
};

class Stream {
 public:
  explicit Stream(base::test::TaskEnvironment& tasks);
  ~Stream();

  void Start(WebStore& store,
             Account* account,
             syncer::DataType type,
             const char* profile = kProfile);

  void Stop();

  void Wait(Result expected = Result::kDelivered);
  // Until the connection fails. It may report deliveries first, or none: a
  // change notice that comes meanwhile makes it fetch again without a report.
  void WaitForFailure();

  raw_ptr<Observed> trace = nullptr;
  raw_ptr<syncer::DataTypeController> controller = nullptr;

 private:
  const raw_ref<base::test::TaskEnvironment> tasks_;
  std::deque<Result> results_;
  base::OnceClosure waiting_;
  std::unique_ptr<SyncConnection> connection_;
};

class WebDataTest : public testing::Test {
 protected:
  WebDataTest();
  ~WebDataTest() override;
  void SetUp() override;

  void TearDown() override;

  base::FilePath Path(const char* leaf) {
    return dir.GetPath().AppendASCII(leaf);
  }
  void Start() { stream.Start(*store, account.get(), type); }
  bool Join() {
    Start();
    stream.Wait();
    return stream.trace != nullptr;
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

}  // namespace web_data
}  // namespace tangent::sync_test

#endif  // TANGENT_BROWSER_SYNC_WEB_DATA_TEST_SUPPORT_H_
