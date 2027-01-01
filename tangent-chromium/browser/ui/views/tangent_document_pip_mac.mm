// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_document_pip_mac.h"

#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>

#include <memory>

#include "base/functional/bind.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/views/frame/picture_in_picture_browser_frame_view.h"
#include "chrome/browser/ui/views/overlay/constants.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/ui/views/tangent_pip_gestures.h"
#include "tangent/browser/ui/views/tangent_pip_motion.h"
#include "ui/compositor/layer.h"
#include "ui/gfx/geometry/rounded_corners_f.h"
#include "ui/views/view.h"
#include "ui/views/widget/widget.h"

namespace tangent {

namespace {

class DocumentPipGestures : public PipGestureWindow {
 public:
  explicit DocumentPipGestures(PictureInPictureBrowserFrameView* frame)
      : frame_(frame), motion_(frame->GetWidget()) {}

  NSWindow* PipWindow() override {
    return frame_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  }
  PipMotion& Motion() override { return motion_; }
  bool KeepsFingersAt(const gfx::Point&) override { return false; }
  content::RenderWidgetHost* PageAt(const gfx::Point& point) override {
    if (point.y() < frame_->GetTopAreaHeight()) {
      return nullptr;
    }
    BrowserView* view = BrowserView::GetBrowserViewForNativeWindow(
        frame_->GetWidget()->GetNativeWindow());
    content::WebContents* page = view ? view->GetActiveWebContents() : nullptr;
    return page && !page->IsCrashed()
               ? page->GetPrimaryMainFrame()->GetRenderWidgetHost()
               : nullptr;
  }
  void BeginPinch() override {
    motion_.BeginPinch(
        frame_->GetMinimumSize(), frame_->GetMaximumSize(),
        gfx::SizeF(frame_->GetWidget()->GetWindowBoundsInScreen().size()));
  }
  void Moved() override {}

 private:
  const raw_ptr<PictureInPictureBrowserFrameView> frame_;
  PipMotion motion_;
  PipGestures gestures_{this};
};

}  // namespace

base::ScopedClosureRunner LetTwoFingersMoveDocumentPip(
    PictureInPictureBrowserFrameView* frame) {
  return base::ScopedClosureRunner(base::DoNothingWithBoundArgs(
      std::make_unique<DocumentPipGestures>(frame)));
}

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
