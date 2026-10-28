// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Owned surfaces end to end (docs/surfaces.md), against the production
// PermissionRequestManager and ChromePermissionsClient seam:
//   - a permission request becomes a surface fact of its tab, never a stock
//     bubble, and answering the surface reaches Chromium's decision path;
//   - a device chooser opened through chrome::ShowDeviceChooserDialog (the
//     wired seam) becomes a surface, not the stock bubble;
//   - the surface audit reports a widget nobody owns (a check proven by
//     failing on purpose) and stays quiet for a tolerated one.

#include <memory>
#include <string>
#include <variant>
#include <vector>

#include "base/run_loop.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/dialogs/browser_dialogs.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/test/base/ui_test_utils.h"
#include "components/permissions/fake_usb_chooser_controller.h"
#include "components/permissions/permission_request_manager.h"
#include "components/permissions/request_type.h"
#include "components/permissions/test/mock_permission_request.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "ui/base/metadata/metadata_header_macros.h"
#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/views/view.h"
#include "ui/views/widget/widget.h"
#include "ui/views/widget/widget_delegate.h"

namespace tangent {
namespace {

using permissions::MockPermissionRequest;
using permissions::RequestType;
using surfaces::DeviceChooserFacts;
using surfaces::PermissionKind;
using surfaces::PermissionPromptFacts;
using surfaces::Surface;
using surfaces::SurfaceAction;
using surfaces::TangentTabSurfaces;

// Runs until `contents` has at least one surface (or the test times out).
class SurfaceWaiter : public TangentTabSurfaces::Observer {
 public:
  explicit SurfaceWaiter(content::WebContents* contents) : contents_(contents) {
    TangentTabSurfaces::AddObserver(this);
  }
  ~SurfaceWaiter() override { TangentTabSurfaces::RemoveObserver(this); }

  std::vector<Surface> Wait() {
    if (TangentTabSurfaces::SurfacesOf(contents_).empty()) {
      run_loop_.Run();
    }
    return TangentTabSurfaces::SurfacesOf(contents_);
  }

  void OnTabSurfacesChanged(content::WebContents* contents) override {
    if (contents == contents_ &&
        !TangentTabSurfaces::SurfacesOf(contents_).empty()) {
      run_loop_.Quit();
    }
  }

 private:
  raw_ptr<content::WebContents> contents_;
  base::RunLoop run_loop_;
};

class TangentOwnedSurfacesTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    ASSERT_TRUE(embedded_test_server()->Start());
    ASSERT_TRUE(ui_test_utils::NavigateToURL(
        browser(), embedded_test_server()->GetURL("/empty.html")));
  }

  content::WebContents* contents() {
    return browser()->tab_strip_model()->GetActiveWebContents();
  }

  // Adds a request through the production manager; returns its state probe.
  std::unique_ptr<MockPermissionRequest::MockPermissionRequestState> Request(
      RequestType type) {
    auto state =
        std::make_unique<MockPermissionRequest::MockPermissionRequestState>();
    permissions::PermissionRequestManager::FromWebContents(contents())
        ->AddRequest(contents()->GetPrimaryMainFrame(),
                     std::make_unique<MockPermissionRequest>(
                         embedded_test_server()->GetURL("/"), type,
                         state->GetWeakPtr()));
    return state;
  }
};

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       PermissionRequestIsASurfaceAndItsAnswerGrants) {
  auto state = Request(RequestType::kMidiSysex);
  const std::vector<Surface> live = SurfaceWaiter(contents()).Wait();

  ASSERT_EQ(live.size(), 1u);
  const auto* facts = std::get_if<PermissionPromptFacts>(&live[0].facts);
  ASSERT_NE(facts, nullptr);
  ASSERT_EQ(facts->requests.size(), 1u);
  EXPECT_EQ(facts->requests[0].kind, PermissionKind::kMidiSysex);
  EXPECT_FALSE(facts->origin.empty());
  EXPECT_TRUE(facts->embedding_origin.empty());
  EXPECT_FALSE(facts->allow_once_available);  // MIDI has no temporary grant.

  // An answer the kind rejects changes nothing.
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                            SurfaceAction::kAllowOnce));
  EXPECT_FALSE(state->finished);

  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kAllow));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(state->granted);
  EXPECT_TRUE(state->finished);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());

  // The answered id is stale now: hostile input, dropped.
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                            SurfaceAction::kAllow));
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       DenyAndDismissReachChromiumsDecisionPath) {
  auto denied = Request(RequestType::kMidiSysex);
  std::vector<Surface> live = SurfaceWaiter(contents()).Wait();
  ASSERT_EQ(live.size(), 1u);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kDeny));
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(denied->granted);
  EXPECT_TRUE(denied->finished);

  auto dismissed = Request(RequestType::kStorageAccess);
  live = SurfaceWaiter(contents()).Wait();
  ASSERT_EQ(live.size(), 1u);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kDismiss));
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(dismissed->granted);
  EXPECT_TRUE(dismissed->finished);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       OneTimeCapableRequestsOfferAllowThisTime) {
  auto state = Request(RequestType::kGeolocation);
  const std::vector<Surface> live = SurfaceWaiter(contents()).Wait();
  ASSERT_EQ(live.size(), 1u);
  const auto* facts = std::get_if<PermissionPromptFacts>(&live[0].facts);
  ASSERT_NE(facts, nullptr);
  EXPECT_TRUE(facts->allow_once_available);

  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kAllowOnce));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(state->granted);
  EXPECT_TRUE(state->finished);
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       DeviceChooserSeamPublishesASurfaceNotTheBubble) {
  base::OnceClosure close = chrome::ShowDeviceChooserDialog(
      contents()->GetPrimaryMainFrame(),
      std::make_unique<FakeUsbChooserController>(/*device_count=*/2));
  const std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(live.size(), 1u);
  const auto* facts = std::get_if<DeviceChooserFacts>(&live[0].facts);
  ASSERT_NE(facts, nullptr);
  EXPECT_EQ(facts->options.size(), 2u);
  EXPECT_FALSE(facts->title.empty());
  EXPECT_NE(facts->options[0].key, facts->options[1].key);

  // The requester closing it removes the surface.
  std::move(close).Run();
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

// A views class nobody in Tangent owns or tolerates.
class UnownedTestSurfaceView : public views::View {
  METADATA_HEADER(UnownedTestSurfaceView, views::View)
};
BEGIN_METADATA(UnownedTestSurfaceView)
END_METADATA

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       AuditReportsAWidgetNobodyOwns) {
  surfaces::SurfaceAudit::EnsureStarted();
  const std::string name = "UnownedTestSurfaceView";
  const auto& counts = surfaces::SurfaceAudit::UnownedCountsForTesting();
  const int before = counts.contains(name) ? counts.at(name) : 0;

  auto delegate = std::make_unique<views::WidgetDelegate>();
  delegate->SetContentsView(std::make_unique<UnownedTestSurfaceView>());
  views::Widget::InitParams params(
      views::Widget::InitParams::CLIENT_OWNS_WIDGET,
      views::Widget::InitParams::TYPE_WINDOW_FRAMELESS);
  params.delegate = delegate.get();
  params.bounds = gfx::Rect(0, 0, 40, 40);
  auto widget = std::make_unique<views::Widget>();
  widget->Init(std::move(params));
  widget->ShowInactive();

  EXPECT_EQ(surfaces::SurfaceAudit::UnownedCountsForTesting().at(name),
            before + 1);
  EXPECT_EQ(surfaces::SurfaceAudit::Classify(widget.get(), name),
            surfaces::SurfaceDisposition::kUnowned);
  EXPECT_EQ(surfaces::SurfaceAudit::Classify(widget.get(), "FindBarView"),
            surfaces::SurfaceDisposition::kTolerated);
  widget->CloseNow();
}

}  // namespace
}  // namespace tangent
