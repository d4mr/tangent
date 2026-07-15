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
#include "tangent/browser/session/tangent_session_restore.h"
#include "tangent/browser/spaces/space_tab_registry.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "ui/base/page_transition_types.h"
#include "ui/views/controls/native/native_view_host.h"
#include "ui/views/view_utils.h"
#include "url/url_constants.h"

namespace tangent {

namespace {

// A command can move a transplanted tab to another Browser before the visible
// host releases its native view. Never assume the Browser recorded at Attach
// time still owns it; resolve current TabStripModel ownership at Detach time.
Browser* FindOwningBrowser(content::WebContents* contents) {
  if (!contents) {
    return nullptr;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->IsDeleteScheduled()) {
      continue;
    }
    Browser* candidate = window->GetBrowserForMigrationOnly();
    if (!candidate || candidate->IsAttemptingToCloseBrowser()) {
      continue;
    }
    if (candidate->tab_strip_model()->GetIndexOfWebContents(contents) !=
        TabStripModel::kNoTab) {
      return candidate;
    }
  }
  return nullptr;
}

}  // namespace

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
  home_close_subscription_ = {};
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
  home_browser_ = {};
}

views::View* TransplantController::content_host_view() const {
  return transplant_host_;
}

Browser* TransplantController::home_browser() const {
  BrowserWindowInterface* window = home_browser_.get();
  if (!window || window->IsDeleteScheduled()) {
    return nullptr;
  }
  Browser* browser = window->GetBrowserForMigrationOnly();
  return browser && !browser->IsAttemptingToCloseBrowser() ? browser : nullptr;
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
  // Not loaded yet: load from disk (never creates). With
  // DestroyProfileOnBrowserClose (default-on for macOS) this is the NORMAL
  // path for a profile whose last window was closed — e.g. the stock
  // new-profile ceremony window — not just for cold profiles. The transplant
  // happens in the callback once initialized; SpaceRegistry's profile
  // keep-alive (acquired via OnProfileAdded) then pins the reloaded profile
  // for as long as a space references it.
  pm->LoadProfileByPath(
      path, /*incognito=*/false,
      base::BindOnce(
          [](base::OnceCallback<void(Browser*)> cb, Profile* profile) {
            std::move(cb).Run(profile ? ResolveOrCreateHiddenBrowser(profile)
                                      : nullptr);
          },
          std::move(cb)));
}

// static
Browser* TransplantController::ResolveOrCreateHiddenBrowser(Profile* profile) {
  // Reuse the profile's EXPLICITLY TAGGED headless home browser and nothing
  // else. The tag is
  // is_headless_home_browser(), set at creation below; visible browsers are
  // never home candidates. Reuse is regardless of tab count — an EMPTY home
  // is still THE home (it stays resident via ShouldKeepEmptyWindowOpen), and
  // requiring count() > 0 leaked one fresh home Browser per revisit of an
  // empty foreign space. Windows mid-close are skipped — attaching to a
  // dying Browser would hand out tabs that are about to be destroyed.
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled()) {
      continue;
    }
    if (window->GetProfile() != profile) {
      continue;
    }
    Browser* browser = window->GetBrowserForMigrationOnly();
    if (!browser || browser->IsAttemptingToCloseBrowser()) {
      continue;
    }
    if (GetInternalBrowserRole(browser->session_id().id()) ==
        InternalBrowserRole::kParking) {
      return browser;
    }
  }
  // None yet: create one that is TRULY headless. The widget (and thus the
  // active tab's WebContents NSView) is realized on creation and is
  // transplantable while the NSWindow is never ordered in — no off-screen
  // placement tricks (a tiling WM tiles any listed window right back
  // on-screen and focuses it): the window never appears in the on-screen
  // window list or the AX window list, so no WM can see, tile, raise, or
  // focus it. Default bounds are fine — placement of a never-ordered-in
  // window is meaningless.
  // Also keep it OUT of session persistence entirely: it must never be
  // written into the profile's session (a persisted hidden home would be
  // restored as a real visible window on the next launch) and it must never
  // trigger the fresh profile's own session restore (which would open a
  // restored window on top of the user's — the "kept trying to open a new
  // window" fight).
  Browser::CreateParams params(profile, /*user_gesture=*/false);
  params.omit_from_session_restore = true;
  params.should_trigger_session_restore = false;
  // Creation-time role: Browser registers this parking Browser before
  // BrowserWindowFeatures constructs extension controllers. Marking it after
  // Browser::Create returns is observably too late (windows.onCreated and a
  // popup's dispatcher can already expose/target the raw infrastructure
  // controller).
  params.tangent_internal_browser_role =
      static_cast<int32_t>(InternalBrowserRole::kParking);
  Browser* browser = Browser::Create(params);
  // Mark headless BEFORE the first tab insert: everything reachable from
  // AddTabAt/Navigate — and every later entry point (renderer
  // window.focus() -> Browser::ActivateContents, app reactivation, tab
  // restore) — that tries to Show()/Activate() this window must already be
  // refused at the window object (TangentBrowserView::MarkHeadlessHomeBrowser).
  if (auto* view = views::AsViewClass<TangentBrowserView>(
          BrowserView::GetBrowserViewForBrowser(browser))) {
    view->MarkHeadlessHomeBrowser();
  }
  const bool restored_authoritative_session =
      RestoreTangentProfileInto(browser);
  // The blank placeholder tab exists ONLY so the widget (and the active tab's
  // WebContents NSView) realizes. Load about:blank explicitly — an empty GURL
  // resolves to chrome://newtab, which Tangent has no NTP for — and mark the
  // contents as infrastructure so the space partition sweep never files it
  // into a space (it used to show up as a ghost row in the displayed foreign
  // space). TangentBrowserView closes it once the home owns a real tab.
  if (!restored_authoritative_session || browser->tab_strip_model()->empty()) {
    chrome::AddTabAt(browser, GURL(url::kAboutBlankURL), /*index=*/-1,
                     /*foreground=*/true);
    SpaceTabRegistry::MarkInfrastructure(
        browser->tab_strip_model()->GetActiveWebContents());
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
  BrowserView* home_view = BrowserView::GetBrowserViewForBrowser(home_browser);
  if (home_view && home_view->contents_web_view()) {
    home_view->contents_web_view()->SetWebContents(nullptr);
  }

  // 2. Reparent the WebContentsViewCocoa NSView into this visible window via
  //    the NativeViewHost/ViewsHostable path (SetParentNSView +
  //    MigrateNSViewBridge + accessibility re-point all happen inside
  //    NativeViewHostMac::AttachNativeView).
  transplant_host_->Attach(contents->GetNativeView());
  transplanted_contents_ = contents;
  home_browser_ = home_browser->GetWeakPtr();
  space_id_ = space_id;
  // Both pointers are now held across time into a Browser we do not own:
  // observe the contents (WebContentsDestroyed clears the transplant before
  // anything can deref a freed WebContents) and the home Browser's close
  // (backstop for home_browser_; tabs die before the Browser does, so the
  // contents observer normally fires first).
  Observe(contents);
  home_close_subscription_ = home_browser->RegisterBrowserDidClose(
      base::BindRepeating(&TransplantController::OnHomeBrowserDidClose,
                          weak_factory_.GetWeakPtr()));

  // 3. Rewire JS dialogs (alert/confirm/prompt) so they SHOW, and show at the
  //    visible island, for this transplanted tab. Two independent Chromium
  //    gates otherwise misfire because the foreign contents is not in the
  //    visible window's tab strip:
  //      a) Anchoring: point the contents' WebContentsModalDialogManager at the
  //         VISIBLE browser's delegate. Its GetWebContentsModalDialogHostFor()
  //         finds no matching ContentsContainerView (the foreign contents isn't
  //         in the visible multi_contents_view) and falls back to the active
  //         contents container's host, which the layout positions at the
  //         visible island rect -- instead of the hidden home window's
  //         offscreen host.
  //      b) Foremost gate: register the contents so TabModalDialogManager's
  //         IsWebContentsForemost() reports it as foremost rather than
  //         suppressing the dialog as a background alert.
  //    Both are undone in Detach(). (beforeunload is app-modal and already
  //    parents to this now-visible NSWindow via GetTopLevelNativeWindow(), so
  //    it needs no rewire.)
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
  Browser* owner = FindOwningBrowser(contents);
  transplanted_contents_ = nullptr;
  home_browser_ = {};
  Observe(nullptr);
  home_close_subscription_ = {};

  // Detach from the visible window; ViewsHostableDetach restores the NSView as
  // its home NSWindow's contentView.
  if (transplant_host_ && transplant_host_->native_view()) {
    transplant_host_->Detach();
  }
  // Re-bind only when the tab is still ACTIVE in its CURRENT owning Browser.
  // If a generic Chromium command moved it elsewhere or selected another tab,
  // that Browser's normal tab-selection path owns the ContentsWebView binding.
  if (owner && owner->tab_strip_model()->GetActiveWebContents() == contents) {
    BrowserView* owner_view = BrowserView::GetBrowserViewForBrowser(owner);
    if (owner_view && owner_view->contents_web_view()) {
      owner_view->contents_web_view()->SetWebContents(contents);
    }
  }

  // Undo the JS-dialog transplant wiring (symmetric with Attach step 3): stop
  // treating the contents as foremost and restore its modal-dialog delegate to
  // the Browser that owns the tab now (which may differ from its original
  // headless home after a move-to-window command).
  JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
      contents, /*transplanted=*/false);
  if (owner) {
    if (auto* modal_manager =
            web_modal::WebContentsModalDialogManager::FromWebContents(
                contents)) {
      modal_manager->SetDelegate(BrowserWindowModalDialogDelegate::From(owner));
    }
  }
}

void TransplantController::WebContentsDestroyed() {
  // The transplanted contents is being destroyed OUTSIDE our own
  // Detach-first close paths (home browser window closed, renderer-initiated
  // window.close(), profile teardown). The WebContentsView (and its NSView)
  // still exists at this notification, so free the NativeViewHost cleanly —
  // but never re-bind into the home ContentsWebView (the home may be dying
  // too, and re-binding a doomed contents helps nobody).
  content::WebContents* contents = transplanted_contents_;
  transplanted_contents_ = nullptr;
  home_browser_ = {};
  Observe(nullptr);
  home_close_subscription_ = {};
  if (contents) {
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        contents, /*transplanted=*/false);
  }
  if (transplant_host_ && transplant_host_->native_view()) {
    transplant_host_->Detach();
  }
  // The host window is now display-less for its foreign space; let it
  // re-orchestrate (re-transplant a surviving home tab or fall into the
  // space's empty state). Deferred inside — we are mid WebContents teardown.
  if (host_view_) {
    host_view_->OnTransplantLost();
  }
}

void TransplantController::OnHomeBrowserDidClose(
    BrowserWindowInterface* browser) {
  // Tabs are destroyed before the Browser finishes closing, so
  // WebContentsDestroyed normally already cleared everything and this is a
  // no-op. It exists so `home_browser_` STRUCTURALLY cannot dangle (e.g. a
  // contents moved out of the home strip by some future path, leaving the
  // home to close with the transplant still recorded).
  // The subscription is bound to exactly the current home and is replaced on
  // every Attach, so the callback itself is the identity proof. The weak
  // Browser pointer may already be invalid by this notification.
  home_browser_ = {};
  home_close_subscription_ = {};
  if (transplanted_contents_) {
    // The contents may outlive its Browser only if something re-parented it;
    // the island NSView is no longer backed by a live home. Drop the
    // transplant without re-binding.
    content::WebContents* contents = transplanted_contents_;
    transplanted_contents_ = nullptr;
    Observe(nullptr);
    JavaScriptTabModalDialogManagerDelegateDesktop::SetContentsTransplanted(
        contents, /*transplanted=*/false);
    if (transplant_host_ && transplant_host_->native_view()) {
      transplant_host_->Detach();
    }
    if (host_view_) {
      host_view_->OnTransplantLost();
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
  Browser* home = home_browser();
  if (!home || !url.is_valid()) {
    return;
  }
  std::array<uint8_t, 16> space = space_id_;
  chrome::AddTabAt(home, url, /*index=*/-1, /*foreground=*/true);
  // Re-transplant the home's new active tab into this window.
  if (content::WebContents* active =
          home->tab_strip_model()->GetActiveWebContents()) {
    Attach(active, home, space);
  }
}

}  // namespace tangent
