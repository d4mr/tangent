// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_OBSERVED_CHANNEL_H_
#define TANGENT_BROWSER_SYNC_OBSERVED_CHANNEL_H_

#include <string>
#include "base/functional/callback.h"
#include "base/memory/raw_ptr_exclusion.h"
#include "base/task/bind_post_task.h"

namespace tangent {
struct SyncPort;
namespace observed {
// Mirrors sync/chromium/src/observed.rs. Only the posting callback crosses
// threads. A successful submit queues work in order. Write errors reach the sink.
struct Handle;
struct Archive;
struct Sink {
  RAW_PTR_EXCLUSION void* context;
  void (*send)(void*, const char*, size_t);
  void (*release)(void*);
};
struct Api {
  Handle* (*open)(const SyncPort*, const char*, size_t, Sink);
  bool (*submit)(Handle*, const char*, size_t);
  bool (*active)(const Handle*);
  void (*release)(Handle*);
  bool (*tabs)(const SyncPort*, const char*, size_t, Sink);
  Archive* (*open_archive)(const SyncPort*, const char*, size_t, Sink);
  bool (*submit_archive)(Archive*, const char*, size_t);
  void (*release_archive)(Archive*);
};
extern "C" const Api* tangent_observed_api();

using Receive = base::RepeatingCallback<void(std::string)>;
inline Sink Post(Receive callback) {
  return {new Receive(base::BindPostTaskToCurrentDefault(std::move(callback))),
          [](void* context, const char* data, size_t size) {
            static_cast<Receive*>(context)->Run(std::string(data, size));
          },
          [](void* context) { delete static_cast<Receive*>(context); }};
}
}  // namespace observed
}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_OBSERVED_CHANNEL_H_
