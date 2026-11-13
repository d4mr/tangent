// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_STOCK_SURFACES_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_STOCK_SURFACES_H_

#include <memory>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "ui/gfx/geometry/rect.h"

namespace content {
class WebContents;
}

namespace views {
class View;
class Widget;
class WidgetDelegate;
}

namespace web_modal {
class WebContentsModalDialogHost;
}

namespace tangent {

class PaneDialogHost;
class StockInfoBarStrip;

// Where one viewport pane shows the Chromium surfaces Tangent does not own, as
// stock UI (docs/surfaces.md, "Unowned surfaces show through"):
//   - the strip: the pane's tab's unowned infobars (kinds with their own
//     view; a confirm infobar is a GPUI card instead), across the top of the
//     pane's page, which they push down as a stock infobar does;
//   - the anchor: a zero-height view along the top edge of the page, from
//     which an unowned bubble raised for the tab hangs
//     (surfaces::PresentUnownedSurface);
//   - the dialog host: where a tab-modal dialog raised for the tab is
//     placed (TabDialogManager reads it through the presenting viewport,
//     TangentBrowserView::GetWebContentsModalDialogHostFor): centered over
//     the pane's page, along its top edge, never wider than the page.
// Both are children of the viewport's TangentBrowserView, placed by its
// layout. This object owns no fact: which tab the pane shows is the
// transplant's checked effect, which infobars a tab has is its
// InfoBarManager's. It is driven only by TransplantController, at exactly
// the points the pane's attachment changes.
class PaneStockSurfaces {
 public:
  // Adds the strip and the anchor as children of `host_view`.
  explicit PaneStockSurfaces(views::View* host_view);
  PaneStockSurfaces(const PaneStockSurfaces&) = delete;
  PaneStockSurfaces& operator=(const PaneStockSurfaces&) = delete;
  ~PaneStockSurfaces();

  // Shows the unowned infobars of `contents` (null: none). A tab's infobars
  // are in at most one strip: a tab is attached in at most one pane, and the
  // transplant releases a pane before any pane attaches the same tab.
  void Present(content::WebContents* contents);

  // Places the strip across the top of `pane_page` and the anchor along the
  // top of what is left, and returns the rect left for the page.
  gfx::Rect Place(const gfx::Rect& pane_page);

  views::View* anchor() const { return anchor_; }
  web_modal::WebContentsModalDialogHost* dialog_host() const;
  // Whether `view` is the strip or the anchor (the layout's zeroing sweep
  // leaves them alone).
  bool Owns(const views::View* view) const;

  // The strip, a keyboard pane of the viewport while it shows a bar
  // (TangentBrowserView::GetAccessiblePanes).
  views::View* strip() const;

 private:
  raw_ptr<StockInfoBarStrip> strip_;
  raw_ptr<views::View> anchor_;
  // Placed by Place(); tells its observers (a shown dialog) to re-place.
  std::unique_ptr<PaneDialogHost> dialog_host_;
};

// Where an attached Peek page shows its tab's unowned infobars, as stock UI.
// The Peek page is an NSView sorted above the GPUI overlay (PeekNativeLayer),
// so a strip in the viewport's views tree would sit under the overlay and the
// page; the strip is instead its own child window of the viewport, along the
// top edge of the Peek page's settled rect. It covers the top of the page by
// its height rather than pushing the page down: the Peek page's frame is a
// checked receipt equal to GPUI's settled rect
// (PeekAttachmentReceipt::frame_verified). Owns no fact: PeekOverlayPresenter
// presents the attached Peek's tab to it at exactly the points that attachment
// changes, and the page rect with it.
class PeekStockInfoBars {
 public:
  // `host_view` is the viewport's TangentBrowserView; its widget parents
  // the strip's window.
  explicit PeekStockInfoBars(views::View* host_view);
  PeekStockInfoBars(const PeekStockInfoBars&) = delete;
  PeekStockInfoBars& operator=(const PeekStockInfoBars&) = delete;
  ~PeekStockInfoBars();

  // Shows the unowned infobars of `contents` (null: none) over the top of
  // `page`, the Peek page's settled rect in widget top-down DIP.
  void Present(content::WebContents* contents, const gfx::Rect& page);

  views::Widget* widget_for_testing() const { return widget_.get(); }
  views::View* strip_for_testing() const;

 private:
  void Place();

  const raw_ptr<views::View> host_view_;
  // The strip window's delegate, whose contents view is the strip (the
  // surface audit names a window by its delegate's contents view). Declared
  // before the widget so it outlives it.
  std::unique_ptr<views::WidgetDelegate> delegate_;
  // Created on the first Present of a tab.
  std::unique_ptr<views::Widget> widget_;
  raw_ptr<StockInfoBarStrip> strip_ = nullptr;
  gfx::Rect page_;
  base::WeakPtrFactory<PeekStockInfoBars> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_STOCK_SURFACES_H_
