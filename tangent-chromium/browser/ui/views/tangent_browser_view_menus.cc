// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_browser_view.h"

#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_media_controller.h"

namespace tangent {

using browser_view_internal::CommittedDisplayContext;

void TangentBrowserView::HandleTabSaveRequested(
    workspace::TabTarget target,
    std::optional<TangentSavedTabBridge::InsertBefore> before) {
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const auto resolved = service->Resolve(target);
  if (!resolved || !resolved.space_id || resolved.is_favorite) {
    return;
  }
  const std::string space_id = resolved.space_id->value();
  Profile* profile = resolved.host->GetProfile();
  std::optional<workspace::SpaceRecord> space =
      service->FindSpace(space_id);
  content::WebContents* contents = resolved.contents;
  if (!space || space->profile_key != target.profile_key || !profile ||
      !contents) {
    return;
  }
  TangentSavedTabBridge* bridge = TangentSavedTabBridge::GetForProfile(profile);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  if (!bridge || !bridge->ready() || !space_uuid.is_valid()) {
    return;
  }
  std::u16string title = contents->GetTitle();
  if (title.empty() || title == u"about:blank" || title == u"New Tab") {
    const std::string url_host(contents->GetVisibleURL().host());
    title = base::UTF8ToUTF16(url_host.empty() ? "Untitled" : url_host);
  }
  const GURL url = contents->GetVisibleURL();
  // `before` names a row of the space folder itself; the bridge resolves it
  // against the model now and refuses an anchor that is gone.
  if (!bridge->AddRow(space_uuid, space->name, url, title, before,
                      TangentTabId::GetOrCreate(contents))) {
    LOG(ERROR) << "Saved row add rejected by authoritative bridge";
    return;
  }
  SyncTabsToAllWindows();
  SyncSavedTabsToAllWindows();
}

void TangentBrowserView::HandleSiteSettingsRequested(
    const base::DictValue& event) {
  // Two senders, one surface:
  //  - the site menu's Page Info tile, {"type":"site_settings_requested"}:
  //    the page the viewport's commands route to (an attached Peek first),
  //    hung under the site-menu button.
  //  - the window bar's security marker adds "page":"window" and
  //    "anchor":{x,y,w,h} (window-local logical px, the basis of
  //    gpui_content_bounds_). The marker describes the page THAT bar names,
  //    the window's own even under a Peek, so it resolves the page exactly as
  //    SyncTabsToGpui does and hangs under the marker.
  const std::string* page = event.FindString("page");
  if (page && *page != "window") {
    LOG(ERROR) << "site_settings_requested: unknown page \"" << *page << "\"";
    return;
  }
  content::WebContents* contents =
      !page ? EffectivePageWebContents()
      : ProjectCommittedSurface() == CommittedSurface::kContent
          ? EffectiveActiveWebContents()
          : nullptr;
  if (!contents || contents->IsBeingDestroyed()) {
    return;
  }
  GURL url = contents->GetLastCommittedURL();
  if (!url.is_valid() || url.is_empty()) {
    return;
  }
  // Screen coords via this view's own screen bounds (it spans the window).
  // Without a sender anchor, hang under the site-settings button: the top
  // bar's right cluster sits just above the content island's top-right
  // corner.
  gfx::Rect screen = GetBoundsInScreen();
  gfx::Rect anchor(screen.x() + gpui_content_bounds_.right() - 44,
                   screen.y() + std::max(0, gpui_content_bounds_.y() - 34), 28,
                   28);
  if (const base::DictValue* rect = event.FindDict("anchor")) {
    anchor = gfx::Rect(
        screen.x() + static_cast<int>(rect->FindDouble("x").value_or(0)),
        screen.y() + static_cast<int>(rect->FindDouble("y").value_or(0)),
        std::max(0, static_cast<int>(rect->FindDouble("w").value_or(0))),
        std::max(0, static_cast<int>(rect->FindDouble("h").value_or(0))));
  }
  std::unique_ptr<PageInfoBubbleSpecification> specification =
      PageInfoBubbleSpecification::Builder(
          views::BubbleAnchor(), GetWidget()->GetNativeWindow(), contents, url)
          .AddAnchorRect(anchor)
          .Build();
  views::BubbleDialogDelegateView* bubble =
      PageInfoBubbleView::CreatePageInfoBubble(std::move(specification));
  bubble->GetWidget()->Show();
}

void TangentBrowserView::HandleExtensionActionClicked(
    const base::DictValue& event) {
  // {"type":"extension_action_clicked","id":"<action id>"}. GPUI closes an
  // open popup before a click reaches here (it is transient UI); one still
  // open goes now, as the click's own popup, or none, takes its place.
  const std::string* id = event.FindString("id");
  if (!id) {
    return;
  }
  const std::string& action_id = *id;
  if (extension_popup_) {
    extension_popup_.reset();
    WindowSetExtensionPopupGpuiMac(gpui_handle_, gfx::Size());
  }
  auto finish_without_popup = [this]() {
    WindowSetExtensionPopupGpuiMac(gpui_handle_, gfx::Size());
  };
  // Stage 0: the click resolves against the
  // DISPLAYED space's profile and the EFFECTIVE (transplanted) tab — the
  // action strip lists that profile's extensions, so the click must run
  // there too: RunAction fires in the extension's own profile and the
  // activeTab grant lands on the tab the user is LOOKING at. Same-profile
  // spaces resolve to this window's own profile/active tab (unchanged).
  Profile* profile = DisplayedProfile();
  if (!profile) {
    return;
  }
  extensions::ExtensionRegistry* registry =
      extensions::ExtensionRegistry::Get(profile);
  const extensions::Extension* extension =
      registry ? registry->enabled_extensions().GetByID(action_id) : nullptr;
  if (!extension) {
    finish_without_popup();
    return;
  }
  // `action_browser` hosts the popup's ExtensionViewHost (its profile must
  // be the extension's profile: for a transplanted space that is the hidden
  // home Browser, never this window — a popup document rendered in the
  // wrong profile would see the wrong cookies/storage).
  const DisplayContext display = CommittedDisplayContext(
      BrowserForInterface(browser()), viewport_id_, ActiveSpaceIdString());
  Browser* action_browser = display.owner_browser;
  content::WebContents* web_contents = display.contents;
  if (display.profile != profile || !action_browser || !web_contents) {
    // An empty or uncommitted space has no tab to grant. Never fall back to
    // the viewport shell or a stale transplant.
    VLOG(1) << "Tangent: extension action click ignored — displayed space "
               "has no committed active tab";
    finish_without_popup();
    return;
  }
  extensions::ExtensionActionRunner* runner =
      extensions::ExtensionActionRunner::GetForWebContents(web_contents);
  if (!runner) {
    finish_without_popup();
    return;
  }
  // RunAction fires action.onClicked / runs blocked actions AND returns whether
  // a popup should open (extension_action_runner.h:74).
  extensions::ExtensionAction::ShowAction show_action =
      runner->RunAction(extension, /*grant_tab_permissions=*/true);

  extensions::ExtensionActionManager* action_manager =
      extensions::ExtensionActionManager::Get(profile);
  extensions::ExtensionAction* action =
      action_manager ? action_manager->GetExtensionAction(*extension) : nullptr;
  int tab_id = extensions::ExtensionTabUtil::GetTabId(web_contents);
  const bool wants_popup =
      show_action == extensions::ExtensionAction::ShowAction::kShowPopup ||
      (action && action->HasPopup(tab_id));
  if (!wants_popup || !action) {
    // No-popup action: RunAction already delivered every side effect.
    finish_without_popup();
    return;
  }
  GURL popup_url = action->GetPopupUrl(tab_id);
  if (!popup_url.is_valid()) {
    finish_without_popup();
    return;
  }
  // The host runs against `action_browser`, so the popup document runs in
  // the extension's own profile; the page shows in this window, the one the
  // user clicked in.
  std::unique_ptr<extensions::ExtensionViewHost> host =
      extensions::ExtensionViewHostFactory::CreatePopupHost(
          *extension, popup_url, action_browser);
  if (!host || !GetWidget()) {
    finish_without_popup();
    return;
  }
  extension_popup_ = std::make_unique<surfaces::ExtensionPopupPanel>(
      this, GetWidget(), action_browser, std::move(host));
}

void TangentBrowserView::OnEventExtensionPopupPlaced(
    const base::DictValue& event) {
  if (!extension_popup_) {
    return;
  }
  extension_popup_->Place(
      gfx::Rect(std::lround(event.FindDouble("x").value_or(0)),
                std::lround(event.FindDouble("y").value_or(0)),
                std::lround(event.FindDouble("w").value_or(0)),
                std::lround(event.FindDouble("h").value_or(0))),
      std::lround(event.FindDouble("radius").value_or(0)));
}

void TangentBrowserView::OnEventExtensionPopupDismissed(
    const base::DictValue&) {
  if (extension_popup_) {
    extension_popup_->Dismiss();
  }
}

void TangentBrowserView::ExtensionPopupSized(const gfx::Size& size) {
  WindowSetExtensionPopupGpuiMac(gpui_handle_, size);
}

void TangentBrowserView::ExtensionPopupClosed(bool page_had_focus) {
  base::SingleThreadTaskRunner::GetCurrentDefault()->DeleteSoon(
      FROM_HERE, std::move(extension_popup_));
  if (page_had_focus) {
    FocusDisplayedPage();
  }
}

}  // namespace tangent
