// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/sync_connection.h"

#include <optional>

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
struct CopyRow {
  Bytes hash;
  Bytes position;
  int64_t source;
  int64_t target;
};
struct Api {
  Handle* (*open)(const SyncPort*, Bytes, uint32_t, Sink);
  bool (*submit)(Handle*, SyncChannel::Request, int64_t, const Bytes*, size_t);
  bool (*active)(const Handle*);
  void (*release)(Handle*);
  void (*stop)(const SyncPort*, bool);
  bool (*wake)(const SyncPort*);
  void (*drop_port)(SyncPort*);
  void (*arrange)(const Bytes*, size_t, void*,
                  void (*)(void*, const Bytes*, size_t));
  void (*forget)(const SyncPort*, Bytes);
  void (*copied)(const SyncPort*, Bytes, Bytes, const CopyRow*, size_t, Sink);
};

extern "C" const void* tangent_sync_api();

const Api& Functions() {
  return *static_cast<const Api*>(tangent_sync_api());
}

class RustChannel final : public SyncChannel {
 public:
  RustChannel(const SyncPort& port, std::string profile, uint32_t store,
              Profiles profiles)
      : port_(std::in_place, port),
        profile_(std::move(profile)),
        store_(store),
        profiles_(std::move(profiles)) {}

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
    handle_.reset(Functions().open(
        &port_->get(), {profile_.data(), profile_.size()}, store_, sink));
    port_.reset();
    return !!handle_;
  }

  bool Active() const override {
    return handle_ && Functions().active(handle_.get());
  }

  bool Send(Request request, int64_t marker, const Batch& data) override {
    // Snapshot storage on the UI sequence immediately before queueing the request.
    const bool read = request == Request::kUpdates && profiles_;
    Batch profiles = read ? profiles_.Run() : Batch{};
    std::vector<Bytes> slices;
    for (const auto& item : read ? profiles : data) {
      slices.push_back({item.data(), item.size()});
    }
    return Functions().submit(handle_.get(), request, marker, slices.data(),
                              slices.size());
  }

 private:
  std::optional<raw_ref<const SyncPort>> port_;
  const std::string profile_;
  const uint32_t store_;
  Profiles profiles_;
  std::unique_ptr<Handle, void (*)(Handle*)> handle_{nullptr,
                                                     Functions().release};
};

}  // namespace

std::vector<std::string> ArrangeCatalog(
    const std::vector<std::pair<std::string, std::string>>& entries) {
  std::vector<Bytes> input;
  for (const auto& [order, id] : entries) {
    input.push_back({order.data(), order.size()});
    input.push_back({id.data(), id.size()});
  }
  std::vector<std::string> result;
  Functions().arrange(
      input.data(), entries.size(), &result,
      [](void* out, const Bytes* orders, size_t count) {
        auto& values = *static_cast<std::vector<std::string>*>(out);
        // SAFETY: arrange borrows exactly count slices until this returns.
        for (auto bytes : UNSAFE_BUFFERS(base::span(orders, count)))
          values.emplace_back(bytes.data, bytes.size);
      });
  return result;
}

void CopyBookmarkBases(const SyncPort& port,
                       const std::string& from,
                       const std::string& to,
                       const std::vector<BookmarkCopy>& rows,
                       base::OnceCallback<void(bool)> done) {
  if (rows.empty())
    return std::move(done).Run(true);
  std::vector<CopyRow> batch;
  auto bytes = [](const std::string& s) { return Bytes{s.data(), s.size()}; };
  for (const auto& row : rows) {
    batch.push_back({bytes(row.hash), bytes(row.position), row.source_version,
                     row.target_version});
  }
  using Done = base::OnceCallback<void(bool)>;
  Sink sink{
      new Done(base::BindPostTaskToCurrentDefault(std::move(done))),
      [](void* context, SyncChannel::Reply reply, int64_t, const Bytes*, size_t) {
        std::move(*static_cast<Done*>(context))
            .Run(reply == SyncChannel::Reply::kCommitted);
      },
      [](void* context) {
        std::unique_ptr<Done> callback(static_cast<Done*>(context));
        if (*callback)  // The worker closed or rejected the request.
          std::move(*callback).Run(false);
      }};
  Functions().copied(&port, bytes(from), bytes(to), batch.data(), batch.size(),
                     sink);
}

void ForgetDeletedProfile(const SyncPort& port, const std::string& profile) {
  Functions().forget(&port, {profile.data(), profile.size()});
}

extern "C" void tangent_sync_stop(const SyncPort* port, bool quitting) {
  Functions().stop(port, quitting);
}

bool WakeSyncPort(const SyncPort* port) {
  return Functions().wake(port);
}

void DropSyncPort(SyncPort* port) {
  Functions().drop_port(port);
}

std::unique_ptr<SyncChannel> SyncChannel::Create(const SyncPort& port,
                                                 std::string profile,
                                                 syncer::DataType type,
                                                 uint32_t store,
                                                 Profiles profiles) {
  // Several independent stores can use the same Chromium processor type.
  if (!store) {
    store = syncer::GetSpecificsFieldNumberFromDataType(type);
  }
  return std::make_unique<RustChannel>(port, std::move(profile), store,
                                       std::move(profiles));
}

}  // namespace tangent
