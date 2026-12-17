// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_SERVICE_RECORDER_H_
#define TANGENT_BROWSER_SYNC_SERVICE_RECORDER_H_

#include "components/sync/model/data_type_store.h"
#include "components/sync/model/proxy_data_type_controller_delegate.h"

namespace syncer {
class SyncableService;
}

namespace tangent {

// One per service in a regular profile. The service and its store factory's
// dependencies must outlive the recorder and all its delegates. Release the
// connection and counting delegate before releasing the recorder.
class ServiceRecorder {
 public:
  using Provider = base::OnceCallback<base::WeakPtr<syncer::SyncableService>()>;

  ServiceRecorder(syncer::DataType type,
                  syncer::OnceDataTypeStoreFactory store,
                  scoped_refptr<base::SequencedTaskRunner> sequence,
                  Provider service);
  ServiceRecorder(const ServiceRecorder&) = delete;
  ServiceRecorder& operator=(const ServiceRecorder&) = delete;
  ~ServiceRecorder();

  std::unique_ptr<syncer::DataTypeControllerDelegate> Delegate() const;

 private:
  const scoped_refptr<base::SequencedTaskRunner> sequence_;
  const syncer::ProxyDataTypeControllerDelegate::DelegateProvider delegate_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SYNC_SERVICE_RECORDER_H_
