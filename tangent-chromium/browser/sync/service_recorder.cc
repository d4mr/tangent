// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/service_recorder.h"

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/ref_counted_delete_on_sequence.h"
#include "base/task/bind_post_task.h"
#include "components/sync/engine/data_type_activation_response.h"
#include "components/sync/model/client_tag_based_data_type_processor.h"
#include "components/sync/model/data_type_activation_request.h"
#include "components/sync/model/syncable_service.h"
#include "components/sync/model/syncable_service_based_bridge.h"
#include "mojo/public/cpp/bindings/callback_helpers.h"

namespace tangent {
namespace {

// A controller stopped during LoadModels retains itself until start replies.
// Closing the bridge can drop that reply, including before the proxy runs.
class ServiceDelegate final : public syncer::ProxyDataTypeControllerDelegate {
 public:
  using ProxyDataTypeControllerDelegate::ProxyDataTypeControllerDelegate;

  void OnSyncStarting(const syncer::DataTypeActivationRequest& request,
                      StartCallback callback) override {
    auto failed = base::BindPostTaskToCurrentDefault(base::BindOnce(
        request.error_handler,
        syncer::ModelError(
            FROM_HERE, syncer::ModelError::Type::
                           kDataTypeStoreServiceBackendInitializationFailed)));
    ProxyDataTypeControllerDelegate::OnSyncStarting(
        request, mojo::WrapCallbackWithDropHandler(std::move(callback),
                                                   std::move(failed)));
  }
};

}  // namespace

class ServiceRecorder::Model : public base::RefCountedDeleteOnSequence<Model> {
 public:
  explicit Model(scoped_refptr<base::SequencedTaskRunner> sequence)
      : RefCountedDeleteOnSequence(std::move(sequence)) {}

  void Open(syncer::DataType type,
            syncer::OnceDataTypeStoreFactory store,
            ServiceRecorder::Provider service) {
    bridge_ = std::make_unique<syncer::SyncableServiceBasedBridge>(
        type, std::move(store),
        std::make_unique<syncer::ClientTagBasedDataTypeProcessor>(
            type, base::DoNothing()),
        std::move(service).Run().get());
  }

  base::WeakPtr<syncer::DataTypeControllerDelegate> Delegate() {
    if (!bridge_)
      return {};
    return bridge_->change_processor()->GetControllerDelegate();
  }

  void Close() { bridge_.reset(); }

 private:
  friend class base::RefCountedDeleteOnSequence<Model>;
  friend class base::DeleteHelper<Model>;
  ~Model() = default;

  std::unique_ptr<syncer::SyncableServiceBasedBridge> bridge_;
};

ServiceRecorder::ServiceRecorder(
    syncer::DataType type,
    syncer::OnceDataTypeStoreFactory store,
    scoped_refptr<base::SequencedTaskRunner> sequence,
    Provider service)
    : sequence_(std::move(sequence)),
      model_(base::MakeRefCounted<Model>(sequence_)) {
  CHECK(type == syncer::EXTENSION_SETTINGS || type == syncer::DICTIONARY ||
        type == syncer::SEARCH_ENGINES || type == syncer::EXTENSIONS);
  auto open = base::BindOnce(&Model::Open, model_, type, std::move(store),
                             std::move(service));
  if (sequence_->RunsTasksInCurrentSequence()) {
    std::move(open).Run();
  } else {
    sequence_->PostTask(FROM_HERE, std::move(open));
  }
}

ServiceRecorder::~ServiceRecorder() {
  if (sequence_->RunsTasksInCurrentSequence()) {
    model_->Close();
  } else {
    sequence_->PostTask(FROM_HERE, base::BindOnce(&Model::Close, model_));
  }
}

std::unique_ptr<syncer::DataTypeControllerDelegate> ServiceRecorder::Delegate()
    const {
  return std::make_unique<ServiceDelegate>(
      sequence_, base::BindRepeating(&Model::Delegate, model_));
}

}  // namespace tangent
