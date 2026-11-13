// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_peek_scrim_view.h"

#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/compositor/layer.h"
#include "ui/compositor/layer_solid_color.h"
#include "ui/compositor/layer_type.h"
#include "ui/views/accessibility/view_accessibility.h"

namespace tangent {

TangentPeekScrimView::TangentPeekScrimView() {
  // Input policy is GPUI's claim (TangentPeekPresentation::UpdateInputClaim);
  // this view must never take a hit-test from the page beneath it.
  SetCanProcessEventsWithinSubtree(false);
  // A solid-colour layer: no paint callback, the compositor fills the
  // (transformed, rounded) bounds with the reported colour. Same technique
  // as the devtools ScrimView, minus the theme-colour indirection — the
  // colour is a reported fact, not a derived one.
  // NOTE: never SetFillsBoundsOpaquely on a solid-colour layer — ui::Layer
  // CHECKs on it; a solid-colour layer derives its opaqueness from the
  // colour's alpha (LayerSolidColor::SetColorFromAnimation).
  SetPaintToLayer(ui::LAYER_SOLID_COLOR);
  layer()->AsSolidColor()->SetColor(SkColor4f::FromColor(color_));
  GetViewAccessibility().SetIsInvisible(true);
  SetVisible(false);
}

TangentPeekScrimView::~TangentPeekScrimView() = default;

void TangentPeekScrimView::SetScrimColor(SkColor color) {
  if (color_ == color) {
    return;
  }
  color_ = color;
  if (ui::Layer* scrim_layer = layer()) {
    scrim_layer->AsSolidColor()->SetColor(SkColor4f::FromColor(color_));
  }
  SetVisible(SkColorGetA(color_) > 0);
}

BEGIN_METADATA(TangentPeekScrimView)
END_METADATA

}  // namespace tangent
