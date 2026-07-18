// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_

#include "base/callback_list.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "content/public/browser/web_contents_observer.h"
#include "url/gurl.h"

class Browser;
class BrowserWindowInterface;

namespace content {
class WebContents;
}

namespace views {
class NativeViewHost;
class View;
}  // namespace views

namespace tangent {

class TangentBrowserView;

// Phase 1 view-transplant machinery (Architecture B). Reparents the active tab
// NSView of a hidden, foreign-profile Browser into the single visible Tangent
// window's content island, using the same ViewsHostable / NativeViewHost path
// that tab-drag-between-windows rides. See tangent_content_transplant.mm for
// the attach/detach contract.
//
// Owned by TangentBrowserView (the "host" window). Creates a NativeViewHost
// child of that view; the layout positions it at gpui_content_bounds_.
//
// Lifetime contract: `transplanted_contents_` and `home_browser_` are held
// ACROSS TIME while the foreign contents lives in a Browser this controller
// does not own — so both are observed, never trusted. WebContentsObserver
// invalidates the transplant the instant the contents is destroyed outside our
// own close paths (home window closed, renderer window.close(), profile
// teardown), and a BrowserDidClose subscription clears `home_browser_` when
// the home Browser is scheduled for deletion. A 2026-07-15 SIGSEGV
// (SyncTabsToGpui virtual call on the freed transplanted WebContents) is the
// failure class this exists to prevent.
class TransplantController : public content::WebContentsObserver {
 public:
  // `host_view` must already be in a Widget (call from AddedToWidget). Adds the
  // transplant NativeViewHost as a child of `host_view`.
  explicit TransplantController(TangentBrowserView* host_view);
  TransplantController(const TransplantController&) = delete;
  TransplantController& operator=(const TransplantController&) = delete;
  ~TransplantController() override;

  // Transplant `contents` (the active tab of hidden `home_browser`) into the
  // host window's island. Detaches any current transplant first. `focus`
  // makes the contents first responder after the reparent; the workspace
  // presentation backend attaches WITHOUT focus
  // and focuses separately after commit (step 8).
  void Attach(content::WebContents* contents,
              Browser* home_browser,
              bool focus);

  // Checked presentation replace: detach the
  // current transplant, attach `new_contents` (active tab of `new_home`)
  // WITHOUT focusing. Strong guarantee: on failure the previously attached
  // contents is re-attached before returning false. Attaching the already
  // attached contents is a cheap no-op returning true.
  bool ReplaceAttached(content::WebContents* new_contents, Browser* new_home);

  // Restore the current transplant to its home hidden window. No-op if none.
  void Detach();

  bool has_transplant() const { return transplanted_contents_ != nullptr; }
  content::WebContents* transplanted_contents() const {
    return transplanted_contents_;
  }
  Browser* home_browser() const;

  // Navigate the transplanted contents (Cmd+L / palette while a foreign space
  // is shown). No-op if no transplant is active.
  void LoadInCurrent(const GURL& url);

  // The NativeViewHost the layout positions at the island rect (never null).
  views::View* content_host_view() const;

  // content::WebContentsObserver — the transplanted contents is being torn
  // down by something other than our own Detach-first close paths. Drop the
  // NSView and clear every pointer BEFORE they dangle, then let the host view
  // re-orchestrate (deferred).
  void WebContentsDestroyed() override;

 private:
  // The home hidden Browser finished closing (scheduled for deletion). Its
  // tabs are destroyed first, so WebContentsDestroyed normally cleared the
  // transplant already; this is the structural backstop that keeps
  // `home_browser_` from ever dangling.
  void OnHomeBrowserDidClose(BrowserWindowInterface* browser);

  // Re-parents the CURRENT transplant's NSView back into this window's
  // island if something re-claimed it (the host's hidden BrowserView binds a
  // newly model-activated contents into its own ContentsWebView), and
  // re-asserts VISIBLE. Multi-window same-space makes that re-claim
  // ordinary: host activation follows the focused viewport while other
  // viewports display model-inactive tabs. No-op when the NSView is still
  // parented here.
  void ReassertAttached();

  raw_ptr<TangentBrowserView> host_view_;
  raw_ptr<views::NativeViewHost> transplant_host_;  // owned by the view tree
  raw_ptr<content::WebContents> transplanted_contents_ = nullptr;
  base::WeakPtr<BrowserWindowInterface> home_browser_;
  // Clears home_browser_ when the home Browser closes; cancelled on Detach.
  base::CallbackListSubscription home_close_subscription_;
  base::WeakPtrFactory<TransplantController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_
