// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_NATIVE_VIEW_HOST_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_NATIVE_VIEW_HOST_H_

#include "ui/base/metadata/metadata_header_macros.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/views/controls/native/native_view_host.h"

namespace tangent {

// A NativeViewHost whose hosted native view geometry is independent of the
// host's own layer transform.
//
// Tangent drives native content through layer transforms that are PURE
// PRESENTATION: the island recede (every page card scales in behind an open
// Peek, tangent_browser_view_layout.cc ApplyContentRecede) and the Peek
// open/close melt (the Peek page scales between its link rect and its settled
// card, PeekOverlayPresenter::ApplyPresentation). views::NativeViewHost::Layout
// positions the hosted NSView with View::ConvertRectToWidget, which folds the
// view's own layer transform into the widget-space rect. Left alone, that
// leaks presentation into AppKit geometry in two ways:
//
//  - any layout that runs while a transform is live MOVES AND RESIZES the
//    hosted WebContents NSView to the transformed rect -- the page reflows
//    to a third of its width mid-melt, or to the receded size behind a Peek;
//  - the Peek attachment receipt's "expected frame" then agrees with the
//    NSView's real frame only if a layout happened to run since the last
//    transform change. At the end of the close melt it does not, the receipt
//    reads unverified, and the host rejects the dismiss.
//
// The contract this class makes true: the hosted native view's frame is
// ALWAYS the host's untransformed bounds in widget space (FrameInWidget),
// whatever transform its layer carries at the time of the layout. The layer
// transform scales pixels in the compositor and nothing else. Every Tangent
// NativeViewHost that can carry a presentation transform (the transplant
// panes and the Peek host) is one of these.
class TangentNativeViewHost : public views::NativeViewHost {
  METADATA_HEADER(TangentNativeViewHost, views::NativeViewHost)

 public:
  TangentNativeViewHost();
  TangentNativeViewHost(const TangentNativeViewHost&) = delete;
  TangentNativeViewHost& operator=(const TangentNativeViewHost&) = delete;
  ~TangentNativeViewHost() override;

  // The widget-space rect NativeViewHost::Layout positions the hosted view at
  // under this class: the host's contents bounds converted through its
  // ANCESTORS only, its own layer transform excluded. Receipts that compare
  // the hosted view's real frame against the host's claim compare against
  // this and nothing else (PeekOverlayPresenter::Receipt).
  static gfx::Rect FrameInWidget(const views::View& host);

  // views::NativeViewHost:
  void Layout(PassKey) override;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_NATIVE_VIEW_HOST_H_
