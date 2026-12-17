// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_SYNC_PROFILE_TEST_PROCESS_H_
#define TANGENT_BROWSER_SYNC_SYNC_PROFILE_TEST_PROCESS_H_

#include <memory>
#include <optional>

#include "base/auto_reset.h"
#include "base/files/scoped_temp_dir.h"
#include "base/memory/raw_ptr.h"
#include "base/test/scoped_path_override.h"
#include "chrome/browser/chrome_content_browser_client.h"
#include "chrome/common/chrome_content_client.h"
#include "chrome/common/scoped_chrome_extensions_client.h"

namespace apps {
class PublisherHostFactory;
}

namespace tangent::sync_test {
// Match Chrome's unit-test bootstrap just for the tests which build a Profile.
// The other sync fixtures supply their own resources and content clients.
class ProfileTestProcess {
 public:
  class Client final : public ChromeContentBrowserClient {
    void OnNetworkServiceCreated(network::mojom::NetworkService*) override {}
  };

  ProfileTestProcess();
  ~ProfileTestProcess();

 private:
  std::optional<base::AutoReset<std::unique_ptr<apps::PublisherHostFactory>>>
      publishers_;
  base::ScopedTempDir dir_;
  std::optional<base::ScopedPathOverride> data_;
  std::optional<base::ScopedPathOverride> user_;
  ChromeContentClient client_;
  std::optional<extensions::ScopedChromeExtensionsClient> extensions_;
  std::optional<Client> browser_;
  raw_ptr<content::ContentBrowserClient> previous_ = nullptr;
};

}  // namespace tangent::sync_test
#endif  // TANGENT_BROWSER_SYNC_SYNC_PROFILE_TEST_PROCESS_H_
