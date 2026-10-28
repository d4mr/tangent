// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#import <AppKit/AppKit.h>

#include <memory>
#include <optional>

#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent {
namespace {

class TangentDiscardIdentityTest : public TangentBrowserTestBase {};

IN_PROC_BROWSER_TEST_F(
    TangentDiscardIdentityTest,
    HiddenHostReplacementPreservesIdentityAndClearsOldCarrier) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
      TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
          space_id, browser()->GetProfile());
  ASSERT_TRUE(registered);
  Browser* host = registered->browser.get();
  ASSERT_NE(host, nullptr);
  EXPECT_EQ(GetInternalBrowserRole(host->GetSessionID().id()),
            InternalBrowserRole::kSpace);

  // A real internal host with no registered viewport: its active contents is
  // model-owned but has never been attached to any visible window.
  chrome::AddTabAt(host, GURL(url::kAboutBlankURL), -1,
                   /*foreground=*/true);
  TabStripModel* model = host->tab_strip_model();
  ASSERT_EQ(model->count(), 1);
  content::WebContents* old_contents = model->GetWebContentsAt(0);
  ASSERT_NE(old_contents, nullptr);
  EXPECT_EQ([old_contents->GetNativeView().GetNativeNSView() window], nil);

  const base::Uuid durable_id = TangentTabId::GetOrCreate(old_contents);
  ASSERT_TRUE(durable_id.is_valid());

  // This is the exact kReplaced seam used by
  // TabLifecycleUnit::FinishDiscard. Retain the removed WebContents so the
  // test can prove migration leaves only one identity carrier.
  std::unique_ptr<content::WebContents> replacement =
      content::WebContents::Create(
          content::WebContents::CreateParams(browser()->GetProfile()));
  content::WebContents* replacement_ptr = replacement.get();
  std::unique_ptr<content::WebContents> discarded =
      model->DiscardWebContents(model->GetWebContentsAt(0),
                                std::move(replacement));

  ASSERT_EQ(model->GetWebContentsAt(0), replacement_ptr);
  ASSERT_EQ(discarded.get(), old_contents);
  const base::Uuid* replacement_id = TangentTabId::Get(replacement_ptr);
  ASSERT_NE(replacement_id, nullptr);
  EXPECT_EQ(*replacement_id, durable_id);
  EXPECT_EQ(TangentTabId::Get(discarded.get()), nullptr);
  EXPECT_EQ([replacement_ptr->GetNativeView().GetNativeNSView() window], nil);
}

}  // namespace
}  // namespace tangent
