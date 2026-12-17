// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_PAYMENT_RECORDER_H_
#define TANGENT_BROWSER_SYNC_PAYMENT_RECORDER_H_

#include <map>

#include "base/memory/raw_ref.h"
#include "base/supports_user_data.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service_observer.h"
#include "components/sync/model/data_type_sync_bridge.h"

namespace autofill {
class AutofillWebDataBackend;
class AutofillWebDataService;
class PaymentsAutofillTable;
class AutofillSyncMetadataTable;
}  // namespace autofill

namespace tangent {

// Owned by the profile Web Data service on its DB sequence. The processor
// continues recording across connection stops, including while offline.
class PaymentRecorder final
    : public base::SupportsUserData::Data,
      public syncer::DataTypeSyncBridge,
      public autofill::AutofillWebDataServiceObserverOnDBSequence {
 public:
  static constexpr uint32_t kStore = 3;
  static void Create(autofill::AutofillWebDataService& service,
                     autofill::AutofillWebDataBackend& backend);
  static PaymentRecorder* From(autofill::AutofillWebDataService& service);
  ~PaymentRecorder() override;

 private:
  using Changes = std::unique_ptr<syncer::MetadataChangeList>;
  using Error = std::optional<syncer::ModelError>;
  explicit PaymentRecorder(autofill::AutofillWebDataBackend& backend);
  autofill::PaymentsAutofillTable& payments() const;
  autofill::AutofillSyncMetadataTable& metadata() const;
  bool Load();
  std::unique_ptr<syncer::DataBatch> ReadAll();
  void CreditCardChanged(const autofill::CreditCardChange&) override;
  void IbanChanged(const autofill::IbanChange&) override;
  void Record(std::string key, bool removed);
  std::unique_ptr<syncer::EntityData> Read(const std::string& key) const;
  enum class Result { kStored, kRefused, kError };
  Result Write(const std::string& key, const std::string& value);
  void Refresh();

  Error MergeFullSyncData(Changes, syncer::EntityChangeList) override;
  Error ApplyIncrementalSyncChanges(Changes, syncer::EntityChangeList) override;
  std::unique_ptr<syncer::DataBatch> GetDataForCommit(StorageKeyList) override;
  std::unique_ptr<syncer::DataBatch> GetAllDataForDebugging() override;
  std::string GetClientTag(const syncer::EntityData&) const override;
  std::string GetStorageKey(const syncer::EntityData&) const override;
  sync_pb::EntitySpecifics TrimAllSupportedFieldsFromRemoteSpecifics(
      const sync_pb::EntitySpecifics&) const override;
  bool IsEntityDataValid(const syncer::EntityData&) const override;

  const raw_ref<autofill::AutofillWebDataBackend> backend_;
  // A refused update has a different processor hash from the unchanged
  // local row. A use of that row must not replace the refused value.
  std::map<std::string, std::string> refused_local_hashes_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SYNC_PAYMENT_RECORDER_H_
