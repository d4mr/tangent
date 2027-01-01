// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Owned surfaces end to end (docs/surfaces.md), against the production
// PermissionRequestManager and ChromePermissionsClient seam:
//   - a permission request becomes a surface fact of its tab, never a stock
//     bubble, and answering the surface reaches Chromium's decision path;
//   - a device chooser opened through chrome::ShowDeviceChooserDialog (the
//     wired seam) becomes a surface, not the stock bubble;
//   - an HTTP auth challenge (LoginHandler::Create, the wired seam) becomes a
//     surface; typed credentials, a saved credential chosen by key, and a
//     cancel each reach LoginHandler's own decision path;
//   - a dangerous download (the profile's watcher, wired where Chromium
//     creates the DownloadManager) becomes a surface on the tab that started
//     it; discard removes the download and keep completes it;
//   - an infobar raised through Chromium's own factory (the tab's watcher,
//     wired where TabFeatures creates the ContentInfoBarManager) becomes a
//     surface, and its close button removes it;
//   - the questions Chromium asks in a window ask in a native sheet on it,
//     never Chromium's Views dialog: removing an extension (its menu's
//     Remove, or uninstallSelf with a confirmation; Remove uninstalls,
//     Cancel keeps it), reloading so an extension can run, and closing with
//     downloads running;
//   - every Tangent browser test runs with --tangent-strict-surfaces;
//   - the surface audit reports a widget nobody owns (a check proven by
//     failing on purpose), a dialog as soon as it is built, and stays quiet
//     for a tolerated one, but not on a hidden host's window, where nobody
//     sees it;
//   - a surface on contents no window can ever show is reported and
//     dismissed; one on a hidden space host's tab waits for a window;
//   - unowned surfaces show through: a stock bubble and a stock infobar raised
//     for a tab of a hidden space host show, visible and non-empty, on the
//     viewport window presenting the tab, and the audit still reports both; a
//     bubble for a tab no window presents stays on its host and is reported as
//     hidden-host, which strict never admits;
//   - an extension action's popup is Tangent's floating panel: its page
//     shows in the window, above the GPUI chrome, never in a Views bubble;
//   - an external-protocol launch asks in a card of its tab (the wired seam),
//     and a refused DRM key system ends in an honest, dismissible card.

#include <algorithm>
#include <cstdlib>
#include <memory>
#include <optional>
#include <string>
#include <variant>
#include <vector>

#import <AppKit/AppKit.h>

#include "base/command_line.h"
#include "chrome/browser/ui/webid/identity_dialog_controller.h"
#include "third_party/blink/public/mojom/webid/federated_request.mojom.h"
#include "third_party/blink/public/common/features.h"
#include "base/functional/callback_helpers.h"
#include "base/run_loop.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/test/bind.h"
#include "base/test/test_future.h"
#include "base/test/run_until.h"
#include "base/uuid.h"
#include "chrome/browser/extensions/api/side_panel/side_panel_service.h"
#include "chrome/browser/extensions/chrome_test_extension_loader.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/external_protocol/external_protocol_handler.h"
#include "chrome/browser/permissions/system/platform_handle.h"
#include "chrome/browser/permissions/system/system_permission_settings.h"
#include "chrome/browser/infobars/simple_alert_infobar_creator.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/find_bar/find_bar.h"
#include "chrome/browser/ui/find_bar/find_bar_controller.h"
#include "chrome/browser/ui/login/login_handler.h"
#include "chrome/browser/ui/qrcode_generator/qrcode_generator_bubble_controller.h"
#include "chrome/browser/ui/tab_sharing/mock_tab_sharing_ui.h"
#include "chrome/browser/ui/tab_sharing/tab_sharing_infobar_delegate.h"
#include "chrome/browser/ui/views/infobars/infobar_view.h"
#include "chrome/browser/ui/views/location_bar/location_bar_bubble_delegate_view.h"
#include "chrome/browser/ui/views/qrcode_generator/qrcode_generator_bubble.h"
#include "chrome/browser/ui/passwords/manage_passwords_ui_controller.h"
#include "chrome/browser/ui/views/passwords/password_bubble_view_base.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/dialogs/browser_dialogs.h"
#include "chrome/browser/ui/download_close_type.h"
#include "chrome/browser/ui/extensions/reload_page_dialog_controller.h"
#include "chrome/browser/ui/tab_dialogs.h"
#include "chrome/browser/ui/tabs/public/tab_dialog_manager.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/extensions/chrome_test_extension_loader.h"
#include "chrome/browser/extensions/extension_uninstall_dialog.h"
#include "chrome/browser/extensions/extension_install_prompt.h"
#include "chrome/browser/extensions/extension_install_prompt_show_params.h"
#include "chrome/browser/extensions/install_tracker_factory.h"
#include "chrome/browser/ui/extensions/extension_post_install_dialog.h"
#include "chrome/test/base/ui_test_utils.h"
#include "components/download/public/common/download_danger_type.h"
#include "components/download/public/common/download_item.h"
#include "components/find_in_page/find_tab_helper.h"
#include "components/infobars/content/content_infobar_manager.h"
#include "components/infobars/core/infobar_delegate.h"
#include "components/permissions/fake_usb_chooser_controller.h"
#include "components/prefs/pref_service.h"
#include "components/safe_browsing/core/common/safe_browsing_prefs.h"
#include "components/permissions/permission_request_manager.h"
#include "components/permissions/request_type.h"
#include "components/permissions/test/mock_permission_request.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_form.h"
#include "components/password_manager/core/browser/password_store/password_form_converters.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/common/password_manager_ui.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/global_routing_id.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/weak_document_ptr.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/referrer.h"
#include "extensions/browser/active_install_data.h"
#include "extensions/browser/install_tracker.h"
#include "extensions/common/extension_builder.h"
#include "extensions/browser/process_manager.h"
#include "extensions/browser/view_type_utils.h"
#include "extensions/common/extension.h"
#include "extensions/common/mojom/view_type.mojom.h"
#include "extensions/test/test_extension_dir.h"
#include "content/public/test/browser_test.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/reload_type.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/browser/render_widget_host.h"
#include "content/public/test/no_renderer_crashes_assertion.h"
#include "content/public/test/test_navigation_observer.h"
#include "extensions/browser/background_script_executor.h"
#include "extensions/browser/extension_function.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/test/test_extension_dir.h"
#include "net/dns/mock_host_resolver.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "ui/base/mojom/dialog_button.mojom.h"
#include "ui/base/models/dialog_model.h"
#include "ui/views/bubble/bubble_dialog_delegate_view.h"
#include "ui/views/bubble/bubble_dialog_model_host.h"
#include "tangent/browser/surfaces/tangent_hung_renderer.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/test/sheet_test_util.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_browser_view_layout.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_context_menus.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"
#include "ui/base/hit_test.h"
#include "tangent/browser/ui/views/tangent_extensions_controller.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_stock_surfaces.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/base/metadata/metadata_header_macros.h"
#include "ui/base/page_transition_types.h"
#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/views/view.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"
#include "ui/views/widget/widget_delegate.h"
#include "ui/views/window/dialog_delegate.h"
#include "url/gurl.h"
#include "url/url_constants.h"

namespace tangent {
namespace {

using permissions::MockPermissionRequest;
using permissions::RequestType;
using surfaces::Credentials;
using surfaces::DeviceChooserFacts;
using surfaces::DownloadWarningFacts;
using surfaces::FindFacts;
using surfaces::HttpAuthFacts;
using surfaces::InfoBarFacts;
using surfaces::PasswordSaveFacts;
using surfaces::PermissionKind;
using surfaces::PermissionPromptFacts;
using surfaces::ContentChipFacts;
using surfaces::SadTabFacts;
using surfaces::Surface;
using surfaces::SurfaceId;
using surfaces::SurfaceAction;
using surfaces::SurfaceAnswer;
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
    // Named hosts resolve to the test server, so a challenge can come from a
    // host that is not potentially trustworthy (127.0.0.1 is).
    host_resolver()->AddRule("*", "127.0.0.1");
    ASSERT_TRUE(embedded_test_server()->Start());
    ASSERT_TRUE(ui_test_utils::NavigateToURL(
        browser(), embedded_test_server()->GetURL("/empty.html")));
  }

  content::WebContents* contents() {
    return browser()->tab_strip_model()->GetActiveWebContents();
  }

  // A new hidden kSpace host, as a space no window shows yet has.
  Browser* HiddenSpaceHost() {
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
            base::Uuid::GenerateRandomV4().AsLowercaseString(),
            browser()->GetProfile());
    Browser* host = registered ? registered->browser.get() : nullptr;
    EXPECT_TRUE(host && IsInternalBrowser(host));
    return host;
  }

  // A second window, registered as a viewport, showing a bound space of this
  // profile: where a page open that names no window lands (docs/tab-model.md
  // "Opens that name no window"). The test's own window holds its tabs and
  // shows no space.
  void ShowABoundSpace() {
    Profile* profile = browser()->GetProfile();
    auto* view = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(
            BrowserForInterface(CreateBrowser(profile))));
    ASSERT_NE(view, nullptr);
    if (view->viewport_id().empty()) {
      view->InitializeWorkspaceViewportForTesting();
    }
    TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
    const std::string profile_key = ProfileRuntimeKey(profile);
    service->EnsureCatalogInitialized(profile_key);
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::test::TestFuture<workspace::Status> added;
    service->AddSpaceForTesting(space_id, profile_key, "Test space", "",
                                /*theme_colors=*/{}, /*theme_grain=*/0.0,
                                /*theme_appearance=*/0,
                                /*theme_translucency=*/0.0,
                                added.GetCallback());
    ASSERT_EQ(added.Get(), workspace::Status::kOk);
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(space_id,
                                                                   profile);
    ASSERT_TRUE(registered);
    base::test::TestFuture<workspace::Status> bound;
    service->BindHost(space_id, profile_key, registered->handle,
                      bound.GetCallback());
    ASSERT_EQ(bound.Get(), workspace::Status::kOk);
    base::test::TestFuture<workspace::SelectionOutcome> selected;
    service->SelectSpace(view->viewport_id(), space_id, selected.GetCallback());
    ASSERT_EQ(selected.Get(), workspace::SelectionOutcome::kCommitted);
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

namespace {

class FakeSystemPermissionPlatformHandle
    : public system_permission_settings::PlatformHandle {
 public:
  bool can_prompt = false;
  bool denied = false;
  bool allowed = false;
  std::vector<ContentSettingsType> requested_types;
  std::vector<ContentSettingsType> opened_settings_types;
  std::vector<system_permission_settings::SystemPermissionResponseCallback>
      pending_callbacks;

  bool CanPrompt(ContentSettingsType) override { return can_prompt; }
  bool IsDenied(ContentSettingsType) override { return denied; }
  bool IsAllowed(ContentSettingsType) override { return allowed; }
  bool HasInitializedPermissionState(ContentSettingsType) const override {
    return true;
  }
  void IsDeniedFresh(
      ContentSettingsType type,
      system_permission_settings::SystemPermissionDeniedCallback cb) override {
    std::move(cb).Run(denied);
  }
  void OpenSystemSettings(content::WebContents*,
                          ContentSettingsType type) override {
    opened_settings_types.push_back(type);
  }
  void Request(
      ContentSettingsType type,
      system_permission_settings::SystemPermissionResponseCallback cb)
      override {
    requested_types.push_back(type);
    pending_callbacks.push_back(std::move(cb));
  }
  std::unique_ptr<system_permission_settings::ScopedObservation> Observe(
      system_permission_settings::SystemPermissionChangedCallback) override {
    return nullptr;
  }
};

}  // namespace

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       EmbeddedPermissionOsPromptFlowAdvancesWithoutCrash) {
  base::test::ScopedFeatureList features;
  features.InitAndEnableFeature(blink::features::kUserMediaElement);

  FakeSystemPermissionPlatformHandle fake_os;
  fake_os.can_prompt = true;
  system_permission_settings::SetInstanceForTesting(&fake_os);
  base::ScopedClosureRunner reset_os(base::BindOnce(
      [] { system_permission_settings::SetInstanceForTesting(nullptr); }));

  const GURL origin = embedded_test_server()->GetURL("/");
  auto cam_state =
      std::make_unique<MockPermissionRequest::MockPermissionRequestState>();
  auto mic_state =
      std::make_unique<MockPermissionRequest::MockPermissionRequestState>();
  auto* manager =
      permissions::PermissionRequestManager::FromWebContents(contents());
  manager->AddRequest(
      contents()->GetPrimaryMainFrame(),
      std::make_unique<MockPermissionRequest>(
          origin, RequestType::kCameraStream,
          /*embedded_permission_element_initiated=*/true,
          cam_state->GetWeakPtr()));
  manager->AddRequest(
      contents()->GetPrimaryMainFrame(),
      std::make_unique<MockPermissionRequest>(
          origin, RequestType::kMicStream,
          /*embedded_permission_element_initiated=*/true,
          mic_state->GetWeakPtr()));

  const std::vector<Surface> live = SurfaceWaiter(contents()).Wait();
  ASSERT_EQ(live.size(), 1u);
  const auto* facts = std::get_if<PermissionPromptFacts>(&live[0].facts);
  ASSERT_NE(facts, nullptr);
  ASSERT_EQ(facts->requests.size(), 2u);

  // Accepting transitions the embedded flow from kAsk -> kOsPrompt with the
  // requests already finalized. Previously TangentPermissionPrompt ignored the
  // flow variant and showed a second Allow card that crashed on re-Accept.
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kAllow));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return fake_os.requested_types.size() == 2u; }));

  // No second Allow/Deny card is published while macOS prompts for access.
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
  EXPECT_TRUE(cam_state->granted);
  EXPECT_TRUE(mic_state->granted);

  // Resolve the OS prompts as granted and confirm the flow finishes cleanly.
  fake_os.can_prompt = false;
  fake_os.allowed = true;
  auto callbacks = std::move(fake_os.pending_callbacks);
  for (auto& cb : callbacks) {
    std::move(cb).Run();
  }
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(cam_state->finished);
  EXPECT_TRUE(mic_state->finished);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

IN_PROC_BROWSER_TEST_F(
    TangentOwnedSurfacesTest,
    EmbeddedPermissionOsDeniedShowsSystemSettingsCardWithoutCrash) {
  base::test::ScopedFeatureList features;
  features.InitAndEnableFeature(blink::features::kUserMediaElement);

  FakeSystemPermissionPlatformHandle fake_os;
  fake_os.denied = true;
  system_permission_settings::SetInstanceForTesting(&fake_os);
  base::ScopedClosureRunner reset_os(base::BindOnce(
      [] { system_permission_settings::SetInstanceForTesting(nullptr); }));

  const GURL origin = embedded_test_server()->GetURL("/");
  auto cam_state =
      std::make_unique<MockPermissionRequest::MockPermissionRequestState>();
  auto* manager =
      permissions::PermissionRequestManager::FromWebContents(contents());
  manager->AddRequest(
      contents()->GetPrimaryMainFrame(),
      std::make_unique<MockPermissionRequest>(
          origin, RequestType::kCameraStream,
          /*embedded_permission_element_initiated=*/true,
          cam_state->GetWeakPtr()));

  const std::vector<Surface> live = SurfaceWaiter(contents()).Wait();
  ASSERT_EQ(live.size(), 1u);
  const auto* notice = std::get_if<InfoBarFacts>(&live[0].facts);
  ASSERT_NE(notice, nullptr);
  EXPECT_EQ(notice->ok_label, "Open System Settings");

  // Pressing the primary action opens macOS System Settings instead of calling
  // delegate_->Accept() on an OS-denied embedded flow.
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kAllow));
  ASSERT_EQ(fake_os.opened_settings_types.size(), 1u);
  EXPECT_EQ(fake_os.opened_settings_types[0],
            ContentSettingsType::MEDIASTREAM_CAMERA);

  // Dismissing cleanly finishes the request.
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kDismiss));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(cam_state->finished);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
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

// Starts a navigation to `url` without waiting for it (an auth challenge holds
// it open) and returns the auth surface once it is published.
Surface AwaitAuthSurface(content::WebContents* contents, const GURL& url) {
  contents->GetController().LoadURL(url, content::Referrer(),
                                    ui::PAGE_TRANSITION_TYPED, std::string());
  const std::vector<Surface> live = SurfaceWaiter(contents).Wait();
  CHECK_EQ(live.size(), 1u);
  CHECK(std::holds_alternative<HttpAuthFacts>(live[0].facts));
  return live[0];
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       HttpAuthIsASurfaceAndTypedCredentialsSignIn) {
  const GURL url =
      embedded_test_server()->GetURL("auth.example.test", "/auth-basic");
  const Surface surface = AwaitAuthSurface(contents(), url);
  const auto& facts = std::get<HttpAuthFacts>(surface.facts);
  EXPECT_NE(facts.origin.find("auth.example.test"), std::string::npos)
      << facts.origin;
  EXPECT_FALSE(facts.proxy);
  EXPECT_TRUE(facts.not_private);  // http to a named host.
  EXPECT_EQ(facts.saved_key, 0u);
  EXPECT_EQ(LoginHandler::GetAllLoginHandlersForTest().size(), 1u);

  // Answers the kind does not take change nothing.
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), surface.id,
                                            SurfaceAction::kAllow));
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(
      contents(), surface.id, SurfaceAnswer(SurfaceAction::kChoose, {1})));
  EXPECT_EQ(LoginHandler::GetAllLoginHandlersForTest().size(), 1u);

  content::TitleWatcher title(contents(), u"basicuser/secret");
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(
      contents(), surface.id,
      SurfaceAnswer(Credentials{u"basicuser", u"secret"})));
  EXPECT_EQ(title.WaitAndGetTitle(), u"basicuser/secret");
  EXPECT_TRUE(LoginHandler::GetAllLoginHandlersForTest().empty());
  // The auth card is gone. What remains is Chromium's offer to save the
  // credentials just typed, which the stock password bubble makes after a
  // basic-auth sign-in too.
  const std::vector<Surface> after = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(after.size(), 1u);
  EXPECT_TRUE(std::holds_alternative<PasswordSaveFacts>(after[0].facts));
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest, HttpAuthCancelEndsTheRequest) {
  const Surface surface = AwaitAuthSurface(
      contents(), embedded_test_server()->GetURL("/auth-basic"));
  EXPECT_FALSE(std::get<HttpAuthFacts>(surface.facts).not_private)
      << "127.0.0.1 is potentially trustworthy";

  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), surface.id,
                                           SurfaceAction::kDeny));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
  ASSERT_TRUE(base::test::RunUntil(
      [] { return LoginHandler::GetAllLoginHandlersForTest().empty(); }));
  // The answered id is stale now.
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), surface.id,
                                            SurfaceAction::kDeny));
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       HttpAuthSavedCredentialSignsInByKey) {
  const GURL url = embedded_test_server()->GetURL("/auth-basic");
  password_manager::PasswordForm saved;
  saved.scheme = password_manager::PasswordForm::Scheme::kBasic;
  saved.url = url;
  saved.signon_realm = embedded_test_server()->base_url().spec() + "testrealm";
  saved.username_value = u"basicuser";
  saved.password_value = password_manager::PasswordString(u"secret");
  base::RunLoop stored;
  ProfilePasswordStoreFactory::GetForProfile(browser()->GetProfile(),
                                             ServiceAccessType::EXPLICIT_ACCESS)
      ->AddLogin(password_manager::FromPasswordForm(saved),
                 stored.QuitClosure());
  stored.Run();

  const SurfaceId id = AwaitAuthSurface(contents(), url).id;
  // The password manager's lookup is asynchronous: the card first appears
  // without the credential, then is updated with it.
  ASSERT_TRUE(base::test::RunUntil([&] {
    const std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(contents());
    return live.size() == 1 &&
           std::get<HttpAuthFacts>(live[0].facts).saved_key != 0;
  }));
  const HttpAuthFacts facts = std::get<HttpAuthFacts>(
      TangentTabSurfaces::SurfacesOf(contents())[0].facts);
  EXPECT_EQ(facts.saved_username, "basicuser");

  // A key the card does not list is rejected.
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(
      contents(), id,
      SurfaceAnswer(SurfaceAction::kChoose, {facts.saved_key + 1})));

  content::TitleWatcher title(contents(), u"basicuser/secret");
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(
      contents(), id,
      SurfaceAnswer(SurfaceAction::kChoose, {facts.saved_key})));
  EXPECT_EQ(title.WaitAndGetTitle(), u"basicuser/secret");
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

// Starts a download of a file type Chromium holds as dangerous without a user
// gesture, from the active tab, and returns its warning card's facts. Safe
// Browsing is off so the file type alone decides, as in Chromium's own
// DownloadTest.DangerousFileWithSBDisabledBeforeStart: with it on, the
// service's verdict on the test file is safe and nothing is held.
DownloadWarningFacts AwaitDangerousDownload(content::WebContents* contents,
                                            const GURL& url) {
  Profile::FromBrowserContext(contents->GetBrowserContext())
      ->GetPrefs()
      ->SetBoolean(prefs::kSafeBrowsingEnabled, false);
  SurfaceWaiter waiter(contents);
  contents->GetController().LoadURL(url, content::Referrer(),
                                    ui::PAGE_TRANSITION_LINK, std::string());
  const std::vector<Surface> live = waiter.Wait();
  CHECK_EQ(live.size(), 1u);
  CHECK(std::holds_alternative<DownloadWarningFacts>(live[0].facts));
  return std::get<DownloadWarningFacts>(live[0].facts);
}

std::vector<download::DownloadItem*> Downloads(Profile* profile) {
  content::DownloadManager::DownloadVector items;
  profile->GetDownloadManager()->GetAllDownloads(&items);
  return {items.begin(), items.end()};
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       DangerousDownloadIsASurfaceAndDiscardRemovesIt) {
  const DownloadWarningFacts facts = AwaitDangerousDownload(
      contents(),
      embedded_test_server()->GetURL("/downloads/dangerous/dangerous.sh"));
  EXPECT_EQ(facts.file_name, "dangerous.sh");
  EXPECT_FALSE(facts.summary.empty());
  // A dangerous file type offers discard (primary) and keep.
  ASSERT_EQ(facts.actions.size(), 2u);
  ASSERT_EQ(Downloads(browser()->GetProfile()).size(), 1u);
  EXPECT_EQ(Downloads(browser()->GetProfile())[0]->GetDangerType(),
            download::DOWNLOAD_DANGER_TYPE_DANGEROUS_FILE);

  const SurfaceId id = TangentTabSurfaces::SurfacesOf(contents())[0].id;
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), id,
                                            SurfaceAction::kDismiss));
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(
      contents(), id,
      SurfaceAnswer(SurfaceAction::kChoose, {facts.actions[0].key})));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Downloads(browser()->GetProfile()).empty(); }));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       DangerousDownloadKeptCompletesAndEndsItsCard) {
  ShowABoundSpace();
  std::vector<GpuiDownloadRowInfo> active;
  SetActiveDownloadsPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::vector<GpuiDownloadRowInfo>& rows) { active = rows; }));
  base::ScopedClosureRunner clear_hook(base::BindOnce(
      [] { SetActiveDownloadsPushCallbackForTesting({}); }));
  const DownloadWarningFacts facts = AwaitDangerousDownload(
      contents(),
      embedded_test_server()->GetURL("/downloads/dangerous/dangerous.sh"));
  ASSERT_EQ(facts.actions.size(), 2u);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return active.size() == 1u && active[0].state == GpuiDownloadState::kHeld;
  }));
  // The row asks what the card asks, and nothing else can be done to it.
  EXPECT_EQ(active[0].actions,
            kGpuiDownloadActionKeep | kGpuiDownloadActionDiscard);
  EXPECT_EQ(active[0].reason, facts.summary);
  const uint32_t download_id = active[0].id;
  const SurfaceId id = TangentTabSurfaces::SurfacesOf(contents())[0].id;
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(
      contents(), id,
      SurfaceAnswer(SurfaceAction::kChoose, {facts.actions[1].key})));
  ASSERT_TRUE(base::test::RunUntil([&] {
    const std::vector<download::DownloadItem*> items =
        Downloads(browser()->GetProfile());
    return active.empty() && items.size() == 1u &&
           items[0]->GetId() == download_id &&
           items[0]->GetState() == download::DownloadItem::COMPLETE;
  }));
  EXPECT_EQ(Downloads(browser()->GetProfile())[0]->GetDangerType(),
            download::DOWNLOAD_DANGER_TYPE_USER_VALIDATED);
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       InfoBarIsASurfaceAndCloseRemovesIt) {
  infobars::ContentInfoBarManager* manager =
      infobars::ContentInfoBarManager::FromWebContents(contents());
  SurfaceWaiter waiter(contents());
  CreateSimpleAlertInfoBar(
      ConfirmInfoBarCreationAllowlist::GetPassKeyForTesting(), manager,
      infobars::InfoBarDelegate::TEST_INFOBAR, nullptr, u"Tangent test infobar",
      /*auto_expire=*/false, /*should_animate=*/false);
  const std::vector<Surface> live = waiter.Wait();
  ASSERT_EQ(live.size(), 1u);
  const auto* facts = std::get_if<InfoBarFacts>(&live[0].facts);
  ASSERT_NE(facts, nullptr);
  EXPECT_EQ(facts->message, "Tangent test infobar");
  // A simple alert offers no buttons and no link, only close.
  EXPECT_TRUE(facts->ok_label.empty());
  EXPECT_TRUE(facts->cancel_label.empty());
  EXPECT_TRUE(facts->link_text.empty());
  EXPECT_TRUE(facts->closeable);
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                            SurfaceAction::kAllow));

  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kDismiss));
  EXPECT_TRUE(manager->infobars().empty());
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ABlockedPopUpIsAChipAndChoosingItOpensThePopUp) {
  ShowABoundSpace();
  // A pop-up without a user gesture is blocked.
  SurfaceWaiter waiter(contents());
  ASSERT_TRUE(content::ExecJs(contents(), "window.open('/empty.html?popup')",
                              content::EXECUTE_SCRIPT_NO_USER_GESTURE));
  const surfaces::SurfaceId chip = [&] {
    const std::vector<Surface> live = waiter.Wait();
    CHECK_EQ(live.size(), 1u);
    return live[0].id;
  }();
  // Opening it builds Chromium's bubble.
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), chip,
                                           SurfaceAnswer(SurfaceAction::kOpen)));
  const std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(live.size(), 1u);
  const auto* facts = std::get_if<ContentChipFacts>(&live[0].facts);
  ASSERT_NE(facts, nullptr);
  EXPECT_TRUE(facts->open);
  ASSERT_EQ(facts->entries.size(), 1u);

  content::WebContentsAddedObserver opened;
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(
      contents(), chip,
      SurfaceAnswer(SurfaceAction::kChoose, {facts->entries[0].key})));
  content::WebContents* popup = opened.GetWebContents();
  EXPECT_TRUE(content::WaitForLoadStop(popup));
  EXPECT_EQ(popup->GetLastCommittedURL().query(), "popup");
  // The last blocked pop-up is gone, so the chip is.
  EXPECT_TRUE(base::test::RunUntil([&] {
    return TangentTabSurfaces::SurfacesOf(contents()).empty();
  }));
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ACrashedTabIsASadTabCardAndReloadBringsItBack) {
  SurfaceWaiter waiter(contents());
  content::CrashTab(contents());
  const std::vector<Surface> live = waiter.Wait();
  ASSERT_EQ(live.size(), 1u);
  const auto* facts = std::get_if<SadTabFacts>(&live[0].facts);
  ASSERT_NE(facts, nullptr);
  EXPECT_FALSE(facts->title.empty());
  EXPECT_FALSE(facts->message.empty());
  EXPECT_FALSE(facts->error_code.empty());
  EXPECT_FALSE(facts->button_label.empty());
  EXPECT_FALSE(facts->link_text.empty());
  // The stock page has no close; neither has the card.
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                            SurfaceAction::kDismiss));

  // Chromium's button reloads; the card goes when the renderer is back.
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live[0].id,
                                           SurfaceAction::kAllow));
  EXPECT_TRUE(content::WaitForLoadStop(contents()));
  EXPECT_FALSE(contents()->IsCrashed());
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

// Cmd+F is IDC_FIND executed on the window, the path its accelerator takes:
// Tangent routes it (BrowserForUnhandledCommand) to the Browser that holds the
// tab the window displays, and that Browser's FindBarController opens the bar.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       FindInPageIsASurfaceDrivenByChromiumsController) {
  surfaces::SurfaceAudit::EnsureStarted();

  // A window that displays no space has no tab for Cmd+F: the command is
  // dropped, no find bar is made, and nothing is registered.
  chrome::ExecuteCommand(browser(), IDC_FIND);
  EXPECT_FALSE(FindBarController::From(browser())->HasFindBar());
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());

  // The window displays a space showing the page.
  TangentBrowserView* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_NE(view, nullptr);
  view->InitializeWorkspaceViewportForTesting();
  ASSERT_TRUE(view->has_gpui_bridge());
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::string profile_key = ProfileRuntimeKey(browser()->GetProfile());
  service->EnsureCatalogInitialized(profile_key);
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::Status> created;
  service->CreateDetachedSpace(space_id, profile_key, "Find",
                               "phosphor:planet", created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::Status::kOk);
  base::test::TestFuture<std::optional<workspace::TabTarget>> opened;
  service->OpenTabInSpace(
      space_id, GURL("data:text/html,<p>apple banana apple cherry apple</p>"),
      opened.GetCallback());
  const std::optional<workspace::TabTarget> tab = opened.Get();
  ASSERT_TRUE(tab);
  base::test::TestFuture<workspace::SelectionOutcome> space_selected;
  service->SelectSpace(view->viewport_id(), space_id,
                       space_selected.GetCallback());
  ASSERT_EQ(space_selected.Get(), workspace::SelectionOutcome::kCommitted);
  base::test::TestFuture<workspace::TabSelectionOutcome> tab_selected;
  service->SelectTab(view->viewport_id(), *tab, tab_selected.GetCallback());
  ASSERT_EQ(tab_selected.Get(), workspace::TabSelectionOutcome::kSelected);
  const TangentWorkspaceService::ResolvedTabTarget resolved =
      service->Resolve(*tab);
  ASSERT_TRUE(resolved);
  content::WebContents* const page = resolved.contents;
  Browser* const host = resolved.host;
  ASSERT_EQ(service->DisplayedContents(view->viewport_id()), page);
  ASSERT_TRUE(content::WaitForLoadStop(page));

  auto find_facts = [page]() -> std::optional<FindFacts> {
    const std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(page);
    if (live.size() != 1u) {
      return std::nullopt;
    }
    const auto* facts = std::get_if<FindFacts>(&live[0].facts);
    return facts ? std::optional<FindFacts>(*facts) : std::nullopt;
  };
  auto answer = [page](SurfaceAnswer answer) {
    const std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(page);
    return live.size() == 1u &&
           TangentTabSurfaces::Dispatch(page, live[0].id, answer);
  };

  // Cmd+F, now that the window displays a tab.
  SurfaceWaiter waiter(page);
  chrome::ExecuteCommand(browser(), IDC_FIND);
  waiter.Wait();
  ASSERT_TRUE(find_facts());
  EXPECT_GT(find_facts()->focus_serial, 0u);
  find_in_page::FindTabHelper* helper =
      find_in_page::FindTabHelper::FromWebContents(page);
  EXPECT_TRUE(helper->find_ui_active());

  // Typing searches the page; Chromium's final count comes back as facts.
  ASSERT_TRUE(answer(SurfaceAnswer(surfaces::FindQuery{u"apple"})));
  ASSERT_TRUE(base::test::RunUntil([&] {
    const std::optional<FindFacts> facts = find_facts();
    return facts && facts->final_update && facts->match_count == 3;
  }));
  EXPECT_EQ(find_facts()->text, "apple");
  const int first = find_facts()->active_ordinal;
  EXPECT_GE(first, 1);

  ASSERT_TRUE(answer(SurfaceAction::kFindNext));
  ASSERT_TRUE(base::test::RunUntil([&] {
    const std::optional<FindFacts> facts = find_facts();
    return facts && facts->active_ordinal == first % 3 + 1;
  }));

  // The bar Chromium drives is Tangent's: the stock FindBarHost lives in a
  // widget of its own, Tangent's has none.
  EXPECT_EQ(FindBarController::From(host)->find_bar()->GetHostWidget(),
            nullptr);

  // Close (and Escape) end Chromium's session; the card goes with it.
  ASSERT_TRUE(answer(SurfaceAction::kDismiss));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(page).empty());
  EXPECT_FALSE(helper->find_ui_active());
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ExtensionInstallTracksApprovalAndFailure) {
  auto extension = extensions::ExtensionBuilder("Vault").Build();
  auto* tracker = extensions::InstallTrackerFactory::GetForBrowserContext(
      browser()->GetProfile());
  tracker->AddActiveInstall(extensions::ActiveInstallData(extension->id()));
  auto prompt = std::make_unique<extensions::InstallPromptData>(
      extensions::InstallPromptData::INSTALL_PROMPT);
  prompt->set_extension(extension.get());
  base::test::TestFuture<ExtensionInstallPrompt::DoneCallbackPayload> done;
  ExtensionInstallPrompt::GetDefaultShowDialogCallback().Run(
      std::make_unique<ExtensionInstallPromptShowParams>(contents()),
      done.GetCallback(), std::move(prompt));
  auto live = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(live.size(), 1u);
  const auto prompt_id = live.front().id;
  ASSERT_TRUE(TangentTabSurfaces::Dispatch(contents(), prompt_id,
                                           SurfaceAction::kAllow));
  EXPECT_TRUE(done.Get().result == ExtensionInstallPrompt::Result::ACCEPTED ||
              done.Get().result == ExtensionInstallPrompt::Result::
                                       ACCEPTED_WITH_WITHHELD_PERMISSIONS);
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), prompt_id,
                                            SurfaceAction::kAllow));
  live = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(live.size(), 1u);
  const auto status_id = live.front().id;
  using Facts = surfaces::ExtensionInstallFacts;
  EXPECT_EQ(std::get<Facts>(live.front().facts).phase, Facts::Phase::kInstalling);
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), status_id,
                                            SurfaceAction::kAllow));
  tracker->OnInstallFailure(extension->id());
  live = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(live.size(), 1u);
  EXPECT_EQ(std::get<Facts>(live.front().facts).phase, Facts::Phase::kFailed);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), status_id,
                                           SurfaceAction::kDismiss));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ExtensionInstalledUsesTangentCard) {
  extensions::TestExtensionDir dir;
  dir.WriteManifest(R"({
    "name": "Vault", "version": "1", "manifest_version": 3,
    "action": {},
    "commands": {"_execute_action": {"suggested_key": {"default": "Ctrl+Shift+9"}}}
  })");
  Profile* profile = browser()->GetProfile();
  auto extension = extensions::ChromeTestExtensionLoader(profile).LoadExtension(
      dir.UnpackedPath());
  ASSERT_TRUE(extension);
  SurfaceWaiter waiter(contents());
  extensions::TriggerPostInstallDialog(
      profile, extension, SkBitmap(),
      base::BindLambdaForTesting([&] { return contents(); }));
  auto live = waiter.Wait();
  ASSERT_EQ(live.size(), 1u);
  using Facts = surfaces::ExtensionInstallFacts;
  const auto& facts = std::get<Facts>(live.front().facts);
  EXPECT_EQ(facts.phase, Facts::Phase::kInstalled);
  EXPECT_EQ(facts.title, "Vault was added to Tangent");
  EXPECT_EQ(facts.accept_label, "Manage shortcuts");
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(contents(), live.front().id,
                                            SurfaceAction::kAllow));
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), live.front().id,
                                           SurfaceAction::kDismiss));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

content::WebContents* ExtensionViewPage(
    Profile* profile,
    const extensions::ExtensionId& id,
    extensions::mojom::ViewType type = extensions::mojom::ViewType::kExtensionPopup) {
  for (content::RenderFrameHost* frame :
       extensions::ProcessManager::Get(profile)
           ->GetRenderFrameHostsForExtension(id)) {
    if (extensions::GetViewType(frame) == type) {
      return content::WebContents::FromRenderFrameHost(frame);
    }
  }
  return nullptr;
}

// Where `page` shows in `window`: its view's frame in the window's content
// view, top-down, when the view is hosted in a layer that sorts above the
// GPUI chrome (-tangentAboveOverlay) and is the content view's frontmost
// subview. Empty otherwise (another window, a Views bubble, under GPUI).
gfx::Rect FrameAboveTheChrome(content::WebContents* page, NSWindow* window) {
  NSView* page_view = page ? page->GetNativeView().GetNativeNSView() : nil;
  NSView* content = window.contentView;
  if (!page_view || page_view.window != window || !content) {
    return gfx::Rect();
  }
  NSView* layer = page_view;
  while (layer && layer.superview != content) {
    layer = layer.superview;
  }
  if (!layer || content.subviews.lastObject != layer ||
      ![layer respondsToSelector:NSSelectorFromString(@"tangentAboveOverlay")]) {
    return gfx::Rect();
  }
  const NSRect frame = [page_view convertRect:page_view.bounds toView:content];
  return gfx::Rect(NSMinX(frame), NSHeight(content.bounds) - NSMaxY(frame),
                   NSWidth(frame), NSHeight(frame));
}

// Where each sandwich rank sits in `content`'s subviews, back to front
// (docs/peek.md; TangentSubviewOrder in prompts.patch): -1 for a rank with no
// view. The backdrop is a background effect view.
struct SandwichIndexes {
  int backdrop = -1;
  int underlay = -1;
  int compositor = -1;
  int overlay = -1;
  int above_overlay = -1;
};

SandwichIndexes SandwichOrder(NSView* content) {
  SandwichIndexes indexes;
  int index = 0;
  for (NSView* subview in content.subviews) {
    if ([subview isKindOfClass:[NSVisualEffectView class]] ||
        [NSStringFromClass([subview class]) isEqualToString:
                                                @"NSGlassEffectView"]) {
      indexes.backdrop = index;
    } else if ([subview respondsToSelector:NSSelectorFromString(
                                               @"tangentBelowCompositor")]) {
      indexes.underlay = index;
    } else if ([NSStringFromClass([subview class])
                   isEqualToString:@"ViewsCompositorSuperview"]) {
      indexes.compositor = index;
    } else if ([subview isKindOfClass:NSClassFromString(
                                          @"TangentGpuiHostView")]) {
      indexes.overlay = index;
    } else if ([subview respondsToSelector:NSSelectorFromString(
                                               @"tangentAboveOverlay")]) {
      indexes.above_overlay = index;
    }
    ++index;
  }
  return indexes;
}

// Extension actions need a committed, displayed tab in the owning profile.
void ShowExtensionTestPage(TangentBrowserView* view,
                           Profile* profile,
                           std::vector<workspace::TabTarget>* test_tabs = nullptr) {
  if (view->viewport_id().empty()) {
    view->InitializeWorkspaceViewportForTesting();
  }
  ASSERT_TRUE(view->has_gpui_bridge());
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::string profile_key = ProfileRuntimeKey(profile);
  service->EnsureCatalogInitialized(profile_key);
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::Status> created;
  service->CreateDetachedSpace(space_id, profile_key, "Popup",
                               "phosphor:planet", created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::Status::kOk);
  base::test::TestFuture<std::optional<workspace::TabTarget>> opened;
  service->OpenTabInSpace(space_id, GURL("data:text/html,<p>page</p>"),
                          opened.GetCallback());
  const std::optional<workspace::TabTarget> tab = opened.Get();
  ASSERT_TRUE(tab);
  if (test_tabs) {
    test_tabs->push_back(*tab);
    base::test::TestFuture<std::optional<workspace::TabTarget>> second;
    service->OpenTabInSpace(space_id, GURL("data:text/html,<p>other</p>"),
                            second.GetCallback());
    ASSERT_TRUE(second.Get());
    test_tabs->push_back(*second.Get());
  }
  base::test::TestFuture<workspace::SelectionOutcome> space_selected;
  service->SelectSpace(view->viewport_id(), space_id,
                       space_selected.GetCallback());
  ASSERT_EQ(space_selected.Get(), workspace::SelectionOutcome::kCommitted);
  base::test::TestFuture<workspace::TabSelectionOutcome> tab_selected;
  service->SelectTab(view->viewport_id(), *tab, tab_selected.GetCallback());
  ASSERT_EQ(tab_selected.Get(), workspace::TabSelectionOutcome::kSelected);
  ASSERT_TRUE(content::WaitForLoadStop(service->Resolve(*tab).contents));
}

// Supply an old drag zone deliberately. A menu can open before the next
// frame pushes its empty list. Closing it must restore normal dragging.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest, MenuOutranksStaleDragZones) {
  auto* view = TangentBrowserView::ForBrowser(browser());
  ASSERT_TRUE(view);
  const gfx::Point point(150, 20);
  view->OnGpuiEvent(
      R"({"type":"window_drag_zones","zones":[{"x":120,"y":0,"w":100,"h":40}]})");
  ASSERT_EQ(HTCAPTION, view->NonClientHitTest(point));
  view->OnGpuiEvent(R"({"type":"transient_ui_opened"})");
  EXPECT_EQ(HTCLIENT, view->NonClientHitTest(point));
  view->OnGpuiEvent(R"({"type":"transient_ui_closed"})");
  EXPECT_EQ(HTCAPTION, view->NonClientHitTest(point));
}

// Replace only AppKit's nested tracking loop. Begin with real widget capture
// and deliberately omit the right mouse-up consumed by a native menu.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       DownloadMenuReturnsTheFirstMoveAndClickToThePage) {
  auto* view = TangentBrowserView::ForBrowser(browser());
  ASSERT_TRUE(view);
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, browser()->GetProfile()));
  auto* page = view->EffectiveActiveWebContents();
  ASSERT_TRUE(page);
  auto* widget = view->GetWidget();
  NSWindow* window = widget->GetNativeWindow().GetNativeNSWindow();
  // Browser tests cannot activate the app. Chromium normally discards
  // hover and the first click in inactive page windows. Use its floating
  // window input policy so real AppKit events can reach this renderer.
  const auto level = window.level;
  base::ScopedClosureRunner restore_level(
      base::BindLambdaForTesting([window, level] { window.level = level; }));
  window.level = NSFloatingWindowLevel;
  const int index = SandwichOrder(window.contentView).overlay;
  ASSERT_GE(index, 0);
  auto* overlay = static_cast<TangentGpuiHostView*>(window.contentView.subviews[index]);
  base::test::TestFuture<bool> painted;
  page->GetPrimaryMainFrame()->InsertVisualStateCallback(painted.GetCallback());
  ASSERT_TRUE(painted.Get());
  ASSERT_TRUE(content::ExecJs(page, R"(
    window.seen = [];
    for (const type of ['mousemove', 'mousedown', 'mouseup', 'click'])
      document.addEventListener(type, () => seen.push(type));
  )"));
  TangentContextMenus menus(*view);
  widget->SetCapture(view);
  ASSERT_TRUE(widget->HasCapture());
  bool tracked = false;
  menus.SetMenuTrackingForTesting(base::BindLambdaForTesting([&] {
    tracked = true;
    EXPECT_TRUE(overlay.trackingContextMenu);
    EXPECT_FALSE(widget->HasCapture());
  }));
  menus.ShowDownloadMenu({});
  ASSERT_TRUE(tracked);
  ASSERT_FALSE(overlay.trackingContextMenu);
  ASSERT_FALSE(widget->HasCapture());
  NSView* renderer = page->GetContentNativeView().GetNativeNSView();
  NSPoint point = [renderer convertPoint:NSMakePoint(100, 60) toView:nil];
  NSView* hit = [window.contentView hitTest:
      [window.contentView.superview convertPoint:point fromView:nil]];
  ASSERT_TRUE([hit isDescendantOf:renderer]);
  auto event = [&](NSEventType type) {
    return [NSEvent mouseEventWithType:type
                              location:point
                         modifierFlags:0
                             timestamp:NSProcessInfo.processInfo.systemUptime
                          windowNumber:window.windowNumber
                               context:nil
                           eventNumber:1
                            clickCount:type == NSEventTypeMouseMoved ? 0 : 1
                              pressure:1];
  };
  auto* target = page->GetPrimaryMainFrame()->GetRenderWidgetHost();
  // AppKit tracking areas follow the hardware cursor. Deliver the move to
  // the actual hit-tested view without warping the user's pointer. Keep
  // the click on NSApp's full path through the native capture monitor.
  [hit mouseMoved:event(NSEventTypeMouseMoved)];
  content::RunUntilInputProcessed(target);
  EXPECT_EQ(true, content::EvalJs(page, "seen.includes('mousemove')"));
  [NSApp sendEvent:event(NSEventTypeLeftMouseDown)];
  [NSApp sendEvent:event(NSEventTypeLeftMouseUp)];
  content::RunUntilInputProcessed(target);
  EXPECT_EQ("mousedown,mouseup,click", content::EvalJs(
      page, "seen.filter(t => t !== 'mousemove').join(',')"));
}

// AppKit routes clicks and trackpad scrolling to the view returned here.
// Library search must leave the page reachable, unlike a floating palette.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       DownloadsLeavesPageInteractiveAndEdgeResizable) {
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_TRUE(view);
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, browser()->GetProfile()));
  NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSView* content = window.contentView;
  const int index = SandwichOrder(content).overlay;
  ASSERT_GE(index, 0);
  NSView* overlay = content.subviews[index];
  auto claims = [&](gfx::Point point) {
    NSPoint local = NSMakePoint(point.x(), NSHeight(overlay.bounds) - point.y());
    NSPoint parent = [overlay convertPoint:local toView:overlay.superview];
    return [overlay hitTest:parent] != nil;
  };
  ASSERT_TRUE(WindowRunCommandGpuiMac(view->gpui_handle(), IDC_SHOW_DOWNLOADS));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view->GetGpuiContentBounds().x() >= 340;
  }));
  const gfx::Rect page = view->GetGpuiContentBounds();
  EXPECT_FALSE(claims(page.CenterPoint()));
  EXPECT_TRUE(claims(gfx::Point(page.x(), page.CenterPoint().y())));
  // A modal can take over while keyboard ownership stays true.
  view->OnGpuiEvent(R"({"type":"keyboard_claim_changed","claimed":true})");
  EXPECT_TRUE(claims(page.CenterPoint()));
  view->OnGpuiEvent(
      R"({"type":"keyboard_claim_changed","claimed":true,"keyboard_only":true})");
  EXPECT_FALSE(claims(page.CenterPoint()));
}

scoped_refptr<const extensions::Extension> LoadTestDrawer(
    Profile* profile,
    extensions::TestExtensionDir& dir) {
  dir.WriteManifest(R"({
    "name": "Test drawer",
    "version": "1",
    "manifest_version": 3,
    "permissions": ["sidePanel"],
    "action": {},
    "side_panel": {"default_path": "drawer.html"}
  })");
  dir.WriteFile(FILE_PATH_LITERAL("drawer.html"), "<p>Panel</p>");
  return extensions::ChromeTestExtensionLoader(profile).LoadExtension(
      dir.UnpackedPath());
}

std::string DrawerClick(const extensions::Extension& extension) {
  return base::StrCat({R"({"type":"extension_action_clicked","id":")",
                       extension.id(), R"("})"});
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ExtensionSidePanelDividerFollowsNativeDrag) {
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_TRUE(view);
  Profile* profile = browser()->GetProfile();
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, profile));
  extensions::TestExtensionDir dir;
  auto extension = LoadTestDrawer(profile, dir);
  ASSERT_TRUE(extension);
  const std::string click = DrawerClick(*extension);
  view->OnGpuiEvent(click);
  auto* panels = view->extensions_controller();
  ASSERT_TRUE(panels->has_side_panel());
  auto* layout = view->GetTangentLayout();
  ASSERT_TRUE(layout);
  const auto grip = [&]() {
    const gfx::Rect& island = view->GetGpuiContentBounds();
    return gfx::Point(island.right() - panels->side_panel_width() - 4,
                      island.CenterPoint().y());
  };
  ASSERT_TRUE(base::test::RunUntil([&] {
    return layout->DividerAt(grip()).has_value();
  }));
  const gfx::Point start = grip();
  const auto divider = layout->DividerAt(start);
  ASSERT_TRUE(divider);
  EXPECT_TRUE(divider->column);
  EXPECT_EQ(8, divider->rect.width());

  NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  NSView* content = window.contentView;
  const int index = SandwichOrder(content).overlay;
  ASSERT_GE(index, 0);
  NSView* overlay = content.subviews[index];
  auto mouse = [&](NSEventType type, int x) {
    const NSPoint point = [overlay convertPoint:
        NSMakePoint(x, NSHeight(overlay.bounds) - start.y()) toView:nil];
    return [NSEvent mouseEventWithType:type
                              location:point
                         modifierFlags:0
                             timestamp:NSProcessInfo.processInfo.systemUptime
                          windowNumber:window.windowNumber
                               context:nil
                           eventNumber:1
                            clickCount:1
                              pressure:1];
  };
  // The opening slide can round to its final width a frame before
  // Secant makes the handle interactive. Wait for its actual hit target.
  ASSERT_TRUE(base::test::RunUntil([&] {
    const NSPoint local = NSMakePoint(start.x(), NSHeight(overlay.bounds) - start.y());
    return [overlay hitTest:[overlay convertPoint:local toView:overlay.superview]] == overlay;
  }));
  const int width = panels->side_panel_width();
  [overlay mouseDown:mouse(NSEventTypeLeftMouseDown, start.x())];
  EXPECT_EQ(DevToolsDividerDragGpuiMac(view->gpui_handle()), true);
  [overlay mouseDragged:mouse(NSEventTypeLeftMouseDragged, start.x() + 42)];
  EXPECT_EQ(DevToolsDividerDragGpuiMac(view->gpui_handle()), true);
  [overlay mouseUp:mouse(NSEventTypeLeftMouseUp, start.x() + 42)];
  EXPECT_FALSE(DevToolsDividerDragGpuiMac(view->gpui_handle()).has_value());
  EXPECT_EQ(width - 42, panels->side_panel_width());
  EXPECT_FALSE(layout->DividerAt(start));
  EXPECT_TRUE(layout->DividerAt(grip()));
  const gfx::Point end = grip();
  view->OnGpuiEvent(click);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !panels->has_side_panel() && !layout->DividerAt(end);
  }));
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ExtensionSidePanelSlideKeepsSplitPagesAligned) {
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_TRUE(view);
  Profile* profile = browser()->GetProfile();
  std::vector<workspace::TabTarget> tabs;
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, profile, &tabs));
  auto* service = TangentWorkspaceService::GetInstance();
  base::test::TestFuture<workspace::TabSelectionOutcome> split;
  service->CreateSplit(view->viewport_id(), tabs[1], split.GetCallback());
  ASSERT_EQ(split.Get(), workspace::TabSelectionOutcome::kSelected);
  extensions::TestExtensionDir dir;
  auto extension = LoadTestDrawer(profile, dir);
  ASSERT_TRUE(extension);
  auto* layout = view->GetTangentLayout();
  auto* transplant = view->transplant_controller();
  ASSERT_TRUE(transplant->pane_host_view(0));
  ASSERT_TRUE(transplant->pane_host_view(1));
  GpuiPageLayout frame;
  frame.island = view->GetGpuiContentBounds();
  ASSERT_GT(frame.island.width(), 320);
  // Supply exact intermediate frames in both directions, independent of
  // the display refresh rate or the test machine's animation settings.
  for (bool closing : {false, true}) {
    view->OnGpuiEvent(DrawerClick(*extension));
    ASSERT_TRUE(view->extensions_controller()->has_side_panel());
    ASSERT_EQ(view->extensions_controller()->is_side_panel_closing(), closing);
    for (int step : {80, 160, 240}) {
      const int shown = closing ? 320 - step : step;
      const int width = (frame.island.width() - shown - 16) / 2;
      for (int pane : {0, 1}) {
        frame.panes[pane].page =
            gfx::Rect(frame.island.x() + pane * (width + 8), frame.island.y(),
                      width, frame.island.height());
      }
      layout->SetPageLayout(frame);
      layout->PlacePanes();
      for (int pane : {0, 1}) {
        EXPECT_EQ(transplant->pane_host_view(pane)->bounds(),
                  frame.panes[pane].page);
      }
    }
  }
  view->extensions_controller()->CloseSidePanel();
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ExtensionSidePanelDefaultSurvivesInvokerClose) {
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_TRUE(view);
  Profile* profile = browser()->GetProfile();
  std::vector<workspace::TabTarget> tabs;
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, profile, &tabs));
  auto* service = TangentWorkspaceService::GetInstance();
  extensions::TestExtensionDir dir;
  auto extension = LoadTestDrawer(profile, dir);
  ASSERT_TRUE(extension);
  auto* panels = view->extensions_controller();
  const std::string click = DrawerClick(*extension);
  view->OnGpuiEvent(click);
  ASSERT_TRUE(panels->has_side_panel());
  ASSERT_TRUE(service->CloseTab(tabs[0]));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service->DisplayedContents(view->viewport_id()) ==
           service->Resolve(tabs[1]).contents;
  }));
  EXPECT_TRUE(panels->has_side_panel());
  panels->CloseSidePanel();
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ExtensionSidePanelRespectsTabScope) {
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_TRUE(view);
  Profile* profile = browser()->GetProfile();
  std::vector<workspace::TabTarget> tabs;
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, profile, &tabs));
  auto* service = TangentWorkspaceService::GetInstance();
  extensions::TestExtensionDir dir;
  auto extension = LoadTestDrawer(profile, dir);
  ASSERT_TRUE(extension);
  auto* panels = view->extensions_controller();
  const std::string click = DrawerClick(*extension);
  auto select = [&](int index) {
    base::test::TestFuture<workspace::TabSelectionOutcome> selected;
    service->SelectTab(view->viewport_id(), tabs[index], selected.GetCallback());
    ASSERT_EQ(selected.Get(), workspace::TabSelectionOutcome::kSelected);
  };
  ASSERT_NO_FATAL_FAILURE(select(1));

  // A per-tab override can use the same path as the global panel.
  extensions::api::side_panel::PanelOptions options;
  options.tab_id = extensions::ExtensionTabUtil::GetTabId(
      service->DisplayedContents(view->viewport_id()));
  options.path = "drawer.html";
  options.enabled = true;
  extensions::SidePanelService::Get(profile)->SetOptions(*extension,
                                                        std::move(options));
  view->OnGpuiEvent(click);
  ASSERT_TRUE(panels->has_side_panel());
  auto panel_page = [&] {
    return ExtensionViewPage(profile, extension->id(),
                             extensions::mojom::ViewType::kExtensionSidePanel);
  };
  ASSERT_TRUE(base::test::RunUntil([&] { return panel_page() != nullptr; }));
  auto document = panel_page()->GetWeakPtr();
  ASSERT_NO_FATAL_FAILURE(select(0));
  EXPECT_FALSE(panels->has_side_panel());
  view->OnGpuiEvent(R"({"type":"extension_side_panel_closed"})");
  ASSERT_NO_FATAL_FAILURE(select(1));
  ASSERT_TRUE(panels->has_side_panel());
  ASSERT_TRUE(document);
  EXPECT_EQ(document.get(), panel_page());
  ASSERT_TRUE(service->CloseTab(tabs[1]));
  ASSERT_TRUE(base::test::RunUntil([&] { return !document; }));
  EXPECT_FALSE(panels->has_side_panel());
}

// An extension action's popup is Tangent's floating panel: GPUI draws the glass
// and places it, and the page shows in a layer above the GPUI chrome at that
// place, in the window: never a Views bubble (which the strict audit refuses).
// The page's window.close() closes it (the host's close path, which Escape also
// takes), and so does GPUI's dismissal (a click outside it).
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ExtensionPopupIsATangentPanelInTheWindow) {
  surfaces::SurfaceAudit::EnsureStarted();
  TangentBrowserView* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_NE(view, nullptr);
  Profile* profile = browser()->GetProfile();
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, profile));

  extensions::TestExtensionDir dir;
  dir.WriteManifest(R"({
    "name": "Vault",
    "version": "1",
    "manifest_version": 3,
    "action": {"default_popup": "popup.html"}
  })");
  dir.WriteFile(FILE_PATH_LITERAL("verify.html"),
                "<!doctype html><style>html,body{margin:0;overflow:hidden}"
                "input{width:240px;height:120px;box-sizing:border-box;display:block}"
                "</style><input id=code>");
  dir.WriteFile(FILE_PATH_LITERAL("popup.html"),
                "<!doctype html><style>html,body{margin:0;overflow:hidden}"
                "body{width:240px;height:120px}</style><p>vault</p>");
  scoped_refptr<const extensions::Extension> extension =
      extensions::ChromeTestExtensionLoader(profile).LoadExtension(
          dir.UnpackedPath());
  ASSERT_TRUE(extension);
  NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const std::string click = base::StrCat(
      {R"({"type":"extension_action_clicked","id":")", extension->id(),
       R"("})"});

  // The click shows the page, at its own size, above the chrome, inside the
  // window.
  view->OnGpuiEvent(click);
  content::WebContents* page = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    page = ExtensionViewPage(profile, extension->id());
    return page && FrameAboveTheChrome(page, window).size() ==
                       gfx::Size(240, 120);
  }));
  const gfx::Rect shown = FrameAboveTheChrome(page, window);
  EXPECT_TRUE(gfx::Rect(gfx::Size(NSWidth(window.contentView.bounds),
                                  NSHeight(window.contentView.bounds)))
                  .Contains(shown))
      << shown.ToString();
  // The popup's native attach re-sorted the content view (SubviewSorter):
  // every sandwich rank is in its slot, back to front.
  const SandwichIndexes order = SandwichOrder(window.contentView);
  ASSERT_GE(order.underlay, 0);
  ASSERT_GE(order.compositor, 0);
  ASSERT_GE(order.overlay, 0);
  ASSERT_GE(order.above_overlay, 0);
  if (order.backdrop >= 0) {
    EXPECT_LT(order.backdrop, order.underlay);
  }
  EXPECT_LT(order.underlay, order.compositor);
  EXPECT_LT(order.compositor, order.overlay);
  EXPECT_LT(order.overlay, order.above_overlay);

  // A second screen can be the same size. Navigate without a pointer exit,
  // then release a keyboard claim just as a transient chrome menu does.
  content::TestNavigationObserver navigated(page);
  content::ExecuteScriptAsync(page, "location.href = 'verify.html'");
  navigated.Wait();
  ASSERT_TRUE(navigated.last_navigation_succeeded());
  ASSERT_TRUE(content::WaitForLoadStop(page));
  view->OnGpuiEvent(R"({"type":"keyboard_claim_changed","claimed":false})");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return window.firstResponder == page->GetContentNativeView().GetNativeNSView();
  }));
  // The load event can precede the first frame. A user sees the input
  // after paint holding ends. Send the first press then, without a move.
  base::test::TestFuture<bool> painted;
  page->GetPrimaryMainFrame()->InsertVisualStateCallback(painted.GetCallback());
  ASSERT_TRUE(painted.Get());
  ASSERT_TRUE(content::ExecJs(page, R"(
    window.seen = [];
    for (const type of ['mousedown', 'mouseup', 'click', 'keydown']) {
      document.addEventListener(type, e => seen.push([type, e.target.id, e.clientX, e.clientY]));
    }
  )"));
  NSView* renderer = page->GetContentNativeView().GetNativeNSView();
  NSPoint point = [renderer convertPoint:NSMakePoint(100, 60) toView:nil];
  NSView* hit = [window.contentView hitTest:
      [window.contentView.superview convertPoint:point fromView:nil]];
  ASSERT_TRUE([hit isDescendantOf:renderer]);
  auto* widget = page->GetPrimaryMainFrame()->GetRenderWidgetHost();
  for (NSEventType type : {NSEventTypeLeftMouseDown, NSEventTypeLeftMouseUp}) {
    [NSApp sendEvent:[NSEvent
        mouseEventWithType:type
                  location:point
             modifierFlags:0
                 timestamp:NSProcessInfo.processInfo.systemUptime
              windowNumber:window.windowNumber
                   context:nil
               eventNumber:1
                clickCount:1
                  pressure:1]];
  }
  content::RunUntilInputProcessed(widget);
  EXPECT_EQ("mousedown,mouseup,click", content::EvalJs(page,
      "seen.map(event => event[0]).join(',')"));
  EXPECT_EQ(true, content::EvalJs(page, "document.activeElement.id === 'code'"))
      << content::EvalJs(page, "JSON.stringify([document.hasFocus(), innerWidth, innerHeight, seen])")
      << " key window " << window.isKeyWindow;
  [window sendEvent:[NSEvent keyEventWithType:NSEventTypeKeyDown
                                     location:point
                                modifierFlags:0
                                    timestamp:NSProcessInfo.processInfo.systemUptime
                                 windowNumber:window.windowNumber
                                      context:nil
                                   characters:@"7"
                  charactersIgnoringModifiers:@"7"
                                    isARepeat:NO
                                      keyCode:26]];
  content::RunUntilInputProcessed(widget);
  EXPECT_EQ("7", content::EvalJs(page, "document.querySelector('input').value"))
      << content::EvalJs(page, "JSON.stringify(seen)");
  // A same-document route change gets no new WebContents or placement.
  [window makeFirstResponder:nil];
  ASSERT_TRUE(content::ExecJs(page, "location.hash = 'next'"));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return window.firstResponder == page->GetContentNativeView().GetNativeNSView();
  }));

  // The page closes itself.
  {
    content::WebContentsDestroyedWatcher closed(page);
    content::ExecuteScriptAsync(page, "window.close()");
    closed.Wait();
  }
  EXPECT_EQ(ExtensionViewPage(profile, extension->id()), nullptr);

  // Opened again, GPUI's dismissal (a click outside it) closes it.
  view->OnGpuiEvent(click);
  ASSERT_TRUE(base::test::RunUntil([&] {
    page = ExtensionViewPage(profile, extension->id());
    return page && !FrameAboveTheChrome(page, window).IsEmpty();
  }));
  {
    content::WebContentsDestroyedWatcher closed(page);
    view->OnGpuiEvent(R"({"type":"extension_popup_dismissed"})");
    closed.Wait();
  }
  for (NSView* subview in window.contentView.subviews) {
    EXPECT_FALSE([subview
        respondsToSelector:NSSelectorFromString(@"tangentAboveOverlay")]);
  }

  // A second Space has its own strip. No selection event on the original
  // strip can dismiss this popup.
  view->OnGpuiEvent(click);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return ExtensionViewPage(profile, extension->id()) != nullptr;
  }));
  auto* service = TangentWorkspaceService::GetInstance();
  auto* original = service->DisplayedContents(view->viewport_id());
  ASSERT_TRUE(original);
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, profile));
  EXPECT_NE(service->DisplayedContents(view->viewport_id()), original);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return !ExtensionViewPage(profile, extension->id());
  }));
}

class TangentPasswordSaveTest : public TangentOwnedSurfacesTest {
 protected:
  // Submits Chromium's test login form, then waits for the save prompt the
  // password manager raises for it, through the production seam.
  PasswordSaveFacts SubmitALogin() {
    EXPECT_TRUE(ui_test_utils::NavigateToURL(
        browser(),
        embedded_test_server()->GetURL("/password/password_form.html")));
    SurfaceWaiter waiter(contents());
    content::TestNavigationObserver submitted(contents());
    EXPECT_TRUE(content::ExecJs(
        contents(),
        "document.getElementById('username_field').value = 'ada';"
        "document.getElementById('password_field').value = 'hunter22';"
        "document.getElementById('input_submit_button').click();"));
    submitted.Wait();
    const std::vector<Surface> live = waiter.Wait();
    EXPECT_EQ(live.size(), 1u);
    const auto* facts = live.empty()
                            ? nullptr
                            : std::get_if<PasswordSaveFacts>(&live[0].facts);
    EXPECT_NE(facts, nullptr);
    return facts ? *facts : PasswordSaveFacts();
  }

  password_manager::ui::State PasswordState() {
    return ManagePasswordsUIController::FromWebContents(contents())->GetState();
  }

  bool Answer(SurfaceAnswer answer) {
    const std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(contents());
    return live.size() == 1u &&
           TangentTabSurfaces::Dispatch(contents(), live[0].id, answer);
  }
};

IN_PROC_BROWSER_TEST_F(TangentPasswordSaveTest,
                       SavingALoginIsASurfaceAndSavesIt) {
  const PasswordSaveFacts facts = SubmitALogin();
  // Shown as a card, and no stock bubble exists beside it.
  EXPECT_EQ(PasswordBubbleViewBase::manage_password_bubble(), nullptr);
  EXPECT_EQ(PasswordState(), password_manager::ui::PENDING_PASSWORD_STATE);
  EXPECT_FALSE(facts.title.empty());
  EXPECT_EQ(facts.username, "ada");
  ASSERT_FALSE(facts.actions.empty());
  EXPECT_TRUE(facts.actions[0].prominent);

  // The primary button is Chromium's save.
  ASSERT_TRUE(Answer({SurfaceAction::kChoose, {facts.actions[0].key}}));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
  ASSERT_TRUE(base::test::RunUntil([&] {
    return PasswordState() == password_manager::ui::MANAGE_STATE;
  }));

}

IN_PROC_BROWSER_TEST_F(TangentPasswordSaveTest,
                       DismissingKeepsThePasswordPending) {
  SubmitALogin();
  EXPECT_EQ(PasswordBubbleViewBase::manage_password_bubble(), nullptr);
  ASSERT_TRUE(Answer(SurfaceAction::kDismiss));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
  base::RunLoop().RunUntilIdle();
  // As closing the stock bubble does: nothing is saved or blocked.
  EXPECT_EQ(PasswordState(), password_manager::ui::PENDING_PASSWORD_STATE);
}

// Records how an uninstall confirmation closed.
class UninstallDialogResult
    : public extensions::ExtensionUninstallDialog::Delegate {
 public:
  void OnExtensionUninstallDialogClosed(bool did_start_uninstall,
                                        const std::u16string& error) override {
    closed_.SetValue(did_start_uninstall);
  }
  bool Wait() { return closed_.Get(); }

 private:
  base::test::TestFuture<bool> closed_;
};

class TangentWindowConfirmTest : public TangentOwnedSurfacesTest {
 protected:
  void SetUpOnMainThread() override {
    TangentOwnedSurfacesTest::SetUpOnMainThread();
    // The window gets its GPUI chrome, which presents the sheet, as a
    // viewport does.
    auto* view = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(browser()));
    ASSERT_NE(view, nullptr);
    view->InitializeWorkspaceViewportForTesting();
    ASSERT_TRUE(view->has_gpui_bridge());
  }

  scoped_refptr<const extensions::Extension> LoadExtension() {
    dir_.WriteManifest(R"({
      "name": "Tangent Test Extension",
      "version": "1",
      "manifest_version": 3,
      "background": {"service_worker": "worker.js"}
    })");
    dir_.WriteFile(FILE_PATH_LITERAL("worker.js"), "");
    return extensions::ChromeTestExtensionLoader(browser()->GetProfile())
        .LoadExtension(dir_.UnpackedPath());
  }

  gfx::NativeWindow Window() {
    return BrowserView::GetBrowserViewForBrowser(browser())->GetNativeWindow();
  }

  bool Installed(const extensions::ExtensionId& id) {
    return extensions::ExtensionRegistry::Get(browser()->GetProfile())
        ->GetInstalledExtension(id);
  }

  // The confirmation the extension menu's Remove asks (TangentBrowserView's
  // kExtensionMenuRemove: Create with the window, then ConfirmUninstall).
  std::unique_ptr<extensions::ExtensionUninstallDialog> AskToRemove(
      const extensions::Extension* extension,
      UninstallDialogResult* result) {
    auto dialog = extensions::ExtensionUninstallDialog::Create(
        browser()->GetProfile(), Window(), result);
    dialog->ConfirmUninstall(extension,
                             extensions::UNINSTALL_REASON_USER_INITIATED,
                             extensions::UNINSTALL_SOURCE_TOOLBAR_CONTEXT_MENU);
    return dialog;
  }

 private:
  extensions::TestExtensionDir dir_;
};

// Remove from the extension menu asks in a native sheet on the window that
// asked (an NSAlert, docs/surfaces.md), never Chromium's Views dialog, which
// strict surfaces would fail on. Remove uninstalls.
IN_PROC_BROWSER_TEST_F(TangentWindowConfirmTest,
                       RemoveAsksInASheetAndRemoveUninstalls) {
  scoped_refptr<const extensions::Extension> extension = LoadExtension();
  ASSERT_TRUE(extension);
  UninstallDialogResult result;
  auto dialog = AskToRemove(extension.get(), &result);
  ASSERT_TRUE(base::test::RunUntil([] { return sheet_test::SheetText().has_value(); }));
  EXPECT_TRUE(sheet_test::HasSheet(Window()));
  EXPECT_NE(sheet_test::SheetText()->find(
                "Remove \u201cTangent Test Extension\u201d?"),
            std::string::npos)
      << *sheet_test::SheetText();
  ASSERT_TRUE(sheet_test::PressSheetButton("Remove"));
  EXPECT_TRUE(result.Wait());
  EXPECT_FALSE(Installed(extension->id()));
  EXPECT_FALSE(sheet_test::SheetText());
}

// Cancel keeps the extension and reports the uninstall as not started.
IN_PROC_BROWSER_TEST_F(TangentWindowConfirmTest, CancelKeepsTheExtension) {
  scoped_refptr<const extensions::Extension> extension = LoadExtension();
  ASSERT_TRUE(extension);
  UninstallDialogResult result;
  auto dialog = AskToRemove(extension.get(), &result);
  ASSERT_TRUE(base::test::RunUntil([] { return sheet_test::SheetText().has_value(); }));
  ASSERT_TRUE(sheet_test::PressSheetButton("Cancel"));
  EXPECT_FALSE(result.Wait());
  EXPECT_TRUE(Installed(extension->id()));
}

// An owner that drops the dialog before an answer takes the sheet down, and
// nothing is uninstalled.
IN_PROC_BROWSER_TEST_F(TangentWindowConfirmTest,
                       DroppingTheDialogWithdrawsTheSheet) {
  scoped_refptr<const extensions::Extension> extension = LoadExtension();
  ASSERT_TRUE(extension);
  UninstallDialogResult result;
  auto dialog = AskToRemove(extension.get(), &result);
  ASSERT_TRUE(base::test::RunUntil([] { return sheet_test::SheetText().has_value(); }));
  dialog.reset();
  EXPECT_TRUE(base::test::RunUntil([] { return !sheet_test::SheetText(); }));
  EXPECT_TRUE(Installed(extension->id()));
}

// Right-clicking an extension inside the site menu opens its native context
// menu without closing the site menu: Pin/Unpin updates in place, while Remove
// ends the site controls session as the native uninstall sheet opens.
IN_PROC_BROWSER_TEST_F(TangentWindowConfirmTest,
                       ExtensionContextMenuKeepsSiteControlsOnPinAndEndsOnRemove) {
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_TRUE(view);
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, browser()->GetProfile()));
  scoped_refptr<const extensions::Extension> extension = LoadExtension();
  ASSERT_TRUE(extension);

  view->OnGpuiEvent(R"({"type":"transient_ui_opened"})");
  view->OnGpuiEvent(R"({"type":"site_controls_opened","generation":1})");
  ASSERT_TRUE(view->has_site_controls_for_testing());

  TangentContextMenus menus(*view);
  bool tracked = false;
  menus.SetMenuTrackingForTesting(base::BindLambdaForTesting([&] {
    tracked = true;
    EXPECT_TRUE(view->has_site_controls_for_testing());
  }));
  menus.ShowExtensionContextMenu(extension->id());
  ASSERT_TRUE(tracked);
  EXPECT_TRUE(view->has_site_controls_for_testing());

  auto* toolbar_model = ToolbarActionsModel::Get(browser()->GetProfile());
  ASSERT_TRUE(toolbar_model);
  const bool was_pinned = toolbar_model->IsActionPinned(extension->id());
  menus.ExecuteCommand(browser_view_internal::kExtensionMenuTogglePin, 0);
  EXPECT_NE(toolbar_model->IsActionPinned(extension->id()), was_pinned);
  EXPECT_TRUE(view->has_site_controls_for_testing());

  menus.ExecuteCommand(browser_view_internal::kExtensionMenuRemove, 0);
  EXPECT_FALSE(view->has_site_controls_for_testing());
  ASSERT_TRUE(
      base::test::RunUntil([] { return sheet_test::SheetText().has_value(); }));
  EXPECT_TRUE(sheet_test::HasSheet(Window()));
  ASSERT_TRUE(sheet_test::PressSheetButton("Cancel"));
  ASSERT_TRUE(base::test::RunUntil([] { return !sheet_test::SheetText(); }));
  EXPECT_TRUE(Installed(extension->id()));

  auto menu = menus.BuildExtensionMenu(extension->id());
  ASSERT_TRUE(menu);
  const auto remove =
      menu->GetIndexOfCommandId(browser_view_internal::kExtensionMenuRemove);
  ASSERT_TRUE(remove);
  menu->ActivatedAt(*remove);
  ASSERT_TRUE(
      base::test::RunUntil([] { return sheet_test::SheetText().has_value(); }));
  ASSERT_TRUE(sheet_test::PressSheetButton("Remove"));
  EXPECT_TRUE(base::test::RunUntil([&] { return !Installed(extension->id()); }));
  EXPECT_FALSE(menus.BuildExtensionMenu(extension->id()));
}

// chrome.management.uninstallSelf({showConfirmDialog: true}) asks through
// the same sheet; Remove uninstalls the extension that asked.
IN_PROC_BROWSER_TEST_F(TangentWindowConfirmTest,
                       UninstallSelfAsksInASheet) {
  scoped_refptr<const extensions::Extension> extension = LoadExtension();
  ASSERT_TRUE(extension);
  // The API asks only with a user gesture; a click in the extension's UI
  // would carry one.
  ExtensionFunction::ScopedUserGestureForTests gesture;
  extensions::BackgroundScriptExecutor::ExecuteScriptAsync(
      browser()->GetProfile(), extension->id(),
      "chrome.management.uninstallSelf({showConfirmDialog: true});");
  ASSERT_TRUE(base::test::RunUntil([] { return sheet_test::SheetText().has_value(); }));
  EXPECT_NE(sheet_test::SheetText()->find("Tangent Test Extension"),
            std::string::npos)
      << *sheet_test::SheetText();
  ASSERT_TRUE(sheet_test::PressSheetButton("Remove"));
  EXPECT_TRUE(
      base::test::RunUntil([&] { return !Installed(extension->id()); }));
}

// An extension that runs on click, whose scripts were blocked until the page
// reloads, asks to reload in a native sheet (the extension button's click,
// ExtensionActionRunner), never Chromium's Views dialog. Reload reloads.
IN_PROC_BROWSER_TEST_F(TangentWindowConfirmTest,
                       ReloadingForAnExtensionAsksInASheet) {
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  // Only the window that shows the page may ask about it.
  ASSERT_NO_FATAL_FAILURE(ShowExtensionTestPage(view, browser()->GetProfile()));
  content::WebContents* page =
      TangentWorkspaceService::GetInstance()->DisplayedContents(
          view->viewport_id());
  ASSERT_TRUE(page);
  scoped_refptr<const extensions::Extension> extension = LoadExtension();
  ASSERT_TRUE(extension);
  extensions::ReloadPageDialogController controller(page,
                                                    browser()->GetProfile());
  content::TestNavigationObserver reloaded(page);
  controller.TriggerShow({extension.get()});
  ASSERT_TRUE(base::test::RunUntil([] { return sheet_test::SheetText().has_value(); }));
  EXPECT_NE(sheet_test::SheetText()->find("Tangent Test Extension"),
            std::string::npos)
      << *sheet_test::SheetText();
  ASSERT_TRUE(sheet_test::PressSheetButton("Reload"));
  reloaded.Wait();
}

// Closing the last Incognito window while downloads run asks in a native
// sheet (UnloadController asks the window), never Chromium's Views dialog.
// Keep Downloading keeps the window; Close Window closes it.
IN_PROC_BROWSER_TEST_F(TangentWindowConfirmTest,
                       ClosingWithDownloadsAsksInASheet) {
  for (const bool close : {false, true}) {
    base::test::TestFuture<bool> answer;
    BrowserView::GetBrowserViewForBrowser(browser())
        ->ConfirmBrowserCloseWithPendingDownloads(
            2, DownloadCloseType::kLastWindowInIncognitoProfile,
            answer.GetCallback());
    ASSERT_TRUE(base::test::RunUntil([] { return sheet_test::SheetText().has_value(); }));
    EXPECT_NE(sheet_test::SheetText()->find("2 downloads"), std::string::npos)
        << *sheet_test::SheetText();
    ASSERT_TRUE(sheet_test::PressSheetButton(close ? "Close Window"
                                                   : "Keep Downloading"));
    EXPECT_EQ(answer.Get(), close);
    ASSERT_TRUE(base::test::RunUntil([] { return !sheet_test::SheetText(); }));
  }
}

// A location-bar bubble constructed with the tab it is raised for, as most
// stock ones are; nobody in Tangent owns or tolerates it.
class TabNamingTestBubble : public LocationBarBubbleDelegateView {
  METADATA_HEADER(TabNamingTestBubble, LocationBarBubbleDelegateView)

 public:
  TabNamingTestBubble(views::View* anchor, content::WebContents* contents)
      : LocationBarBubbleDelegateView(anchor, contents) {
    SetButtons(static_cast<int>(ui::mojom::DialogButton::kNone));
  }
};
BEGIN_METADATA(TabNamingTestBubble)
END_METADATA

// A views class nobody in Tangent owns or tolerates.
class UnownedTestSurfaceView : public views::View {
  METADATA_HEADER(UnownedTestSurfaceView, views::View)
};
BEGIN_METADATA(UnownedTestSurfaceView)
END_METADATA

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       BrowserWindowsRespectDisplayMode) {
  auto* view = BrowserView::GetBrowserViewForBrowser(browser());
  NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(window.visible);
  EXPECT_EQ(NSApp.activationPolicy, NSApplicationActivationPolicyProhibited);
  const char* display = getenv("SECANT_OFFSCREEN_DISPLAY");
  if (!display) {
    return;  // Desktop placement belongs to Chromium and the window manager.
  }
  NSScreen* screen = window.screen;
  ASSERT_TRUE(screen);
  EXPECT_EQ([screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue],
            static_cast<unsigned>([@(display) intValue]));
  EXPECT_TRUE(NSContainsRect(screen.frame, window.frame));

  // A native panel bypasses Chromium's browser placement switches.
  NSPanel* panel = [[NSPanel alloc]
      initWithContentRect:NSMakeRect(0, 0, 160, 120)
                styleMask:NSWindowStyleMaskNonactivatingPanel
                  backing:NSBackingStoreBuffered
                    defer:NO];
  panel.releasedWhenClosed = NO;
  panel.alphaValue = 0;
  [panel orderFront:nil];
  EXPECT_TRUE(panel.visible);
  EXPECT_TRUE(NSContainsRect(screen.frame, panel.frame));
  [panel close];
}

// The audit is a gate only if browser tests run strict; the base turns it on
// for every Tangent browser test, and this fails if that ever stops.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       EveryBrowserTestRunsWithStrictSurfaces) {
  EXPECT_TRUE(base::CommandLine::ForCurrentProcess()->HasSwitch(
      switches::kTangentStrictSurfaces));
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       AuditReportsAWidgetNobodyOwns) {
  surfaces::SurfaceAudit::EnsureStarted();
  const std::string name = "UnownedTestSurfaceView";
  // Raised on purpose: without this, the strict audit fails the test.
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(name);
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
  EXPECT_EQ(
      surfaces::SurfaceAudit::Classify(widget.get(), "PageInfoBubbleView"),
      surfaces::SurfaceDisposition::kTolerated);
  // Find in page is owned (TangentFindBar): a stock find bar is a bug.
  EXPECT_EQ(surfaces::SurfaceAudit::Classify(widget.get(), "FindBarView"),
            surfaces::SurfaceDisposition::kUnowned);
  // So is the password save / update prompt (tangent_password_save.cc).
  EXPECT_EQ(
      surfaces::SurfaceAudit::Classify(widget.get(), "PasswordSaveUpdateView"),
      surfaces::SurfaceDisposition::kUnowned);
  widget->CloseNow();
}

// A dialog is judged when it is built: its show can wait on its parent or
// anchor past the end of a test (Chromium's uninstall bubble waited for an
// extensions container Tangent never shows), and strict must still fail it.
// Showing it later does not count it again.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       AuditJudgesADialogWhenItIsBuilt) {
  surfaces::SurfaceAudit::EnsureStarted();
  const std::string name = "UnownedTestSurfaceView";
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(name);
  const auto& counts = surfaces::SurfaceAudit::UnownedCountsForTesting();
  const int before = counts.contains(name) ? counts.at(name) : 0;

  auto delegate = std::make_unique<views::DialogDelegate>();
  delegate->SetContentsView(std::make_unique<UnownedTestSurfaceView>());
  views::Widget::InitParams params(
      views::Widget::InitParams::CLIENT_OWNS_WIDGET,
      views::Widget::InitParams::TYPE_WINDOW_FRAMELESS);
  params.delegate = delegate.get();
  params.bounds = gfx::Rect(0, 0, 40, 40);
  auto widget = std::make_unique<views::Widget>();
  widget->Init(std::move(params));
  EXPECT_EQ(surfaces::SurfaceAudit::UnownedCountsForTesting().at(name),
            before + 1);

  widget->ShowInactive();
  EXPECT_EQ(surfaces::SurfaceAudit::UnownedCountsForTesting().at(name),
            before + 1);
  widget->CloseNow();
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       AuditDetectsDialogReparentedAfterCreation) {
  surfaces::SurfaceAudit::EnsureStarted();
  Browser* host = HiddenSpaceHost();
  ASSERT_TRUE(host);
  auto* hidden = BrowserView::GetBrowserViewForBrowser(host)->GetWidget();
  const std::string name = "UnownedTestSurfaceView";
  const std::string hidden_name = "hidden-host:" + name;
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(name);
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting stranded(hidden_name);
  const auto& counts = surfaces::SurfaceAudit::UnownedCountsForTesting();
  const int built = counts.contains(name) ? counts.at(name) : 0;
  const int before = counts.contains(hidden_name) ? counts.at(hidden_name) : 0;
  auto delegate = std::make_unique<views::DialogDelegate>();
  delegate->SetContentsView(std::make_unique<UnownedTestSurfaceView>());
  views::Widget::InitParams params(
      views::Widget::InitParams::CLIENT_OWNS_WIDGET,
      views::Widget::InitParams::TYPE_WINDOW_FRAMELESS);
  params.delegate = delegate.get();
  params.parent = BrowserView::GetBrowserViewForBrowser(browser())
                      ->GetWidget()->GetNativeView();
  params.bounds = gfx::Rect(0, 0, 40, 40);
  auto widget = std::make_unique<views::Widget>();
  widget->Init(std::move(params));
  ASSERT_TRUE(counts.contains(name));
  ASSERT_EQ(counts.at(name), built + 1);
  ASSERT_NE(widget->parent(), hidden);
  views::Widget::ReparentNativeView(widget->GetNativeView(),
                                    hidden->GetNativeView());
  ASSERT_EQ(widget->parent(), hidden);
  widget->ShowInactive();
  widget->ShowInactive();
  ASSERT_TRUE(counts.contains(hidden_name));
  EXPECT_EQ(counts.at(hidden_name), before + 1);
  widget->CloseNow();
}

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       AuditCountsAStockWidgetOnAHiddenHostAsUnowned) {
  Browser* host = HiddenSpaceHost();
  ASSERT_TRUE(host);
  views::Widget* host_frame =
      BrowserView::GetBrowserViewForBrowser(host)->GetWidget();
  // The hidden host's own frame is still a frame.
  EXPECT_EQ(surfaces::SurfaceAudit::Classify(host_frame, "BrowserView"),
            surfaces::SurfaceDisposition::kFrame);

  auto delegate = std::make_unique<views::WidgetDelegate>();
  delegate->SetContentsView(std::make_unique<UnownedTestSurfaceView>());
  views::Widget::InitParams params(
      views::Widget::InitParams::CLIENT_OWNS_WIDGET,
      views::Widget::InitParams::TYPE_WINDOW_FRAMELESS);
  params.delegate = delegate.get();
  params.parent = host_frame->GetNativeView();
  params.bounds = gfx::Rect(0, 0, 40, 40);
  auto widget = std::make_unique<views::Widget>();
  widget->Init(std::move(params));

  // A stock surface is tolerated because it shows; anchored in a window
  // nobody sees, it is unowned like any other.
  EXPECT_EQ(
      surfaces::SurfaceAudit::Classify(widget.get(), "PageInfoBubbleView"),
      surfaces::SurfaceDisposition::kUnowned);
  widget->CloseNow();
}

// Unowned surfaces show through. Chromium resolves a tab's window through its
// Browser, a hidden space host here; a stock bubble and a stock infobar raised
// for that tab must still show, usable, on the viewport window presenting it,
// and the audit must still report both.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       UnownedSurfacesShowOnThePresentingViewport) {
  surfaces::SurfaceAudit::EnsureStarted();
  TangentBrowserView* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(browser()));
  ASSERT_NE(view, nullptr);
  view->InitializeWorkspaceViewportForTesting();
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const std::string profile_key = ProfileRuntimeKey(browser()->GetProfile());
  service->EnsureCatalogInitialized(profile_key);
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::Status> created;
  service->CreateDetachedSpace(space_id, profile_key, "Stock",
                               "phosphor:planet", created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::Status::kOk);
  base::test::TestFuture<std::optional<workspace::TabTarget>> opened;
  service->OpenTabInSpace(space_id, GURL("data:text/html,<p>page</p>"),
                          opened.GetCallback());
  const std::optional<workspace::TabTarget> tab = opened.Get();
  ASSERT_TRUE(tab);
  base::test::TestFuture<workspace::SelectionOutcome> space_selected;
  service->SelectSpace(view->viewport_id(), space_id,
                       space_selected.GetCallback());
  ASSERT_EQ(space_selected.Get(), workspace::SelectionOutcome::kCommitted);
  base::test::TestFuture<workspace::TabSelectionOutcome> tab_selected;
  service->SelectTab(view->viewport_id(), *tab, tab_selected.GetCallback());
  ASSERT_EQ(tab_selected.Get(), workspace::TabSelectionOutcome::kSelected);
  const TangentWorkspaceService::ResolvedTabTarget resolved =
      service->Resolve(*tab);
  ASSERT_TRUE(resolved);
  content::WebContents* const page = resolved.contents;
  Browser* const host = resolved.host;
  ASSERT_TRUE(IsInternalBrowser(host));
  ASSERT_EQ(host->tab_strip_model()->GetActiveWebContents(), page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  TransplantController* const transplant = view->transplant_controller();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return transplant->StockAnchorFor(page) != nullptr; }))
      << "the viewport's pane must present the page";
  views::Widget* const viewport_widget = view->GetWidget();
  views::Widget* const host_widget =
      BrowserView::GetBrowserViewForBrowser(host)->GetWidget();
  ASSERT_NE(viewport_widget, host_widget);
  const auto& counts = surfaces::SurfaceAudit::UnownedCountsForTesting();
  const auto count_of = [&](const std::string& name) {
    return counts.contains(name) ? counts.at(name) : 0;
  };

  // A stock bubble, raised through Chromium's own controller: it resolves
  // its anchor through the tab's Browser, the hidden host's toolbar.
  const std::string bubble_name = "QRCodeGeneratorBubble";
  ASSERT_TRUE(surfaces::SurfaceAudit::IsKnownUnownedForTesting(bubble_name));
  const int bubble_before = count_of(bubble_name);
  auto* qr = qrcode_generator::QRCodeGeneratorBubbleController::Get(page);
  qr->ShowBubble(embedded_test_server()->GetURL("/empty.html"));
  ASSERT_TRUE(qr->IsBubbleShown());
  ASSERT_NE(qr->qrcode_generator_bubble_view(), nullptr);
  views::Widget* const bubble =
      static_cast<qrcode_generator::QRCodeGeneratorBubble*>(
          qr->qrcode_generator_bubble_view())
          ->GetWidget();
  ASSERT_NE(bubble, nullptr);
  EXPECT_TRUE(bubble->IsVisible()) << "the stock bubble must show";
  EXPECT_FALSE(bubble->GetWindowBoundsInScreen().IsEmpty())
      << "the stock bubble must not be zero-sized";
  EXPECT_EQ(bubble->parent(), viewport_widget)
      << "the stock bubble must be parented to the presenting viewport";
  EXPECT_TRUE(viewport_widget->GetWindowBoundsInScreen().Contains(
      bubble->GetWindowBoundsInScreen().origin()))
      << "the stock bubble hangs inside the presenting window";
  EXPECT_EQ(count_of(bubble_name), bubble_before + 1)
      << "the audit must still report the stock bubble";
  EXPECT_EQ(count_of("hidden-host:" + bubble_name), 0);
  qr->HideBubble();

  // A tab-modal dialog through Chromium's TabDialogManager (autofill
  // payments, FedCM and credential leak take this path): parented to the
  // viewport presenting the tab and placed over the pane showing it, never
  // by the hidden host's geometry.
  tabs::TabInterface* const page_tab = tabs::TabInterface::GetFromContents(page);
  const auto show_tab_modal = [&]() -> std::unique_ptr<views::Widget> {
    ui::DialogModel::Builder dialog_builder;
    dialog_builder.SetInternalName("TangentTabModalProbe");
    dialog_builder.AddParagraph(ui::DialogModelLabel(u"Probe"));
    auto model_host = views::BubbleDialogModelHost::CreateModal(
        dialog_builder.Build(), ui::mojom::ModalType::kChild);
    model_host->SetOwnershipOfNewWidget(
        views::Widget::InitParams::CLIENT_OWNS_WIDGET);
    // Judged when built, so expected only until then.
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected_dialog(
        std::string(model_host->GetContentsView()->GetClassName()));
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected_parked(
        "hidden-host:" + std::string(model_host->GetContentsView()->GetClassName()));
    return tabs::TabDialogManager::From(page_tab)->CreateAndShowDialog(
        model_host.release(), std::make_unique<tabs::TabDialogManager::Params>());
  };
  {
    std::unique_ptr<views::Widget> dialog = show_tab_modal();
    ASSERT_NE(dialog, nullptr);
    EXPECT_EQ(dialog->parent(), viewport_widget)
        << "the tab-modal dialog is parented to the presenting viewport";
    EXPECT_TRUE(base::test::RunUntil([&] { return dialog->IsVisible(); }))
        << "the tab-modal dialog must show";
    const gfx::Rect pane_page = transplant->pane_host_view(0)->GetBoundsInScreen();
    const gfx::Rect dialog_bounds = dialog->GetWindowBoundsInScreen();
    EXPECT_FALSE(dialog_bounds.IsEmpty());
    EXPECT_TRUE(pane_page.Contains(dialog_bounds.CenterPoint()))
        << "the dialog lies over the presenting pane: " << dialog_bounds.ToString()
        << " in " << pane_page.ToString();
    EXPECT_LE(std::abs(dialog_bounds.CenterPoint().x() -
                       pane_page.CenterPoint().x()),
              2)
        << "the dialog is centered over the pane's page";
    EXPECT_GE(dialog_bounds.y(), pane_page.y() - 32)
        << "the dialog hangs from the top of the pane's page";
    dialog->CloseNow();
  }

  // A stock infobar (a kind with its own view, not a GPUI card), raised
  // through Chromium's own factory on the tab's InfoBarManager.
  const std::string infobar_name = base::StrCat(
      {"infobar:",
       base::NumberToString(static_cast<int>(
           infobars::InfoBarDelegate::TAB_SHARING_INFOBAR_DELEGATE))});
  ASSERT_TRUE(surfaces::SurfaceAudit::IsKnownUnownedForTesting(infobar_name));
  const int infobar_before = count_of(infobar_name);
  testing::NiceMock<MockTabSharingUI> sharing_ui;
  infobars::InfoBar* const infobar = TabSharingInfoBarDelegate::Create(
      infobars::ContentInfoBarManager::FromWebContents(page),
      /*old_infobar=*/nullptr, content::GlobalRenderFrameHostId(),
      content::GlobalRenderFrameHostId(), u"Shared tab", u"Capturer", page,
      TabSharingInfoBarDelegate::TabRole::kCapturedTab,
      TabSharingInfoBarDelegate::ButtonState::NOT_SHOWN,
      /*captured_surface_control_active=*/false, &sharing_ui,
      TabSharingInfoBarDelegate::TabShareType::CAPTURE);
  ASSERT_NE(infobar, nullptr);
  auto* const infobar_view = static_cast<InfoBarView*>(infobar);
  views::View* const strip =
      transplant->stock_surfaces(0)->strip();
  EXPECT_EQ(infobar_view->parent(), strip)
      << "the stock infobar must be in the presenting pane's strip";
  EXPECT_EQ(strip->parent(), view);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return infobar_view->IsDrawn() && infobar_view->height() > 0 &&
           strip->height() > 0;
  })) << "the stock infobar must show, non-empty";
  EXPECT_EQ(infobar_view->GetWidget(), viewport_widget)
      << "the stock infobar must show in the presenting viewport's window";
  EXPECT_EQ(count_of(infobar_name), infobar_before + 1)
      << "the audit must still report the stock infobar";
  {
    // The strip is a keyboard pane of the window while it shows a bar, as
    // Chrome's infobar container is (pane cycling, F6 / Cmd+Opt+Down).
    std::vector<views::View*> panes;
    // Through the WidgetDelegate interface FocusManager cycles with.
    static_cast<views::WidgetDelegate*>(view)->GetAccessiblePanes(&panes);
    EXPECT_TRUE(std::ranges::find(panes, strip) != panes.end())
        << "the stock infobar strip is in the pane-focus cycle";
  }
  {
    // The pane's page starts below its strip, and so does a tab-modal
    // dialog raised for its tab: the pane's dialog host, not the window's
    // content rect, which the strip's top shares.
    std::unique_ptr<views::Widget> dialog = show_tab_modal();
    ASSERT_NE(dialog, nullptr);
    EXPECT_TRUE(base::test::RunUntil([&] { return dialog->IsVisible(); }));
    const gfx::Rect strip_in_screen = strip->GetBoundsInScreen();
    EXPECT_GE(dialog->GetWindowBoundsInScreen().y(),
              strip_in_screen.bottom() - 16)
        << "a tab-modal dialog hangs below the pane's stock strip, not over "
           "it: dialog "
        << dialog->GetWindowBoundsInScreen().ToString() << ", strip "
        << strip_in_screen.ToString();
    dialog->CloseNow();
  }
  infobars::ContentInfoBarManager::FromWebContents(page)->RemoveAllInfoBars(
      /*animate=*/false);
  EXPECT_TRUE(base::test::RunUntil([&] { return !strip->GetVisible(); }))
      << "an empty strip gives the page its height back";
  {
    std::vector<views::View*> panes;
    // Through the WidgetDelegate interface FocusManager cycles with.
    static_cast<views::WidgetDelegate*>(view)->GetAccessiblePanes(&panes);
    EXPECT_TRUE(std::ranges::find(panes, strip) == panes.end())
        << "an empty strip is no keyboard stop";
  }

  // Host A stays active while the same native window presents B. Exercise
  // both the real FedCM factory and an unrelated stock tab-modal widget.
  {
    bool projected = false;
    SetSurfacesPushCallbackForTesting(base::BindLambdaForTesting(
        [&](uintptr_t handle, const std::vector<GpuiSurfaceInfo>& rows) {
          if (handle == view->gpui_handle()) {
            projected = std::ranges::any_of(rows, [](const auto& row) {
              return row.kind == GpuiSurfaceKind::kFedCm;
            });
          }
        }));
    base::ScopedClosureRunner clear_hook(base::BindOnce(
        [] { SetSurfacesPushCallbackForTesting({}); }));
    auto controller = std::make_unique<IdentityDialogController>(page);
    ASSERT_TRUE(controller->ShowLoadingDialog(
        content::RelyingPartyData(u"rp.test", u""), "idp.test",
        blink::mojom::RpContext::kSignIn, blink::mojom::RpMode::kActive,
        base::DoNothing()));
    ASSERT_TRUE(base::test::RunUntil([&] { return projected; }));
    auto dialog = show_tab_modal();
    ASSERT_TRUE(dialog && dialog->IsVisible());

    const auto other_space = base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::test::TestFuture<workspace::Status> made;
    service->CreateDetachedSpace(other_space, profile_key, "Other",
                                 "phosphor:planet", made.GetCallback());
    ASSERT_EQ(made.Get(), workspace::Status::kOk);
    base::test::TestFuture<std::optional<workspace::TabTarget>> other;
    service->OpenTabInSpace(other_space, GURL("data:text/html,other"),
                            other.GetCallback());
    ASSERT_TRUE(other.Get());
    base::test::TestFuture<workspace::SelectionOutcome> switched;
    service->SelectSpace(view->viewport_id(), other_space, switched.GetCallback());
    ASSERT_EQ(switched.Get(), workspace::SelectionOutcome::kCommitted);
    base::test::TestFuture<workspace::TabSelectionOutcome> chosen;
    service->SelectTab(view->viewport_id(), *other.Get(), chosen.GetCallback());
    ASSERT_EQ(chosen.Get(), workspace::TabSelectionOutcome::kSelected);
    auto* sibling = service->Resolve(*other.Get()).contents.get();
    ASSERT_TRUE(sibling && sibling != page);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return transplant->StockAnchorFor(sibling) != nullptr; }));
    EXPECT_EQ(host->tab_strip_model()->GetActiveWebContents(), page);
    EXPECT_FALSE(projected);
    EXPECT_FALSE(dialog->IsVisible());
    EXPECT_FALSE(tabs::TabDialogManager::From(page_tab)->UpdateDialogVisibility());
    EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(sibling).empty());
    EXPECT_TRUE(std::ranges::any_of(TangentTabSurfaces::SurfacesOf(page),
        [](const auto& row) {
          return std::holds_alternative<surfaces::FedCmFacts>(row.facts);
        }));

    // Simulate a late native show after the manager hid the old widget.
    // Its parent still exists, but no longer presents the requesting tab.
    {
      const std::string violation = base::StrCat(
          {"wrong-viewport:", dialog->widget_delegate()->GetContentsView()->GetClassName()});
      surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(violation);
      const int before = count_of(violation);
      dialog->ShowInactive();
      ASSERT_TRUE(dialog->IsVisible());
      surfaces::SurfaceAudit::CheckPageWidgets();
      EXPECT_GT(count_of(violation), before);
      dialog->Hide();
    }

    // Repeat initial creation while A is still host-active but unattached.
    dialog->CloseNow();
    dialog.reset();
    controller.reset();
    EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(page).empty());
    controller = std::make_unique<IdentityDialogController>(page);
    ASSERT_TRUE(controller->ShowLoadingDialog(
        content::RelyingPartyData(u"rp.test", u""), "idp.test",
        blink::mojom::RpContext::kSignIn, blink::mojom::RpMode::kActive,
        base::DoNothing()));
    dialog = show_tab_modal();
    ASSERT_TRUE(dialog);
    EXPECT_FALSE(dialog->IsVisible());
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(host->tab_strip_model()->GetActiveWebContents(), page);
    EXPECT_FALSE(dialog->IsVisible());
    EXPECT_FALSE(projected);
    EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(sibling).empty());
    EXPECT_TRUE(std::ranges::any_of(TangentTabSurfaces::SurfacesOf(page),
        [](const auto& row) {
          return std::holds_alternative<surfaces::FedCmFacts>(row.facts);
        }));

    base::test::TestFuture<workspace::SelectionOutcome> returned;
    service->SelectSpace(view->viewport_id(), space_id, returned.GetCallback());
    ASSERT_EQ(returned.Get(), workspace::SelectionOutcome::kCommitted);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return projected && dialog->IsVisible(); }));
    EXPECT_EQ(dialog->parent(), viewport_widget);
    dialog->CloseNow();
  }

  // A tab no viewport presents: the bubble stays where Chromium put it
  // (tab-model.md, the owner), and the audit names it hidden-host, a name no
  // allowlist admits: strict fails it unless expected here.
  Browser* const unpresented_host = HiddenSpaceHost();
  ASSERT_TRUE(unpresented_host);
  chrome::AddTabAt(unpresented_host,
                   embedded_test_server()->GetURL("/empty.html"), -1,
                   /*foreground=*/true);
  content::WebContents* const unpresented =
      unpresented_host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(unpresented));
  const std::string hidden_name = "hidden-host:" + bubble_name;
  ASSERT_FALSE(surfaces::SurfaceAudit::IsKnownUnownedForTesting(hidden_name));
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(
      hidden_name);
  const int hidden_before = count_of(hidden_name);
  auto* unpresented_qr =
      qrcode_generator::QRCodeGeneratorBubbleController::Get(unpresented);
  unpresented_qr->ShowBubble(embedded_test_server()->GetURL("/empty.html"));
  ASSERT_NE(unpresented_qr->qrcode_generator_bubble_view(), nullptr);
  views::Widget* const stranded =
      static_cast<qrcode_generator::QRCodeGeneratorBubble*>(
          unpresented_qr->qrcode_generator_bubble_view())
          ->GetWidget();
  EXPECT_EQ(stranded->parent(),
            BrowserView::GetBrowserViewForBrowser(unpresented_host)
                ->GetWidget());
  EXPECT_EQ(count_of(hidden_name), hidden_before + 1)
      << "a surface left on a hidden host is reported as hidden-host";
  unpresented_qr->HideBubble();

  // The bubble's own tab, not its host's active tab (rule 7): a background
  // tab of the SAME presented host is presented nowhere, so a bubble that
  // names it (every LocationBarBubbleDelegateView constructed with its
  // WebContents: translate, page info, cookie controls, save card...) stays
  // on the host and is reported hidden-host. Resolving the host's active
  // tab instead would hang it from the page pane, over the wrong tab. Check both
  // the real QR controller and a minimal tab-naming bubble.
  {
    chrome::AddTabAt(host, embedded_test_server()->GetURL("/empty.html"), -1,
                     /*foreground=*/false);
    content::WebContents* const background =
        host->tab_strip_model()->GetWebContentsAt(
            host->tab_strip_model()->count() - 1);
    ASSERT_NE(background, page);
    ASSERT_EQ(host->tab_strip_model()->GetActiveWebContents(), page)
        << "the presented page stays the host's active tab";
    ASSERT_TRUE(content::WaitForLoadStop(background));
    auto* background_qr =
        qrcode_generator::QRCodeGeneratorBubbleController::Get(background);
    background_qr->ShowBubble(embedded_test_server()->GetURL("/empty.html"));
    ASSERT_NE(background_qr->qrcode_generator_bubble_view(), nullptr);
    EXPECT_EQ(static_cast<qrcode_generator::QRCodeGeneratorBubble*>(
                  background_qr->qrcode_generator_bubble_view())
                  ->GetWidget()->parent(),
              host_widget);
    EXPECT_EQ(count_of(hidden_name), hidden_before + 2);
    background_qr->HideBubble();
    const std::string stranded_name = "hidden-host:TabNamingTestBubble";
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected_stranded(
        stranded_name);
    const int stranded_before = count_of(stranded_name);
    std::unique_ptr<views::Widget> background_bubble(
        views::BubbleDialogDelegateView::CreateBubble(
            std::make_unique<TabNamingTestBubble>(
                BrowserView::GetBrowserViewForBrowser(host), background),
            views::Widget::InitParams::CLIENT_OWNS_WIDGET));
    ASSERT_NE(background_bubble, nullptr);
    EXPECT_EQ(background_bubble->parent(), host_widget)
        << "a bubble for a tab no viewport presents is not moved to the pane "
           "presenting its host's active tab";
    EXPECT_EQ(count_of(stranded_name), stranded_before + 1);
    background_bubble->CloseNow();

    // A plain delegate carries no tab identity. Even a single presenter
    // for this host is insufficient evidence that it owns the request.
    const std::string plain_name = "hidden-host:UnownedTestSurfaceView";
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected_plain(
        plain_name);
    const int plain_before = count_of(plain_name);
    views::BubbleDialogDelegate plain(BrowserView::GetBrowserViewForBrowser(host),
                                      views::BubbleBorder::TOP_LEFT);
    plain.SetContentsView(std::make_unique<UnownedTestSurfaceView>());
    auto plain_widget = views::BubbleDialogDelegate::CreateBubble(&plain);
    ASSERT_TRUE(plain_widget);
    EXPECT_EQ(plain_widget->parent(), host_widget);
    EXPECT_NE(plain_widget->parent(), viewport_widget);
    EXPECT_EQ(count_of(plain_name), plain_before + 1);
    plain_widget->CloseNow();
  }
}

// Records the answers a surface was given.
class RecordingClient : public surfaces::SurfaceClient {
 public:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    actions.push_back(answer.action);
    return true;
  }

  std::vector<SurfaceAction> actions;
};

IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ASurfaceNoWindowCanShowIsReportedAndDismissed) {
  using surfaces::SurfaceAudit;
  using surfaces::SurfaceReach;
  SurfaceAudit::EnsureStarted();

  // A tab of a hidden space host renders once a window shows its space, as
  // a stock prompt waits for its background tab: it is left pending.
  Browser* host = HiddenSpaceHost();
  ASSERT_TRUE(host);
  chrome::AddTabAt(host, GURL(url::kAboutBlankURL), -1, /*foreground=*/true);
  content::WebContents* waiting = host->tab_strip_model()->GetActiveWebContents();
  EXPECT_EQ(SurfaceAudit::ReachOf(waiting, FindFacts()),
            SurfaceReach::kWaiting);
  RecordingClient waiting_client;
  surfaces::ScopedSurface waiting_surface = TangentTabSurfaces::Register(
      waiting, &waiting_client, PermissionPromptFacts());

  // Contents in no tab strip: no window ever projects it.
  std::unique_ptr<content::WebContents> loose = content::WebContents::Create(
      content::WebContents::CreateParams(browser()->GetProfile()));
  EXPECT_EQ(SurfaceAudit::ReachOf(loose.get(), FindFacts()),
            SurfaceReach::kNever);
  const std::string name = "undisplayable:permission";
  SurfaceAudit::ScopedExpectedUnownedForTesting expected(name);
  const auto& counts = SurfaceAudit::UnownedCountsForTesting();
  const int before = counts.contains(name) ? counts.at(name) : 0;
  RecordingClient client;
  surfaces::ScopedSurface surface = TangentTabSurfaces::Register(
      loose.get(), &client, PermissionPromptFacts());
  EXPECT_EQ(SurfaceAudit::UnownedCountsForTesting().at(name), before + 1);
  // Its request ends instead of hanging.
  ASSERT_TRUE(base::test::RunUntil([&] { return !client.actions.empty(); }));
  EXPECT_EQ(client.actions,
            std::vector<SurfaceAction>{SurfaceAction::kDismiss});

  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(waiting_client.actions.empty());
}

// Through Chromium's own entry point: the stock dialog would fail the strict
// audit. Only Cancel is pressed, so no real application can open.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ExternalProtocolAsksInACardOfItsTab) {
  ExternalProtocolHandler::RunExternalProtocolDialog(
      GURL("tangent-test-app://open"), contents(), ui::PAGE_TRANSITION_LINK,
      /*has_user_gesture=*/true, /*is_in_fenced_frame_tree=*/false,
      url::Origin::Create(embedded_test_server()->GetURL("/")),
      content::WeakDocumentPtr(), u"Test App");

  std::vector<Surface> cards = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(cards.size(), 1u);
  const auto& card = std::get<surfaces::InfoBarFacts>(cards.front().facts);
  EXPECT_NE(card.title.find("127.0.0.1"), std::string::npos);
  EXPECT_NE(card.ok_label.find("Test App"), std::string::npos);
  EXPECT_FALSE(card.cancel_label.empty());

  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), cards.front().id,
                                           SurfaceAction::kDeny));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

// Through Chromium's own reload path, on a page a real form POST reached: the
// stock dialog would fail the strict audit.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       ReloadingAPostPageAsksInACardOfItsTab) {
  content::TestNavigationObserver posted(contents());
  ASSERT_TRUE(content::ExecJs(contents(), R"js(
      const form = document.createElement('form');
      form.method = 'POST';
      form.action = '/echoall';
      document.body.appendChild(form);
      form.submit();)js"));
  posted.Wait();
  content::NavigationController& controller = contents()->GetController();
  ASSERT_TRUE(controller.GetLastCommittedEntry()->GetHasPostData());

  // Cancel leaves the page as it is.
  controller.Reload(content::ReloadType::NORMAL, /*check_for_repost=*/true);
  std::vector<Surface> cards = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(cards.size(), 1u);
  const auto& card = std::get<surfaces::InfoBarFacts>(cards.front().facts);
  EXPECT_FALSE(card.title.empty());
  EXPECT_FALSE(card.ok_label.empty());
  EXPECT_FALSE(card.cancel_label.empty());
  EXPECT_EQ(controller.GetPendingEntry(), nullptr);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), cards.front().id,
                                           SurfaceAction::kDeny));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
  EXPECT_EQ(controller.GetPendingEntry(), nullptr);

  // Continue sends the form again.
  controller.Reload(content::ReloadType::NORMAL, /*check_for_repost=*/true);
  cards = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(cards.size(), 1u);
  content::TestNavigationObserver resent(contents());
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), cards.front().id,
                                           SurfaceAction::kAllow));
  resent.Wait();
  EXPECT_TRUE(resent.last_navigation_succeeded());
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

// Through the real TabDialogs seam BrowserWebContentsDelegate calls.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       AHungPageAsksInACardAndGoesWhenItResponds) {
  surfaces::BypassHungRendererForegroundCheckForTesting();
  content::RenderWidgetHost* const widget =
      contents()->GetPrimaryMainFrame()->GetRenderWidgetHost();
  TabDialogs* const dialogs = TabDialogs::FromWebContents(contents());
  int restarts = 0;
  const base::RepeatingClosure restart =
      base::BindLambdaForTesting([&restarts] { ++restarts; });

  dialogs->ShowHungRendererDialog(widget, restart);
  ASSERT_TRUE(dialogs->IsShowingHungRendererDialog());
  std::vector<Surface> cards = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(cards.size(), 1u);
  const auto& card = std::get<surfaces::InfoBarFacts>(cards.front().facts);
  EXPECT_FALSE(card.title.empty());
  EXPECT_FALSE(card.ok_label.empty());
  EXPECT_FALSE(card.cancel_label.empty());
  EXPECT_FALSE(card.closeable);

  // The renderer answered: the card goes, and nothing was done to the page.
  dialogs->HideHungRendererDialog(widget);
  EXPECT_FALSE(dialogs->IsShowingHungRendererDialog());
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
  EXPECT_EQ(restarts, 0);

  // Wait restarts the hang monitor.
  dialogs->ShowHungRendererDialog(widget, restart);
  cards = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(cards.size(), 1u);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), cards.front().id,
                                           SurfaceAction::kAllow));
  EXPECT_EQ(restarts, 1);
  EXPECT_FALSE(dialogs->IsShowingHungRendererDialog());
  EXPECT_FALSE(contents()->IsCrashed());
}

// Exit really ends the renderer, and the tab's Sad Tab card takes over.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest, ExitingAHungPageEndsItsRenderer) {
  surfaces::BypassHungRendererForegroundCheckForTesting();
  content::ScopedAllowRendererCrashes allow_renderer_crash;
  content::RenderWidgetHost* const widget =
      contents()->GetPrimaryMainFrame()->GetRenderWidgetHost();
  TabDialogs* const dialogs = TabDialogs::FromWebContents(contents());
  dialogs->ShowHungRendererDialog(widget, base::DoNothing());
  std::vector<Surface> cards = TangentTabSurfaces::SurfacesOf(contents());
  ASSERT_EQ(cards.size(), 1u);

  content::RenderProcessHostWatcher exited(
      widget->GetProcess(),
      content::RenderProcessHostWatcher::WATCH_FOR_PROCESS_EXIT);
  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), cards.front().id,
                                           SurfaceAction::kDeny));
  exited.Wait();

  EXPECT_FALSE(dialogs->IsShowingHungRendererDialog());
  ASSERT_TRUE(base::test::RunUntil([&] {
    const std::vector<Surface> now = TangentTabSurfaces::SurfacesOf(contents());
    return now.size() == 1u &&
           std::holds_alternative<surfaces::SadTabFacts>(now.front().facts);
  }));
}

// The whole path: Blink refuses the key system, reports it over the frame's
// broker, and after the playback grace the tab has the card. Fails if a build
// ever ships Widevine, which is when this card must go.
IN_PROC_BROWSER_TEST_F(TangentOwnedSurfacesTest,
                       RefusedDrmKeySystemShowsAnHonestCard) {
  EXPECT_EQ(content::EvalJs(contents(), R"js(
      navigator.requestMediaKeySystemAccess('com.widevine.alpha', [{
        initDataTypes: ['cenc'],
        videoCapabilities: [{contentType: 'video/mp4; codecs="avc1.42E01E"'}],
      }]).then(() => 'granted', error => error.name))js"),
            "NotSupportedError");

  std::vector<Surface> cards = SurfaceWaiter(contents()).Wait();
  ASSERT_EQ(cards.size(), 1u);
  const auto& card = std::get<surfaces::InfoBarFacts>(cards.front().facts);
  EXPECT_EQ(card.title, "This video needs Apple FairPlay");
  // This server is plain http, which a WebKit tab may not hold: no offer.
  EXPECT_TRUE(card.ok_label.empty());
  EXPECT_TRUE(card.link_text.empty());
  EXPECT_TRUE(card.closeable);

  EXPECT_TRUE(TangentTabSurfaces::Dispatch(contents(), cards.front().id,
                                           SurfaceAction::kDismiss));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(contents()).empty());
}

}  // namespace
}  // namespace tangent
