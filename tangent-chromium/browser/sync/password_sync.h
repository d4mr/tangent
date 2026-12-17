// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_PASSWORD_SYNC_H_
#define TANGENT_BROWSER_SYNC_PASSWORD_SYNC_H_

#include "base/memory/scoped_refptr.h"
#include "tangent/browser/sync/sync_connection.h"

class Profile;
namespace password_manager {
class PasswordStoreInterface;
}
namespace syncer {
class DataTypeControllerDelegate;
}

namespace tangent {

// One profile, on the browser UI sequence. The controller posts to the
// password database's own sequence. Keep the store until it disconnects.
class PasswordSync {
 public:
  using Result = SyncConnection::Result;
  using Report = base::RepeatingCallback<void(Result)>;

  explicit PasswordSync(Report report);
  ~PasswordSync();
  void Start(Profile* profile,
             const SyncPort& port,
             const std::string& cache_guid);
  bool Seen() const {
    return settled_ && connection_ && connection_->IsSettled();
  }

  std::optional<Result> result() const { return result_; }

 private:
  void Round(Result result, std::string error);
  void Counted(size_t count);
  void Finish(Result result);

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
