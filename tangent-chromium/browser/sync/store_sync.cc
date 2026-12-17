// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/store_sync.h"

#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/task/bind_post_task.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/autofill/core/browser/webdata/addresses/autofill_profile_sync_bridge.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_sync_bridge.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/common/autofill_prefs.h"
#include "components/history/core/browser/history_service.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "tangent/browser/sync/history_recorder.h"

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

namespace {

using Delegates =
    base::OnceCallback<void(StoreSync::Delegate, StoreSync::Delegate)>;

void RemovalDelegates(std::string membership,
                      Delegates reply,
                      history::HistoryBackend* backend,
                      history::URLDatabase* db) {
  auto* recorder = history::HistoryRecorder::From(*backend);
  if (!db || !recorder || !recorder->Prepare(membership)) {
    return std::move(reply).Run(nullptr, nullptr);
  }
  auto provider = base::BindRepeating(
      [](base::WeakPtr<syncer::DataTypeControllerDelegate> delegate) {
        return delegate;
      },
      recorder->change_processor()->GetControllerDelegate());
  auto delegate = [&] {
    return std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
        base::SequencedTaskRunner::GetCurrentDefault(), provider);
  };
  std::move(reply).Run(delegate(), delegate());
}

void ListVisits(base::WeakPtr<history::HistoryService> service,
                int64_t before,
                SyncConnection::Page reply) {
  if (!service) {
    return std::move(reply).Run(-1, {});
  }
  service->ScheduleDBTaskForUI(base::BindOnce(
      [](int64_t before, SyncConnection::Page reply,
         history::HistoryBackend* backend, history::URLDatabase* db) {
        auto* recorder = history::HistoryRecorder::From(*backend);
        if (!db || !recorder) {
          return std::move(reply).Run(-1, {});
        }
        recorder->List(before, std::move(reply));
      },
      before, std::move(reply)));
}

}  // namespace

void StoreSync::StartHistory(Profile* profile,
                             std::shared_ptr<SyncPort> port,
                             const std::string& cache_guid,
                             std::string membership,
                             StoreSync& visits) {
  CHECK_EQ(type_, syncer::PREFERENCES);
  CHECK_EQ(visits.type_, syncer::HISTORY);
  auto* history = HistoryServiceFactory::GetForProfile(
      profile, ServiceAccessType::IMPLICIT_ACCESS);
  if (!history) {
    return Finish(Result::kFailed);
  }
  after_first_round_ = base::BindOnce(
      &StoreSync::StartVisits, visits.weak_.GetWeakPtr(), profile, port,
      cache_guid, history->AsWeakPtr());
  auto ready = base::BindOnce(
      [](base::WeakPtr<StoreSync> owner, Profile* profile,
         std::shared_ptr<SyncPort> port, const std::string& cache_guid,
         Delegate delegate, Delegate counts) {
        if (owner) {
          owner->Start(profile, *port, cache_guid, std::move(delegate),
                       std::move(counts),
                       history::HistoryRecorder::kDeletionStore);
        }
      },
      weak_.GetWeakPtr(), profile, port, cache_guid);
  history->ScheduleDBTaskForUI(base::BindOnce(
      &RemovalDelegates, std::move(membership),
      base::BindPostTaskToCurrentDefault(std::move(ready))));
}

void StoreSync::LeaveHistory(Profile* profile, std::string membership) {
  auto* service = HistoryServiceFactory::GetForProfileWithoutCreating(profile);
  if (!service) {
    return;
  }
  service->ScheduleDBTaskForUI(base::BindOnce(
      [](std::string membership, history::HistoryBackend* backend,
         history::URLDatabase* db) {
        auto* recorder = history::HistoryRecorder::From(*backend);
        if (!db || !recorder || !recorder->Prepare(membership)) {
          LOG(ERROR) << "Could not retire history removals at sign-out. "
                        "They must be retired before the next join.";
        }
      },
      std::move(membership)));
}

void StoreSync::StartVisits(Profile* profile,
                            std::shared_ptr<SyncPort> port,
                            const std::string& cache_guid,
                            base::WeakPtr<history::HistoryService> service) {
  if (!service) {
    return Finish(Result::kFailed);
  }
  Start(profile, *port, cache_guid, service->GetHistorySyncControllerDelegate(),
        service->GetHistorySyncControllerDelegate(), 0,
        base::BindRepeating(&ListVisits, service));
}

void StoreSync::Start(Profile* profile,
                      const SyncPort& port,
                      const std::string& cache_guid,
                      Delegate delegate,
                      Delegate counts,
                      uint32_t store,
                      SyncConnection::List list) {
  CHECK(profile->IsRegularProfile() && !profile->IsOffTheRecord());
  if (!delegate || !counts) {
    return Finish(Result::kFailed);
  }
  counts_ = std::move(counts);
  auto controller = std::make_unique<syncer::DataTypeController>(
      type_, std::move(delegate), nullptr);
  connection_ = std::make_unique<SyncConnection>(
      std::move(controller),
      SyncChannel::Create(port, profile->GetPath().BaseName().value(), type_,
                          store),
      cache_guid, base::BindRepeating(&StoreSync::Round, weak_.GetWeakPtr()),
      std::move(list));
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
    if (settled_ && after_first_round_) {
      std::move(after_first_round_).Run();
    }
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
