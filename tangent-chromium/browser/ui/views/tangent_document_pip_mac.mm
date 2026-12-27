// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_document_pip_mac.h"

#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>

#include "chrome/browser/ui/views/overlay/constants.h"
#include "ui/compositor/layer.h"
#include "ui/gfx/geometry/rounded_corners_f.h"
#include "ui/views/view.h"
#include "ui/views/widget/widget.h"

namespace tangent {

void ApplyDocumentPipWindowStyleMac(views::Widget* widget) {
  if (!widget) {
    return;
  }

  if (views::View* root = widget->GetRootView()) {
    if (!root->layer()) {
      root->SetPaintToLayer(ui::LAYER_TEXTURED);
    }
    if (ui::Layer* layer = root->layer()) {
      layer->SetMasksToBounds(true);
      layer->SetRoundedCornerRadius(
          gfx::RoundedCornersF(kTangentPipCornerRadius));
      layer->SetIsFastRoundedCorner(true);
    }
  }

  NSWindow* window = widget->GetNativeWindow().GetNativeNSWindow();
  if (!window) {
    return;
  }

  [window setOpaque:NO];
  [window setBackgroundColor:[NSColor clearColor]];
  [window setHasShadow:YES];
  [window setAccessibilitySubrole:NSAccessibilityUnknownSubrole];
  [window setAccessibilityRoleDescription:@"floating picture in picture"];
  [window setHidesOnDeactivate:NO];

  NSWindowCollectionBehavior behavior = [window collectionBehavior];
  behavior &= ~NSWindowCollectionBehaviorManaged;
  behavior |= NSWindowCollectionBehaviorTransient |
              NSWindowCollectionBehaviorCanJoinAllSpaces |
              NSWindowCollectionBehaviorFullScreenAuxiliary |
              NSWindowCollectionBehaviorIgnoresCycle;
  [window setCollectionBehavior:behavior];

  if (NSView* content_view = [window contentView]) {
    [content_view setWantsLayer:YES];
    if (CALayer* layer = [content_view layer]) {
      layer.cornerRadius = kTangentPipCornerRadius;
      layer.cornerCurve = kCACornerCurveContinuous;
      layer.masksToBounds = YES;
    }
  }
}

}  // namespace tangent
