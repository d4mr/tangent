// Copyright 2026 The Tangent Authors

#include "tangent/browser/ui/views/tangent_native_view_host.h"

#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/compositor/layer.h"
#include "ui/gfx/geometry/transform.h"

namespace tangent {

TangentNativeViewHost::TangentNativeViewHost() = default;

TangentNativeViewHost::~TangentNativeViewHost() = default;

// static
gfx::Rect TangentNativeViewHost::FrameInWidget(const views::View& host) {
  // Mirror View::ConvertRectToParent for the host itself with an identity
  // transform (contents bounds offset to the host's mirrored position), then
  // let the ancestors convert the rest of the way. This is byte-for-byte what
  // NativeViewHost::Layout computes under Layout() below.
  gfx::Rect in_parent = host.GetContentsBounds();
  in_parent.Offset(host.GetMirroredPosition().OffsetFromOrigin());
  const views::View* parent = host.parent();
  return parent ? parent->ConvertRectToWidget(in_parent) : in_parent;
}

void TangentNativeViewHost::Layout(PassKey) {
  // Hide the presentation transform from the geometry walk for the duration
  // of the superclass layout. ui::Layer::SetTransform with no animator
  // duration is immediate; the compositor sees the original transform again
  // before this frame commits, so nothing is drawn untransformed.
  ui::Layer* const host_layer = layer();
  const gfx::Transform presentation =
      host_layer ? host_layer->transform() : gfx::Transform();
  const bool presented = host_layer && !presentation.IsIdentity();
  if (presented) {
    host_layer->SetTransform(gfx::Transform());
  }
  LayoutSuperclass<views::NativeViewHost>(this);
  if (presented) {
    host_layer->SetTransform(presentation);
  }
}

BEGIN_METADATA(TangentNativeViewHost)
END_METADATA

}  // namespace tangent
