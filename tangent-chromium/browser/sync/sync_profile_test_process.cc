// Copyright 2026 The Tangent Authors
#include "tangent/browser/sync/sync_profile_test_process.h"

#include "base/apple/bundle_locations.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "chrome/browser/apps/app_service/app_service_proxy_factory.h"
#include "chrome/browser/apps/app_service/publishers/publisher_host_factory_impl.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/scoped_chrome_extensions_client.h"
#include "chrome/test/base/chrome_unit_test_suite.h"
#include "chrome/test/base/testing_browser_process.h"
#include "content/browser/network_service_instance_impl.h"
#include "content/public/common/content_client.h"
#include "content/public/test/test_utils.h"
#include "ui/base/resource/resource_bundle.h"

namespace tangent::sync_test {
ProfileTestProcess::ProfileTestProcess() {
  static const bool registered = [] {
    // As in content::UnitTestTestSuite, partition services must live on
    // the test IO thread, including during extension data deletion.
    content::ForceCreateNetworkServiceDirectlyForTesting();
    content::ForceInProcessStorageServiceForTesting();
    ChromeContentClient client;
    ChromeUnitTestSuite::RegisterContentSchemes(&client);
    // Like ChromeUnitTestSuite, register manifest handlers once per process.
    static base::NoDestructor<extensions::ScopedChromeExtensionsClient> extensions;
    ChromeUnitTestSuite::InitializeProviders();
    ChromeUnitTestSuite::RegisterInProcessThreads();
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
  content::SetUtilityClientForTesting(&utility_);
  browser_.emplace();
  previous_ = content::SetBrowserClientForTesting(&*browser_);
  TestingBrowserProcess::CreateInstance();
  publishers_ =
      apps::AppServiceProxyFactory::GetInstance()->SetPublisherHostFactory(
          std::make_unique<apps::PublisherHostFactoryImpl>());
}
ProfileTestProcess::~ProfileTestProcess() {
  TestingBrowserProcess::TearDownAndDeleteInstance();
  publishers_.reset();
  content::SetBrowserClientForTesting(previous_);
  browser_.reset();
  content::SetUtilityClientForTesting(nullptr);
  content::SetContentClient(nullptr);
  content::ResetNetworkServiceForTesting();
  ui::ResourceBundle::CleanupSharedInstance();
  base::apple::SetOverrideFrameworkBundlePath({});
}

}  // namespace tangent::sync_test
