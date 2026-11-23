// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#import <AppKit/AppKit.h>

#include <memory>
#include <optional>

#include "base/test/scoped_feature_list.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/content_features.h"
#include "content/public/test/browser_test.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/workspace/tangent_discard_protection.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent {
namespace {

class TangentDiscardIdentityTest : public TangentBrowserTestBase {};

class TangentReplacementDiscardIdentityTest : public TangentDiscardIdentityTest {
 public:
  TangentReplacementDiscardIdentityTest() {
    scoped_feature_list_.InitAndDisableFeature(features::kWebContentsDiscard);
  }

 private:
  base::test::ScopedFeatureList scoped_feature_list_;
};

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

// The order Chromium really uses: AboutToBeDiscarded first, the strip swap
// later. Between them the old contents is still the model's resident.
IN_PROC_BROWSER_TEST_F(TangentReplacementDiscardIdentityTest,
                       FirstDiscardHookMovesIdentityBeforeTheStripSwaps) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
      TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
          space_id, browser()->GetProfile());
  ASSERT_TRUE(registered);
  Browser* host = registered->browser.get();
  chrome::AddTabAt(host, GURL(url::kAboutBlankURL), -1, /*foreground=*/true);
  TabStripModel* model = host->tab_strip_model();
  content::WebContents* old_contents = model->GetWebContentsAt(0);
  const base::Uuid durable_id = TangentTabId::GetOrCreate(old_contents);

  std::unique_ptr<content::WebContents> replacement =
      content::WebContents::Create(
          content::WebContents::CreateParams(browser()->GetProfile()));
  content::WebContents* replacement_ptr = replacement.get();
  old_contents->AboutToBeDiscarded(replacement_ptr);

  ASSERT_NE(TangentTabId::Get(replacement_ptr), nullptr);
  EXPECT_EQ(*TangentTabId::Get(replacement_ptr), durable_id);
  EXPECT_EQ(TangentTabId::Get(old_contents), nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(model, durable_id), old_contents);

  std::unique_ptr<content::WebContents> discarded =
      model->DiscardWebContents(old_contents, std::move(replacement));
  EXPECT_EQ(TangentTabId::FindInModel(model, durable_id), replacement_ptr);
  ASSERT_NE(TangentTabId::Get(replacement_ptr), nullptr);
  EXPECT_EQ(*TangentTabId::Get(replacement_ptr), durable_id);
}

// Every role, so a new role has to take a position here.
IN_PROC_BROWSER_TEST_F(TangentDiscardIdentityTest,
                       DiscardProtectionDecisionTable) {
  using enum DiscardProtection;
  EXPECT_EQ(ClassifyDiscardProtection(InternalBrowserRole::kNone, false),
            kStock);
  EXPECT_EQ(ClassifyDiscardProtection(InternalBrowserRole::kNone, true),
            kStock);
  for (InternalBrowserRole role :
       {InternalBrowserRole::kSpace, InternalBrowserRole::kFavoritesHost}) {
    EXPECT_EQ(ClassifyDiscardProtection(role, true), kDisplayed);
    EXPECT_EQ(ClassifyDiscardProtection(role, false), kUndisplayedHostTab);
  }
  for (InternalBrowserRole role : {InternalBrowserRole::kEphemeralViewport,
                                   InternalBrowserRole::kPeek}) {
    EXPECT_EQ(ClassifyDiscardProtection(role, true), kDisplayed);
    EXPECT_EQ(ClassifyDiscardProtection(role, false), kStock);
  }
  EXPECT_EQ(DiscardProtectionFor(nullptr), kStock);
}

// A hidden space host's active tab, shown by no viewport, is reclaimable.
IN_PROC_BROWSER_TEST_F(TangentDiscardIdentityTest,
                       UndisplayedHostActiveTabIsNotProtected) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
      TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
          space_id, browser()->GetProfile());
  ASSERT_TRUE(registered);
  Browser* host = registered->browser.get();
  chrome::AddTabAt(host, GURL(url::kAboutBlankURL), -1, /*foreground=*/true);
  content::WebContents* contents = host->tab_strip_model()->GetWebContentsAt(0);
  TangentTabId::GetOrCreate(contents);
  EXPECT_EQ(DiscardProtectionFor(contents),
            DiscardProtection::kUndisplayedHostTab);
}

}  // namespace
}  // namespace tangent
