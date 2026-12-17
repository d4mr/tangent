// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/payment_recorder.h"

#include <set>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/hash/sha1.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/memory/ptr_util.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/uuid.h"
#include "components/autofill/core/browser/webdata/autofill_sync_metadata_table.h"
#include "components/autofill/core/browser/webdata/autofill_table_util.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_backend.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/browser/webdata/payments/payments_autofill_table.h"
#include "components/autofill/core/common/credit_card_number_validation.h"
#include "components/sync/base/deletion_origin.h"
#include "components/sync/model/client_tag_based_data_type_processor.h"
#include "components/sync/model/metadata_batch.h"
#include "components/sync/model/mutable_data_batch.h"
#include "components/sync/model/sync_metadata_store_change_list.h"
#include "components/sync/protocol/entity_metadata.pb.h"
#include "components/webdata/common/web_database.h"
#include "sql/database.h"
#include "sql/transaction.h"

namespace tangent {
namespace {
using autofill::CreditCard;
using autofill::Iban;
using syncer::PREFERENCES;

int kRecorderKey;

// In scoped mode this owns the transaction. In legacy mode a nested
// rollback poisons the enclosing transaction. Finish it on either path
// before another Web Data task can start.
template <class Action>
bool Transact(autofill::AutofillWebDataBackend& backend, Action action) {
  auto* db = backend.GetDatabase()->GetSQLConnection();
  const bool enclosing = db->HasActiveTransactions();
  bool ok;
  {
    sql::Transaction transaction(db);
    ok = transaction.Begin() && action() && transaction.Commit();
  }
  if (enclosing) {
    backend.CommitChanges();
  }
  return ok;
}

syncer::ModelError DatabaseError() {
  return {FROM_HERE,
          syncer::ModelError::Type::kAutofillWalletFailedToLoadDatabase};
}

bool ValidKey(const std::string& key) {
  return (key.starts_with("card\n") || key.starts_with("iban\n")) &&
         base::Uuid::ParseLowercase(key.substr(5)).is_valid();
}

base::DictValue Fields(const CreditCard& card) {
  base::DictValue fields;
  auto number = autofill::StripSeparatorsAndNormalizeDigits(card.number());
  if (number.empty() || !base::ContainsOnlyChars(number, u"0123456789")) {
    return fields;
  }
  fields.Set("number", number);
  auto holder = card.GetRawInfo(autofill::CREDIT_CARD_NAME_FULL);
  if (!holder.empty()) {
    fields.Set("holder", holder);
  }
  if (card.expiration_month()) {
    fields.Set("month", card.expiration_month());
  }
  if (card.expiration_year()) {
    fields.Set("year", card.expiration_year());
  }
  if (!card.nickname().empty()) {
    fields.Set("nickname", card.nickname());
  }
  if (base::Uuid::ParseLowercase(card.billing_address_id()).is_valid()) {
    fields.Set("address", card.billing_address_id());
  }
  return fields;
}

base::DictValue Fields(const Iban& iban) {
  base::DictValue fields;
  if (!iban.value().empty()) {
    fields.Set("iban", iban.value());
    if (!iban.nickname().empty()) {
      fields.Set("nickname", iban.nickname());
    }
  }
  return fields;
}

std::unique_ptr<syncer::EntityData> Entry(std::string key,
                                          base::DictValue fields) {
  if (!ValidKey(key) || fields.empty()) {
    return nullptr;
  }
  auto value = base::WriteJson(fields);
  if (!value) {
    return nullptr;
  }
  auto data = std::make_unique<syncer::EntityData>();
  data->name = key;
  auto* pref = data->specifics.mutable_preference();
  pref->set_name(key);
  pref->set_value(*value);
  return data;
}

// The processor sees no retained specifics. Only a value that Chromium
// cannot represent occupies this field in the encrypted on-disk message.
class PaymentChanges final : public syncer::SyncMetadataStoreChangeList {
 public:
  using SyncMetadataStoreChangeList::SyncMetadataStoreChangeList;

  void UpdateMetadata(const std::string& key,
                      const sync_pb::EntityMetadata& metadata) override {
    auto it = refused.find(key);
    if (it == refused.end()) {
      SyncMetadataStoreChangeList::UpdateMetadata(key, metadata);
      return;
    }
    auto kept = metadata;
    *kept.mutable_possibly_trimmed_base_specifics() = it->second;
    SyncMetadataStoreChangeList::UpdateMetadata(key, kept);
  }

  std::map<std::string, sync_pb::EntitySpecifics> refused;
};

}  // namespace

void PaymentRecorder::Create(autofill::AutofillWebDataService& service,
                             autofill::AutofillWebDataBackend& backend) {
  CHECK(!From(service));
  service.GetDBUserData().SetUserData(
      &kRecorderKey, base::WrapUnique(new PaymentRecorder(backend)));
}

PaymentRecorder* PaymentRecorder::From(
    autofill::AutofillWebDataService& service) {
  return static_cast<PaymentRecorder*>(
      service.GetDBUserData().GetUserData(&kRecorderKey));
}

PaymentRecorder::PaymentRecorder(autofill::AutofillWebDataBackend& backend)
    : DataTypeSyncBridge(
          std::make_unique<syncer::ClientTagBasedDataTypeProcessor>(
              PREFERENCES,
              base::DoNothing())),
      backend_(backend) {
  backend_->AddObserver(this);
  if ((!backend_->GetDatabase() || !Load()) &&
      !change_processor()->GetError()) {
    change_processor()->ReportError(DatabaseError());
  }
}

PaymentRecorder::~PaymentRecorder() {
  backend_->RemoveObserver(this);
}

autofill::PaymentsAutofillTable& PaymentRecorder::payments() const {
  return *autofill::PaymentsAutofillTable::FromWebDatabase(
      backend_->GetDatabase());
}

autofill::AutofillSyncMetadataTable& PaymentRecorder::metadata() const {
  return *autofill::AutofillSyncMetadataTable::FromWebDatabase(
      backend_->GetDatabase());
}

void PaymentRecorder::Refresh() {
  // This is the UI invalidation understood by PaymentsDataManager for
  // both cards and IBANs. No Wallet bridge or server table is involved.
  backend_->NotifyOnAutofillChangedBySync(syncer::AUTOFILL_WALLET_DATA);
}

bool PaymentRecorder::Load() {
  auto batch = std::make_unique<syncer::MetadataBatch>();
  if (!metadata().GetAllSyncMetadata(PREFERENCES, batch.get())) {
    return false;
  }
  // Distinguish a missing row from a present row whose number couldn't
  // be opened. The latter must stop sync before even accepting updates.
  auto rows = ReadAll();
  if (!rows) {
    return false;
  }
  std::set<std::string> present;
  while (rows->HasNext()) {
    present.insert(rows->Next().first);
  }
  bool reset = false;
  bool refresh = false;
  if (!Transact(*backend_, [&] {
        for (const auto& [key, entry] : batch->GetAllMetadata()) {
          if (!ValidKey(key)) {
            return false;
          }
          const auto& kept = entry->possibly_trimmed_base_specifics();
          if (kept.has_preference()) {
            if (kept.preference().name() != key || entry->is_deleted()) {
              return false;
            }
            auto result = Write(key, kept.preference().value());
            if (result == Result::kError) {
              return false;
            }
            entry->clear_possibly_trimmed_base_specifics();
            if (result == Result::kStored) {
              if (!metadata().UpdateEntityMetadata(PREFERENCES, key, *entry)) {
                return false;
              }
              refresh = true;
            }
          } else if (!entry->is_deleted() && !present.contains(key)) {
            // No tombstone authorizes deleting this entry anywhere else.
            reset = true;
            return metadata().DeleteAllSyncMetadata(PREFERENCES) &&
                   metadata().ClearDataTypeState(PREFERENCES);
          }
        }
        return true;
      })) {
    return false;
  }
  if (refresh) {
    Refresh();
  }
  if (reset) {
    refused_local_hashes_.clear();
    batch = std::make_unique<syncer::MetadataBatch>();
  }
  change_processor()->ModelReadyToSync(std::move(batch));
  return true;
}

void PaymentRecorder::CreditCardChanged(
    const autofill::CreditCardChange& change) {
  if (change.data_model().record_type() == CreditCard::RecordType::kLocalCard) {
    Record("card\n" + change.key(),
           change.type() == autofill::CreditCardChange::REMOVE);
  }
}

void PaymentRecorder::IbanChanged(const autofill::IbanChange& change) {
  if (change.data_model().record_type() == Iban::kLocalIban) {
    Record("iban\n" + change.data_model().guid(),
           change.type() == autofill::IbanChange::REMOVE);
  }
}

void PaymentRecorder::Record(std::string key, bool removed) {
  if (!change_processor()->IsTrackingMetadata() ||
      change_processor()->GetError()) {
    return;
  }
  // The service owns the outer transaction. Roll it back too if the
  // row and its sequence cannot both be stored.
  sql::Transaction transaction(backend_->GetDatabase()->GetSQLConnection());
  if (!transaction.Begin() || !ValidKey(key)) {
    return change_processor()->ReportError(DatabaseError());
  }
  syncer::SyncMetadataStoreChangeList store(
      &metadata(), PREFERENCES,
      base::BindRepeating(&syncer::DataTypeLocalChangeProcessor::ReportError,
                          change_processor()->GetWeakPtr()));
  if (removed) {
    change_processor()->Delete(key, syncer::DeletionOrigin::Unspecified(),
                               &store);
  } else {
    auto data = Read(key);
    if (!data) {
      return change_processor()->ReportError(DatabaseError());
    }
    auto it = refused_local_hashes_.find(key);
    if (it != refused_local_hashes_.end() &&
        it->second ==
            base::SHA1HashString(data->specifics.SerializeAsString())) {
      if (!transaction.Commit()) {
        change_processor()->ReportError(DatabaseError());
      }
      return;
    }
    change_processor()->Put(key, std::move(data), &store);
  }
  refused_local_hashes_.erase(key);
  if (!change_processor()->GetError() && !transaction.Commit()) {
    change_processor()->ReportError(DatabaseError());
  }
}

std::unique_ptr<syncer::EntityData> PaymentRecorder::Read(
    const std::string& key) const {
  if (!ValidKey(key)) {
    return nullptr;
  }
  if (key.starts_with("card\n")) {
    auto card = payments().GetCreditCard(key.substr(5));
    return card ? Entry(key, Fields(*card)) : nullptr;
  }
  auto iban = payments().GetLocalIban(key.substr(5));
  return iban ? Entry(key, Fields(*iban)) : nullptr;
}

std::unique_ptr<syncer::DataBatch> PaymentRecorder::GetDataForCommit(
    StorageKeyList keys) {
  auto batch = std::make_unique<syncer::MutableDataBatch>();
  for (const auto& key : keys) {
    auto data = Read(key);
    if (!data) {
      change_processor()->ReportError(DatabaseError());
      return nullptr;
    }
    batch->Put(key, std::move(data));
  }
  return batch;
}

std::unique_ptr<syncer::DataBatch> PaymentRecorder::GetAllDataForDebugging() {
  // The sync-internals node browser must never receive payment details.
  return std::make_unique<syncer::MutableDataBatch>();
}

std::unique_ptr<syncer::DataBatch> PaymentRecorder::ReadAll() {
  std::vector<std::unique_ptr<CreditCard>> cards;
  std::vector<std::unique_ptr<Iban>> ibans;
  auto batch = std::make_unique<syncer::MutableDataBatch>();
  auto add = [&](const auto& entries, const char* prefix) {
    for (const auto& row : entries) {
      std::string key = prefix + row->guid();
      auto data = Entry(key, Fields(*row));
      if (!data) {
        return false;
      }
      batch->Put(key, std::move(data));
    }
    return true;
  };
  if (!payments().GetCreditCards(&cards) || !payments().GetLocalIbans(&ibans) ||
      !add(cards, "card\n") || !add(ibans, "iban\n")) {
    change_processor()->ReportError(DatabaseError());
    return nullptr;
  }
  return batch;
}

PaymentRecorder::Result PaymentRecorder::Write(const std::string& key,
                                               const std::string& value) {
  const auto guid = key.substr(5);
  auto fields = base::JSONReader::ReadDict(value, base::JSON_PARSE_RFC);
  auto text = [&](std::string_view field) {
    const auto* s = fields->FindString(field);
    return s ? base::UTF8ToUTF16(*s) : std::u16string();
  };
  refused_local_hashes_.erase(key);
  auto refuse = [&](const auto& old) {
    if (old) {
      auto data = Entry(key, Fields(*old));
      if (!data) {
        return Result::kError;
      }
      refused_local_hashes_[key] =
          base::SHA1HashString(data->specifics.SerializeAsString());
    }
    return Result::kRefused;
  };
  if (key.starts_with("card\n")) {
    auto old = payments().GetCreditCard(guid);
    if (old && old->number().empty()) {
      return Result::kError;
    }
    if (!fields || payments().GetLocalIban(guid)) {
      return refuse(old);
    }
    CreditCard card(guid);
    card.SetNumber(text("number"));
    card.SetRawInfo(autofill::CREDIT_CARD_NAME_FULL, text("holder"));
    card.SetNickname(text("nickname"));
    card.SetExpirationMonth(fields->FindInt("month").value_or(0));
    card.SetExpirationYear(fields->FindInt("year").value_or(0));
    card.set_billing_address_id(base::UTF16ToUTF8(text("address")));
    if (!card.HasValidCardNumber() || Fields(card) != *fields ||
        autofill::Truncate(text("holder")) != text("holder")) {
      return refuse(old);
    }
    if (old) {
      card.usage_history() = old->usage_history();
      card.set_is_user_confirmed(old->is_user_confirmed());
      // Like the settings editor, carry the local CVC through a number
      // edit. Only an explicit local CVC operation supplies a new code.
      card.set_cvc(old->cvc());
    }
    if (!(old ? payments().UpdateCreditCard(card)
              : payments().AddCreditCard(card))) {
      return Result::kError;
    }
    auto stored = payments().GetCreditCard(guid);
    return stored && Fields(*stored) == *fields && stored->cvc() == card.cvc()
               ? Result::kStored
               : Result::kError;
  }

  auto old = payments().GetLocalIban(guid);
  if (old && old->value().empty()) {
    return Result::kError;
  }
  if (!fields || payments().GetCreditCard(guid)) {
    return refuse(old);
  }
  Iban iban{Iban::Guid(guid)};
  iban.set_value(text("iban"));
  iban.set_nickname(text("nickname"));
  if (iban.value().empty() || Fields(iban) != *fields) {
    return refuse(old);
  }
  if (old) {
    iban.usage_history() = old->usage_history();
  }
  if (!(old ? payments().UpdateLocalIban(iban)
            : payments().AddLocalIban(iban))) {
    return Result::kError;
  }
  auto stored = payments().GetLocalIban(guid);
  return stored && Fields(*stored) == *fields ? Result::kStored
                                              : Result::kError;
}

PaymentRecorder::Error PaymentRecorder::MergeFullSyncData(
    Changes changes,
    syncer::EntityChangeList incoming) {
  auto rows = ReadAll();
  if (!rows) {
    changes->DropAllChanges();
    return DatabaseError();
  }
  while (rows->HasNext()) {
    auto [key, data] = rows->Next();
    change_processor()->Put(key, std::move(data), changes.get());
  }
  return ApplyIncrementalSyncChanges(std::move(changes), std::move(incoming));
}

PaymentRecorder::Error PaymentRecorder::ApplyIncrementalSyncChanges(
    Changes changes,
    syncer::EntityChangeList incoming) {
  bool refresh = false;
  bool ok = Transact(*backend_, [&] {
    PaymentChanges store(
        &metadata(), PREFERENCES,
        base::BindRepeating(&syncer::DataTypeLocalChangeProcessor::ReportError,
                            change_processor()->GetWeakPtr()));
    for (const auto& change : incoming) {
      const auto& key = change->storage_key();
      if (!ValidKey(key)) {
        return false;
      }
      if (change->type() == syncer::EntityChange::ACTION_DELETE) {
        refused_local_hashes_.erase(key);
        if (!(key.starts_with("card\n")
                  ? payments().RemoveCreditCard(key.substr(5))
                  : payments().RemoveLocalIban(key.substr(5)))) {
          return false;
        }
      } else {
        const auto& specifics = change->data().specifics;
        auto result = Write(key, specifics.preference().value());
        if (result == Result::kError) {
          return false;
        }
        if (result == Result::kRefused) {
          store.refused.emplace(key, specifics);
          continue;
        }
      }
      refresh = true;
    }
    changes->TransferChangesTo(&store);
    return !change_processor()->GetError();
  });
  if (!ok) {
    changes->DropAllChanges();
    return DatabaseError();
  }
  if (refresh) {
    Refresh();
  }
  return std::nullopt;
}

std::string PaymentRecorder::GetStorageKey(
    const syncer::EntityData& data) const {
  return data.specifics.preference().name();
}

std::string PaymentRecorder::GetClientTag(
    const syncer::EntityData& data) const {
  return GetStorageKey(data);
}

bool PaymentRecorder::IsEntityDataValid(const syncer::EntityData& data) const {
  return ValidKey(GetStorageKey(data));
}

sync_pb::EntitySpecifics
PaymentRecorder::TrimAllSupportedFieldsFromRemoteSpecifics(
    const sync_pb::EntitySpecifics&) const {
  return {};
}

}  // namespace tangent
