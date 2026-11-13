// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_stock_surfaces.h"

#include <algorithm>
#include <memory>
#include <vector>

#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/logging.h"
#include "base/observer_list.h"
#include "chrome/browser/ui/views/infobars/infobar_container_view.h"
#include "chrome/browser/ui/views/infobars/infobar_view.h"
#include "components/infobars/content/content_infobar_manager.h"
#include "components/infobars/core/infobar.h"
#include "components/infobars/core/infobar_container.h"
#include "components/infobars/core/infobar_delegate.h"
#include "components/infobars/core/infobar_manager.h"
#include "components/web_modal/modal_dialog_host.h"
#include "components/web_modal/web_contents_modal_dialog_host.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_infobars.h"
#include "ui/base/metadata/metadata_header_macros.h"
#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/gfx/geometry/insets.h"
#include "ui/views/view.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"
#include "ui/views/widget/widget_delegate.h"

namespace tangent {

// Chromium's own infobar container, admitting only the infobars Tangent does
// not draw. Stock InfoBarContainerView shows every infobar of its manager;
// the confirm kinds are GPUI cards (surfaces::IsOwnedInfoBar), so the strip
// keeps them out and they are never drawn twice. Everything else is the
// stock container: priority queueing, animation, layout, focus.
//
// Delegate is the FIRST base so the pointer handed to InfoBarContainerView's
// constructor points at an already constructed subobject.
class StockInfoBarStrip : public infobars::InfoBarContainer::Delegate,
                          public InfoBarContainerView {
  METADATA_HEADER(StockInfoBarStrip, InfoBarContainerView)

 public:
  // `on_changed` re-places the strip: its bars changed or one is animating.
  explicit StockInfoBarStrip(base::RepeatingClosure on_changed)
      : InfoBarContainerView(this), on_changed_(std::move(on_changed)) {}
  StockInfoBarStrip(const StockInfoBarStrip&) = delete;
  StockInfoBarStrip& operator=(const StockInfoBarStrip&) = delete;
  ~StockInfoBarStrip() override = default;

  void Present(infobars::InfoBarManager* infobar_manager) {
    if (infobar_manager != manager()) {
      ChangeInfoBarManager(infobar_manager);
    }
  }

  // Whether the strip holds a bar that is opening or open. A bar's opening
  // animation is driven by its window's compositor (InfoBarView animates
  // through views::AnimationDelegateViews), so in a window of its own the
  // strip must show before its bars have any height, or they never get one.
  bool HasOpeningBar() const {
    return std::ranges::any_of(children(), [](const views::View* child) {
      const auto* const bar = views::AsViewClass<InfoBarView>(child);
      return bar && bar->target_height() > 0;
    });
  }

  // infobars::InfoBarContainer:
  void ChangeInfoBarManager(
      infobars::InfoBarManager* infobar_manager) override {
    // The stock implementation admits every infobar of the manager. Clear
    // through it, then admit the unowned ones the same way a new one is.
    InfoBarContainerView::ChangeInfoBarManager(nullptr);
    if (!infobar_manager) {
      return;
    }
    // An infobar is a view with one parent (on desktop every InfoBar is an
    // InfoBarView). One already in another container means two panes claim
    // one tab: refuse rather than take its views.
    for (infobars::InfoBar* infobar : infobar_manager->infobars()) {
      const views::View* const shown_in =
          static_cast<InfoBarView*>(infobar)->parent();
      if (shown_in && shown_in != this) {
        LOG(ERROR) << "tangent-stock-surfaces: an infobar of this tab is "
                      "already shown by another container; not presenting";
        return;
      }
    }
    scoped_observation_.Observe(infobar_manager);
    const std::vector<infobars::InfoBar*> infobars(
        infobar_manager->infobars().begin(), infobar_manager->infobars().end());
    for (infobars::InfoBar* infobar : infobars) {
      OnInfoBarAdded(infobar);
    }
  }

 protected:
  // infobars::InfoBarManager::Observer, through InfoBarContainerWithPriority:
  void OnInfoBarAdded(infobars::InfoBar* infobar) override {
    if (Shows(*infobar)) {
      InfoBarContainerView::OnInfoBarAdded(infobar);
    }
  }
  void OnInfoBarRemoved(infobars::InfoBar* infobar, bool animate) override {
    if (Shows(*infobar)) {
      InfoBarContainerView::OnInfoBarRemoved(infobar, animate);
    }
  }
  void OnInfoBarReplaced(infobars::InfoBar* old_infobar,
                         infobars::InfoBar* new_infobar) override {
    const bool old_shown = Shows(*old_infobar);
    const bool new_shown = Shows(*new_infobar);
    if (old_shown && new_shown) {
      InfoBarContainerView::OnInfoBarReplaced(old_infobar, new_infobar);
      return;
    }
    if (old_shown) {
      InfoBarContainerView::OnInfoBarRemoved(old_infobar, /*animate=*/false);
    }
    if (new_shown) {
      InfoBarContainerView::OnInfoBarAdded(new_infobar);
    }
  }

 private:
  // A bar whose delegate is already gone cannot be classified; it is handed
  // to the stock removal path, which tolerates a bar it never admitted.
  static bool Shows(const infobars::InfoBar& infobar) {
    return !infobar.delegate() ||
           !surfaces::IsOwnedInfoBar(*infobar.delegate());
  }

  // infobars::InfoBarContainer::Delegate: an infobar grew, shrank or is
  // animating; whoever places the strip re-places it.
  void InfoBarContainerStateChanged(bool is_animating) override {
    on_changed_.Run();
  }

  // views::View: a bar removed without animation never reports a state
  // change, and the removal's own invalidation is not seen to reach the
  // viewport (read back in the browser test), so the strip asks for the
  // re-place itself whenever its bars change.
  void ViewHierarchyChanged(
      const views::ViewHierarchyChangedDetails& details) override {
    InfoBarContainerView::ViewHierarchyChanged(details);
    if (details.parent == this) {
      on_changed_.Run();
    }
  }

  const base::RepeatingClosure on_changed_;
};

BEGIN_METADATA(StockInfoBarStrip)
END_METADATA

// A pane's dialog host: where TabDialogManager places a tab-modal dialog
// raised for the pane's tab (its position is relative to the widget's
// client area, which the viewport's TangentBrowserView fills, as the
// window's own GPUI-bound host assumes). The rect is the pane's page as last
// placed, below the stock strip. Owns no fact: Place() hands it the rect
// the layout computed and it tells its observers to re-place.
class PaneDialogHost : public web_modal::WebContentsModalDialogHost {
 public:
  explicit PaneDialogHost(views::View* host_view) : host_view_(host_view) {}
  PaneDialogHost(const PaneDialogHost&) = delete;
  PaneDialogHost& operator=(const PaneDialogHost&) = delete;
  ~PaneDialogHost() override {
    for (web_modal::ModalDialogHostObserver& observer : observers_) {
      observer.OnHostDestroying();
    }
  }

  void SetPage(const gfx::Rect& page) {
    if (page == page_) {
      return;
    }
    page_ = page;
    for (web_modal::ModalDialogHostObserver& observer : observers_) {
      observer.OnPositionRequiresUpdate();
    }
  }

  // web_modal::WebContentsModalDialogHost:
  gfx::NativeView GetHostView() const override {
    views::Widget* const widget = host_view_->GetWidget();
    return widget ? widget->GetNativeView() : gfx::NativeView();
  }
  gfx::Point GetDialogPosition(const gfx::Size& size) override {
    return gfx::Point(
        page_.x() + std::max(0, (page_.width() - size.width()) / 2),
        page_.y());
  }
  gfx::Size GetMaximumDialogSize() override { return page_.size(); }
  void AddObserver(web_modal::ModalDialogHostObserver* observer) override {
    observers_.AddObserver(observer);
  }
  void RemoveObserver(web_modal::ModalDialogHostObserver* observer) override {
    observers_.RemoveObserver(observer);
  }

 private:
  const raw_ptr<views::View> host_view_;
  gfx::Rect page_;
  base::ObserverList<web_modal::ModalDialogHostObserver> observers_;
};

PaneStockSurfaces::PaneStockSurfaces(views::View* host_view)
    : dialog_host_(std::make_unique<PaneDialogHost>(host_view)) {
  // The viewport's layout places the strip (Place).
  strip_ = host_view->AddChildView(
      std::make_unique<StockInfoBarStrip>(base::BindRepeating(
          [](views::View* view) { view->InvalidateLayout(); },
          base::Unretained(host_view))));
  auto anchor = std::make_unique<views::View>();
  anchor->SetCanProcessEventsWithinSubtree(false);
  anchor_ = host_view->AddChildView(std::move(anchor));
}

PaneStockSurfaces::~PaneStockSurfaces() = default;

web_modal::WebContentsModalDialogHost* PaneStockSurfaces::dialog_host() const {
  return dialog_host_.get();
}

void PaneStockSurfaces::Present(content::WebContents* contents) {
  strip_->Present(
      contents ? infobars::ContentInfoBarManager::FromWebContents(contents)
               : nullptr);
}

gfx::Rect PaneStockSurfaces::Place(const gfx::Rect& pane_page) {
  // The strip shows exactly while it holds a bar with height (stock
  // InfoBarContainerView::IsEmpty is the same preferred-height test).
  const int height = std::clamp(strip_->GetPreferredSize().height(), 0,
                                pane_page.height());
  strip_->SetVisible(height > 0);
  strip_->SetBounds(pane_page.x(), pane_page.y(), pane_page.width(), height);
  gfx::Rect page = pane_page;
  page.Inset(gfx::Insets::TLBR(height, 0, 0, 0));
  anchor_->SetBounds(page.x(), page.y(), page.width(), 0);
  dialog_host_->SetPage(page);
  return page;
}

bool PaneStockSurfaces::Owns(const views::View* view) const {
  return view && (view == strip_.get() || view == anchor_.get());
}

views::View* PaneStockSurfaces::strip() const {
  return strip_;
}

PeekStockInfoBars::PeekStockInfoBars(views::View* host_view)
    : host_view_(host_view) {}

PeekStockInfoBars::~PeekStockInfoBars() {
  // The strip's teardown removes its bars, which would ask to re-place.
  weak_factory_.InvalidateWeakPtrs();
  if (strip_) {
    strip_->Present(nullptr);
  }
  strip_ = nullptr;
  widget_.reset();
  delegate_.reset();
}

void PeekStockInfoBars::Present(content::WebContents* contents,
                                const gfx::Rect& page) {
  page_ = page;
  if (!widget_ && contents && host_view_->GetWidget()) {
    delegate_ = std::make_unique<views::WidgetDelegate>();
    delegate_->SetCanActivate(false);
    strip_ = delegate_->SetContentsView(
        std::make_unique<StockInfoBarStrip>(base::BindRepeating(
            &PeekStockInfoBars::Place, weak_factory_.GetWeakPtr())));
    views::Widget::InitParams params(
        views::Widget::InitParams::CLIENT_OWNS_WIDGET,
        views::Widget::InitParams::TYPE_POPUP);
    params.delegate = delegate_.get();
    params.parent = host_view_->GetWidget()->GetNativeView();
    params.name = "TangentPeekInfoBars";
    params.shadow_type = views::Widget::InitParams::ShadowType::kNone;
    widget_ = std::make_unique<views::Widget>();
    widget_->Init(std::move(params));
  }
  if (strip_) {
    strip_->Present(
        contents ? infobars::ContentInfoBarManager::FromWebContents(contents)
                 : nullptr);
  }
  Place();
}

void PeekStockInfoBars::Place() {
  if (!widget_ || !strip_) {
    return;
  }
  // An opening bar shows at least a pixel of the window so its animation
  // runs; each animation step re-places the window at the bar's new height.
  const int height = std::clamp(
      std::max(strip_->GetPreferredSize().height(),
               strip_->HasOpeningBar() ? 1 : 0),
      0, page_.height());
  // InfoBarContainerView starts hidden; whoever places it shows it, as
  // PaneStockSurfaces::Place does.
  strip_->SetVisible(height > 0);
  if (height <= 0 || !host_view_->GetWidget()) {
    widget_->Hide();
    return;
  }
  gfx::Rect bounds(page_.x(), page_.y(), page_.width(), height);
  views::View::ConvertRectToScreen(host_view_->GetWidget()->GetRootView(),
                                   &bounds);
  widget_->SetBounds(bounds);
  if (!widget_->IsVisible()) {
    widget_->ShowInactive();
  }
}

views::View* PeekStockInfoBars::strip_for_testing() const {
  return strip_;
}

}  // namespace tangent
