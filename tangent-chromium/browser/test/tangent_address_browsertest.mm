// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include "chrome/browser/ui/autofill/payments/mandatory_reauth_bubble_controller_impl.h"
#include "chrome/browser/ui/translate/translate_controller.h"
#include "chrome/browser/ui/views/autofill/autofill_location_bar_bubble.h"
#include "chrome/browser/ui/views/frame/toolbar_button_provider.h"
#include "chrome/browser/ui/views/qrcode_generator/qrcode_generator_bubble.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/test/address_form.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"

namespace tangent::presentation_test {
namespace {
using Requests = surfaces::TangentTabSurfaces;
using control_test::Frames;

class TangentAddressTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    ASSERT_TRUE(embedded_test_server()->Start());
    const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    auto* host = AddBoundSpace(space);
    ASSERT_TRUE(host);
    source_ = AddTab(host, true);
    SelectSpace(space);
    SelectTab(source_);
    [view_->GetWidget()->GetNativeWindow().GetNativeNSWindow() makeKeyWindow];
    ASSERT_TRUE(
        content::NavigateToURL(view_->EffectiveActiveWebContents(),
                               embedded_test_server()->GetURL("/empty.html")));
  }

  std::string source_;
};

IN_PROC_BROWSER_TEST_F(TangentAddressTest, ShippingAddressCard) {
  auto* page = view_->EffectiveActiveWebContents();
  const auto other_space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* other_host = AddBoundSpace(other_space);
  ASSERT_TRUE(other_host);
  const auto other_tab = AddTab(other_host, true);
  auto* other = AddViewport();
  base::test::TestFuture<SelectionOutcome> committed;
  service_->SelectSpace(other->viewport_id(), other_space,
                        committed.GetCallback());
  ASSERT_EQ(committed.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(other->viewport_id(), TabTarget(other_tab),
                      selected.GetCallback());
  ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
  auto* sibling = other->EffectiveActiveWebContents();
  ASSERT_TRUE(sibling && sibling != page);
  auto* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  auto* second = other->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  [window makeKeyWindow];
  ASSERT_NO_FATAL_FAILURE(
      SubmitShipping(page, "24 Example Loop", "5035550112"));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return control_test::Find(window, @"Save address?") != nil; }));
  [second makeKeyWindow];
  Frames();
  auto live = Requests::SurfacesOf(page);
  ASSERT_EQ(live.size(), 1u);
  ASSERT_TRUE(
      std::holds_alternative<surfaces::AddressSaveFacts>(live.front().facts));
  EXPECT_TRUE(Requests::SurfacesOf(sibling).empty());
  EXPECT_FALSE(control_test::Find(second, @"Save address?"));
  EXPECT_FALSE(Requests::Dispatch(sibling, live.front().id,
                                  surfaces::SurfaceAction::kAllow));
  auto* anchor = view_->transplant_controller()->StockAnchorFor(page);
  ASSERT_TRUE(anchor);
  const NSRect card =
      [control_test::Find(window, @"Save address?") accessibilityFrame];
  ASSERT_FALSE(NSIsEmptyRect(card));
  EXPECT_GE(NSMinX(card) - NSMinX(window.frame),
            anchor->GetBoundsInScreen().x() -
                view_->GetWidget()->GetWindowBoundsInScreen().x());
  EXPECT_FALSE(surfaces::SurfaceAudit::UnownedCountsForTesting().contains(
      "SaveAddressProfileView"));

  // The stock address decision belongs to the tab and survives navigation
  // (including the form's own redirect). A hidden tab dismisses the view.
  ASSERT_TRUE(content::NavigateToURL(
      page, embedded_test_server()->GetURL("/title2.html")));
  live = Requests::SurfacesOf(page);
  ASSERT_EQ(live.size(), 1u);
  EXPECT_EQ(other->EffectiveActiveWebContents(), sibling);
  [window makeKeyWindow];
  auto resolved = service_->Resolve(TabTarget(source_));
  ASSERT_TRUE(resolved);
  auto third = AddTab(resolved.host, false);
  SelectTab(third);
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Requests::SurfacesOf(page).empty(); }));
  SelectTab(source_);
  Frames();
  EXPECT_TRUE(Requests::SurfacesOf(page).empty());
  EXPECT_FALSE(Requests::Dispatch(page, live.front().id,
                                  surfaces::SurfaceAction::kAllow));
  EXPECT_FALSE(control_test::Find(window, @"Save address?"));
  EXPECT_EQ(other->EffectiveActiveWebContents(), sibling);
}

IN_PROC_BROWSER_TEST_F(TangentAddressTest, PrivateShippingNeverOffersSave) {
  auto* browser_otr =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser_otr));
  ASSERT_TRUE(view);
  view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const auto tab = AddTab(browser_otr, true);
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(
      view->viewport_id(),
      workspace::TabTarget{
          ProfileKey(ProfileRuntimeKey(browser_otr->GetProfile())), TabId(tab)},
      selected.GetCallback());
  ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
  auto* page = view->EffectiveActiveWebContents();
  ASSERT_TRUE(page->GetBrowserContext()->IsOffTheRecord());
  ASSERT_TRUE(content::NavigateToURL(
      page, embedded_test_server()->GetURL("/empty.html")));
  ASSERT_NO_FATAL_FAILURE(
      SubmitShipping(page, "24 Example Loop", "5035550112"));
  Frames(600);
  auto* controller = autofill::AddressBubblesController::FromWebContents(page);
  EXPECT_FALSE(controller && controller->IsBubbleActive());
  EXPECT_TRUE(Requests::SurfacesOf(page).empty());
  EXPECT_TRUE(
      Requests::SurfacesOf(view_->EffectiveActiveWebContents()).empty());
}

// Force the two facts apart: the supplied toolbar belongs to a real,
// visible viewport, while its location bar occupies no space at all.
IN_PROC_BROWSER_TEST_F(TangentAddressTest, VisibleParentStillNeedsPaneAnchor) {
  auto* page = view_->EffectiveActiveWebContents();
  auto* pane = view_->transplant_controller()->StockAnchorFor(page);
  ASSERT_TRUE(pane);
  auto anchor = view_->toolbar_button_provider()->GetBubbleAnchor(std::nullopt);
  ASSERT_TRUE(anchor.GetIfView());
  ASSERT_EQ(anchor.GetIfView()->GetWidget(), view_->GetWidget());
  ASSERT_TRUE(anchor.GetIfView()->GetBoundsInScreen().IsEmpty());
  auto check = [&](views::Widget* widget, NSString* name) {
    ASSERT_TRUE(widget);
    Frames(400);
    EXPECT_TRUE(widget->IsVisible());
    EXPECT_EQ(widget->parent(), view_->GetWidget());
    auto* bubble = widget->widget_delegate()->AsBubbleDialogDelegate();
    ASSERT_TRUE(bubble);
    EXPECT_EQ(bubble->GetAnchorView(), pane);
    auto bounds = widget->GetClientAreaBoundsInScreen();
    EXPECT_FALSE(bounds.IsEmpty());
    EXPECT_GE(bounds.x(), pane->GetBoundsInScreen().x());
    EXPECT_GE(bounds.y(), pane->GetBoundsInScreen().y());
    NSString* prefix =
        NSProcessInfo.processInfo.environment[@"ADDRESS_CAPTURE"];
    if (prefix) {
      ASSERT_TRUE(control_test::ChromeControl(
                      widget->GetNativeWindow().GetNativeNSWindow(), prefix)
                      .Save(name));
    }
  };
  {
    auto qr = std::make_unique<qrcode_generator::QRCodeGeneratorBubble>(
        anchor, page->GetWeakPtr(), base::DoNothing(),
        page->GetLastCommittedURL());
    auto* bubble = qr.get();
    auto* widget = views::BubbleDialogDelegateView::CreateBubble(std::move(qr));
    bubble->Show();
    check(widget, @"qr");
    bubble->Hide();
    Frames();
  }
  {
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(
        "TranslateBubbleView");
    auto* translate = TranslateController::From(view_->browser());
    ASSERT_TRUE(translate);
    auto* widget = translate->ShowTranslateBubble(
        page, anchor, std::nullopt, translate::TRANSLATE_STEP_BEFORE_TRANSLATE,
        "fr", "en", translate::TranslateErrors::NONE, true);
    check(widget, @"translate");
    translate->CloseBubble();
    Frames();
  }
  {
    // This view inherits the metadata name of AutofillLocationBarBubble.
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(
        "AutofillLocationBarBubble");
    auto* controller = autofill::MandatoryReauthBubbleControllerImpl::
        GetOrCreateForWebContents(page);
    controller->SetupAndShowBubble(base::DoNothing(), base::DoNothing(),
                                   base::DoNothing());
    ASSERT_TRUE(controller->GetBubbleView());
    auto* bubble = static_cast<autofill::AutofillLocationBarBubble*>(
        controller->GetBubbleView());
    check(bubble->GetWidget(), @"payments");
    bubble->Hide();
    Frames();
  }
}
}  // namespace
}  // namespace tangent::presentation_test
