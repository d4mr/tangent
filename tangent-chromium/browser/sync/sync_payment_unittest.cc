// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/web_data_test_support.h"

#include "components/autofill/core/browser/data_manager/payments/payments_data_manager.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "components/webdata/common/web_database.h"
#include "sql/database.h"
#include "sql/statement.h"
#include "sql/transaction.h"

namespace tangent::sync_test::web_data {
namespace {

using autofill::CreditCard;
using autofill::Iban;
using syncer::PREFERENCES;

constexpr char kNumber[] = "4111111111111111";
constexpr char kIban[] = "DE89370400440532013000";

CreditCard Card(const std::string& guid = kGuid) {
  CreditCard card(guid);
  card.SetNumber(u"4111 1111 1111 1111");
  card.SetRawInfo(autofill::CREDIT_CARD_NAME_FULL, u"Zoë 李");
  card.SetExpirationMonth(4);
  card.SetExpirationYear(2031);
  card.SetNickname(u"Travel");
  return card;
}

class Payments : public WebDataTest {
 protected:
  void SetUp() override {
    WebDataTest::SetUp();
    type = PREFERENCES;
    autofill::prefs::RegisterProfilePrefs(prefs.registry());
  }

  void OpenManager() {
    manager = std::make_unique<autofill::PersonalDataManager>(
        store->service, nullptr, &prefs, nullptr, nullptr, nullptr, nullptr,
        nullptr, base::i18n::GetKnownLanguageTag("en-US"), "DE", nullptr);
    tasks.RunUntilIdle();
    ASSERT_TRUE(payments().is_payments_data_loaded());
  }

  autofill::PaymentsDataManager& payments() {
    return manager->payments_data_manager();
  }

  void CloseManager() {
    if (manager) {
      manager->Shutdown();
      manager.reset();
      tasks.RunUntilIdle();
    }
  }

  void TearDown() override {
    CloseManager();
    WebDataTest::TearDown();
  }

  sync_preferences::TestingPrefServiceSyncable prefs;
  std::unique_ptr<autofill::PersonalDataManager> manager;
};

TEST_F(Payments, StartupKeepsExpiredCardUnusedHere) {
  CreditCard old = Card();
  old.SetExpirationYear(2018);
  old.usage_history().set_use_date(first - base::Days(800));
  ASSERT_TRUE(old.IsDeletable());
  store->service->AddCreditCard(old);
  OpenManager();
  EXPECT_TRUE(payments().GetCreditCardByGUID(kGuid));
  CloseManager();
  store->Reopen();
  OpenManager();
  EXPECT_TRUE(payments().GetCreditCardByGUID(kGuid));
}

TEST_F(Payments, MetadataIsEncryptedInWebData) {
  const std::string key = std::string("card\n") + kGuid;
  sync_pb::EntityMetadata metadata;
  metadata.set_specifics_hash("known specifics fingerprint");
  store->service->GetAutofillBackend(base::BindLambdaForTesting(
      [&](AutofillWebDataBackend* backend) {
        auto* db = backend->GetDatabase();
        auto transaction = db->AcquireTransaction();
        auto* table = autofill::AutofillSyncMetadataTable::FromWebDatabase(db);
        ASSERT_TRUE(table->UpdateEntityMetadata(PREFERENCES, key, metadata));
        backend->CommitChanges();
        if (transaction) {
          ASSERT_TRUE(transaction->Commit());
        }
        sql::Statement row(db->GetSQLConnection()->GetUniqueStatement(
            "SELECT value FROM autofill_sync_metadata WHERE storage_key=?"));
        row.BindString(0, key);
        ASSERT_TRUE(row.Step());
        EXPECT_EQ(row.ColumnString(0).find(metadata.specifics_hash()),
                  std::string::npos);
        syncer::MetadataBatch batch;
        ASSERT_TRUE(table->GetAllSyncMetadata(PREFERENCES, &batch));
        ASSERT_TRUE(batch.GetAllMetadata().contains(key));
        EXPECT_EQ(batch.GetAllMetadata().at(key)->specifics_hash(),
                  metadata.specifics_hash());
      }));
  tasks.RunUntilIdle();
}

}  // namespace
}  // namespace tangent::sync_test::web_data
