// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_PASSWORD_SYNC_H_
#define TANGENT_BROWSER_SYNC_PASSWORD_SYNC_H_

#include "base/functional/bind.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/sync/model/data_type_controller_delegate.h"
#include "tangent/browser/sync/sync_connection.h"

namespace tangent {

// One profile, on the browser UI sequence. The controller posts to the
// password database's own sequence. Keep the store until it disconnects.
class PasswordSync {
 public:
  using Result = SyncConnection::Result;
  using Report = base::RepeatingCallback<void(Result)>;

  explicit PasswordSync(Report report) : report_(std::move(report)) {}

  void Start(Profile* profile, const SyncPort& port, const std::string& device) {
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
        device, base::BindRepeating(&PasswordSync::Round, weak_.GetWeakPtr()));
    connection_->Start();
  }

  bool Seen() const {
    return settled_ && connection_ && connection_->IsSettled();
  }

  std::optional<Result> result() const { return result_; }

 private:
  void Round(Result result, std::string error) {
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

  void Counted(size_t count) {
    if (connection_->IsSettled()) {
      settled_ = count == 0;
      Finish(Result::kDelivered);
    }
  }

  void Finish(Result result) {
    result_ = result;
    report_.Run(result);
  }

  Report report_;
  std::optional<Result> result_;
  bool settled_ = false;
  scoped_refptr<password_manager::PasswordStoreInterface> store_;
  std::unique_ptr<syncer::DataTypeControllerDelegate> counts_;
  std::unique_ptr<SyncConnection> connection_;
  base::WeakPtrFactory<PasswordSync> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_PASSWORD_SYNC_H_
