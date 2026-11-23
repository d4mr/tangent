// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/webkit/tangent_webkit_data_stores.h"

#import <Foundation/Foundation.h>

#include <memory>
#include <optional>
#include <string>
#include <utility>

#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/scoped_observation.h"
#include "base/strings/sys_string_conversions.h"
#include "base/supports_user_data.h"
#include "base/task/sequenced_task_runner.h"
#include "base/uuid.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/profiles/profile_manager_observer.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/scoped_user_pref_update.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"
#include "tangent/browser/webkit/tangent_webkit_loader.h"

// The WKWebsiteDataStore class methods this file calls. Declared here because
// importing WebKit's headers would risk an autolink against the framework.
@protocol TangentWKDataStoreClass <NSObject>
+ (id)nonPersistentDataStore;
+ (id)dataStoreForIdentifier:(NSUUID*)identifier;
+ (void)removeDataStoreForIdentifier:(NSUUID*)identifier
                   completionHandler:(void (^)(NSError*))completionHandler;
@end

namespace tangent::webkit {

namespace {

Class<TangentWKDataStoreClass> DataStoreClass() {
  return EnsureWebKitLoaded()
             ? (Class<TangentWKDataStoreClass>)NSClassFromString(
                   @"WKWebsiteDataStore")
             : nil;
}

NSUUID* ToNSUUID(const base::Uuid& id) {
  return [[NSUUID alloc]
      initWithUUIDString:base::SysUTF8ToNSString(id.AsLowercaseString())];
}

PrefService* LocalStateWithTable() {
  PrefService* local_state =
      g_browser_process ? g_browser_process->local_state() : nullptr;
  return local_state && local_state->FindPreference(kWebKitDataStoresPref)
             ? local_state
             : nullptr;
}

// The ephemeral store of one off-the-record profile; dies with the profile.
class EphemeralStoreHolder : public base::SupportsUserData::Data {
 public:
  explicit EphemeralStoreHolder(NSObject* store) : store_(store) {}
  NSObject* store() const { return store_; }

  static const void* Key() {
    static const char key = 0;
    return &key;
  }

 private:
  NSObject* __strong store_;
};

void ForgetRow(const std::string& basename, const base::Uuid& id) {
  PrefService* local_state = LocalStateWithTable();
  if (!local_state) {
    return;
  }
  ScopedDictPrefUpdate update(local_state, kWebKitDataStoresPref);
  ForgetDeletedDataStore(update.Get(), basename, id);
}

// WebKit refuses to remove a store a live view still uses. The row then stays
// `deleting` and the next launch tries again: the data is only forgotten on
// WebKit's own confirmation.
void RemoveStore(const std::string& basename, const base::Uuid& id) {
  Class<TangentWKDataStoreClass> store_class = DataStoreClass();
  NSUUID* identifier = ToNSUUID(id);
  if (!store_class || !identifier) {
    LOG(ERROR) << "tangent: WebKit store removal deferred to the next launch";
    return;
  }
  scoped_refptr<base::SequencedTaskRunner> runner =
      base::SequencedTaskRunner::GetCurrentDefault();
  std::string name = basename;
  base::Uuid uuid = id;
  [store_class removeDataStoreForIdentifier:identifier
                          completionHandler:^(NSError* error) {
                            if (error) {
                              LOG(ERROR) << "tangent: WebKit store removal "
                                            "failed, retrying next launch: "
                                         << base::SysNSStringToUTF8(
                                                error.localizedDescription);
                              return;
                            }
                            runner->PostTask(
                                FROM_HERE,
                                base::BindOnce(&ForgetRow, name, uuid));
                          }];
}

class DeletionWatch : public ProfileManagerObserver {
 public:
  void Install() {
    if (observation_.IsObserving()) {
      return;
    }
    ProfileManager* manager =
        g_browser_process ? g_browser_process->profile_manager() : nullptr;
    if (!manager) {
      return;
    }
    observation_.Observe(manager);
  }

  // ProfileManagerObserver:
  void OnProfileMarkedForPermanentDeletion(Profile* profile) override {
    PrefService* local_state = LocalStateWithTable();
    if (!local_state || profile->IsOffTheRecord()) {
      return;
    }
    const std::string basename = profile->GetBaseName().AsUTF8Unsafe();
    std::optional<DataStoreRow> row;
    {
      ScopedDictPrefUpdate update(local_state, kWebKitDataStoresPref);
      if (!MarkDataStoreDeleting(update.Get(), basename)) {
        return;
      }
      row = ReadDataStoreRow(update.Get(), basename);
    }
    // On disk before the removal starts: a crash mid-removal retries.
    local_state->CommitPendingWrite(
        base::BindOnce(&RemoveStore, basename, row->id));
  }

  void OnProfileManagerDestroying() override {
    // BrowserProcessImpl::StartTearDown() resets its profile_manager_ pointer
    // before ~ProfileManager() fires OnProfileManagerDestroying(), so rely on
    // ScopedObservation's cached source pointer rather than g_browser_process.
    observation_.Reset();
  }

 private:
  base::ScopedObservation<ProfileManager, ProfileManagerObserver> observation_{
      this};
};

DeletionWatch& Watch() {
  static base::NoDestructor<DeletionWatch> watch;
  return *watch;
}

void CreatePersistentStore(const base::Uuid& id, DataStoreCallback callback) {
  Class<TangentWKDataStoreClass> store_class = DataStoreClass();
  NSUUID* identifier = ToNSUUID(id);
  std::move(callback).Run(
      store_class && identifier
          ? [store_class dataStoreForIdentifier:identifier]
          : nil);
}

}  // namespace

void StartWebKitDataStores() {
  Watch().Install();
  PrefService* local_state = LocalStateWithTable();
  if (!local_state) {
    return;
  }
  static bool retried = false;
  if (std::exchange(retried, true)) {
    return;
  }
  for (const auto& [basename, id] :
       DataStoresPendingDeletion(local_state->GetDict(kWebKitDataStoresPref))) {
    RemoveStore(basename, id);
  }
}

void AcquireWebKitDataStore(Profile* profile, DataStoreCallback callback) {
  Class<TangentWKDataStoreClass> store_class = DataStoreClass();
  if (!profile || !store_class) {
    std::move(callback).Run(nil);
    return;
  }
  if (profile->IsOffTheRecord()) {
    auto* holder = static_cast<EphemeralStoreHolder*>(
        profile->GetUserData(EphemeralStoreHolder::Key()));
    if (!holder) {
      auto owned = std::make_unique<EphemeralStoreHolder>(
          [store_class nonPersistentDataStore]);
      holder = owned.get();
      profile->SetUserData(EphemeralStoreHolder::Key(), std::move(owned));
    }
    std::move(callback).Run(holder->store());
    return;
  }
  PrefService* local_state = LocalStateWithTable();
  if (!local_state) {
    std::move(callback).Run(nil);
    return;
  }
  const std::string basename = profile->GetBaseName().AsUTF8Unsafe();
  const base::DictValue& table = local_state->GetDict(kWebKitDataStoresPref);
  if (const std::optional<DataStoreRow> existing =
          ReadDataStoreRow(table, basename);
      existing && existing->state == DataStoreState::kActive) {
    CreatePersistentStore(existing->id, std::move(callback));
    return;
  }
  std::optional<DataStoreRow> row;
  {
    ScopedDictPrefUpdate update(local_state, kWebKitDataStoresPref);
    row = GetOrCreateDataStoreRow(update.Get(), basename,
                                  base::Uuid::GenerateRandomV4());
  }
  if (!row) {
    // The profile's store is being deleted.
    std::move(callback).Run(nil);
    return;
  }
  // The identifier is durable before WebKit makes a directory for it.
  local_state->CommitPendingWrite(base::BindOnce(
      &CreatePersistentStore, row->id, std::move(callback)));
}

}  // namespace tangent::webkit
