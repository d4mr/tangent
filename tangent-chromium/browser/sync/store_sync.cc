// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/store_sync.h"

#include "base/functional/bind.h"
#include "base/task/bind_post_task.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/autofill/core/browser/webdata/addresses/autofill_profile_sync_bridge.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_sync_bridge.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/common/autofill_prefs.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"

namespace tangent {

StoreSync::StoreSync(syncer::DataType type, std::string name, Report report)
    : type_(type), name_(std::move(name)), report_(std::move(report)) {}

StoreSync::~StoreSync() = default;

void StoreSync::StartPasswords(Profile* profile,
                               const SyncPort& port,
                               const std::string& cache_guid) {
  CHECK_EQ(type_, syncer::PASSWORDS);
  passwords_ = ProfilePasswordStoreFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!passwords_) {
    return Finish(Result::kFailed);
  }
  Start(profile, port, cache_guid, passwords_->CreateSyncControllerDelegate(),
        passwords_->CreateSyncControllerDelegate());
}

bool StoreSync::AutofillAllowed(const PrefService& prefs) {
  return !autofill::prefs::IsAutofillProfileManaged(&prefs) ||
         autofill::prefs::IsAutofillProfileEnabled(&prefs);
}

void StoreSync::StartWebData(
    Profile* profile,
    const SyncPort& port,
    const std::string& cache_guid,
    scoped_refptr<autofill::AutofillWebDataService> service) {
  CHECK(type_ == syncer::AUTOFILL || type_ == syncer::AUTOFILL_PROFILE);
  if (!service) {
    return Finish(Result::kFailed);
  }
  auto provider = base::BindRepeating(
      [](scoped_refptr<autofill::AutofillWebDataService> service,
         syncer::DataType type, base::RepeatingClosure failed) {
        auto* bridge = type == syncer::AUTOFILL
                           ? autofill::AutocompleteSyncBridge::FromWebDataService(
                                 service.get())
                           : autofill::AutofillProfileSyncBridge::FromWebDataService(
                                 service.get());
        base::WeakPtr<syncer::DataTypeControllerDelegate> delegate;
        if (bridge) {
          delegate = bridge->change_processor()->GetControllerDelegate();
        }
        if (!delegate) {
          failed.Run();
        }
        return delegate;
      },
      service, type_,
      base::BindPostTaskToCurrentDefault(base::BindRepeating(
          &StoreSync::Finish, weak_.GetWeakPtr(), Result::kFailed)));
  auto delegate = [&] {
    return std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
        service->GetDBTaskRunner(), provider);
  };
  Start(profile, port, cache_guid, delegate(), delegate());
}

void StoreSync::Start(Profile* profile,
                      const SyncPort& port,
                      const std::string& cache_guid,
                      Delegate delegate,
                      Delegate counts) {
  CHECK(profile->IsRegularProfile() && !profile->IsOffTheRecord());
  if (!delegate || !counts) {
    return Finish(Result::kFailed);
  }
  counts_ = std::move(counts);
  auto controller = std::make_unique<syncer::DataTypeController>(
      type_, std::move(delegate), nullptr);
  connection_ = std::make_unique<SyncConnection>(
      std::move(controller),
      SyncChannel::Create(port, profile->GetPath().BaseName().value(), type_),
      cache_guid, base::BindRepeating(&StoreSync::Round, weak_.GetWeakPtr()));
  connection_->Start();
}

void StoreSync::Disable() {
  weak_.InvalidateWeakPtrs();
  connection_.reset();
  if (counts_) {
    counts_->ClearMetadataIfStopped();
  }
}

void StoreSync::Round(Result result, std::string error) {
  settled_ = false;
  if (result != Result::kDelivered) {
    Finish(result);
    return;
  }
  // The last commit and update are only posted. Ask behind both of
  // them, including any local edits whose nudges are still on the way.
  counts_->GetUnsyncedDataCount(
      base::BindOnce(&StoreSync::Counted, weak_.GetWeakPtr()));
}

void StoreSync::Counted(size_t count) {
  if (connection_->IsSettled()) {
    settled_ = count == 0;
    Finish(Result::kDelivered);
  }
}

void StoreSync::Finish(Result result) {
  if (result == Result::kFailed) {
    settled_ = false;
  }
  result_ = result;
  report_.Run();
}

}  // namespace tangent
