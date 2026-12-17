// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_SYNC_PROFILE_TEST_PROCESS_H_
#define TANGENT_BROWSER_SYNC_SYNC_PROFILE_TEST_PROCESS_H_

#include <optional>

#include "base/apple/bundle_locations.h"
#include "base/files/scoped_temp_dir.h"
#include "base/memory/raw_ptr.h"
#include "base/path_service.h"
#include "base/test/scoped_path_override.h"
#include "chrome/browser/chrome_content_browser_client.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_content_client.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/scoped_chrome_extensions_client.h"
#include "chrome/test/base/chrome_unit_test_suite.h"
#include "chrome/test/base/testing_browser_process.h"
#include "content/public/common/content_client.h"
#include "ui/base/resource/resource_bundle.h"

namespace tangent::sync_test {
// Match Chrome's unit-test bootstrap just for the tests which build a Profile.
// The other sync fixtures supply their own resources and content clients.
class ProfileTestProcess {
 public:
  class Client final : public ChromeContentBrowserClient {
    void OnNetworkServiceCreated(network::mojom::NetworkService*) override {}
  };

  ProfileTestProcess() {
    static const bool registered = [] {
      ChromeUnitTestSuite::InitializeProviders();
      return true;
    }();
    CHECK(registered);
    CHECK(dir_.CreateUniqueTempDir());
    data_.emplace(chrome::DIR_TEST_DATA, dir_.GetPath());
    user_.emplace(chrome::DIR_USER_DATA, dir_.GetPath());
    base::apple::SetOverrideFrameworkBundlePath(
        base::PathService::CheckedGet(base::DIR_EXE)
            .Append(chrome::kFrameworkName));
    ChromeUnitTestSuite::InitializeResourceBundle();
    content::SetContentClient(&client_);
    extensions_.emplace();
    browser_.emplace();
    previous_ = content::SetBrowserClientForTesting(&*browser_);
    TestingBrowserProcess::CreateInstance();
  }
  ~ProfileTestProcess() {
    TestingBrowserProcess::TearDownAndDeleteInstance();
    content::SetBrowserClientForTesting(previous_);
    browser_.reset();
    extensions_.reset();
    content::SetContentClient(nullptr);
    ui::ResourceBundle::CleanupSharedInstance();
    base::apple::SetOverrideFrameworkBundlePath({});
  }

 private:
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
