// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_POPUP_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_POPUP_H_

#include <memory>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "chrome/browser/extensions/extension_view.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "content/public/browser/web_contents_observer.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extension_registry_observer.h"
#include "extensions/common/extension_id.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/size.h"
#include "ui/views/controls/webview/unhandled_keyboard_event_handler.h"

class Browser;

namespace extensions {
class ExtensionViewHost;
}

namespace views {
class Widget;
}

namespace tangent::surfaces {

// An extension action's popup as Tangent's floating panel, in place of
// Chromium's ExtensionPopup bubble.
//
// It is the ExtensionView of the popup's ExtensionViewHost, so the page's
// renderer, its auto-resize within Chromium's popup limits, Escape and
// window.close() all reach it exactly as they reach the stock view. GPUI
// draws the panel (the menu glass, radius and shadow) around the page and
// says where the page goes; the page's own NSView is hosted bare in a layer
// that sorts above the GPUI chrome (-tangentAboveOverlay, as Peek's page is),
// at that place, rounded to the panel's inner radius.
//
// Authority ledger: the page, its size and its lifetime are Chromium's (the
// host); where it shows is GPUI's (Place). The owner relays both ways and
// destroys the popup once it says it closed. It closes on Escape,
// window.close(), its extension unloading, the active tab changing, and
// GPUI's dismissal (a click outside it) unless a dialog of the page or
// DevTools inspecting it holds it open.
class ExtensionPopupPanel : public extensions::ExtensionView,
                            public extensions::ExtensionRegistryObserver,
                            public TabStripModelObserver,
                            public content::WebContentsObserver {
 public:
  class Owner {
   public:
    // The page's size while it shows; empty once it closed by itself (GPUI's
    // dismissal needs no answer).
    virtual void ExtensionPopupSized(const gfx::Size& size) = 0;
    // It closed and is hidden: the owner destroys it, after this returns.
    virtual void ExtensionPopupClosed(bool page_had_focus) = 0;

   protected:
    virtual ~Owner() = default;
  };

  // Shows `host`'s page in `window` once it has loaded. `action_browser` is
  // the Browser the action ran in (its active tab changing closes the popup).
  ExtensionPopupPanel(Owner* owner,
                      views::Widget* window,
                      Browser* action_browser,
                      std::unique_ptr<extensions::ExtensionViewHost> host);
  ExtensionPopupPanel(const ExtensionPopupPanel&) = delete;
  ExtensionPopupPanel& operator=(const ExtensionPopupPanel&) = delete;
  ~ExtensionPopupPanel() override;

  // GPUI placed the page at `bounds` (window-local, top-down) with corners of
  // `radius`: it shows there, focused the first time. A place that does not
  // fit the page's size is ignored.
  void Place(const gfx::Rect& bounds, int radius);
  // Give the current renderer keyboard focus while the popup owns the page.
  bool FocusIfShown();
  // GPUI dismissed it.
  void Dismiss();
  // Closes it; GPUI hears that it is gone.
  void Close();

 private:
  struct Layer;

  void CloseWithReport(bool report);
  // The page sizes itself within Chromium's popup limits once its main frame
  // is live (the stock view's EnableSizingFromWebContents).
  void EnableAutoResize(content::RenderFrameHost* render_frame_host);

  // extensions::ExtensionView:
  gfx::NativeView GetNativeView() override;
  void ResizeDueToAutoResize(content::WebContents* web_contents,
                             const gfx::Size& new_size) override;
  void RenderFrameCreated(content::RenderFrameHost* render_frame_host) override;
  bool HandleKeyboardEvent(content::WebContents* source,
                           const input::NativeWebKeyboardEvent& event) override;
  void OnLoaded() override;

  // extensions::ExtensionRegistryObserver:
  void OnExtensionUnloaded(content::BrowserContext* browser_context,
                           const extensions::Extension* extension,
                           extensions::UnloadedExtensionReason reason) override;
  void OnShutdown(extensions::ExtensionRegistry* registry) override;

  // TabStripModelObserver:
  void OnTabStripModelChanged(
      TabStripModel* tab_strip_model,
      const TabStripModelChange& change,
      const TabStripSelectionChange& selection) override;
  void OnTabStripModelDestroyed(TabStripModel* tab_strip_model) override;

  // content::WebContentsObserver: the popup's document commits in a new main
  // frame, which becomes the primary one here, not at RenderFrameCreated.
  void RenderFrameHostChanged(content::RenderFrameHost* old_host,
                              content::RenderFrameHost* new_host) override;
  void DidFinishNavigation(content::NavigationHandle* navigation) override;

  raw_ptr<Owner> owner_;
  raw_ptr<views::Widget> window_;
  std::unique_ptr<extensions::ExtensionViewHost> host_;
  std::unique_ptr<Layer> layer_;
  gfx::Size size_;
  bool loaded_ = false;
  bool shown_ = false;
  bool closed_ = false;
  views::UnhandledKeyboardEventHandler unhandled_keyboard_;
  base::ScopedObservation<extensions::ExtensionRegistry,
                          extensions::ExtensionRegistryObserver>
      registry_observation_{this};
  base::WeakPtrFactory<ExtensionPopupPanel> weak_factory_{this};
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_EXTENSION_POPUP_H_
