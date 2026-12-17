// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_COOKIE_RECORDER_H_
#define TANGENT_BROWSER_SYNC_COOKIE_RECORDER_H_

#include <memory>
#include <string>

#include "base/functional/callback.h"
#include "base/values.h"
#include "services/network/public/mojom/network_context.mojom-forward.h"
#include "url/gurl.h"

namespace tangent {
struct SyncPort;

// Owned once by a regular profile. The supplier returns the default
// partition's current context, including after a network service restart.
class CookieRecorder {
 public:
  using Context = base::RepeatingCallback<network::mojom::NetworkContext*()>;
  using Allowed = base::RepeatingCallback<bool(const GURL&)>;
  using Report = base::RepeatingCallback<void(base::DictValue)>;

  CookieRecorder(const SyncPort& port,
                 std::string profile,
                 Context context,
                 Allowed allowed,
                 Report report);
  ~CookieRecorder();
  void Used(const GURL& url);
  void PolicyChanged();

 private:
  class Listener;
  std::unique_ptr<Listener> listener_;
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_COOKIE_RECORDER_H_
