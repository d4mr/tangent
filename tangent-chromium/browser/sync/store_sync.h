// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_STORE_SYNC_H_
#define TANGENT_BROWSER_SYNC_STORE_SYNC_H_

#include "base/memory/scoped_refptr.h"
#include "tangent/browser/sync/sync_connection.h"

class PrefService;
class Profile;
namespace autofill {
class AutofillWebDataService;
}
namespace history {
class HistoryService;
}
namespace password_manager {
class PasswordStoreInterface;
}
namespace syncer {
class DataTypeControllerDelegate;
}

namespace tangent {

class CatalogRecorder;
class SpaceRecorder;

// One kind in one regular profile, on the browser UI sequence. Each delegate
// posts to the model sequence. The second counts behind the first one's writes.
class StoreSync {
 public:
  using Result = SyncConnection::Result;
  using Report = base::RepeatingClosure;
  using Delegate = std::unique_ptr<syncer::DataTypeControllerDelegate>;

  StoreSync(syncer::DataType type, std::string name, Report report);
  ~StoreSync();

  // Called by regular profile initialization, before its first window or
  // account connection. The recorders live through disconnects.
  static void Initialize(Profile* profile);
  static void Shutdown(Profile* profile);
  static void LeavePreferences(Profile* profile, const std::string& membership);
  void StartCatalog(CatalogRecorder& recorder,
                    std::shared_ptr<SyncPort> port,
                    const std::string& cache_guid,
                    uint32_t store,
                    SyncChannel::Profiles profiles = {});
  void StartPreferences(Profile* profile,
                        std::shared_ptr<SyncPort> port,
                        const std::string& cache_guid,
                        const std::string& membership,
                        uint32_t store);
  void StartService(Profile* profile,
                    std::shared_ptr<SyncPort> port,
                    const std::string& cache_guid);
  // The account keeps the recorder alive until all stores have stopped.
  void StartBookmarks(Profile* profile,
                      std::shared_ptr<const SyncPort> port,
                      const std::string& cache_guid,
                      SpaceRecorder& spaces);
  void StartPasswords(Profile* profile,
                      const SyncPort& port,
                      const std::string& cache_guid);
  static bool PaymentsAllowed(const PrefService& prefs);
  void StartPayments(Profile* profile,
                     std::shared_ptr<SyncPort> port,
                     const std::string& cache_guid);
  static bool AutofillAllowed(const PrefService& prefs);
  void StartWebData(Profile* profile,
                    const SyncPort& port,
                    const std::string& cache_guid,
                    scoped_refptr<autofill::AutofillWebDataService> service);
  // Start the visit processor exactly once, behind the first confirmed
  // removal round including any directives recorded while disconnected.
  void StartHistory(Profile* profile,
                    std::shared_ptr<SyncPort> port,
                    const std::string& cache_guid,
                    std::string membership,
                    StoreSync& visits);
  static void LeaveHistory(Profile* profile, std::string membership);
  void Disable();
  bool Seen() const {
    return settled_ && connection_ && connection_->IsSettled() &&
           !connection_->WaitingForBookmarkFolders();
  }

  const std::string& name() const { return name_; }
  std::optional<Result> result() const { return result_; }

 private:
  void ConnectWebData(Profile* profile,
                      const SyncPort& port,
                      const std::string& cache_guid,
                      scoped_refptr<autofill::AutofillWebDataService> service,
                      uint32_t store,
                      base::ScopedClosureRunner stopped);
  void Start(Profile* profile,
             const SyncPort& port,
             const std::string& cache_guid,
             Delegate delegate,
             Delegate counts,
             uint32_t store = 0,
             SyncConnection::List list = {},
             base::ScopedClosureRunner stopped = {},
             Delegate transport = {},
             SyncConnection::BookmarkFolders folders = {},
             SyncConnection::DeletedLinks deleted_links = {});
  void StartVisits(Profile* profile,
                   std::shared_ptr<SyncPort> port,
                   const std::string& cache_guid,
                   base::WeakPtr<history::HistoryService> service);
  void Round(Result result, std::string error);
  void Counted(size_t count);
  void Finish(Result result);

  const syncer::DataType type_;
  const std::string name_;
  Report report_;
  std::optional<Result> result_;
  bool settled_ = false;
  scoped_refptr<password_manager::PasswordStoreInterface> passwords_;
  base::OnceClosure after_first_round_;
  SyncChannel::Profiles profiles_;
  Delegate counts_;
  std::unique_ptr<SyncConnection> connection_;
  base::WeakPtrFactory<StoreSync> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_STORE_SYNC_H_
