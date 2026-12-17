// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/service_recorder.h"

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/ref_counted_delete_on_sequence.h"
#include "components/sync/model/client_tag_based_data_type_processor.h"
#include "components/sync/model/syncable_service.h"
#include "components/sync/model/syncable_service_based_bridge.h"

namespace tangent {
namespace {

// Like NonUiSyncableServiceBasedDataTypeController's BridgeBuilder, but
// shared by successive controllers and the independent count delegate.
class Model : public base::RefCountedDeleteOnSequence<Model> {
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
    return bridge_->change_processor()->GetControllerDelegate();
  }

 private:
  friend class base::RefCountedDeleteOnSequence<Model>;
  friend class base::DeleteHelper<Model>;
  ~Model() = default;

  std::unique_ptr<syncer::SyncableServiceBasedBridge> bridge_;
};

syncer::ProxyDataTypeControllerDelegate::DelegateProvider OpenModel(
    syncer::DataType type,
    syncer::OnceDataTypeStoreFactory store,
    scoped_refptr<base::SequencedTaskRunner> sequence,
    ServiceRecorder::Provider service) {
  CHECK(type == syncer::EXTENSION_SETTINGS || type == syncer::DICTIONARY ||
        type == syncer::SEARCH_ENGINES || type == syncer::EXTENSIONS);
  auto model = base::MakeRefCounted<Model>(sequence);
  auto open = base::BindOnce(&Model::Open, model, type, std::move(store),
                             std::move(service));
  if (sequence->RunsTasksInCurrentSequence()) {
    std::move(open).Run();
  } else {
    sequence->PostTask(FROM_HERE, std::move(open));
  }
  return base::BindRepeating(&Model::Delegate, std::move(model));
}

}  // namespace

ServiceRecorder::ServiceRecorder(
    syncer::DataType type,
    syncer::OnceDataTypeStoreFactory store,
    scoped_refptr<base::SequencedTaskRunner> sequence,
    Provider service)
    : sequence_(std::move(sequence)),
      delegate_(
          OpenModel(type, std::move(store), sequence_, std::move(service))) {}

ServiceRecorder::~ServiceRecorder() = default;

std::unique_ptr<syncer::DataTypeControllerDelegate> ServiceRecorder::Delegate()
    const {
  return std::make_unique<syncer::ProxyDataTypeControllerDelegate>(sequence_,
                                                                   delegate_);
}

}  // namespace tangent
