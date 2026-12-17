// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/password_sync.h"

#include "base/functional/bind.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/sync/model/data_type_controller_delegate.h"

namespace tangent {
PasswordSync::PasswordSync(Report report) : report_(std::move(report)) {}

PasswordSync::~PasswordSync() = default;

void PasswordSync::Start(Profile* profile,
                         const SyncPort& port,
                         const std::string& cache_guid) {
  CHECK(profile->IsRegularProfile() && !profile->IsOffTheRecord());
  store_ = ProfilePasswordStoreFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!store_) {
    Finish(Result::kFailed);
    return;
  }
  counts_ = store_->CreateSyncControllerDelegate();
  auto controller = std::make_unique<syncer::DataTypeController>(
      syncer::PASSWORDS, store_->CreateSyncControllerDelegate(), nullptr);
  connection_ = std::make_unique<SyncConnection>(
      std::move(controller),
      SyncChannel::Create(port, profile->GetPath().BaseName().value(),
                          syncer::PASSWORDS),
      cache_guid,
      base::BindRepeating(&PasswordSync::Round, weak_.GetWeakPtr()));
  connection_->Start();
}

void PasswordSync::Round(Result result, std::string error) {
  settled_ = false;
  if (result != Result::kDelivered) {
    Finish(result);
    return;
  }
  // The last commit and update are only posted. Ask behind both of
  // them, including any local edits whose nudges are still on the way.
  counts_->GetUnsyncedDataCount(
      base::BindOnce(&PasswordSync::Counted, weak_.GetWeakPtr()));
}

void PasswordSync::Counted(size_t count) {
  if (connection_->IsSettled()) {
    settled_ = count == 0;
    Finish(Result::kDelivered);
  }
}

void PasswordSync::Finish(Result result) {
  result_ = result;
  report_.Run(result);
}

}  // namespace tangent
