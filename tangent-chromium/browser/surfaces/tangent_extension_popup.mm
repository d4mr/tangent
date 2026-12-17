// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_extension_popup.h"

#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/message_loop/message_pump_apple.h"
#include "base/task/single_thread_task_runner.h"
#include "chrome/browser/devtools/devtools_window.h"
#include "chrome/browser/extensions/extension_view_host.h"
#include "chrome/browser/ui/extensions/extension_popup_types.h"
#include "components/javascript_dialogs/app_modal_dialog_queue.h"
#include "components/web_modal/web_modal_utils.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
#include "extensions/common/extension.h"
#include "ui/views/view.h"
#include "ui/views/widget/widget.h"

// The popup page's layer: a view in the window's content view that answers
// -tangentAboveOverlay, so Chromium's patched SubviewSorter keeps it above
// the GPUI chrome (prompts.patch), and AppKit hit-tests it first.
// Unflipped, like its superview: the flip lives in Place.
@interface TangentExtensionPopupLayerView : NSView
@end

@implementation TangentExtensionPopupLayerView

- (BOOL)tangentAboveOverlay {
  return YES;
}

@end

namespace tangent::surfaces {

// The layer and the page view it hosts. Destroying it takes both out of the
// window, the page first, so the WebContents sees its view leave.
struct ExtensionPopupPanel::Layer {
  Layer() {
    view = [[TangentExtensionPopupLayerView alloc] initWithFrame:NSZeroRect];
    view.wantsLayer = YES;
    // The panel hangs from the top: a window resize keeps its top edge.
    view.autoresizingMask = NSViewMinYMargin;
  }
  ~Layer() {
    [NSEvent removeMonitor:monitor];
    [page removeFromSuperview];
    [view removeFromSuperview];
  }

  // AppKit can keep routing presses to the previous view after navigation,
  // even when the window's hit test already returns the new renderer. Resolve
  // the live target on each down, then keep the drag and up with that press.
  // Return nil only for events actually delivered, so no click fires twice.
  void TrackInput(base::WeakPtr<ExtensionPopupPanel> popup) {
    monitor = [NSEvent
        addLocalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown |
                                              NSEventMaskLeftMouseDragged |
                                              NSEventMaskLeftMouseUp
        handler:^NSEvent*(NSEvent* event) {
          if (!popup || popup->closed_ || !popup->shown_) {
            return event;
          }
          return popup->layer_->RouteMouse(event, popup->host_->host_contents());
        }];
  }

  NSEvent* RouteMouse(NSEvent* event, content::WebContents* contents) {
    NSWindow* window = page.window;
    if (!window || event.window != window) {
      return event;
    }
    NSView* renderer = contents->GetContentNativeView().GetNativeNSView();
    if (event.type == NSEventTypeLeftMouseDown) {
      pressed = nil;
      if (!window.keyWindow || window.attachedSheet || NSApp.modalWindow ||
          !renderer || ![renderer isDescendantOf:page] ||
          web_modal::WebContentsHasActiveWebModal(contents) ||
          javascript_dialogs::AppModalDialogQueue::GetInstance()->HasActiveDialog()) {
        return event;
      }
      NSView* root = window.contentView;
      NSPoint point = [root.superview convertPoint:event.locationInWindow
                                          fromView:nil];
      if ([root hitTest:point] != renderer) {
        return event;
      }
      contents->Focus();
      pressed = renderer;
      [renderer mouseDown:event];
    } else if (!renderer || pressed != renderer) {
      return event;
    } else if (event.type == NSEventTypeLeftMouseUp) {
      pressed = nil;
      [renderer mouseUp:event];
    } else {
      [renderer mouseDragged:event];
    }
    return nil;
  }

  TangentExtensionPopupLayerView* __strong view = nil;
  NSView* __strong page = nil;
  NSView* __weak pressed = nil;
  id __strong monitor = nil;
};

// The panel itself observes the extension document, a different page.
class ExtensionPopupPanel::ActionPageObserver
    : public content::WebContentsObserver {
 public:
  ActionPageObserver(ExtensionPopupPanel* panel, content::WebContents* page)
      : WebContentsObserver(page), panel_(panel) {}

  void OnVisibilityChanged(content::Visibility visibility) override {
    if (visibility == content::Visibility::HIDDEN) {
      panel_->Close();
    }
  }
  void WebContentsDestroyed() override { panel_->Close(); }

 private:
  raw_ptr<ExtensionPopupPanel> panel_;
};

ExtensionPopupPanel::ExtensionPopupPanel(
    Owner* owner,
    views::Widget* window,
    content::WebContents* action_page,
    std::unique_ptr<extensions::ExtensionViewHost> host)
    : action_page_(std::make_unique<ActionPageObserver>(this, action_page)),
      owner_(owner),
      window_(window),
      host_(std::move(host)),
      loaded_(host_->has_loaded_once()) {
  Observe(host_->host_contents());
  host_->set_view(this);
  host_->SetCloseHandler(base::BindOnce(
      [](base::WeakPtr<ExtensionPopupPanel> popup, extensions::ExtensionHost*) {
        if (popup) {
          popup->Close();
        }
      },
      weak_factory_.GetWeakPtr()));
  registry_observation_.Observe(
      extensions::ExtensionRegistry::Get(host_->browser_context()));
  host_->CreateRendererSoon();
}

ExtensionPopupPanel::~ExtensionPopupPanel() {
  // Nothing the host says while it goes reaches the owner.
  closed_ = true;
  layer_.reset();
  host_.reset();
}

void ExtensionPopupPanel::Place(const gfx::Rect& bounds, int radius) {
  NSView* content = window_->GetNativeView().GetNativeNSView();
  NSView* page = host_->host_contents()->GetNativeView().GetNativeNSView();
  VLOG(1) << "tangent extension popup: placed " << bounds.ToString()
          << " for " << size_.ToString() << (loaded_ ? "" : " (loading)");
  // A place for another size is a frame GPUI drew before this size reached
  // it: the next one fits.
  if (closed_ || !loaded_ || bounds.size() != size_ || !content || !page) {
    return;
  }
  if (!layer_) {
    layer_ = std::make_unique<Layer>();
    layer_->TrackInput(weak_factory_.GetWeakPtr());
  }
  // GPUI owns the motion: the layer shows this frame's place now.
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  NSView* view = layer_->view;
  if (view.superview != content) {
    [content addSubview:view positioned:NSWindowAbove relativeTo:nil];
  }
  if (page.superview != view) {
    [page removeFromSuperview];
    [view addSubview:page];
    page.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    layer_->page = page;
  }
  // The views root's height, not the content view's bounds (stale inside a
  // resize), flips the top-down place into AppKit's bottom-up content view.
  const int height = window_->GetRootView()->height();
  view.frame = NSMakeRect(bounds.x(), height - bounds.bottom(), bounds.width(),
                          bounds.height());
  page.frame = view.bounds;
  // AppKit may hand the view a new layer as it moves; set it every time.
  view.layer.masksToBounds = YES;
  view.layer.cornerRadius = radius;
  [CATransaction commit];
  if (!shown_) {
    shown_ = true;
    host_->host_contents()->WasShown();
  }
  FocusIfShown();
}

bool ExtensionPopupPanel::FocusIfShown() {
  if (closed_ || !shown_ || !layer_->page.window) {
    return false;
  }
  auto* contents = host_->host_contents();
  NSWindow* window = layer_->page.window;
  if (!window.attachedSheet && !web_modal::WebContentsHasActiveWebModal(contents) &&
      !javascript_dialogs::AppModalDialogQueue::GetInstance()->HasActiveDialog()) {
    contents->Focus();
  }
  return true;
}

void ExtensionPopupPanel::DidFinishNavigation(
    content::NavigationHandle* navigation) {
  if (!shown_ || closed_ || !navigation->HasCommitted() ||
      !navigation->IsInPrimaryMainFrame()) {
    return;
  }
  // The panel can keep exactly the same bounds across a renderer swap or
  // a client-side route change. No Place arrives in that case. Restore the
  // responder after Chromium finishes attaching the new document.
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(base::IgnoreResult(&ExtensionPopupPanel::FocusIfShown),
                                weak_factory_.GetWeakPtr()));
}

void ExtensionPopupPanel::Dismiss() {
  if (closed_) {
    return;
  }
  content::WebContents* contents = host_->host_contents();
  // The stock popup's exceptions: the page's own dialog, or DevTools
  // inspecting it, keeps it open; GPUI shows it again.
  if (shown_ &&
      (javascript_dialogs::AppModalDialogQueue::GetInstance()
           ->HasActiveDialog() ||
       web_modal::WebContentsHasActiveWebModal(contents) ||
       DevToolsWindow::GetInstanceForInspectedWebContents(contents))) {
    owner_->ExtensionPopupSized(size_);
    return;
  }
  CloseWithReport(/*report=*/false);
}

void ExtensionPopupPanel::Close() {
  CloseWithReport(/*report=*/true);
}

void ExtensionPopupPanel::CloseWithReport(bool report) {
  if (closed_) {
    return;
  }
  // Never inside AppKit's dispatch of an event to the page, whose view this
  // takes out of the window (the stock popup's rule).
  if (base::message_pump_apple::IsHandlingSendEvent()) {
    base::WeakPtr<ExtensionPopupPanel> popup = weak_factory_.GetWeakPtr();
    CFRunLoopPerformBlock(CFRunLoopGetCurrent(), kCFRunLoopDefaultMode, ^{
      if (popup) {
        popup->CloseWithReport(report);
      }
    });
    return;
  }
  closed_ = true;
  NSResponder* responder =
      window_->GetNativeWindow().GetNativeNSWindow().firstResponder;
  const bool page_had_focus =
      layer_ && layer_->page && [responder isKindOfClass:[NSView class]] &&
      [static_cast<NSView*>(responder) isDescendantOf:layer_->page];
  layer_.reset();
  if (report) {
    owner_->ExtensionPopupSized(gfx::Size());
  }
  owner_->ExtensionPopupClosed(page_had_focus);
}

gfx::NativeView ExtensionPopupPanel::GetNativeView() {
  return host_->host_contents()->GetNativeView();
}

void ExtensionPopupPanel::ResizeDueToAutoResize(
    content::WebContents* web_contents,
    const gfx::Size& new_size) {
  if (new_size == size_) {
    return;
  }
  size_ = new_size;
  VLOG(1) << "tangent extension popup: sized " << size_.ToString()
          << (loaded_ ? "" : " (loading)");
  if (loaded_ && !closed_) {
    owner_->ExtensionPopupSized(size_);
  }
}

void ExtensionPopupPanel::RenderFrameCreated(
    content::RenderFrameHost* render_frame_host) {
  EnableAutoResize(render_frame_host);
}

void ExtensionPopupPanel::RenderFrameHostChanged(
    content::RenderFrameHost* old_host,
    content::RenderFrameHost* new_host) {
  EnableAutoResize(new_host);
}

void ExtensionPopupPanel::EnableAutoResize(
    content::RenderFrameHost* render_frame_host) {
  if (render_frame_host &&
      render_frame_host == host_->host_contents()->GetPrimaryMainFrame() &&
      render_frame_host->IsRenderFrameLive() && render_frame_host->GetView()) {
    VLOG(1) << "tangent extension popup: auto-resize on";
    render_frame_host->GetView()->EnableAutoResize(
        extensions::kExtensionPopupMinSize, extensions::kExtensionPopupMaxSize);
  }
}

bool ExtensionPopupPanel::HandleKeyboardEvent(
    content::WebContents* source,
    const input::NativeWebKeyboardEvent& event) {
  // Keys the page left go to the window's accelerators (Escape never
  // reaches here: the host closes the popup on it).
  return unhandled_keyboard_.HandleKeyboardEvent(event,
                                                 window_->GetFocusManager());
}

void ExtensionPopupPanel::OnLoaded() {
  VLOG(1) << "tangent extension popup: loaded at " << size_.ToString();
  loaded_ = true;
  if (!size_.IsEmpty() && !closed_) {
    owner_->ExtensionPopupSized(size_);
  }
}

void ExtensionPopupPanel::OnExtensionUnloaded(
    content::BrowserContext* browser_context,
    const extensions::Extension* extension,
    extensions::UnloadedExtensionReason reason) {
  if (extension->id() == host_->extension_id()) {
    Close();
  }
}

void ExtensionPopupPanel::OnShutdown(extensions::ExtensionRegistry* registry) {
  registry_observation_.Reset();
}

}  // namespace tangent::surfaces
