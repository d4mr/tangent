// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_content_transplant.h"

#include <memory>
#include <utility>

#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/path_service.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/views/frame/contents_web_view.h"
#include "chrome/browser/ui/web_modal/browser_window_modal_dialog_delegate.h"
#include "chrome/common/chrome_paths.h"
#include "components/web_modal/web_contents_modal_dialog_manager.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/web_contents.h"
#include "content/public/common/referrer.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/base/page_transition_types.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/views/controls/native/native_view_host.h"

namespace tangent {

TransplantController::TransplantController(TangentBrowserView* host_view)
    : host_view_(host_view) {
  // The NativeViewHost lives at the front of the host view's child list so its
  // hosted content NSView is the topmost content subview (covers this window's
  // own ContentsWebView). The layout (TangentBrowserViewLayout) positions it at
  // the GPUI island rect and whitelists it from the zeroing sweep.
  auto host = std::make_unique<views::NativeViewHost>();
  transplant_host_ = host_view_->AddChildView(std::move(host));
}

TransplantController::~TransplantController() {
  // The host view still owns transplant_host_ at this point (members are
  // destroyed before the BrowserView base tears down child views). Detach the
  // NSView so it does not dangle; do NOT re-bind to a possibly-closing home.
  if (transplanted_contents_) {
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        transplanted_contents_, /*transplanted=*/false);
  }
  if (transplant_host_ && transplant_host_->native_view()) {
    transplant_host_->Detach();
  }
  transplant_host_ = nullptr;
  transplanted_contents_ = nullptr;
  home_browser_ = nullptr;
}

views::View* TransplantController::content_host_view() const {
  return transplant_host_;
}

void TransplantController::EnsureHiddenBrowser(
    const std::string& profile_key,
    base::OnceCallback<void(Browser*)> cb) {
  base::FilePath user_data_dir;
  if (!base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    std::move(cb).Run(nullptr);
    return;
  }
  base::FilePath path = user_data_dir.Append(profile_key);
  ProfileManager* pm = g_browser_process->profile_manager();
  if (!pm) {
    std::move(cb).Run(nullptr);
    return;
  }
  if (Profile* profile = pm->GetProfileByPath(path)) {
    std::move(cb).Run(ResolveOrCreateHiddenBrowser(profile));
    return;
  }
  // Not loaded yet: load from disk (never creates). The transplant happens in
  // the callback once initialized.
  pm->LoadProfileByPath(
      path, /*incognito=*/false,
      base::BindOnce(
          [](base::OnceCallback<void(Browser*)> cb, Profile* profile) {
            std::move(cb).Run(
                profile ? ResolveOrCreateHiddenBrowser(profile) : nullptr);
          },
          std::move(cb)));
}

// static
Browser* TransplantController::ResolveOrCreateHiddenBrowser(Profile* profile) {
  // Reuse an existing normal Browser for this profile: in the single-visible-
  // window model these are the hidden per-profile browsers created here.
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL) {
      continue;
    }
    if (window->GetProfile() != profile) {
      continue;
    }
    Browser* browser = window->GetBrowserForMigrationOnly();
    if (browser && browser->tab_strip_model()->count() > 0) {
      return browser;
    }
  }
  // None yet: create one and NEVER Show() it. The widget (and thus the active
  // tab's WebContents NSView) is realized on creation and is transplantable
  // while the window stays hidden. Park it off-screen so any stray reveal is
  // invisible.
  Browser* browser =
      Browser::Create(Browser::CreateParams(profile, /*user_gesture=*/false));
  chrome::AddTabAt(browser, GURL(), /*index=*/-1, /*foreground=*/true);
  if (browser->window()) {
    browser->window()->SetBounds(gfx::Rect(-32000, -32000, 1024, 768));
  }
  return browser;
}

void TransplantController::Attach(content::WebContents* contents,
                                  Browser* home_browser,
                                  const std::array<uint8_t, 16>& space_id) {
  if (!contents || !home_browser || !transplant_host_) {
    return;
  }
  if (transplanted_contents_ == contents) {
    space_id_ = space_id;
    return;
  }
  // Restore any previous transplant to its own home first.
  Detach();

  // 1. Free the NSView from the home hidden Browser's WebView so the
  //    ViewsHostable bookkeeping is consistent (a clean ViewsHostableDetach),
  //    not orphaned by a second ViewsHostableAttach.
  BrowserView* home_view =
      BrowserView::GetBrowserViewForBrowser(home_browser);
  if (home_view && home_view->contents_web_view()) {
    home_view->contents_web_view()->SetWebContents(nullptr);
  }

  // 2. Reparent the WebContentsViewCocoa NSView into this visible window via
  //    the NativeViewHost/ViewsHostable path (SetParentNSView +
  //    MigrateNSViewBridge + accessibility re-point all happen inside
  //    NativeViewHostMac::AttachNativeView).
  transplant_host_->Attach(contents->GetNativeView());
  transplanted_contents_ = contents;
  home_browser_ = home_browser;
  space_id_ = space_id;

  // 3. Rewire JS dialogs (alert/confirm/prompt) so they SHOW, and show at the
  //    visible island, for this transplanted tab. Two independent Chromium gates
  //    otherwise misfire because the foreign contents is not in the visible
  //    window's tab strip:
  //      a) Anchoring: point the contents' WebContentsModalDialogManager at the
  //         VISIBLE browser's delegate. Its GetWebContentsModalDialogHostFor()
  //         finds no matching ContentsContainerView (the foreign contents isn't
  //         in the visible multi_contents_view) and falls back to the active
  //         contents container's host, which the layout positions at the visible
  //         island rect -- instead of the hidden home window's offscreen host.
  //      b) Foremost gate: register the contents so TabModalDialogManager's
  //         IsWebContentsForemost() reports it as foremost rather than
  //         suppressing the dialog as a background alert.
  //    Both are undone in Detach(). (beforeunload is app-modal and already
  //    parents to this now-visible NSWindow via GetTopLevelNativeWindow(), so it
  //    needs no rewire.)
  if (auto* modal_manager =
          web_modal::WebContentsModalDialogManager::FromWebContents(contents)) {
    modal_manager->SetDelegate(
        BrowserWindowModalDialogDelegate::From(host_view_->browser()));
  }
  JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
      contents, /*transplanted=*/true);

  // 4. First responder in the now-visible NSWindow.
  contents->Focus();

  // 5. Size to the island rect (the layout keeps it synced from here on).
  host_view_->InvalidateLayout();
}

void TransplantController::Detach() {
  if (!transplanted_contents_) {
    return;
  }
  content::WebContents* contents = transplanted_contents_;
  Browser* home = home_browser_;
  transplanted_contents_ = nullptr;
  home_browser_ = nullptr;

  // Detach from the visible window; ViewsHostableDetach restores the NSView as
  // its home NSWindow's contentView.
  if (transplant_host_ && transplant_host_->native_view()) {
    transplant_host_->Detach();
  }
  // Re-bind into the home hidden window's WebView so the home Browser owns its
  // NSView again (symmetric with Attach step 1).
  if (home) {
    BrowserView* home_view = BrowserView::GetBrowserViewForBrowser(home);
    if (home_view && home_view->contents_web_view()) {
      home_view->contents_web_view()->SetWebContents(contents);
    }
  }

  // Undo the JS-dialog transplant wiring (symmetric with Attach step 3): stop
  // treating the contents as foremost and restore its modal-dialog delegate to
  // the home browser that owns the tab.
  JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
      contents, /*transplanted=*/false);
  if (home) {
    if (auto* modal_manager =
            web_modal::WebContentsModalDialogManager::FromWebContents(
                contents)) {
      modal_manager->SetDelegate(BrowserWindowModalDialogDelegate::From(home));
    }
  }
}

void TransplantController::LoadInCurrent(const GURL& url) {
  if (!transplanted_contents_ || !url.is_valid()) {
    return;
  }
  transplanted_contents_->GetController().LoadURL(
      url, content::Referrer(), ui::PAGE_TRANSITION_TYPED, std::string());
}

void TransplantController::OpenInNewTab(const GURL& url) {
  if (!home_browser_ || !url.is_valid()) {
    return;
  }
  Browser* home = home_browser_;
  std::array<uint8_t, 16> space = space_id_;
  chrome::AddTabAt(home, url, /*index=*/-1, /*foreground=*/true);
  // Re-transplant the home's new active tab into this window.
  if (content::WebContents* active =
          home->tab_strip_model()->GetActiveWebContents()) {
    Attach(active, home, space);
  }
}

}  // namespace tangent
