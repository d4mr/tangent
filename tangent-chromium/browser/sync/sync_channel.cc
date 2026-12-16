// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/sync_connection.h"

#include "base/containers/span.h"
#include "base/memory/raw_ptr_exclusion.h"
#include "base/memory/raw_ref.h"
#include "base/task/bind_post_task.h"

namespace tangent {
namespace {

// Mirrors sync/chromium/src/connection.rs. Rust borrows input until the call
// returns, and owns one copy of the posting callback until the last send.
struct Handle;
struct Bytes {
  const char* data;
  size_t size;
};
struct Sink {
  // Passed by value across the Rust C ABI.
  RAW_PTR_EXCLUSION void* context;
  void (*send)(void*, SyncChannel::Reply, int64_t, const Bytes*, size_t);
  void (*release)(void*);
};
extern "C" {
Handle* tangent_sync_open(const SyncPort*, Bytes, uint32_t, Sink);
bool tangent_sync_submit(Handle*,
                         SyncChannel::Request,
                         int64_t,
                         const Bytes*,
                         size_t);
bool tangent_sync_active(const Handle*);
void tangent_sync_release(Handle*);
}

class RustChannel final : public SyncChannel {
 public:
  RustChannel(const SyncPort& port, std::string profile, syncer::DataType type)
      : port_(port),
        profile_(std::move(profile)),
        field_(syncer::GetSpecificsFieldNumberFromDataType(type)) {}

  bool Listen(Receive receive) override {
    Sink sink{
        new Receive(base::BindPostTaskToCurrentDefault(std::move(receive))),
        [](void* context, Reply reply, int64_t number, const Bytes* data,
           size_t count) {
          Batch batch;
          // SAFETY: the Rust sender holds all count slices until we return.
          for (auto bytes : UNSAFE_BUFFERS(base::span(data, count))) {
            batch.emplace_back(bytes.data, bytes.size);
          }
          static_cast<Receive*>(context)->Run(reply, number, std::move(batch));
        },
        [](void* context) { delete static_cast<Receive*>(context); }};
    handle_.reset(tangent_sync_open(
        &port_.get(), {profile_.data(), profile_.size()}, field_, sink));
    return !!handle_;
  }

  bool Active() const override {
    return handle_ && tangent_sync_active(handle_.get());
  }

  bool Send(Request request, int64_t marker, const Batch& data) override {
    std::vector<Bytes> slices;
    for (const auto& item : data) {
      slices.push_back({item.data(), item.size()});
    }
    return tangent_sync_submit(handle_.get(), request, marker, slices.data(),
                               slices.size());
  }

 private:
  const raw_ref<const SyncPort> port_;
  const std::string profile_;
  const uint32_t field_;
  std::unique_ptr<Handle, decltype(&tangent_sync_release)> handle_{
      nullptr, tangent_sync_release};
};

}  // namespace

std::unique_ptr<SyncChannel> SyncChannel::Create(const SyncPort& port,
                                                 std::string profile,
                                                 syncer::DataType type) {
  return std::make_unique<RustChannel>(port, std::move(profile), type);
}

}  // namespace tangent
