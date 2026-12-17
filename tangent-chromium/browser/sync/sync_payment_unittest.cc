// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/web_data_test_support.h"

#include <set>

#include "base/base64.h"
#include "base/files/file_enumerator.h"
#include "base/hash/sha1.h"
#include "base/json/json_reader.h"
#include "base/strings/string_util.h"
#include "base/strings/string_view_util.h"
#include "base/strings/utf_string_conversions.h"
#include "components/autofill/core/browser/data_manager/payments/payments_data_manager.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "components/autofill/core/common/credit_card_number_validation.h"
#include "components/sync/model/data_batch.h"
#include "components/webdata/common/web_database.h"
#include "crypto/hash.h"
#include "sql/database.h"
#include "sql/statement.h"
#include "sql/transaction.h"

namespace tangent::sync_test::web_data {
namespace {

using autofill::CreditCard;
using autofill::Iban;
using syncer::PREFERENCES;

constexpr char kAddressGuid[] = "50000000-0000-4000-8000-000000000005";
constexpr char kBankGuid[] = "40000000-0000-4000-8000-000000000004";
constexpr char kNumber[] = "4111111111111111";
constexpr char kIban[] = "DE89370400440532013000";

Iban Bank(const std::string& guid = kGuid) {
  Iban iban{Iban::Guid(guid)};
  iban.set_value(u"DE89 3704 0044 0532 0130 00");
  iban.set_nickname(u"Travel");
  return iban;
}

CreditCard Card(const std::string& guid = kGuid) {
  CreditCard card(guid);
  card.SetNumber(u"4111 1111 1111 1111");
  card.SetRawInfo(autofill::CREDIT_CARD_NAME_FULL, u"Zoë 李");
  card.SetExpirationMonth(4);
  card.SetExpirationYear(2031);
  card.SetNickname(u"Travel");
  return card;
}

extern "C" bool sync_test_payment_name(const Account*,
                                       bool second,
                                       const char* kind,
                                       char* output,
                                       size_t capacity);

std::string PaymentName(const Account* account,
                        const char* kind,
                        bool second = false) {
  std::string name(36, '\0');
  if (!sync_test_payment_name(account, second, kind, name.data(),
                              name.size())) {
    ADD_FAILURE() << "Expected exactly one " << kind << " in the account";
    return {};
  }
  EXPECT_TRUE(base::Uuid::ParseLowercase(name).is_valid());
  return name;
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
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  stream.Stop();
  OpenManager();
  EXPECT_TRUE(payments().GetCreditCardByGUID(kGuid));
  CloseManager();
  store->Reopen();
  OpenManager();
  EXPECT_TRUE(payments().GetCreditCardByGUID(kGuid));
  ASSERT_TRUE(Join());
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_F(Payments, MetadataIsEncryptedInWebData) {
  const std::string key = std::string("card\n") + kGuid;
  sync_pb::EntityMetadata metadata;
  metadata.set_specifics_hash("known specifics fingerprint");
  store->service->GetAutofillBackend(
      base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
        auto* db = backend->GetDatabase();
        auto transaction = db->AcquireTransaction();
        auto* table = autofill::AutofillSyncMetadataTable::FromWebDatabase(db);
        ASSERT_TRUE(table->UpdateEntityMetadata(PREFERENCES, key, metadata));
        if (transaction) {
          ASSERT_TRUE(transaction->Commit());
        } else {
          backend->CommitChanges();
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

enum class Method { kCard, kIban };

class PaymentCase : public Payments {
 protected:
  bool IsCard() const { return method == Method::kCard; }
  const char* Kind() const { return IsCard() ? "card" : "iban"; }

  void Add(WebStore& target, const char* guid = kGuid) {
    if (IsCard()) {
      target.service->AddCreditCard(Card(guid));
    } else {
      target.service->AddLocalIban(Bank(guid));
    }
  }

  void Edit() {
    if (IsCard()) {
      auto card = Card();
      card.SetNickname(u"Local");
      store->service->UpdateCreditCard(card);
    } else {
      auto iban = Bank();
      iban.set_nickname(u"Local");
      store->service->UpdateLocalIban(iban);
    }
  }

  void Remove() {
    if (IsCard()) {
      store->service->RemoveCreditCard(kGuid);
    } else {
      store->service->RemoveLocalIban(kGuid);
    }
  }

  void Remote(bool remove = false, const char* create = nullptr) {
    const char* value =
        IsCard()
            ? R"({"number":"4111111111111111","nickname":"Remote","x-future":8})"
            : R"({"iban":"DE89370400440532013000","nickname":"Remote","x-future":8})";
    auto id = create ? std::string(create) : PaymentName(account.get(), Kind());
    ASSERT_FALSE(id.empty());
    sync_test_change(account.get(), Kind(), id.c_str(),
                     remove ? nullptr : value);
  }

  bool Has(const char* fields = "{}", bool second = false) {
    auto id =
        fields ? PaymentName(account.get(), Kind(), second) : std::string();
    return sync_test_record(account.get(), second, Kind(), id.c_str(), fields);
  }

  std::string UploadedName() {
    // Delivery to the Rust store precedes upload. Verify that the account
    // really has the item before destroying the only copy in Web Data.
    sync_test_flush(account.get());
    auto name = PaymentName(account.get(), Kind());
    AccountPtr peer(
        sync_test_peer(account.get(), Path("witness").value().c_str()),
        sync_test_drop);
    EXPECT_TRUE(sync_test_record(peer.get(), false, Kind(), name.c_str(),
                                 R"({"nickname":"Travel"})"));
    return name;
  }

  void Check(WebStore& target,
             std::u16string_view nickname = u"Travel",
             const char* guid = kGuid) {
    auto rows = target.Read(type);
    ASSERT_EQ(rows->metadata.GetAllMetadata().size(), 1u);
    EXPECT_TRUE(rows->metadata.GetAllMetadata().contains(std::string(Kind()) +
                                                         "\n" + guid));
    if (IsCard()) {
      ASSERT_EQ(rows->cards.size(), 1u);
      const auto& card = *rows->cards.front();
      EXPECT_EQ(card.guid(), guid);
      EXPECT_EQ(autofill::StripSeparatorsAndNormalizeDigits(card.number()),
                u"4111111111111111");
      EXPECT_EQ(card.nickname(), nickname);
      EXPECT_TRUE(rows->ibans.empty());
    } else {
      ASSERT_EQ(rows->ibans.size(), 1u);
      const auto& iban = *rows->ibans.front();
      EXPECT_EQ(iban.guid(), guid);
      EXPECT_EQ(iban.value(), u"DE89370400440532013000");
      EXPECT_EQ(iban.nickname(), nickname);
      EXPECT_TRUE(rows->cards.empty());
    }
  }

  void Empty() {
    auto rows = Read();
    EXPECT_TRUE(rows->cards.empty());
    EXPECT_TRUE(rows->ibans.empty());
  }

  Method method = Method::kCard;
};

class RecordedPayment : public PaymentCase,
                        public testing::WithParamInterface<Method> {
 protected:
  void SetUp() override {
    method = GetParam();
    PaymentCase::SetUp();
  }
};

TEST_P(RecordedPayment, JoinFetchesTheLastPage) {
  // Reuse published test numbers. Distinct local GUIDs exercise paging
  // even when the account subsequently matches equal numbers.
  std::set<std::string> keys;
  for (int i = 0; i < 129; ++i) {
    auto guid = base::Uuid::GenerateRandomV4().AsLowercaseString();
    Add(*store, guid.c_str());
    keys.insert(std::string(Kind()) + "\n" + guid);
  }
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 129u);
  for (const auto& wire : stream.trace->commits) {
    EXPECT_EQ(keys.erase(wire.specifics().preference().name()), 1u);
  }
  EXPECT_TRUE(keys.empty());
  Restart();
  ASSERT_TRUE(Join());
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_P(RecordedPayment, JoinEditDeleteAndReopen) {
  Add(*store);
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(Has(R"({"nickname":"Travel"})"));
  Restart();
  ASSERT_TRUE(Join());
  Check(*store);
  EXPECT_TRUE(stream.trace->commits.empty());
  Edit();
  stream.Wait();
  EXPECT_TRUE(Has(R"({"nickname":"Local"})"));
  Remove();
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  EXPECT_TRUE(stream.trace->commits.back().deleted());
  EXPECT_TRUE(Has(nullptr));
  Restart();
  ASSERT_TRUE(Join());
  Empty();
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_P(RecordedPayment, IncomingUpdatesReachOpenManager) {
  OpenManager();
  ASSERT_TRUE(Join());
  Remote(false, kGuid);
  stream.Wait();
  Check(*store, u"Remote");
  EXPECT_EQ(Entry().sequence_number(), 0);
  if (IsCard()) {
    ASSERT_TRUE(payments().GetCreditCardByGUID(kGuid));
    EXPECT_EQ(payments().GetCreditCardByGUID(kGuid)->nickname(), u"Remote");
  } else {
    ASSERT_TRUE(payments().GetIbanByGUID(kGuid));
    EXPECT_EQ(payments().GetIbanByGUID(kGuid)->nickname(), u"Remote");
  }
  Edit();
  stream.Wait();
  EXPECT_TRUE(Has(R"({"nickname":"Local","x-future":8})"));
  Remote(true);
  stream.Wait();
  Empty();
  EXPECT_FALSE(payments().GetCreditCardByGUID(kGuid));
  EXPECT_FALSE(payments().GetIbanByGUID(kGuid));
  EXPECT_TRUE(Read()->metadata.GetAllMetadata().empty());
}

TEST_P(RecordedPayment, StopWhileLoadingAndRecordWhileDisconnected) {
  Start();
  stream.Stop();
  Add(*store);
  ASSERT_TRUE(Join());
  stream.Stop();
  Edit();
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(Has(R"({"nickname":"Local"})"));
  stream.Stop();
  Remove();
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_TRUE(Has(nullptr));
}

TEST_P(RecordedPayment, DeleteBeforeFirstSend) {
  ASSERT_TRUE(Join());
  stream.Stop();
  Add(*store);
  Remove();
  Restart();
  EXPECT_TRUE(Entry().is_deleted());
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_TRUE(Has(nullptr));
  Empty();
}

TEST_P(RecordedPayment, LostCreationAnswerThenDeletion) {
  ASSERT_TRUE(Join());
  base::RunLoop held;
  stream.trace->reached = held.QuitClosure();
  stream.trace->pause_reply = SyncChannel::Reply::kCommitted;
  Add(*store);
  held.Run();
  EXPECT_TRUE(Has());
  Restart();
  Remove();
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_TRUE(Has(nullptr));
  Empty();
}

TEST_P(RecordedPayment, LossOfWebDataRestoresPayment) {
  Add(*store);
  ASSERT_TRUE(Join());
  const auto name = UploadedName();
  stream.Stop();
  store->Reopen(true);
  Empty();
  ASSERT_TRUE(Join());
  Check(*store, u"Travel", name.c_str());
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_P(RecordedPayment, LossOfSyncFileRejoins) {
  Add(*store);
  ASSERT_TRUE(Join());
  sync_test_flush(account.get());
  stream.Stop();
  sync_test_restart(account.get(), true);
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_EQ(stream.trace->commits.front().version(), -1);
  Check(*store);
  EXPECT_TRUE(Has());
}

TEST_P(RecordedPayment, FailureReoffersSameChangeBeforeGiving) {
  Add(*store);
  ASSERT_TRUE(Join());
  auto prior = Entry();
  int given = stream.trace->updates;
  stream.trace->commits.clear();
  sync_test_fault(account.get(), true);
  Edit();
  stream.Wait(Result::kRetry);
  sync_test_fault(account.get(), false);
  EXPECT_EQ(stream.trace->updates, given);
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  EXPECT_EQ(stream.trace->commits.front().version(), prior.server_version());
  EXPECT_EQ(stream.trace->commits.front().SerializeAsString(),
            stream.trace->commits.back().SerializeAsString());
  auto after = Entry();
  EXPECT_EQ(after.sequence_number(), prior.sequence_number() + 1);
  EXPECT_EQ(after.sequence_number(), after.acked_sequence_number());
}

TEST_P(RecordedPayment, LateConfirmationAfterStop) {
  Add(*store);
  ASSERT_TRUE(Join());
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

TEST_P(RecordedPayment, FailedProcessorLeavesOtherProfileRunning) {
  Add(*store);
  ASSERT_TRUE(Join());
  WebStore other(tasks, Path("Other Web Data"));
  Add(other);
  Stream second(tasks);
  second.Start(other, account.get(), type, kSecond);
  second.Wait();
  ASSERT_TRUE(second.trace);
  ASSERT_TRUE(Has("{}", true));
  second.controller->ReportBridgeErrorForTest();
  second.Wait(Result::kFailed);
  Remove();
  stream.Wait();
  EXPECT_TRUE(Has(nullptr));
  EXPECT_TRUE(Has("{}", true));
  Check(other);
}

TEST_P(RecordedPayment, EqualNumbersShareOneAccountRecordAfterRestart) {
  Add(*store);
  ASSERT_TRUE(Join());
  const auto name = PaymentName(account.get(), Kind());
  sync_test_flush(account.get());
  AccountPtr peer(sync_test_peer(account.get(), Path("peer").value().c_str()),
                  sync_test_drop);
  WebStore other(tasks, Path("Other Web Data"));
  Add(other, kOther);
  Stream second(tasks);
  second.Start(other, peer.get(), type);
  second.Wait();
  ASSERT_TRUE(second.trace);
  sync_test_flush(peer.get());
  ASSERT_TRUE(sync_test_record(peer.get(), false, Kind(), name.c_str(), "{}"));
  Check(other, u"Travel", kOther);
  second.Stop();
  other.Reopen();
  sync_test_restart(peer.get(), false);
  second.Start(other, peer.get(), type);
  second.Wait();
  ASSERT_TRUE(second.trace);
  Check(other, u"Travel", kOther);
  EXPECT_TRUE(second.trace->commits.empty());
  Edit();
  stream.Wait();
  sync_test_flush(account.get());
  sync_test_flush(peer.get());
  second.Wait();
  ASSERT_TRUE(second.trace);
  Check(other, u"Local", kOther);
  EXPECT_TRUE(sync_test_record(peer.get(), false, Kind(), name.c_str(),
                               R"({"nickname":"Local"})"));
}

TEST_P(RecordedPayment, UseStaysLocal) {
  Add(*store);
  ASSERT_TRUE(Join());
  auto before = Entry();
  OpenManager();
  if (IsCard()) {
    auto* card = payments().GetCreditCardByGUID(kGuid);
    ASSERT_TRUE(card);
    payments().RecordUseOfCard(*card);
  } else {
    auto* iban = payments().GetIbanByGUID(kGuid);
    ASSERT_TRUE(iban);
    auto copy = *iban;
    auto old_count = copy.usage_history().use_count();
    payments().RecordUseOfIban(copy);
    EXPECT_EQ(copy.usage_history().use_count(), old_count + 1);
  }
  tasks.RunUntilIdle();
  EXPECT_EQ(Entry().sequence_number(), before.sequence_number());
  ASSERT_TRUE(stream.trace);
  EXPECT_EQ(stream.trace->commits.size(), 1u);
  CloseManager();
  Restart();
  ASSERT_TRUE(Join());
  auto rows = Read();
  ASSERT_EQ(rows->cards.size() + rows->ibans.size(), 1u);
  // UpdateLocalIban skips an equal IBAN. Iban::Compare ignores usage,
  // so only the card's increment is persisted by Chromium.
  if (IsCard()) {
    EXPECT_GT(rows->cards.front()->usage_history().use_count(), 1u);
  }
  EXPECT_EQ(Entry().sequence_number(), before.sequence_number());
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_P(RecordedPayment, BackupReplaysOnlyTheNewerChanges) {
  Add(*store);
  ASSERT_TRUE(Join());
  stream.Stop();
  store->Backup(Path("backup"), false);
  ASSERT_TRUE(Join());
  Edit();
  stream.Wait();
  ASSERT_TRUE(Has(R"({"nickname":"Local"})"));
  stream.Stop();
  store->Backup(Path("backup"), true);
  Check(*store);
  ASSERT_TRUE(Join());
  Check(*store, u"Local");
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_P(RecordedPayment, MissingRowWithoutDeletionRejoins) {
  Add(*store);
  ASSERT_TRUE(Join());
  const auto name = UploadedName();
  stream.Stop();
  store->service->GetAutofillBackend(
      base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
        auto* db = backend->GetDatabase()->GetSQLConnection();
        if (IsCard()) {
          ASSERT_TRUE(db->Execute("DELETE FROM credit_cards"));
        } else {
          ASSERT_TRUE(db->Execute("DELETE FROM local_ibans"));
        }
        ASSERT_EQ(db->GetLastChangeCount(), 1);
      }));
  tasks.RunUntilIdle();
  store->Reopen();
  Empty();
  EXPECT_TRUE(Marker().empty());
  ASSERT_TRUE(Join());
  Check(*store, u"Travel", name.c_str());
  EXPECT_TRUE(Has());
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_P(RecordedPayment, MetadataFailureRollsBackLocalEdit) {
  Add(*store);
  ASSERT_TRUE(Join());
  auto prior = Entry().SerializeAsString();
  store->service->GetAutofillBackend(
      base::BindLambdaForTesting([](AutofillWebDataBackend* backend) {
        ASSERT_TRUE(backend->GetDatabase()->GetSQLConnection()->Execute(
            "CREATE TEMP TRIGGER reject_sequence BEFORE INSERT ON "
            "autofill_sync_metadata BEGIN SELECT RAISE(FAIL,'sequence'); END"));
      }));
  tasks.RunUntilIdle();
  Edit();
  stream.Wait(Result::kFailed);
  Restart();
  Check(*store);
  EXPECT_EQ(Entry().SerializeAsString(), prior);
  ASSERT_TRUE(Join());
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_TRUE(Has(R"({"nickname":"Travel"})"));
}

TEST_P(RecordedPayment, MarkerFailureRollsBackRemoteEdit) {
  Add(*store);
  ASSERT_TRUE(Join());
  auto prior = Entry().SerializeAsString();
  auto marker = Marker();
  base::RunLoop held;
  stream.trace->pause_reply = SyncChannel::Reply::kUpdates;
  stream.trace->reached = held.QuitClosure();
  Remote();
  held.Run();
  store->service->GetAutofillBackend(
      base::BindLambdaForTesting([](AutofillWebDataBackend* backend) {
        ASSERT_TRUE(backend->GetDatabase()->GetSQLConnection()->Execute(
            "CREATE TEMP TRIGGER reject_marker BEFORE INSERT ON "
            "autofill_model_type_state BEGIN SELECT RAISE(FAIL,'marker'); "
            "END"));
      }));
  tasks.RunUntilIdle();
  std::move(stream.trace->paused).Run();
  stream.Wait(Result::kDelivered);
  stream.Wait(Result::kFailed);
  Restart();
  Check(*store);
  EXPECT_EQ(Marker(), marker);
  EXPECT_EQ(Entry().SerializeAsString(), prior);
  ASSERT_TRUE(Join());
  Check(*store, u"Remote");
  EXPECT_TRUE(stream.trace->commits.empty());
}

INSTANTIATE_TEST_SUITE_P(Chromium,
                         RecordedPayment,
                         testing::Values(Method::kCard, Method::kIban));

class PaymentCut : public PaymentCase,
                   public testing::WithParamInterface<std::tuple<Method, Cut>> {
 protected:
  enum class Action { kJoin, kEdit, kDelete };

  void Interrupt(Action action) {
    auto [kind, cut] = GetParam();
    method = kind;
    Add(*store);
    Start();
    ASSERT_TRUE(stream.trace);
    const bool joining = action == Action::kJoin;
    const bool deleting = action == Action::kDelete;
    std::string marker = "0";
    int64_t version = -1;
    int64_t sequence = 0;
    if (!joining) {
      stream.Wait();
      ASSERT_TRUE(stream.trace);
      marker = Marker();
      auto prior = Entry();
      version = prior.server_version();
      sequence = prior.sequence_number();
      ASSERT_GT(version, 0);
      ASSERT_EQ(sequence, prior.acked_sequence_number());
    }
    base::RunLoop held;
    stream.trace->reached = held.QuitClosure();
    PauseAt(*stream.trace, cut);
    if (deleting) {
      Remove();
    } else if (!joining) {
      Edit();
    }
    if (cut == Cut::kAfterGive) {
      stream.Wait();
    } else {
      held.Run();
      ASSERT_TRUE(stream.trace->paused);
    }
    // Inspect the reopened database before Rust has a chance to repair it.
    Restart();
    const bool pending =
        cut == Cut::kBeforeCommit || cut == Cut::kBeforeConfirmation;
    if (pending) {
      EXPECT_EQ(Marker(), marker);
    } else {
      EXPECT_FALSE(Marker().empty());
      EXPECT_NE(Marker(), marker);
    }
    if (deleting) {
      Empty();
    } else {
      Check(*store, joining ? u"Travel" : u"Local");
    }
    if (deleting && !pending) {
      EXPECT_TRUE(Read()->metadata.GetAllMetadata().empty());
    } else {
      auto entry = Entry();
      EXPECT_EQ(entry.is_deleted(), deleting);
      EXPECT_EQ(entry.sequence_number(), sequence + 1);
      EXPECT_EQ(entry.acked_sequence_number(),
                pending ? sequence : sequence + 1);
      if (pending) {
        EXPECT_EQ(entry.server_version(), version);
      } else {
        EXPECT_GT(entry.server_version(), version);
      }
    }
    ASSERT_TRUE(Join());
    const bool replay = joining ? cut != Cut::kAfterGive : pending;
    EXPECT_EQ(stream.trace->commits.size(), replay ? 1u : 0u);
    if (deleting) {
      Empty();
      EXPECT_TRUE(Has(nullptr));
      EXPECT_TRUE(Read()->metadata.GetAllMetadata().empty());
    } else {
      Check(*store, joining ? u"Travel" : u"Local");
      EXPECT_TRUE(Has(joining ? R"({"nickname":"Travel"})"
                              : R"({"nickname":"Local"})"));
      auto entry = Entry();
      EXPECT_EQ(entry.sequence_number(), entry.acked_sequence_number());
    }
  }
};

TEST_P(PaymentCut, Join) {
  Interrupt(Action::kJoin);
}
TEST_P(PaymentCut, Edit) {
  Interrupt(Action::kEdit);
}
TEST_P(PaymentCut, Deletion) {
  Interrupt(Action::kDelete);
}

INSTANTIATE_TEST_SUITE_P(
    Recovery,
    PaymentCut,
    testing::Combine(testing::Values(Method::kCard, Method::kIban),
                     testing::Values(Cut::kBeforeCommit,
                                     Cut::kBeforeConfirmation,
                                     Cut::kAfterConfirmation,
                                     Cut::kBeforeGive,
                                     Cut::kAfterGive)));

class PaymentRace
    : public PaymentCase,
      public testing::WithParamInterface<std::tuple<Method, bool>> {};

TEST_P(PaymentRace, PreservePendingBase) {
  auto [kind, remove] = GetParam();
  method = kind;
  Add(*store);
  ASSERT_TRUE(Join());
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
  std::move(stream.trace->paused).Run();
  Restart();
  EXPECT_NE(marker, Marker());
  auto pending = Entry();
  EXPECT_EQ(pending.server_version(), prior.server_version());
  EXPECT_GT(pending.sequence_number(), pending.acked_sequence_number());
  if (remove) {
    Empty();
  } else {
    Check(*store, u"Local");
  }
  ASSERT_TRUE(Join());
  ASSERT_FALSE(stream.trace->commits.empty());
  EXPECT_EQ(stream.trace->commits.front().version(), prior.server_version());
  EXPECT_EQ(stream.trace->commits.front().deleted(), remove);
}

TEST_P(PaymentRace, ReopenAroundRemoteDeletion) {
  auto [kind, before] = GetParam();
  method = kind;
  Add(*store);
  ASSERT_TRUE(Join());
  base::RunLoop held;
  if (before) {
    stream.trace->pause_reply = SyncChannel::Reply::kUpdates;
    stream.trace->reached = held.QuitClosure();
  }
  Remote(true);
  if (before) {
    held.Run();
    Check(*store);
  } else {
    stream.Wait();
    Empty();
  }
  Restart();
  ASSERT_TRUE(Join());
  Empty();
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_TRUE(Has(nullptr));
}

INSTANTIATE_TEST_SUITE_P(Recovery,
                         PaymentRace,
                         testing::Combine(testing::Values(Method::kCard,
                                                          Method::kIban),
                                          testing::Bool()));

TEST_F(Payments, DiagnosticsDoNotExposeLocalPayments) {
  store->service->AddCreditCard(Card());
  store->service->AddLocalIban(Bank(kBankGuid));
  auto rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  ASSERT_EQ(rows->ibans.size(), 1u);
  store->service->GetAutofillBackend(
      base::BindLambdaForTesting([&](AutofillWebDataBackend*) {
        syncer::DataTypeSyncBridge* bridge =
            PaymentRecorder::From(*store->service);
        ASSERT_TRUE(bridge);
        auto data = bridge->GetAllDataForDebugging();
        ASSERT_TRUE(data);
        EXPECT_FALSE(data->HasNext());
        sync_pb::EntitySpecifics specifics;
        specifics.mutable_preference()->set_value(kNumber);
        EXPECT_EQ(bridge->TrimAllSupportedFieldsFromRemoteSpecifics(specifics)
                      .ByteSizeLong(),
                  0u);
      }));
  tasks.RunUntilIdle();
}

TEST_F(Payments, CvcNeverTravelsAndEditingNumberMatchesSettings) {
  auto card = Card();
  card.set_cvc(u"937");
  store->service->AddCreditCard(card);
  ASSERT_TRUE(Join());
  const auto card_name = PaymentName(account.get(), "card");
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  const auto& pref = stream.trace->commits.front().specifics().preference();
  auto fields = base::JSONReader::ReadDict(pref.value(), base::JSON_PARSE_RFC);
  ASSERT_TRUE(fields);
  ASSERT_EQ(fields->size(), 5u);
  EXPECT_FALSE(fields->contains("cvc"));
  EXPECT_EQ(pref.value().find("937"), std::string::npos);
  auto prior = Entry();
  store->service->UpdateLocalCvc(kGuid, u"842");
  tasks.RunUntilIdle();
  EXPECT_EQ(Entry().sequence_number(), prior.sequence_number());
  sync_test_change(account.get(), "card", card_name.c_str(),
                   R"({"number":"4111111111111111","nickname":"Home"})");
  stream.Wait();
  auto rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_EQ(rows->cards.front()->cvc(), u"842");
  EXPECT_EQ(rows->cards.front()->nickname(), u"Home");
  EXPECT_EQ(rows->cards.front()->expiration_month(), 0);
  EXPECT_EQ(rows->cards.front()->expiration_year(), 0);
  EXPECT_TRUE(
      rows->cards.front()->GetRawInfo(autofill::CREDIT_CARD_NAME_FULL).empty());
  sync_test_change(account.get(), "card", card_name.c_str(),
                   R"({"number":"4242424242424242","nickname":"Other"})");
  stream.Wait();
  Restart();
  rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_EQ(rows->cards.front()->number(), u"4242424242424242");
  EXPECT_EQ(rows->cards.front()->cvc(), u"842");
}

TEST_F(Payments, TimeRangeAndDeleteAllOnlyRemoveSelectedCards) {
  store->service->AddCreditCard(Card());
  auto other = Card(kOther);
  other.SetNumber(u"4242424242424242");
  store->service->AddCreditCard(other);
  store->service->AddLocalIban(Bank(kBankGuid));
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 3u);
  stream.Stop();
  // Give the older card an earlier date without changing any synced field.
  store->service->GetAutofillBackend(
      base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
        sql::Statement older(
            backend->GetDatabase()->GetSQLConnection()->GetUniqueStatement(
                "UPDATE credit_cards SET date_modified=1 WHERE guid=?"));
        older.BindString(0, kOther);
        ASSERT_TRUE(older.Run());
      }));
  OpenManager();
  ASSERT_TRUE(Join());
  payments().RemoveLocalDataModifiedBetween(first, base::Time::Max());
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
  EXPECT_TRUE(sync_test_record(account.get(), false, "card",
                               PaymentName(account.get(), "card").c_str(),
                               R"({"number":"4242424242424242"})"));
  EXPECT_TRUE(payments().GetCreditCardByGUID(kOther));
  EXPECT_FALSE(payments().GetCreditCardByGUID(kGuid));
  payments().DeleteAllLocalCreditCards();
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  EXPECT_TRUE(stream.trace->commits.back().deleted());
  EXPECT_EQ(sync_test_count(account.get(), "card"), 0u);
  EXPECT_TRUE(sync_test_record(account.get(), false, "iban",
                               PaymentName(account.get(), "iban").c_str(),
                               R"({"iban":"DE89370400440532013000"})"));
  payments().RemoveByGUID(kBankGuid);
  stream.Wait();
  ASSERT_EQ(stream.trace->commits.size(), 3u);
  EXPECT_TRUE(stream.trace->commits.back().deleted());
  EXPECT_EQ(sync_test_count(account.get(), "iban"), 0u);
}

TEST_F(Payments, LossOfSharedDatabaseRestoresAllFourKinds) {
  auto billing = Address();
  billing.set_guid(kAddressGuid);
  store->service->AddAutofillProfile(billing, base::DoNothing());
  store->service->UpdateAutocompleteEntries(
      {{{u"project|code", u"München #7"}, first, first}});
  store->service->AddCreditCard(Card());
  store->service->AddLocalIban(Bank(kBankGuid));
  Stream forms(tasks), addresses(tasks);
  auto connect = [&] {
    forms.Start(*store, account.get(), AUTOFILL);
    addresses.Start(*store, account.get(), AUTOFILL_PROFILE);
    ASSERT_TRUE(Join());
    forms.Wait();
    addresses.Wait();
  };
  ASSERT_NO_FATAL_FAILURE(connect());
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  ASSERT_EQ(forms.trace->commits.size(), 1u);
  ASSERT_EQ(addresses.trace->commits.size(), 1u);
  sync_test_flush(account.get());
  const auto card_name = PaymentName(account.get(), "card");
  const auto bank_name = PaymentName(account.get(), "iban");
  stream.Stop();
  forms.Stop();
  addresses.Stop();
  store->Reopen(true);
  auto rows = Read();
  ASSERT_TRUE(rows->forms.empty() && rows->addresses.empty() &&
              rows->cards.empty() && rows->ibans.empty());
  ASSERT_NO_FATAL_FAILURE(connect());
  rows = Read();
  ASSERT_EQ(rows->forms.size(), 1u);
  EXPECT_EQ(rows->forms.front().key().value(), u"München #7");
  ASSERT_EQ(rows->addresses.size(), 1u);
  EXPECT_EQ(rows->addresses.front().guid(), kAddressGuid);
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_EQ(rows->cards.front()->guid(), card_name);
  ASSERT_EQ(rows->ibans.size(), 1u);
  EXPECT_EQ(rows->ibans.front()->guid(), bank_name);
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_TRUE(forms.trace->commits.empty());
  EXPECT_TRUE(addresses.trace->commits.empty());
}

TEST_F(Payments, BothDirectionsWithDifferentBillingAddressGuids) {
  auto card = Card();
  card.set_billing_address_id(kAddressGuid);
  card.set_cvc(u"937");
  card.usage_history().set_use_count(9);
  card.usage_history().set_use_date(first);
  auto billing = Address();
  billing.set_guid(kAddressGuid);
  store->service->AddAutofillProfile(billing, base::DoNothing());
  Stream addresses(tasks);
  addresses.Start(*store, account.get(), AUTOFILL_PROFILE);
  addresses.Wait();
  store->service->AddCreditCard(card);
  auto bank = Bank(kBankGuid);
  bank.usage_history().set_use_count(7);
  bank.usage_history().set_use_date(first);
  store->service->AddLocalIban(bank);
  ASSERT_TRUE(Join());
  const auto bank_name = PaymentName(account.get(), "iban");
  const auto card_name = PaymentName(account.get(), "card");
  auto link = R"({"address":")" + std::string(kAddressGuid) + R"("})";
  EXPECT_TRUE(sync_test_record(account.get(), false, "card", card_name.c_str(),
                               link.c_str()));
  sync_test_flush(account.get());
  AccountPtr peer(sync_test_peer(account.get(), Path("peer").value().c_str()),
                  sync_test_drop);
  WebStore other(tasks, Path("Other Web Data"));
  auto address = Address();
  address.set_guid(kOther);
  other.service->AddAutofillProfile(address, base::DoNothing());
  Stream second(tasks), peer_addresses(tasks);
  second.Start(other, peer.get(), type);
  second.Wait();
  ASSERT_TRUE(second.trace);
  auto rows = other.Read(type);
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_TRUE(rows->cards.front()->billing_address_id().empty());
  EXPECT_TRUE(rows->cards.front()->cvc().empty());
  EXPECT_NE(rows->cards.front()->usage_history().use_count(), 9u);
  EXPECT_NE(rows->cards.front()->usage_history().use_date(), first);
  const int signals = second.trace->signals;
  peer_addresses.Start(other, peer.get(), AUTOFILL_PROFILE);
  peer_addresses.Wait();
  // Reading the account puts a barrier behind the address worker. Only
  // that connection ran. Its mapping must wake payments without a poll.
  ASSERT_EQ(sync_test_count(peer.get(), "address"), 1u);
  tasks.RunUntilIdle();
  ASSERT_TRUE(second.trace);
  ASSERT_GT(second.trace->signals, signals);
  second.Wait();
  ASSERT_TRUE(second.trace);
  EXPECT_TRUE(second.trace->commits.empty());
  rows = other.Read(type);
  ASSERT_EQ(rows->cards.size(), 1u);
  ASSERT_EQ(rows->ibans.size(), 1u);
  auto& received = *rows->cards.front();
  EXPECT_EQ(received.guid(), card_name);
  EXPECT_EQ(received.number(), u"4111111111111111");
  EXPECT_EQ(received.GetRawInfo(autofill::CREDIT_CARD_NAME_FULL), u"Zoë 李");
  EXPECT_EQ(received.nickname(), u"Travel");
  EXPECT_EQ(received.expiration_month(), 4);
  EXPECT_EQ(received.expiration_year(), 2031);
  EXPECT_EQ(received.billing_address_id(), kOther);
  EXPECT_TRUE(sync_test_record(peer.get(), false, "card", card_name.c_str(),
                               link.c_str()));
  auto& iban = *rows->ibans.front();
  EXPECT_EQ(iban.guid(), bank_name);
  EXPECT_EQ(iban.value(), u"DE89370400440532013000");
  EXPECT_EQ(iban.nickname(), u"Travel");
  EXPECT_NE(iban.usage_history().use_count(), 7u);
  EXPECT_NE(iban.usage_history().use_date(), first);
  received.SetNumber(u"4242424242424242");
  received.SetRawInfo(autofill::CREDIT_CARD_NAME_FULL, u"Grace");
  received.SetNickname(u"Home");
  received.SetExpirationMonth(6);
  received.SetExpirationYear(2032);
  received.set_cvc(u"842");
  iban.set_value(u"GB82WEST12345698765432");
  iban.set_nickname(u"Work");
  other.service->UpdateCreditCard(received);
  second.Wait();
  ASSERT_TRUE(second.trace);
  other.service->UpdateLocalIban(iban);
  second.Wait();
  ASSERT_TRUE(second.trace);
  sync_test_flush(peer.get());
  sync_test_flush(account.get());
  stream.Wait();
  rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  ASSERT_EQ(rows->ibans.size(), 1u);
  auto& updated = *rows->cards.front();
  EXPECT_EQ(updated.number(), u"4242424242424242");
  EXPECT_EQ(updated.GetRawInfo(autofill::CREDIT_CARD_NAME_FULL), u"Grace");
  EXPECT_EQ(updated.nickname(), u"Home");
  EXPECT_EQ(updated.expiration_month(), 6);
  EXPECT_EQ(updated.expiration_year(), 2032);
  EXPECT_EQ(updated.billing_address_id(), kAddressGuid);
  EXPECT_TRUE(sync_test_record(account.get(), false, "card", card_name.c_str(),
                               link.c_str()));
  EXPECT_EQ(updated.cvc(), u"937");
  EXPECT_EQ(updated.usage_history().use_count(), 9u);
  EXPECT_EQ(updated.usage_history().use_date(), first);
  EXPECT_EQ(rows->ibans.front()->value(), u"GB82WEST12345698765432");
  EXPECT_EQ(rows->ibans.front()->nickname(), u"Work");
  EXPECT_EQ(rows->ibans.front()->usage_history().use_count(), 7u);
  EXPECT_EQ(rows->ibans.front()->usage_history().use_date(), first);
}

TEST_F(Payments, LocalCardGetsItsLinkWhenTheAddressIsUploaded) {
  auto card = Card();
  card.set_billing_address_id(kAddressGuid);
  store->service->AddCreditCard(card);
  ASSERT_TRUE(Join());
  const auto card_name = PaymentName(account.get(), "card");
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  auto link = R"({"address":")" + std::string(kAddressGuid) + R"("})";
  ASSERT_TRUE(sync_test_record(account.get(), false, "card", card_name.c_str(),
                               R"({"number":"4111111111111111"})"));
  EXPECT_FALSE(sync_test_record(account.get(), false, "card", card_name.c_str(),
                                link.c_str()));
  auto rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_EQ(rows->cards.front()->billing_address_id(), kAddressGuid);
  auto sequence = Entry().sequence_number();

  // Observe both uploads in the receiving account before starting its
  // payment processor. Otherwise an in-flight network notification can
  // wake the processor instead of the address worker.
  sync_test_flush(account.get());
  AccountPtr peer(sync_test_peer(account.get(), Path("peer").value().c_str()),
                  sync_test_drop);
  ASSERT_TRUE(sync_test_record(peer.get(), false, "card", card_name.c_str(),
                               R"({"number":"4111111111111111"})"));
  EXPECT_FALSE(sync_test_record(peer.get(), false, "card", card_name.c_str(),
                                link.c_str()));
  ASSERT_EQ(sync_test_count(peer.get(), "address"), 0u);

  auto address = Address();
  address.set_guid(kAddressGuid);
  store->service->AddAutofillProfile(address, base::DoNothing());
  Stream addresses(tasks);
  addresses.Start(*store, account.get(), AUTOFILL_PROFILE);
  addresses.Wait();
  ASSERT_TRUE(
      sync_test_record(account.get(), false, "address", kAddressGuid, "{}"));
  EXPECT_TRUE(sync_test_record(account.get(), false, "card", card_name.c_str(),
                               link.c_str()));
  EXPECT_EQ(Entry().sequence_number(), sequence);
  EXPECT_EQ(stream.trace->commits.size(), 1u);
  rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_EQ(rows->cards.front()->billing_address_id(), kAddressGuid);
  sync_test_flush(account.get());
  sync_test_flush(peer.get());
  ASSERT_TRUE(sync_test_record(peer.get(), false, "card", card_name.c_str(),
                               link.c_str()));
  ASSERT_EQ(sync_test_count(peer.get(), "address"), 1u);

  WebStore other(tasks, Path("Other Web Data"));
  Stream second(tasks), peer_addresses(tasks);
  second.Start(other, peer.get(), type);
  second.Wait();
  ASSERT_TRUE(second.trace);
  auto remote = other.Read(type);
  ASSERT_TRUE(remote->addresses.empty());
  ASSERT_EQ(remote->cards.size(), 1u);
  EXPECT_EQ(remote->cards.front()->guid(), card_name);
  EXPECT_TRUE(remote->cards.front()->billing_address_id().empty());

  // The account has linked the card, but only the address worker can
  // make the new billing address available to this browser.
  const int signals = second.trace->signals;
  base::RunLoop incoming;
  second.trace->incoming = incoming.QuitClosure();
  peer_addresses.Start(other, peer.get(), AUTOFILL_PROFILE);
  peer_addresses.Wait();
  ASSERT_EQ(sync_test_count(peer.get(), "address"), 1u);
  tasks.RunUntilIdle();
  ASSERT_TRUE(second.trace);
  ASSERT_GT(second.trace->signals, signals);
  incoming.Run();
  remote = other.Read(type);
  ASSERT_EQ(remote->addresses.size(), 1u);
  ASSERT_EQ(remote->cards.size(), 1u);
  EXPECT_EQ(remote->cards.front()->billing_address_id(),
            remote->addresses.front().guid());
  EXPECT_EQ(remote->cards.front()->guid(), card_name);
  EXPECT_TRUE(second.trace->commits.empty());
}

TEST_F(Payments, RemovingAddressElsewhereKeepsTheCard) {
  auto address = Address();
  address.set_guid(kAddressGuid);
  store->service->AddAutofillProfile(address, base::DoNothing());
  Stream addresses(tasks);
  addresses.Start(*store, account.get(), AUTOFILL_PROFILE);
  addresses.Wait();
  auto card = Card();
  card.set_billing_address_id(kAddressGuid);
  card.set_cvc(u"937");
  store->service->AddCreditCard(card);
  ASSERT_TRUE(Join());
  const auto card_name = PaymentName(account.get(), "card");
  auto rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_EQ(rows->cards.front()->billing_address_id(), kAddressGuid);
  auto before = Entry();
  auto signals = stream.trace->signals;
  sync_test_change(account.get(), "address", kAddressGuid, nullptr);
  addresses.Wait();
  ASSERT_EQ(sync_test_count(account.get(), "address"), 0u);
  tasks.RunUntilIdle();
  ASSERT_TRUE(stream.trace);
  ASSERT_GT(stream.trace->signals, signals);
  stream.Wait();
  ASSERT_TRUE(stream.trace);
  rows = Read();
  EXPECT_TRUE(rows->addresses.empty());
  ASSERT_EQ(rows->cards.size(), 1u);
  const auto& remaining = *rows->cards.front();
  EXPECT_TRUE(remaining.billing_address_id().empty());
  EXPECT_EQ(remaining.guid(), kGuid);
  EXPECT_EQ(remaining.nickname(), u"Travel");
  EXPECT_EQ(remaining.GetRawInfo(autofill::CREDIT_CARD_NAME_FULL), u"Zoë 李");
  EXPECT_EQ(remaining.number(), u"4111111111111111");
  EXPECT_EQ(remaining.expiration_month(), 4);
  EXPECT_EQ(remaining.expiration_year(), 2031);
  EXPECT_EQ(remaining.cvc(), u"937");
  EXPECT_EQ(Entry().sequence_number(), before.sequence_number());
  EXPECT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(sync_test_record(account.get(), false, "card", card_name.c_str(),
                               R"({"number":"4111111111111111"})"));
}

TEST_F(Payments, SameNumberPairsKeepBothNicknamesWhenRejoining) {
  auto pair = [](WebStore& web, const char* travel, const char* work) {
    web.service->AddCreditCard(Card(travel));
    auto card = Card(work);
    card.SetNickname(u"Work");
    web.service->AddCreditCard(card);
  };
  pair(*store, kGuid, kOther);
  ASSERT_TRUE(Join());
  sync_test_flush(account.get());
  ASSERT_EQ(sync_test_count(account.get(), "card"), 2u);
  // Use both pairings. An implementation that takes the first number
  // match must pick the wrong card in at least one ordering.
  for (bool reversed : {false, true}) {
    const char* travel = reversed ? kAddressGuid : kBankGuid;
    const char* work = reversed ? kBankGuid : kAddressGuid;
    AccountPtr peer(
        sync_test_peer(account.get(),
                       Path(reversed ? "two" : "one").value().c_str()),
        sync_test_drop);
    WebStore other(tasks, Path(reversed ? "Two Web Data" : "One Web Data"));
    pair(other, travel, work);
    for (bool fresh : {false, true}) {
      if (fresh) {
        other.Reopen();
        sync_test_restart(peer.get(), true);
      }
      Stream second(tasks);
      second.Start(other, peer.get(), type);
      second.Wait();
      ASSERT_TRUE(second.trace);
      ASSERT_EQ(second.trace->commits.size(), 2u);
      sync_test_flush(peer.get());
      EXPECT_EQ(sync_test_count(peer.get(), "card"), 2u);
      auto rows = other.Read(type);
      ASSERT_EQ(rows->cards.size(), 2u);
      ASSERT_EQ(rows->metadata.GetAllMetadata().size(), 2u);
      for (const auto& card : rows->cards) {
        ASSERT_TRUE(card->guid() == travel || card->guid() == work);
        EXPECT_EQ(card->nickname(),
                  card->guid() == travel ? u"Travel" : u"Work");
        EXPECT_EQ(autofill::StripSeparatorsAndNormalizeDigits(card->number()),
                  u"4111111111111111");
      }
    }
  }
  sync_test_flush(account.get());
  EXPECT_EQ(sync_test_count(account.get(), "card"), 2u);
}

TEST_F(Payments, MissingKeysBeforeAndAfterFirstSync) {
  store->service->AddCreditCard(Card());
  store->service->AddLocalIban(Bank(kBankGuid));
  auto locked = [&](bool joined) {
    store->ReopenWithoutKeys();
    store->service->GetAutofillBackend(
        base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
          auto* db = backend->GetDatabase();
          auto* table = autofill::PaymentsAutofillTable::FromWebDatabase(db);
          auto card = table->GetCreditCard(kGuid);
          auto iban = table->GetLocalIban(kBankGuid);
          ASSERT_TRUE(card);
          ASSERT_TRUE(iban);
          EXPECT_TRUE(card->number().empty());
          EXPECT_TRUE(iban->value().empty());
          syncer::MetadataBatch batch;
          EXPECT_EQ(autofill::AutofillSyncMetadataTable::FromWebDatabase(db)
                        ->GetAllSyncMetadata(PREFERENCES, &batch),
                    !joined);
          auto* bridge = PaymentRecorder::From(*store->service);
          ASSERT_TRUE(bridge);
          EXPECT_TRUE(bridge->change_processor()->GetError());
        }));
    tasks.RunUntilIdle();
    Start();
    stream.Wait(Result::kFailed);
    stream.Stop();
    store->Reopen();
    auto rows = Read();
    ASSERT_EQ(rows->cards.size(), 1u);
    ASSERT_EQ(rows->ibans.size(), 1u);
    EXPECT_EQ(rows->cards.front()->number(), Card().number());
    EXPECT_EQ(rows->ibans.front()->value(), Bank().value());
    EXPECT_EQ(rows->metadata.GetAllMetadata().size(), joined ? 2u : 0u);
  };
  ASSERT_NO_FATAL_FAILURE(locked(false));
  EXPECT_EQ(sync_test_count(account.get(), "card"), 0u);
  EXPECT_EQ(sync_test_count(account.get(), "iban"), 0u);
  ASSERT_TRUE(Join());
  const auto bank_name = PaymentName(account.get(), "iban");
  const auto card_name = PaymentName(account.get(), "card");
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  stream.Stop();
  auto marker = Marker();
  ASSERT_FALSE(marker.empty());
  ASSERT_NO_FATAL_FAILURE(locked(true));
  EXPECT_EQ(Marker(), marker);
  ASSERT_TRUE(Join());
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_TRUE(sync_test_record(account.get(), false, "card", card_name.c_str(),
                               R"({"number":"4111111111111111"})"));
  EXPECT_TRUE(sync_test_record(account.get(), false, "iban", bank_name.c_str(),
                               R"({"iban":"DE89370400440532013000"})"));
}

TEST_F(Payments, UnreadableNumberStopsSyncUntilNextOpen) {
  store->service->AddCreditCard(Card());
  ASSERT_TRUE(Join());
  const auto card_name = PaymentName(account.get(), "card");
  stream.Stop();
  auto marker = Marker();
  auto metadata = Entry().SerializeAsString();
  std::string encrypted;
  auto replace = [&](bool restore) {
    store->service->GetAutofillBackend(
        base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
          auto* db = backend->GetDatabase()->GetSQLConnection();
          if (!restore) {
            sql::Statement get(db->GetUniqueStatement(
                "SELECT card_number_encrypted FROM credit_cards"));
            ASSERT_TRUE(get.Step());
            encrypted = get.ColumnString(0);
            ASSERT_FALSE(encrypted.empty());
          }
          sql::Statement write(db->GetUniqueStatement(
              "UPDATE credit_cards SET card_number_encrypted=?"));
          write.BindBlob(0, restore ? encrypted : encrypted.substr(0, 3));
          ASSERT_TRUE(write.Run());
        }));
    tasks.RunUntilIdle();
    store->Reopen();
  };
  replace(false);
  auto rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  ASSERT_TRUE(rows->cards.front()->number().empty());
  Start();
  stream.Wait(Result::kFailed);
  stream.Stop();
  EXPECT_EQ(Entry().SerializeAsString(), metadata);
  EXPECT_EQ(Marker(), marker);
  EXPECT_TRUE(sync_test_record(account.get(), false, "card", card_name.c_str(),
                               R"({"number":"4111111111111111"})"));
  replace(true);
  ASSERT_TRUE(Join());
  rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_EQ(rows->cards.front()->number(), Card().number());
  EXPECT_TRUE(stream.trace->commits.empty());
}

TEST_F(Payments, RefusedEditSurvivesUseUntilAnExplicitEdit) {
  store->service->AddCreditCard(Card());
  ASSERT_TRUE(Join());
  const auto card_name = PaymentName(account.get(), "card");
  // SetNickname trims spaces. Applying only part of the update would
  // silently discard both the original card and the precise account value.
  sync_test_change(account.get(), "card", card_name.c_str(),
                   R"({"number":"4242424242424242","nickname":"  Home  "})");
  stream.Wait();
  for (int attempt = 0; attempt < 2; ++attempt) {
    auto rows = Read();
    ASSERT_EQ(rows->cards.size(), 1u);
    EXPECT_EQ(rows->cards.front()->number(), Card().number());
    EXPECT_EQ(rows->cards.front()->nickname(), u"Travel");
    auto entry = Entry();
    ASSERT_TRUE(entry.possibly_trimmed_base_specifics().has_preference());
    auto kept = base::JSONReader::ReadDict(
        entry.possibly_trimmed_base_specifics().preference().value(),
        base::JSON_PARSE_RFC);
    ASSERT_TRUE(kept);
    ASSERT_TRUE(kept->FindString("nickname"));
    EXPECT_EQ(*kept->FindString("nickname"), "  Home  ");
    EXPECT_EQ(entry.sequence_number(), entry.acked_sequence_number());
    stream.Stop();
    OpenManager();
    auto* card = payments().GetCreditCardByGUID(kGuid);
    ASSERT_TRUE(card);
    payments().RecordUseOfCard(*card);
    CloseManager();
    Restart();
    ASSERT_TRUE(Join());
    EXPECT_TRUE(stream.trace->commits.empty());
    EXPECT_TRUE(sync_test_record(
        account.get(), false, "card", card_name.c_str(),
        R"({"number":"4242424242424242","nickname":"  Home  "})"));
  }
  auto rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  EXPECT_GT(rows->cards.front()->usage_history().use_count(), 2u);
  rows->cards.front()->SetNickname(u"Personal");
  store->service->UpdateCreditCard(*rows->cards.front());
  stream.Wait();
  EXPECT_TRUE(sync_test_record(
      account.get(), false, "card", card_name.c_str(),
      R"({"number":"4111111111111111","nickname":"Personal"})"));
  EXPECT_FALSE(Entry().possibly_trimmed_base_specifics().has_preference());
}

TEST_F(Payments, RefusedValueRetriedWithItsOriginalGuid) {
  // Chromium's remove-by-GUID cannot distinguish a card and IBAN that
  // collide. Free the ID while stopped so only startup can retry it.
  store->service->AddCreditCard(Card());
  ASSERT_TRUE(Join());
  sync_test_change(account.get(), "iban", kGuid,
                   R"({"iban":"DE89370400440532013000","nickname":"Work"})");
  stream.Wait();
  auto rows = Read();
  ASSERT_EQ(rows->cards.size(), 1u);
  ASSERT_TRUE(rows->ibans.empty());
  auto key = std::string("iban\n") + kGuid;
  ASSERT_TRUE(rows->metadata.GetAllMetadata().contains(key));
  const auto& entry = *rows->metadata.GetAllMetadata().at(key);
  EXPECT_EQ(entry.sequence_number(), entry.acked_sequence_number());
  EXPECT_TRUE(entry.possibly_trimmed_base_specifics().has_preference());
  stream.Stop();
  store->service->RemoveCreditCard(kGuid);
  tasks.RunUntilIdle();
  EXPECT_TRUE(Read()->ibans.empty());
  store->Reopen();
  rows = Read();
  ASSERT_EQ(rows->ibans.size(), 1u);
  EXPECT_EQ(rows->ibans.front()->guid(), kGuid);
  EXPECT_EQ(rows->ibans.front()->nickname(), u"Work");
  ASSERT_TRUE(rows->metadata.GetAllMetadata().contains(key));
  EXPECT_FALSE(rows->metadata.GetAllMetadata()
                   .at(key)
                   ->has_possibly_trimmed_base_specifics());
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 1u);
  EXPECT_TRUE(stream.trace->commits.front().deleted());
}

TEST_F(Payments, WalletChangesNeverCommit) {
  ASSERT_TRUE(Join());
  CreditCard wallet(CreditCard::RecordType::kMaskedServerCard, "wallet-id");
  wallet.SetNumber(u"1111");
  wallet.SetNetworkForMaskedCard("visaCC");
  store->service->AddServerCreditCardForTesting(wallet);
  store->service->GetAutofillBackend(
      base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
        auto* table = autofill::PaymentsAutofillTable::FromWebDatabase(
            backend->GetDatabase());
        std::vector<std::unique_ptr<CreditCard>> cards;
        ASSERT_TRUE(table->GetServerCreditCards(cards));
        ASSERT_EQ(cards.size(), 1u);
        Iban iban{Iban::InstrumentId(42)};
        backend->NotifyOfIbanChanged(autofill::IbanChange(
            autofill::IbanChange::UPDATE, iban.instrument_id(), iban));
      }));
  tasks.RunUntilIdle();
  EXPECT_TRUE(Read()->metadata.GetAllMetadata().empty());
  ASSERT_TRUE(stream.trace);
  EXPECT_TRUE(stream.trace->commits.empty());
  EXPECT_EQ(sync_test_count(account.get(), "card"), 0u);
  EXPECT_EQ(sync_test_count(account.get(), "iban"), 0u);
}

TEST_F(Payments, FilesContainNeitherNumbersNorHashes) {
  store->service->AddCreditCard(Card());
  store->service->AddLocalIban(Bank(kBankGuid));
  ASSERT_TRUE(Join());
  ASSERT_EQ(stream.trace->commits.size(), 2u);
  std::vector<std::string> needles;
  auto include = [&](std::string bytes) {
    needles.push_back(bytes);
    needles.push_back(base::HexEncode(bytes));
    needles.push_back(base::HexEncodeLower(bytes));
    auto encoded = base::Base64Encode(bytes);
    while (encoded.ends_with('=')) {
      encoded.pop_back();
    }
    needles.push_back(encoded);
  };
  auto check_value = [&](std::string bytes) {
    include(bytes);
    include(base::SHA1HashString(bytes));
    auto sha256 = crypto::hash::Sha256(bytes);
    include(std::string(base::as_string_view(sha256)));
  };
  for (std::string value : {kNumber, "4111 1111 1111 1111", kIban}) {
    check_value(value);
    auto wide = base::UTF8ToUTF16(value);
    check_value(std::string(base::as_string_view(base::as_byte_span(wide))));
  }
  auto rows = Read();
  for (const auto& wire : stream.trace->commits) {
    auto hash = base::SHA1HashString(wire.specifics().SerializeAsString());
    auto key = wire.specifics().preference().name();
    ASSERT_TRUE(rows->metadata.GetAllMetadata().contains(key));
    EXPECT_EQ(rows->metadata.GetAllMetadata().at(key)->specifics_hash(),
              base::Base64Encode(hash));
    include(hash);
  }
  auto scan = [&](bool writing) {
    std::set<std::string> files;
    base::FileEnumerator all(dir.GetPath(), true, base::FileEnumerator::FILES);
    for (auto path = all.Next(); !path.empty(); path = all.Next()) {
      files.insert(path.BaseName().value());
      std::string bytes;
      ASSERT_TRUE(base::ReadFileToString(path, &bytes));
      if (writing && path.BaseName().value() == "Web Data-journal") {
        EXPECT_FALSE(bytes.empty());
      }
      for (const auto& needle : needles) {
        EXPECT_EQ(bytes.find(needle), std::string::npos) << path.BaseName();
      }
    }
    EXPECT_TRUE(files.contains("Web Data"));
    EXPECT_TRUE(files.contains("sync"));
    if (writing) {
      EXPECT_TRUE(files.contains("Web Data-journal") ||
                  files.contains("Web Data-wal"));
    }
  };
  scan(false);
  stream.Stop();
  auto card = Card();
  card.SetNickname(u"Edited");
  store->service->UpdateCreditCard(card);
  tasks.RunUntilIdle();
  auto pending = Read();
  const auto& entry =
      *pending->metadata.GetAllMetadata().at(std::string("card\n") + kGuid);
  ASSERT_GT(entry.sequence_number(), entry.acked_sequence_number());
  ASSERT_FALSE(entry.base_specifics_hash().empty());
  for (const auto& digest :
       {entry.specifics_hash(), entry.base_specifics_hash()}) {
    std::string raw;
    ASSERT_TRUE(base::Base64Decode(digest, &raw));
    ASSERT_FALSE(raw.empty());
    include(raw);
  }
  // Force both pages into a real rollback journal. After a normal commit
  // SQLite may have already truncated or unlinked it.
  store->service->GetAutofillBackend(
      base::BindLambdaForTesting([&](AutofillWebDataBackend* backend) {
        auto* db = backend->GetDatabase()->GetSQLConnection();
        const bool enclosing = db->HasActiveTransactions();
        sql::Transaction transaction(db);
        ASSERT_TRUE(transaction.Begin());
        ASSERT_TRUE(db->Execute("UPDATE credit_cards SET nickname='journal'"));
        ASSERT_EQ(db->GetLastChangeCount(), 1);
        ASSERT_TRUE(db->Execute("DELETE FROM autofill_sync_metadata"));
        ASSERT_EQ(db->GetLastChangeCount(), 2);
        scan(true);
        transaction.Rollback();
        if (enclosing) {
          backend->CommitChanges();
        }
      }));
  tasks.RunUntilIdle();
  EXPECT_EQ(Read()->metadata.GetAllMetadata().size(), 2u);
  store.reset();
  account.reset();
  scan(false);
}

}  // namespace
}  // namespace tangent::sync_test::web_data
