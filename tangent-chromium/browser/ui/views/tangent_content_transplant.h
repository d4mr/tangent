// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_

#include <array>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <vector>

#include "base/callback_list.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/timer/timer.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/rect.h"
#include "url/gurl.h"

class Browser;
class BrowserWindowInterface;

namespace content {
class WebContents;
}

namespace views {
class NativeViewHost;
class View;
} // namespace views

namespace web_modal {
class WebContentsModalDialogHost;
} // namespace web_modal

namespace tangent {

class PaneStockSurfaces;
class PeekNativeLayer;
class PeekStockInfoBars;
class TangentBrowserView;

// One pane of a requested transplant presentation: the contents and the
// hidden Browser that owns it NOW (derived by the caller, never cached here).
struct TransplantPane {
  raw_ptr<content::WebContents> contents = nullptr;
  raw_ptr<Browser> home = nullptr;
};

// Read-back receipt for the native presentation, taken from AppKit at the
// return point: `panes` are the recorded contents in slot order, and
// `verified` means every one of them has its NSView parented in this
// viewport's island window and bound to its pane's NativeViewHost. Every
// checked replace commits only on a receipt that shows exactly what it was
// asked to attach.
struct AttachmentReceipt {
  bool verified = false;
  size_t pane_count = 0;
  int active_pane = 0;
  std::array<raw_ptr<content::WebContents>, 2> panes{};
};

// Complete immutable identity for one native Peek attachment request.
struct PeekAttachmentTarget {
  uint64_t generation = 0;
  std::array<uint8_t, 16> anchor_tab_id{};
  std::array<uint8_t, 16> peek_tab_id{};
  raw_ptr<content::WebContents> contents = nullptr;
  raw_ptr<Browser> home = nullptr;
};

// Observable receipt for a Peek native effect. This is intentionally richer
// than a success boolean: callers can prove the exact target, parentage,
// visibility and geometry established (or restored) by the operation.
struct PeekAttachmentReceipt {
  PeekAttachmentTarget target;
  gfx::Rect bounds;
  int corner_radius = 0;
  bool attached = false;
  bool parent_verified = false;
  bool visibility_verified = false;
  // The NSView's actual widget-space frame equals `bounds`. `bounds` alone is
  // the presenter's own claim copied back out (a tautology); the AppKit frame
  // is the observable effect. Only meaningful while attached — NativeViewHost
  // positions the NSView during layout, so callers must force layout before
  // reading a receipt they intend to verify.
  bool frame_verified = false;

  bool verified() const {
    return parent_verified && visibility_verified &&
           (!attached || frame_verified);
  }
};

// Per-viewport checked-effect adapter for Peek's native overlay. It owns
// no logical Peek fact: WorkspaceState remains the authority for existence
// and placement. TransplantController owns exactly one alongside its bounded
// ordinary one/two-pane presenter.
//
// The Peek page is NOT a views-hosted pane: it is hosted bare by a
// PeekNativeLayer — one AppKit view sorted ABOVE the GPUI overlay — that
// carries the page, its plate, the link snapshot, its corners and its
// open/close motion. The card's bar, the scrim and the controls stay GPUI paint
// in the overlay below; the window's receded strip can never paint over the
// Peek page because nothing in the overlay can.
class PeekOverlayPresenter {
public:
  explicit PeekOverlayPresenter(TangentBrowserView *host_view);
  PeekOverlayPresenter(const PeekOverlayPresenter &) = delete;
  PeekOverlayPresenter &operator=(const PeekOverlayPresenter &) = delete;
  ~PeekOverlayPresenter();

  PeekAttachmentReceipt Attach(const PeekAttachmentTarget &target,
                               const gfx::Rect &bounds, int corner_radius);
  PeekAttachmentReceipt Park(const PeekAttachmentTarget &target);
  PeekAttachmentReceipt SetBounds(const PeekAttachmentTarget &target,
                                  const gfx::Rect &bounds, int corner_radius);
  // Re-take the receipt for the current attachment without mutating it —
  // for post-layout verification (frame_verified reads the layer's frame).
  PeekAttachmentReceipt VerifyAttached() const;

  // GPUI's per-tick presentation (docs/peek.md): the Peek PAGE's PRESENTED rect
  // in the same window-logical coordinates as `bounds()` (empty or equal =
  // identity), the link snapshot's opacity, and the opaque plate under the page
  // / snapshot. Applied as the layer's scale-to-fill transform, the snapshot
  // layer's opacity, and the layer's background. Stored so an attach applies it
  // immediately.
  void SetPresentation(const gfx::Rect &presented, float snapshot_alpha,
                       SkColor plate);
  // The clicked link's PNG for the open's first frames (empty = none),
  // pushed by TangentTabsProjection::SyncPeeks with each projection.
  // Reset on detach.
  void SetSnapshot(const std::vector<uint8_t> &png);
  // Re-pin the layer's frame and every layer fact after bounds settle
  // (TangentBrowserViewLayout::Layout).
  void ApplyLayout();

  bool is_attached() const { return attached_; }
  const PeekAttachmentTarget &target() const { return target_; }
  // The attached Peek page's unowned infobars.
  PeekStockInfoBars *stock_infobars_for_testing() const {
    return stock_infobars_.get();
  }
  const gfx::Rect &bounds() const { return bounds_; }
  int corner_radius() const { return corner_radius_; }

private:
  class ContentsObserver;

  bool Matches(const PeekAttachmentTarget &target) const;
  void DetachWithoutReceipt();
  void OnContentsDestroyed(content::WebContents *contents);
  // A discard is replacing the Peek's contents. The logical Peek survives:
  // the presenter follows the replacement and re-attaches it one task later,
  // once Chromium has copied its history (FinishDiscardRebind).
  void OnContentsAboutToBeDiscarded(content::WebContents *old_contents,
                                    content::WebContents *new_contents);
  void FinishDiscardRebind(uint64_t generation,
                           base::WeakPtr<content::WebContents> contents);
  // The attached Peek page has something to show (first visually-non-empty
  // paint, or the load completed): the layer may show it. Idempotent.
  void OnContentsPainted(content::WebContents *contents);
  // The content NSView's height in DIP: the flip constant for layer frames.
  int SuperviewHeight() const;

  raw_ptr<TangentBrowserView> tangent_view_;
  std::unique_ptr<PeekNativeLayer> layer_;
  // Presented the attached Peek's tab where the attachment changes.
  std::unique_ptr<PeekStockInfoBars> stock_infobars_;
  PeekAttachmentTarget target_;
  gfx::Rect bounds_;
  int corner_radius_ = 0;
  bool attached_ = false;
  gfx::Rect presented_;
  float snapshot_alpha_ = 0.0f;
  SkColor plate_color_ = SK_ColorBLACK;
  std::vector<uint8_t> snapshot_png_;
  // Whether the attached page has painted (shown) — reset with the attachment.
  bool page_painted_ = false;
  std::unique_ptr<ContentsObserver> observer_;
  base::WeakPtrFactory<PeekOverlayPresenter> weak_factory_{this};
};

// View-transplant machinery (Architecture B), generalized to one or two panes
//. Reparents the tab NSViews of a hidden, foreign-profile Browser
// into the single visible Tangent window's content island, using the same
// ViewsHostable / NativeViewHost path that tab-drag-between-windows rides.
// See tangent_content_transplant.mm for the attach/detach contract.
//
// Owned by TangentBrowserView (the "host" window). Creates per-pane
// NativeViewHost children of that view (the second lazily, on the first split
// attach); the layout positions pane 0 at the island rect for a Single
// presentation and both panes side-by-side (host split visual ratio) for a
// Split.
//
// Lifetime contract: each pane's contents is held ACROSS TIME while it lives in
// a Browser this controller does not own — so it is observed, never trusted. A
// per-pane WebContentsObserver invalidates that pane the instant the contents
// is destroyed outside our own close paths (home window closed, renderer
// window.close(), profile teardown). This prevents a use after free
// (SyncTabsToGpui calling into a freed transplanted WebContents).
//
// There is deliberately NO cached home Browser: the owning Browser is derived
// fresh at use via the tab's own Chromium relationship (`OwningBrowserOf`,
// tab-model.md — a cached copy with no write path on cross-host moves would go
// stale).
class TransplantController {
public:
  // `host_view` must already be in a Widget (call from AddedToWidget). Adds
  // the primary transplant NativeViewHost as a child of `host_view`.
  explicit TransplantController(TangentBrowserView *host_view);
  TransplantController(const TransplantController &) = delete;
  TransplantController &operator=(const TransplantController &) = delete;
  ~TransplantController();

  // Checked presentation replace to a SINGLE pane (docs/tab-model.md,
  // "Operations"): detach the current transplant (all panes — a displayed split
  // collapses), attach `new_contents` (a tab of `new_home`) WITHOUT focusing.
  // On failure, restoring the previous presentation is best effort because its
  // contents may have died. `previous_restored` reports whether it came back
  // whole so the coordinator can degrade to Landing when needed.
  bool ReplaceAttached(content::WebContents *new_contents, Browser *new_home,
                       bool *previous_restored = nullptr);

  // Checked presentation replace to a TWO-PANE SPLIT (Phase 3.5). `panes` is
  // the host split's visual order (pane 0 left); `active_pane` selects which
  // pane commands/dialogs/focus target; `split_ratio` is the host split's
  // SplitTabVisualData ratio (pane 0's share of the island width), cached
  // here for the layout. Never focuses — the backend focuses post-commit.
  // Checked-effect discipline: BOTH panes attach before success is reported;
  // on any failure restoration is best effort and reported through
  // `previous_restored`. Re-requesting the currently attached split is a
  // cheap no-op that still adopts `active_pane` and `split_ratio`.
  bool ReplaceAttachedSplit(const std::array<TransplantPane, 2> &panes,
                            int active_pane, double split_ratio,
                            bool *previous_restored = nullptr);

  // Restore the current transplant (every pane) to its home hidden window.
  // Returns the read-back receipt: no pane is recorded, no pane host holds a
  // native view, and no contents detached here is still parented in the
  // island window. A no-op (nothing attached) is a verified detach.
  bool Detach();

  bool has_transplant() const { return pane_contents(0) || pane_contents(1); }
  bool is_split() const { return pane_contents(0) && pane_contents(1); }
  size_t pane_count() const {
    return static_cast<size_t>(pane_contents(0) != nullptr) +
           static_cast<size_t>(pane_contents(1) != nullptr);
  }
  int active_pane() const { return active_pane_; }
  double split_ratio() const { return split_ratio_; }

  // The ACTIVE pane's contents (pane 0 for a Single) — existing callers'
  // semantics: commands, dialogs, URL loads, and focus target the active
  // pane. Null when nothing is attached.
  content::WebContents *transplanted_contents() const;
  content::WebContents *pane_contents(int pane) const;
  // True only when the pane's recorded contents NSView is actually parented
  // in this viewport's native window. A stale slot whose view was reparented
  // elsewhere therefore fails attachment agreement.
  bool pane_is_attached(int pane) const;

  // The Browser that owns `contents` NOW, derived via
  // TabInterface::GetBrowserWindowInterface (tab-model.md — never a BrowserList
  // scan, never a cached copy). Null while the tab is mid detach/insert (no
  // owner) or the owner is closing; callers fail closed for that interval.
  static Browser *OwningBrowserOf(content::WebContents *contents);

  // Navigate the ACTIVE pane's contents (Cmd+L / palette while a foreign
  // space is shown). No-op if no transplant is active.
  void LoadInCurrent(const GURL &url);

  // The NativeViewHost the layout positions for `pane`. Pane 0 is created at
  // construction (never null); pane 1 is lazy — null until the first split
  // attach.
  views::View *pane_host_view(int pane) const;
  PeekOverlayPresenter *peek_presenter() const { return peek_.get(); }

  // Where `pane` shows the Chromium surfaces Tangent does not own: the strip of
  // its tab's unowned infobars and the anchor unowned bubbles hang from. Each
  // pane's follow its attachment: set where the pane attaches, released where
  // it detaches or its contents dies. Null for pane 1 until its host exists.
  PaneStockSurfaces *stock_surfaces(int pane) const;
  // The anchor an unowned bubble raised for `contents` hangs from: that of
  // the pane showing it, checked against AppKit (pane_is_attached). Null
  // when no pane of this viewport shows `contents`.
  views::View *StockAnchorFor(content::WebContents *contents) const;
  // Where a tab-modal dialog raised for `contents` is placed: the dialog
  // host of the pane showing it, under the same AppKit check. Null when no
  // pane of this viewport shows `contents`.
  web_modal::WebContentsModalDialogHost *
  StockDialogHostFor(content::WebContents *contents) const;
  // Whether `view` is one of the panes' stock-surface views.
  bool OwnsStockSurfaceView(const views::View *view) const;

  // Makes the pane showing `contents` host the view its engine presents (its
  // WebKit surface, or its own view) and reads the attachment back. Only the
  // content-engine gateway calls these.
  bool SyncPaneNativeView(content::WebContents *contents);
  // The carrier now in the tab model takes over its pane's stock surfaces,
  // dialog routing and visibility.
  bool CompleteCarrierAttach(content::WebContents *carrier);

  // Whether the island's Chromium compositor layer should stay hidden while
  // transitioning to a new tab (waiting for a cold/discarded tab's first paint
  // or for the compositor to present the new attachment's frame so the old
  // tab's pixels never linger on screen).
  bool ShouldHideCompositorForTransition() const;

  // The next attachment read-back reports what AppKit would if the island
  // did not show the attached panes (their NSViews parented elsewhere).
  void FailNextAttachmentReadBackForTesting();

private:
  class PaneObserver;

  struct Pane {
    raw_ptr<views::NativeViewHost> host = nullptr; // owned by the view tree
    raw_ptr<content::WebContents> contents = nullptr;
    std::unique_ptr<PaneObserver> observer;
    // Created with `host`; its views are owned by the view tree too.
    std::unique_ptr<PaneStockSurfaces> stock;
    // True when a cold/discarded Chromium tab was just attached and has not
    // yet produced its first visually non-empty paint or completed loading.
    bool awaiting_first_paint = false;
  };

  // Saved previous presentation for the both-or-nothing restore.
  struct SavedPresentation {
    std::array<TransplantPane, 2> panes;
    int active_pane = 0;
    bool split = false;
  };

  // The per-pane attach primitive (never focuses): steps 1–3 of the attach
  // contract (home unbind invariant, NSView reparent + VISIBLE assert,
  // discarded-tab reload, JS-dialog rewire). Fails without side effects when
  // the contents has no native view or the pane is occupied.
  bool AttachPane(int pane, content::WebContents *contents, Browser *home);
  // The per-pane detach primitive: NSView back to parentless, role-aware
  // re-bind or explicit HIDDEN, JS-dialog unwire.
  void DetachPane(int pane);
  // Lazily creates pane 1's NativeViewHost.
  void EnsureSecondaryHost();

  SavedPresentation CapturePresentation() const;
  // Best-effort re-attach of a captured presentation (each pane re-validated
  // against its home model). Used only on a failed replace.
  bool RestorePresentation(const SavedPresentation &saved);

  // The pure read-back: what AppKit shows in the island now. No effects.
  AttachmentReceipt ReadAttached() const;
  // ReadAttached, then re-asserts VISIBLE for a correctly parented pane. A
  // foreign parent is logged but never repaired.
  AttachmentReceipt ReassertAttached();

  // A pane's contents is being destroyed outside our own Detach-first close
  // paths. Drops that pane's NSView and pointers BEFORE they dangle,
  // promotes a surviving pane to the primary slot, then lets the host view
  // re-orchestrate (deferred).
  void OnPaneContentsDestroyed(content::WebContents *contents);
  // A WebKit carrier is replacing this pane's contents, whose surface the
  // pane already hosts: the pane follows the tab, with no native change.
  void OnPaneContentsReplacedByCarrier(content::WebContents *old_contents,
                                       content::WebContents *carrier);
  // A pane's page took focus: the inactive pane of a split asks its view to
  // make it the active one.
  void OnPaneContentsFocused(content::WebContents *contents);
  // A pane navigated (e.g., entering or leaving Secant-rendered
  // `tangent://settings`): sync native pane visibility.
  void OnPaneNavigationChanged(content::WebContents *contents);
  // A cold/discarded pane completed its first visually non-empty paint (or
  // finished loading): advance the compositor reveal once all attached panes
  // are ready.
  void OnPanePainted(content::WebContents *contents);

  bool HasUnpaintedPane() const;
  void BeginTransitionReveal();
  void RequestCompositorReveal();
  void OnPaintFailsafeTimeout();
  void FinishCompositorReveal(uint64_t expected_generation);

  raw_ptr<TangentBrowserView> host_view_;
  std::array<Pane, 2> panes_;
  std::unique_ptr<PeekOverlayPresenter> peek_;
  int active_pane_ = 0;
  double split_ratio_ = 0.5;
  bool awaiting_compositor_commit_ = false;
  uint64_t reveal_generation_ = 0;
  base::OneShotTimer paint_failsafe_timer_;
  base::OneShotTimer compositor_failsafe_timer_;
  mutable bool fail_next_read_back_for_testing_ = false;
  base::CallbackListSubscription webkit_focus_subscription_;
  base::WeakPtrFactory<TransplantController> weak_factory_{this};
};

} // namespace tangent

#endif // TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_
