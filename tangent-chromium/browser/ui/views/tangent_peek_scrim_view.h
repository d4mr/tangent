// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_SCRIM_VIEW_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_SCRIM_VIEW_H_

#include "third_party/skia/include/core/SkColor.h"
#include "ui/base/metadata/metadata_header_macros.h"
#include "ui/views/view.h"

namespace tangent {

// The Peek scrim as a NATIVE between-page layer: a solid-colour ui::Layer that
// TangentBrowserViewLayout lays at the island content rect and orders above
// every island content view (anchor page, pane hosts, devtools dock) and below
// the Peek page's host — so it dims exactly the receded anchor page and nothing
// that GPUI paints.
//
// It owns no fact. The colour is the one GPUI reports per tick through
// TangentBrowserView::SetGpuiPeekPresentation (alpha already recede-scaled;
// 0 = no scrim); GPUI owns the clock. Input-inert: the Peek input claim
// (UpdatePeekInputClaim) is unchanged by this view — it paints, it never
// hit-tests. The layout gives it the same recede transform as the island
// content so it covers the page exactly while the island shrinks.
class TangentPeekScrimView : public views::View {
  METADATA_HEADER(TangentPeekScrimView, views::View)

 public:
  TangentPeekScrimView();
  TangentPeekScrimView(const TangentPeekScrimView&) = delete;
  TangentPeekScrimView& operator=(const TangentPeekScrimView&) = delete;
  ~TangentPeekScrimView() override;

  // Apply the reported scrim colour. Visible iff alpha > 0.
  void SetScrimColor(SkColor color);
  SkColor scrim_color() const { return color_; }

 private:
  SkColor color_ = SK_ColorTRANSPARENT;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_PEEK_SCRIM_VIEW_H_
