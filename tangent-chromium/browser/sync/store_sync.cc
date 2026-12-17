// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/store_sync.h"

#include <deque>
#include <functional>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/task/bind_post_task.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "chrome/browser/extensions/api/storage/settings_sync_util.h"
#include "chrome/browser/extensions/sync/extension_sync_service.h"
#include "chrome/browser/favicon/favicon_service_factory.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/search_engines/template_url_service_factory.h"
#include "chrome/browser/spellchecker/spellcheck_custom_dictionary.h"
#include "chrome/browser/spellchecker/spellcheck_factory.h"
#include "chrome/browser/spellchecker/spellcheck_service.h"
#include "chrome/browser/sync/data_type_store_service_factory.h"
#include "chrome/browser/sync/local_or_syncable_bookmark_sync_service_factory.h"
#include "chrome/browser/webdata_services/web_data_service_factory.h"
#include "components/autofill/core/browser/webdata/addresses/autofill_profile_sync_bridge.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_sync_bridge.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/common/autofill_prefs.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/history/core/browser/history_service.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/scoped_user_pref_update.h"
#include "components/search_engines/template_url_service.h"
#include "components/sync/model/data_type_local_change_processor.h"
#include "components/sync/model/data_type_store_service.h"
#include "components/sync/model/forwarding_data_type_controller_delegate.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"
#include "components/sync/model/syncable_service.h"
#include "components/sync_bookmarks/bookmark_sync_service.h"
#include "components/translate/core/browser/translate_prefs.h"
#include "content/public/browser/host_zoom_map.h"
#include "extensions/browser/api/storage/backend_task_runner.h"
#include "extensions/browser/api/storage/storage_frontend.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/sync/bookmark_folders.h"
#include "tangent/browser/sync/history_recorder.h"
#include "tangent/browser/sync/payment_recorder.h"
#include "tangent/browser/sync/preference_recorder.h"
#include "tangent/browser/sync/profile_recorder.h"
#include "tangent/browser/sync/service_recorder.h"
#include "tangent/browser/sync/space_recorder.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {
namespace {

// One processor must finish stopping before its next start or reset. In
// particular, a stop during LoadModels can be deferred beyond account teardown.
class StoreQueue : public base::SupportsUserData::Data {
 public:
  using Task = base::OnceCallback<void(base::ScopedClosureRunner)>;

  void Run(Task task) {
    if (busy_) {
      pending_.push_back(std::move(task));
      return;
    }
    busy_ = true;
    std::move(task).Run(base::ScopedClosureRunner(
        base::BindPostTaskToCurrentDefault(
            base::BindOnce(&StoreQueue::Next, weak_.GetWeakPtr()))));
  }

 private:
  void Next() {
    busy_ = false;
    if (!pending_.empty()) {
      auto task = std::move(pending_.front());
      pending_.pop_front();
      Run(std::move(task));
    }
  }

  bool busy_ = false;
  std::deque<Task> pending_;
  base::WeakPtrFactory<StoreQueue> weak_{this};
};

base::WeakPtr<syncer::DataTypeControllerDelegate> BookmarkDelegate(
    base::WeakPtr<Profile> profile) {
  if (!profile || profile->ShutdownStarted())
    return {};
  auto* service =
      LocalOrSyncableBookmarkSyncServiceFactory::GetForProfile(profile.get());
  auto* icons = FaviconServiceFactory::GetForProfile(
      profile.get(), ServiceAccessType::IMPLICIT_ACCESS);
  if (!service || !icons)
    return {};
  return service->GetBookmarkSyncControllerDelegate(icons);
}

using WebService = scoped_refptr<autofill::AutofillWebDataService>;

WebService PaymentService(Profile* profile) {
  auto service = WebDataServiceFactory::GetAutofillWebDataForProfile(
      profile, ServiceAccessType::IMPLICIT_ACCESS);
  if (service) {
    service->GetAutofillBackend(base::BindOnce(
        [](WebService service, autofill::AutofillWebDataBackend* backend) {
          if (backend && !PaymentRecorder::From(*service))
            PaymentRecorder::Create(*service, *backend);
        },
        service));
  }
  return service;
}

constexpr char kRecorders = 0;
using Store = PreferenceRecorder::Store;

class Recorders final : public base::SupportsUserData::Data {
 public:
  static Recorders* Get(Profile* profile) {
    return static_cast<Recorders*>(profile->GetUserData(&kRecorders));
  }

  explicit Recorders(Profile& profile)
      : prefs_(*profile.GetPrefs()), translate_(profile.GetPrefs()) {
    auto* extension_service = ExtensionSyncService::Get(&profile);
    auto* permissions = HostContentSettingsMapFactory::GetForProfile(&profile);
    auto* zoom = content::HostZoomMap::GetDefaultForBrowserContext(&profile);
    auto* defaults = profile.GetZoomLevelPrefs();
    if (permissions && zoom && defaults) {
      for (auto store : {Store::kPreferences, Store::kSecure}) {
        preferences_.try_emplace(
            store, store, prefs_.get(), *permissions, *defaults, *zoom,
            translate_, store == Store::kSecure ? extension_service : nullptr);
      }
    }

    auto* stores = DataTypeStoreServiceFactory::GetForProfile(&profile);
    if (!stores)
      return;
    auto add = [&](syncer::DataType type, syncer::SyncableService* service) {
      if (service) {
        services_.try_emplace(type, type, stores->GetStoreFactory(),
                              base::SequencedTaskRunner::GetCurrentDefault(),
                              base::ReturnValueOnce(service->AsWeakPtr()));
      }
    };
    add(syncer::EXTENSIONS, extension_service);
    if (auto* spellcheck = SpellcheckServiceFactory::GetForContext(&profile))
      add(syncer::DICTIONARY, spellcheck->GetCustomDictionary());
    if (auto* search = TemplateURLServiceFactory::GetForProfile(&profile)) {
      search->Load();
      add(syncer::SEARCH_ENGINES, search);
    }
    auto* storage = extensions::StorageFrontend::Get(&profile);
    if (storage &&
        storage->IsStorageEnabled(extensions::settings_namespace::SYNC)) {
      constexpr auto type = syncer::EXTENSION_SETTINGS;
      services_.try_emplace(
          type, type, stores->GetStoreFactory(),
          extensions::GetBackendTaskRunner(),
          extensions::settings_sync_util::GetSyncableServiceProvider(&profile,
                                                                     type));
    }
  }

  ServiceRecorder* service(syncer::DataType type) {
    auto it = services_.find(type);
    return it == services_.end() ? nullptr : &it->second;
  }

  StoreQueue& queue(uint32_t store) { return queues_[store]; }

  // Membership is stored beside the number it qualifies. On a deliberate
  // departure retire refused remote values as well as the processor metadata.
  // A profile that was unloaded at sign-out does this before its next join.
  syncer::DataTypeLocalChangeProcessor* Prepare(Store store,
                                               const std::string& membership) {
    auto found = preferences_.find(store);
    if (found == preferences_.end())
      return nullptr;
    auto* processor = found->second.change_processor();
    const char* path = PreferenceRecorder::MetadataPath(store);
    const auto* previous = prefs_->GetDict(path).FindString("membership");
    if (!previous || *previous != membership) {
      auto delegate = processor->GetControllerDelegate();
      if (!delegate || processor->GetError())
        return nullptr;
      delegate->ClearMetadataIfStopped();
      if (processor->GetError() || processor->IsTrackingMetadata())
        return nullptr;
      ScopedDictPrefUpdate metadata(&prefs_.get(), path);
      metadata->clear();
      metadata->Set("membership", membership);
    }
    return processor;
  }

 private:
  const raw_ref<PrefService> prefs_;
  translate::TranslatePrefs translate_;
  std::map<Store, PreferenceRecorder> preferences_;
  std::map<syncer::DataType, ServiceRecorder> services_;
  std::map<uint32_t, StoreQueue> queues_;
};

StoreSync::Delegate UIDelegate(syncer::DataTypeLocalChangeProcessor& processor) {
  return std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
      base::SequencedTaskRunner::GetCurrentDefault(),
      base::BindRepeating(
          [](base::WeakPtr<syncer::DataTypeControllerDelegate> delegate) {
            return delegate;
          },
          processor.GetControllerDelegate()));
}

}  // namespace

void StoreSync::Initialize(Profile* profile) {
  if (!profile->IsRegularProfile() || profile->IsOffTheRecord() ||
      profile->GetPrefs()->ReadOnly())
    return;
  // A previously joined database must record offline edits from the first
  // local write. Managed payment policy gates the account connection only.
  PaymentService(profile);
  profile->SetUserData(&kRecorders, std::make_unique<Recorders>(*profile));
}

void StoreSync::Shutdown(Profile* profile) {
  profile->RemoveUserData(&kRecorders);
}

void StoreSync::LeavePreferences(Profile* profile,
                                 const std::string& membership) {
  auto* recorders = Recorders::Get(profile);
  if (!recorders)
    return;
  for (auto store : {Store::kPreferences, Store::kSecure}) {
    recorders->queue(store).Run(base::BindOnce(
        [](Recorders* recorders, Store store, const std::string& membership,
           base::ScopedClosureRunner) {
          if (!recorders->Prepare(store, membership))
            LOG(ERROR) << "Could not retire settings at sign-out. "
                          "They must be retired before the next join.";
        },
        base::Unretained(recorders), store, membership));
  }
}

void StoreSync::StartCatalog(CatalogRecorder& recorder,
                             std::shared_ptr<SyncPort> port,
                             const std::string& cache_guid,
                             uint32_t store,
                             SyncChannel::Profiles profiles) {
  profiles_ = std::move(profiles);
  CHECK_EQ(type_, syncer::PREFERENCES);
  CHECK(store == ProfileRecorder::kStore || store == SpaceRecorder::kStore);
  static base::NoDestructor<std::map<uint32_t, StoreQueue>> queues;
  (*queues)[store].Run(base::BindOnce(
      [](base::WeakPtr<StoreSync> owner, CatalogRecorder& recorder,
         std::shared_ptr<SyncPort> port, const std::string& cache_guid,
         uint32_t store, base::ScopedClosureRunner stopped) {
        if (!owner)
          return;
        auto& processor = *recorder.change_processor();
        if (processor.GetError())
          return owner->Finish(Result::kFailed);
        owner->Start(nullptr, *port, cache_guid, UIDelegate(processor),
                     UIDelegate(processor), store, {}, std::move(stopped), {}, {},
                     base::BindRepeating(&CatalogRecorder::DeletedLinks,
                                         base::Unretained(&recorder)));
      },
      weak_.GetWeakPtr(), std::ref(recorder), port, cache_guid, store));
}

void StoreSync::StartPreferences(Profile* profile,
                                 std::shared_ptr<SyncPort> port,
                                 const std::string& cache_guid,
                                 const std::string& membership,
                                 uint32_t store) {
  CHECK_EQ(type_, syncer::PREFERENCES);
  CHECK(store == Store::kPreferences || store == Store::kSecure);
  auto* recorders = Recorders::Get(profile);
  if (!recorders)
    return Finish(Result::kFailed);
  recorders->queue(store).Run(base::BindOnce(
      [](base::WeakPtr<StoreSync> owner, Profile* profile,
         std::shared_ptr<SyncPort> port, const std::string& cache_guid,
         const std::string& membership, Store store,
         base::ScopedClosureRunner stopped) {
        if (!owner)
          return;
        auto* processor = Recorders::Get(profile)->Prepare(store, membership);
        if (!processor || processor->GetError())
          return owner->Finish(Result::kFailed);
        auto delegate = [&] { return UIDelegate(*processor); };
        owner->Start(profile, *port, cache_guid, delegate(), delegate(), store,
                     {}, std::move(stopped));
      },
      weak_.GetWeakPtr(), profile, port, cache_guid, membership,
      static_cast<Store>(store)));
}

StoreSync::StoreSync(syncer::DataType type, std::string name, Report report)
    : type_(type), name_(std::move(name)), report_(std::move(report)) {}

StoreSync::~StoreSync() = default;

void StoreSync::StartService(Profile* profile,
                             std::shared_ptr<SyncPort> port,
                             const std::string& cache_guid) {
  auto* recorders = Recorders::Get(profile);
  auto* service = recorders ? recorders->service(type_) : nullptr;
  if (!service)
    return Finish(Result::kFailed);
  auto& queue =
      recorders->queue(syncer::GetSpecificsFieldNumberFromDataType(type_));
  queue.Run(base::BindOnce(
      [](base::WeakPtr<StoreSync> owner, Profile* profile,
         std::shared_ptr<SyncPort> port, const std::string& cache_guid,
         ServiceRecorder* service, base::ScopedClosureRunner stopped) {
        if (!owner)
          return;
        Delegate transport;
        if (owner->type_ == syncer::EXTENSIONS ||
            owner->type_ == syncer::EXTENSION_SETTINGS)
          transport = service->Delegate();
        owner->Start(profile, *port, cache_guid, service->Delegate(),
                     service->Delegate(), 0, {}, std::move(stopped),
                     std::move(transport));
      },
      weak_.GetWeakPtr(), profile, port, cache_guid,
      base::Unretained(service)));
}

void StoreSync::StartBookmarks(Profile* profile,
                               std::shared_ptr<const SyncPort> port,
                               const std::string& cache_guid,
                               SpaceRecorder& spaces) {
  CHECK_EQ(type_, syncer::BOOKMARKS);
  static const char kBookmarkQueue = 0;
  if (!profile->GetUserData(&kBookmarkQueue))
    profile->SetUserData(&kBookmarkQueue, std::make_unique<StoreQueue>());
  auto* queue = static_cast<StoreQueue*>(profile->GetUserData(&kBookmarkQueue));
  queue->Run(base::BindOnce(
      [](base::WeakPtr<StoreSync> owner, Profile* profile,
         std::shared_ptr<const SyncPort> port, const std::string& cache_guid,
         SpaceRecorder& spaces,
         base::ScopedClosureRunner stopped) {
        if (!owner)
          return;
        auto* model = BookmarkModelFactory::GetForBrowserContext(profile);
        auto delegate = BookmarkDelegate(profile->GetWeakPtr());
        if (!model || !delegate)
          return owner->Finish(Result::kFailed);
        auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
        if (!bridge)
          return owner->Finish(Result::kFailed);
        bridge->SetBookmarkSync(port);
        SyncConnection::BookmarkFolders folders{
            base::BindRepeating(
                [](bookmarks::BookmarkModel* model) {
                  return ReadBookmarkFolders(*model->other_node());
                },
                base::Unretained(model)),
            profile->GetPath().BaseName().value(),
            base::BindRepeating([](const std::string& id) {
              return TangentWorkspaceService::GetInstance()->FindSpace(id);
            }),
            base::BindRepeating(&TangentSavedTabBridge::EnsureSyncFolder,
                                base::Unretained(bridge)),
            base::BindRepeating(&SpaceRecorder::IsMoving,
                                base::Unretained(&spaces)),
            base::BindOnce(&SpaceRecorder::OnMovesFinished,
                           base::Unretained(&spaces)),
            base::BindRepeating(&BookmarkSpace, base::Unretained(model))};
        // Count after the posted model writes. A metadata reset invalidates
        // the controller weak pointer, so reacquire it on the model sequence.
        auto counts = std::make_unique<syncer::ProxyDataTypeControllerDelegate>(
            base::SequencedTaskRunner::GetCurrentDefault(),
            base::BindRepeating(&BookmarkDelegate, profile->GetWeakPtr()));
        owner->Start(
            profile, *port, cache_guid,
            std::make_unique<syncer::ForwardingDataTypeControllerDelegate>(
                delegate.get()),
            std::move(counts), 0, {}, std::move(stopped), {}, std::move(folders));
      },
      weak_.GetWeakPtr(), profile, std::move(port), cache_guid,
      std::ref(spaces)));
}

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

bool StoreSync::PaymentsAllowed(const PrefService& prefs) {
  return !autofill::prefs::IsAutofillCreditCardManaged(&prefs) ||
         autofill::prefs::IsAutofillPaymentMethodsEnabled(&prefs);
}

void StoreSync::StartPayments(Profile* profile,
                              std::shared_ptr<SyncPort> port,
                              const std::string& cache_guid) {
  CHECK_EQ(type_, syncer::PREFERENCES);
  auto* recorders = Recorders::Get(profile);
  if (!recorders)
    return Finish(Result::kFailed);
  recorders->queue(PaymentRecorder::kStore).Run(base::BindOnce(
      [](base::WeakPtr<StoreSync> owner, Profile* profile,
         std::shared_ptr<SyncPort> port, const std::string& cache_guid,
         base::ScopedClosureRunner stopped) {
        if (owner) {
          owner->ConnectWebData(profile, *port, cache_guid,
                                PaymentService(profile), PaymentRecorder::kStore,
                                std::move(stopped));
        }
      },
      weak_.GetWeakPtr(), profile, port, cache_guid));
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
  ConnectWebData(profile, port, cache_guid, std::move(service), 0, {});
}

void StoreSync::ConnectWebData(Profile* profile,
                               const SyncPort& port,
                               const std::string& cache_guid,
                               WebService service,
                               uint32_t store,
                               base::ScopedClosureRunner stopped) {
  if (!service) {
    return Finish(Result::kFailed);
  }
  auto provider = base::BindRepeating(
      [](scoped_refptr<autofill::AutofillWebDataService> service,
         syncer::DataType type, base::RepeatingClosure failed) {
        syncer::DataTypeSyncBridge* bridge = nullptr;
        if (type == syncer::PREFERENCES) {
          bridge = PaymentRecorder::From(*service);
        } else if (type == syncer::AUTOFILL) {
          bridge = autofill::AutocompleteSyncBridge::FromWebDataService(
              service.get());
        } else {
          bridge = autofill::AutofillProfileSyncBridge::FromWebDataService(
              service.get());
        }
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
  Start(profile, port, cache_guid, delegate(), delegate(), store, {},
        std::move(stopped));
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
                      SyncConnection::List list,
                      base::ScopedClosureRunner stopped,
                      Delegate transport,
                      SyncConnection::BookmarkFolders folders,
                      SyncConnection::DeletedLinks deleted_links) {
  CHECK(!profile || (profile->IsRegularProfile() && !profile->IsOffTheRecord()));
  if (!delegate || !counts) {
    return Finish(Result::kFailed);
  }
  counts_ = std::move(counts);
  auto controller = std::make_unique<syncer::DataTypeController>(
      type_, std::move(delegate), std::move(transport));
  connection_ = std::make_unique<SyncConnection>(
      std::move(controller),
      SyncChannel::Create(port, profile ? profile->GetPath().BaseName().value() : "",
                          type_, store, std::move(profiles_)),
      cache_guid, base::BindRepeating(&StoreSync::Round, weak_.GetWeakPtr()),
      std::move(list), std::move(folders), std::move(deleted_links));
  connection_->Start(std::move(stopped));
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
    settled_ = !connection_->HasOpenChanges(count);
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
