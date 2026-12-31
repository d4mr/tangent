// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/sync/tangent_account_mac.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

#import <Carbon/Carbon.h>
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import <QuartzCore/CAMetalLayer.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <dlfcn.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <condition_variable>
#include <cstddef>
#include <mutex>
#include <string_view>
#include <tuple>
#include <utility>

#include "base/apple/bundle_locations.h"
#include "base/check_is_test.h"
#include "base/containers/span.h"
#include "base/command_line.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/strings/stringprintf.h"
#include "base/strings/sys_string_conversions.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/thread_pool.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "net/base/apple/url_conversions.h"
#include "tangent/browser/agent/tangent_agent_bridge.h"
#include "tangent/browser/agent/tangent_agent_sessions.h"
#include "tangent/browser/extensions/extension_refusal.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_test_input.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/ui/views/tangent_welcome_panel_mac.h"
#include "tangent_gpui.h"
#include "ui/base/accelerators/accelerator.h"
#import "ui/base/accelerators/platform_accelerator_cocoa.h"
#include "ui/events/event.h"
#include "ui/events/event_constants.h"
#include "ui/events/keycodes/keyboard_codes.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"

#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/ui/views/tangent_gpui_prewarm.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"

// Standalone standardWindowButtons have no titlebar to track their shared
// hover. Keep AppKit's buttons as the hit targets and accessibility elements.
// This transparent overlay owns only the group rollover, including the gaps.
@interface TangentWelcomeLightHover : NSView
- (instancetype)initWithLights:(NSArray<NSButton*>*)lights;
@end

@implementation TangentWelcomeLightHover {
  NSArray<NSButton*>* _buttons;
  BOOL _inside;
}

- (instancetype)initWithLights:(NSArray<NSButton*>*)lights {
  if ((self = [super initWithFrame:NSZeroRect])) {
    _buttons = lights;
    self.accessibilityElement = NO;
    [self addTrackingArea:[[NSTrackingArea alloc]
        initWithRect:NSZeroRect
             options:NSTrackingActiveAlways | NSTrackingInVisibleRect |
                     NSTrackingMouseEnteredAndExited
               owner:self
            userInfo:nil]];
  }
  return self;
}

- (NSView*)hitTest:(NSPoint)point {
  return nil;
}

- (void)mouseEntered:(NSEvent*)event {
  _inside = YES;
  self.needsDisplay = YES;
}

- (void)mouseExited:(NSEvent*)event {
  _inside = NO;
  self.needsDisplay = YES;
}

- (void)drawRect:(NSRect)dirty {
  if (!_inside)
    return;
  // Inactive windows have gray lights. Restore color for the duration of
  // the rollover and draw the close, minimize and zoom marks at 1x and 2x.
  NSArray<NSColor*>* colors = @[
    [NSColor colorWithSRGBRed:1. green:0.37 blue:0.34 alpha:1.],
    [NSColor colorWithSRGBRed:1. green:0.74 blue:0.18 alpha:1.],
    [NSColor colorWithSRGBRed:0.15 green:0.79 blue:0.25 alpha:1.],
  ];
  for (NSUInteger i = 0; i < _buttons.count; ++i) {
    NSButton* button = _buttons[i];
    NSRect rect = [self convertRect:button.bounds fromView:button];
    CGFloat x = NSMidX(rect);
    CGFloat y = NSMidY(rect);
    if (!self.window.isKeyWindow || !NSApp.isActive) {
      [colors[i] setFill];
      [[NSBezierPath bezierPathWithOvalInRect:NSMakeRect(x - 7, y - 7, 14, 14)]
          fill];
    }
    NSBezierPath* mark = [NSBezierPath bezierPath];
    mark.lineWidth = 1.35;
    mark.lineCapStyle = NSLineCapStyleRound;
    if (i == 0) {
      [mark moveToPoint:NSMakePoint(x - 2.5, y - 2.5)];
      [mark lineToPoint:NSMakePoint(x + 2.5, y + 2.5)];
      [mark moveToPoint:NSMakePoint(x - 2.5, y + 2.5)];
      [mark lineToPoint:NSMakePoint(x + 2.5, y - 2.5)];
    } else {
      [mark moveToPoint:NSMakePoint(x - 3.25, y)];
      [mark lineToPoint:NSMakePoint(x + 3.25, y)];
      if (i == 2) {
        [mark moveToPoint:NSMakePoint(x, y - 3.25)];
        [mark lineToPoint:NSMakePoint(x, y + 3.25)];
      }
    }
    [[NSColor colorWithWhite:0. alpha:0.67] setStroke];
    [mark stroke];
  }
}
@end

// The surface moved to another window, where the pointer's last place is
// another point. Until the pointer moves it is on nothing, or the control
// that was pressed to open setup stays lit after Escape.
static void ForgetPointer(void* handle) {
  tangent::gpui_bridge_internal::g_api.window_handle_mouse(
      handle, TANGENT_MOUSE_EXITED, -1, -1, UINT32_MAX, 0, 0, 0, 0);
}

// This is a display-sized presentation surface, independent of the browser's
// tile. Only the transparent Metal host moves. Chromium's content, underlay,
// layout and saved window frame all stay with the original browser.
@interface TangentWelcomePanel : NSPanel
- (instancetype)initWithHost:(TangentGpuiHostView*)host
                  importOnly:(BOOL)importOnly;
- (void)present;
@property(nonatomic, readonly, weak) NSWindow* browser;
- (NSWindow*)setCheckingMail:(BOOL)checking;
- (BOOL)restoreForDockReopen;
- (void)detachRestoringBrowser:(BOOL)restore;
@end

@implementation TangentWelcomePanel {
  __weak NSWindow* _browser;
  __weak NSView* _container;
  __weak TangentGpuiHostView* _host;
  NSArray<NSButton*>* _lights;
  TangentWelcomeLightHover* _lightHover;
  BOOL _expanded;
  // Opened from Settings to import. Closing it leaves the browser window.
  BOOL _importOnly;
}

- (instancetype)initWithHost:(TangentGpuiHostView*)host
                  importOnly:(BOOL)importOnly {
  NSScreen* screen = host.window.screen ?: NSScreen.mainScreen;
  if (!screen || !host.superview) {
    return nil;
  }
  self = [super initWithContentRect:screen.frame
                          styleMask:NSWindowStyleMaskBorderless |
                                    NSWindowStyleMaskMiniaturizable
                            backing:NSBackingStoreBuffered
                              defer:NO];
  if (self) {
    _browser = host.window;
    _container = host.superview;
    _host = host;
    _importOnly = importOnly;
    self.releasedWhenClosed = NO;
    self.opaque = NO;
    self.hasShadow = NO;
    self.movable = NO;
    self.hidesOnDeactivate = NO;
    self.acceptsMouseMovedEvents = YES;
    self.excludedFromWindowsMenu = YES;
    self.title =
        importOnly ? @"Import from Another Browser" : @"Welcome to Tangent";
    self.collectionBehavior = NSWindowCollectionBehaviorTransient |
                              NSWindowCollectionBehaviorFullScreenAuxiliary;
    self.backgroundColor = [NSColor colorWithSRGBRed:0.018
                                               green:0.026
                                                blue:0.065
                                               alpha:0.58];
    self.contentView.wantsLayer = YES;
    const NSWindowStyleMask mask =
        NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
        NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable;
    _lights = @[
      [NSWindow standardWindowButton:NSWindowCloseButton forStyleMask:mask],
      [NSWindow standardWindowButton:NSWindowMiniaturizeButton
                        forStyleMask:mask],
      [NSWindow standardWindowButton:NSWindowZoomButton forStyleMask:mask]
    ];
    _lightHover = [[TangentWelcomeLightHover alloc] initWithLights:_lights];
    _lights[0].action = @selector(closeWelcome:);
    _lights[1].action = @selector(miniaturize:);
    _lights[2].action = @selector(zoomWelcome:);
    for (NSButton* button in _lights) {
      button.target = self;
      button.enabled = YES;
    }
  }
  return self;
}

- (BOOL)canBecomeKeyWindow {
  return YES;
}
- (BOOL)canBecomeMainWindow {
  return YES;
}
- (NSString*)accessibilitySubrole {
  return NSAccessibilityFloatingWindowSubrole;
}

- (void)layoutWelcome {
  TangentGpuiHostView* host = _host;
  NSScreen* screen = self.screen ?: NSScreen.mainScreen;
  if (!host || !screen) {
    return;
  }
  [self setFrame:screen.frame display:NO];
  NSRect bounds = self.contentView.bounds;
  CGFloat width = floor(std::min(NSWidth(bounds) * (_expanded ? .93 : .78),
                                 _expanded ? 1480. : 1040.));
  CGFloat height = floor(std::min(NSHeight(bounds) * (_expanded ? .90 : .8),
                                  _expanded ? 920. : 660.));
  width = std::min(width, floor(height * 1.8));
  host.frame = NSMakeRect(floor(NSMidX(bounds) - width / 2),
                          floor(NSMidY(bounds) - height / 2), width, height);
  CGFloat left = NSMinX(host.frame) + 20;
  for (NSButton* button in _lights) {
    [button setFrameOrigin:NSMakePoint(left,
                                       NSMaxY(host.frame) - 31 -
                                           floor(NSHeight(button.frame) / 2))];
    left += 23;
  }
  _lightHover.frame = NSInsetRect(
      NSUnionRect(_lights.firstObject.frame, _lights.lastObject.frame), -4, -5);
  // Refresh the overlay drawable from its new view. The browser's page
  // geometry is still the tile's and must never be published as screen size.
  if (void* handle = host.tangentHandle) {
    tangent::gpui_bridge_internal::g_api.window_set_scale(
        handle, self.backingScaleFactor);
  }
}

- (void)screenChanged:(NSNotification*)note {
  [self layoutWelcome];
}

- (void)welcomeActivityChanged:(NSNotification*)notification {
  void* handle = _host.tangentHandle;
  if (!handle)
    return;
  // AccessKit follows the panel that now hosts the controls. The original
  // browser is ordered out, and app activation separately gates the score.
  tangent::WindowSetActiveGpuiMac(reinterpret_cast<uintptr_t>(handle),
                                  self.isKeyWindow);
  const bool active = NSApp.isActive && self.isKeyWindow &&
                      self.isVisible && !self.isMiniaturized;
  tangent::gpui_bridge_internal::g_api.window_onboarding_update(
      handle, active ? R"({"kind":"activity","active":true})"
                     : R"({"kind":"activity","active":false})");
}

- (void)present {
  TangentGpuiHostView* host = _host;
  host.autoresizingMask = NSViewNotSizable;
  [self.contentView addSubview:host];
  for (NSButton* button in _lights) {
    [self.contentView addSubview:button];
  }
  [self.contentView addSubview:_lightHover];
  [self layoutWelcome];
  if (void* handle = host.tangentHandle)
    ForgetPointer(handle);
  [NSNotificationCenter.defaultCenter
      addObserver:self
         selector:@selector(screenChanged:)
             name:NSApplicationDidChangeScreenParametersNotification
           object:nil];
  for (NSNotificationName name in @[
         NSWindowDidBecomeKeyNotification, NSWindowDidResignKeyNotification,
         NSWindowDidMiniaturizeNotification, NSWindowDidDeminiaturizeNotification
       ]) {
    [NSNotificationCenter.defaultCenter addObserver:self
        selector:@selector(welcomeActivityChanged:) name:name object:self];
  }
  for (NSNotificationName name in @[
         NSApplicationDidBecomeActiveNotification, NSApplicationDidResignActiveNotification
       ]) {
    [NSNotificationCenter.defaultCenter addObserver:self
        selector:@selector(welcomeActivityChanged:) name:name object:NSApp];
  }
  // Do not leave an empty browser tile behind the translucent panel. A full
  // screen window has a macOS Space of its own, which must keep it. There the
  // panel hides it instead.
  if (_browser.styleMask & NSWindowStyleMaskFullScreen)
    self.backgroundColor = [self.backgroundColor colorWithAlphaComponent:1];
  else
    [_browser orderOut:nil];
  [self makeKeyAndOrderFront:nil];
  [self welcomeActivityChanged:nil];
  VLOG(1) << "Tangent welcome display=" << NSStringFromRect(self.frame).UTF8String
          << " card=" << NSStringFromRect(host.frame).UTF8String
          << " key=" << self.isKeyWindow << " browser_visible=" << _browser.isVisible;
}

- (NSWindow*)browser {
  return _browser;
}

- (NSWindow*)setCheckingMail:(BOOL)checking {
  TangentGpuiHostView* host = _host;
  NSWindow* browser = _browser;
  if (!host.tangentHandle || !browser || !_container || self.attachedSheet)
    return nil;
  if (checking) {
    if (host.welcomePanel != self || host.window != self)
      return nil;
    host.welcomePanel = nil;
    [self detachRestoringBrowser:YES];
    _host = host;  // The account retains this same panel until return.
    if (host.window != browser) {
      host.welcomePanel = self;
      [self present];
      return nil;
    }
  } else {
    if (host.welcomePanel || host.window != browser || browser.attachedSheet)
      return nil;
    host.welcomePanel = self;
    [self present];
    if (host.window != self) {
      host.welcomePanel = nil;
      [self detachRestoringBrowser:YES];
      _host = host;
      return nil;
    }
  }
  return browser;
}

- (BOOL)restoreForDockReopen {
  // A detached panel can outlive its host during teardown.
  if (_host.welcomePanel != self || !_browser)
    return NO;
  if (self.isMiniaturized)
    [self deminiaturize:nil];
  [self makeKeyAndOrderFront:nil];
  [self.attachedSheet makeKeyAndOrderFront:nil];
  return YES;
}

- (void)zoomWelcome:(id)sender {
  _expanded = !_expanded;
  [self layoutWelcome];
}

- (void)closeWelcome:(id)sender {
  void* handle = _host.tangentHandle;
  if (_importOnly && handle) {
    // Back to Settings. An import that is running stops, like one whose
    // window is closed.
    tangent::gpui_bridge_internal::g_api.window_onboarding_update(
        handle, R"({"kind":"close"})");
    return;
  }
  // A close is an interruption. Only Skip or completion sets first-run prefs.
  [_browser performClose:sender];
}

// AppKit asks the window for a shortcut before the menu, whose own Command-W
// is made for a window with tabs and would swallow it here.
- (BOOL)performKeyEquivalent:(NSEvent*)event {
  if (event.type == NSEventTypeKeyDown &&
      (event.modifierFlags & NSEventModifierFlagDeviceIndependentFlagsMask &
       ~NSEventModifierFlagCapsLock) == NSEventModifierFlagCommand &&
      [event.charactersIgnoringModifiers.lowercaseString
          isEqualToString:@"w"]) {
    if (!event.isARepeat)
      [self closeWelcome:nil];
    return YES;
  }
  return [super performKeyEquivalent:event];
}

// The menu's Close Window. AppKit does nothing for a window without a title
// bar, and leaves the item gray.
- (void)performClose:(id)sender {
  [self closeWelcome:sender];
}

- (BOOL)validateMenuItem:(NSMenuItem*)item {
  return item.action == @selector(performClose:) ||
         [super validateMenuItem:item];
}

- (BOOL)validateUserInterfaceItem:(id<NSValidatedUserInterfaceItem>)item {
  return item.action == @selector(performClose:) ||
         [super validateUserInterfaceItem:item];
}
- (void)sendEvent:(NSEvent*)event {
  if (event.type == NSEventTypeKeyDown || event.type == NSEventTypeKeyUp) {
    const bool down = event.type == NSEventTypeKeyDown;
    const bool command = event.modifierFlags & NSEventModifierFlagCommand;
    const char* key = nullptr;
    switch (event.keyCode) {
      case kVK_Return:
      case kVK_ANSI_KeypadEnter:
        key = "enter";
        break;
      case kVK_Escape:
        key = "escape";
        break;
      case kVK_Tab:
        key = "tab";
        break;
      case kVK_Space:
        key = "space";
        break;
      case kVK_ANSI_T:
        if (command)
          key = "t";
        break;
    }
    void* handle = _host.tangentHandle;
    if (key && handle) {
      const uint32_t flags =
          (command ? 8 : 0) |
          ((event.modifierFlags & NSEventModifierFlagShift) ? 4 : 0);
      if (!event.isARepeat) {
        tangent::gpui_bridge_internal::g_api.window_handle_key(
            handle, down, key, nullptr, flags, false);
      }
      return;
    }
  }
  [super sendEvent:event];
}

- (void)detachRestoringBrowser:(BOOL)restore {
  [NSNotificationCenter.defaultCenter removeObserver:self];
  TangentGpuiHostView* host = _host;
  NSView* container = _container;
  NSWindow* browser = _browser;
  // Ordering out a panel alone does not deliver NSWindowWillClose to its
  // account sheet. End it so the coordinator releases this window's draft.
  if (self.attachedSheet)
    [self endSheet:self.attachedSheet];
  _host = nil;
  [host removeFromSuperview];
  if (restore && container && browser) {
    host.frame = container.bounds;
    host.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [container addSubview:host positioned:NSWindowAbove relativeTo:nil];
    [browser makeKeyAndOrderFront:nil];
    if (void* handle = host.tangentHandle) {
      tangent::gpui_bridge_internal::g_api.window_set_scale(
          handle, browser.backingScaleFactor);
      ForgetPointer(handle);
    }
  }
  [self orderOut:nil];
}
@end

namespace tangent {

bool HasWelcomePanel(uintptr_t handle) {
  return handle && gpui_bridge_internal::HostViewFor(handle).welcomePanel;
}

gfx::NativeWindow SetCheckingMail(gfx::NativeWindow parent, bool checking) {
  NSWindow* window = parent.GetNativeNSWindow();
  TangentWelcomePanel* welcome = nil;
  if ([window isKindOfClass:TangentWelcomePanel.class]) {
    welcome = static_cast<TangentWelcomePanel*>(window);
    window = welcome.browser;
  }
  if (!window)
    return {};
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForNativeWindow(gfx::NativeWindow(window)));
  if (!view || !view->gpui_handle())
    return {};
  auto* host = gpui_bridge_internal::HostViewFor(view->gpui_handle());
  if (!host.tangentHandle || (welcome ? [welcome setCheckingMail:checking] != window
                                     : host.window != window))
    return {};
  gpui_bridge_internal::g_api.window_onboarding_update(
      host.tangentHandle,
      checking ? R"({"kind":"checking_mail","active":true})"
               : R"({"kind":"checking_mail","active":false})");
  return gfx::NativeWindow(window);
}

bool RestoreWelcomePanelForDockReopen() {
  // NSApp.windows includes minimized panels. The Chromium browser list
  // excludes them and the underlying viewport is deliberately ordered out.
  for (NSWindow* window in NSApp.windows) {
    if ([window isKindOfClass:TangentWelcomePanel.class] &&
        [static_cast<TangentWelcomePanel*>(window) restoreForDockReopen]) {
      return true;
    }
  }
  return false;
}

}  // namespace tangent

// Runtime receipt for the sandwich's NSView order: the content view's subviews
// BACK->FRONT by class name, with the three slots the design depends on marked.
// Logged at init and after every Peek claim update (which follows a Peek
// attach, i.e. after Chromium's SortSubviews has re-sorted the content view —
// exactly the moment an unpatched sorter would raise the underlay above the
// pages). VLOG(1) only; a receipt, never a gate. ViewsCompositorSuperview is
// private to remote_cocoa, so it is matched by class name.
namespace tangent::gpui_bridge_internal {

void LogContentViewOrder(NSView* content_view, const char* tag) {
  if (!VLOG_IS_ON(1) || !content_view) {
    return;
  }
  std::string order;
  for (NSView* subview in [content_view subviews]) {
    if (!order.empty()) {
      order += " < ";
    }
    NSString* class_name = NSStringFromClass([subview class]);
    order += [class_name UTF8String];
    if ([subview isKindOfClass:[TangentGpuiHostView class]]) {
      order += "[overlay]";
    } else if ([subview isKindOfClass:[TangentGpuiUnderlayView class]]) {
      order += "[underlay]";
    } else if ([class_name isEqualToString:@"ViewsCompositorSuperview"]) {
      order += "[compositor]";
    } else if ([subview respondsToSelector:NSSelectorFromString(
                                               @"tangentAboveOverlay")]) {
      order += "[peek]";
    }
    if ([subview isHidden]) {
      order += "(hidden)";
    }
  }
  VLOG(1) << "tangent-diag: content-view order[" << tag
          << "] back->front: " << order;
}

}  // namespace tangent::gpui_bridge_internal

namespace tangent {

void ShowTabLinksSharePicker(views::Widget* widget, std::vector<GURL> urls) {
  NSWindow* window =
      widget ? widget->GetNativeWindow().GetNativeNSWindow() : nil;
  NSView* view = window.contentView;
  if (!view || !window.isVisible) {
    return;
  }
  NSMutableArray<NSURL*>* items =
      [NSMutableArray arrayWithCapacity:urls.size()];
  for (const GURL& url : urls) {
    if (NSURL* item = net::NSURLWithGURL(url)) {
      [items addObject:item];
    }
  }
  if (!items.count) {
    return;
  }

  NSSharingServicePicker* picker =
      [[NSSharingServicePicker alloc] initWithItems:items];
  const NSPoint point =
      [view convertPoint:window.mouseLocationOutsideOfEventStream fromView:nil];
  [picker showRelativeToRect:NSMakeRect(point.x, point.y, 1, 1)
                      ofView:view
               preferredEdge:NSMinYEdge];
}

namespace {
NSSharingService* SharingServiceForLink(LinkShareService service) {
  switch (service) {
    case LinkShareService::kMail:
      return [NSSharingService sharingServiceNamed:NSSharingServiceNameComposeEmail];
    case LinkShareService::kMessages:
      return [NSSharingService sharingServiceNamed:NSSharingServiceNameComposeMessage];
    case LinkShareService::kAirDrop:
      return [NSSharingService sharingServiceNamed:NSSharingServiceNameSendViaAirDrop];
  }
}
}  // namespace

bool CanShareLink(LinkShareService service, const GURL& url) {
  NSURL* link = net::NSURLWithGURL(url);
  return link && [SharingServiceForLink(service) canPerformWithItems:@[link]];
}

void ShareLink(LinkShareService service, const GURL& url) {
  NSURL* link = net::NSURLWithGURL(url);
  NSSharingService* target = SharingServiceForLink(service);
  if (link && [target canPerformWithItems:@[link]]) {
    [target performWithItems:@[link]];
  }
}

void ShowCustomizePageDialog(views::Widget* widget,
                             const std::string& host,
                             int zoom_percent,
                             base::OnceCallback<void(int)> on_save) {
  NSWindow* window = widget ? widget->GetNativeWindow().GetNativeNSWindow() : nil;
  if (!window.isVisible) {
    return;
  }
  NSAlert* alert = [[NSAlert alloc] init];
  alert.messageText = @"Customize Page";
  alert.informativeText = [NSString stringWithFormat:@"Page zoom for %@",
                                                    base::SysUTF8ToNSString(host)];
  [alert addButtonWithTitle:@"Save"];
  [alert addButtonWithTitle:@"Cancel"];
  NSPopUpButton* zoom = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(0, 0, 210, 26)
                                                  pullsDown:NO];
  [zoom addItemWithTitle:@"Use browser default"];
  for (int value : {50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500}) {
    [zoom addItemWithTitle:[NSString stringWithFormat:@"%d%%", value]];
    zoom.lastItem.tag = value;
  }
  if (zoom_percent && ![zoom selectItemWithTag:zoom_percent]) {
    [zoom addItemWithTitle:[NSString stringWithFormat:@"%d%%", zoom_percent]];
    zoom.lastItem.tag = zoom_percent;
    [zoom selectItemWithTag:zoom_percent];
  }
  alert.accessoryView = zoom;
  __block base::OnceCallback<void(int)> callback = std::move(on_save);
  [alert beginSheetModalForWindow:window completionHandler:^(NSModalResponse response) {
    if (response == NSAlertFirstButtonReturn && callback) {
      std::move(callback).Run(static_cast<int>(zoom.selectedItem.tag));
    }
  }];
}

void ShowSavedPageDialog(views::Widget* widget,
                         SavedPageField kind,
                         const std::string& initial,
                         base::OnceCallback<void(std::string)> on_save) {
  NSWindow* window =
      widget ? widget->GetNativeWindow().GetNativeNSWindow() : nil;
  if (!window || !window.isVisible) {
    return;
  }
  NSAlert* alert = [[NSAlert alloc] init];
  switch (kind) {
    case SavedPageField::kUrl:
      alert.messageText = @"Edit Pinned Page";
      alert.informativeText = @"Enter the address to open with this pin.";
      break;
    case SavedPageField::kName:
      alert.messageText = @"Rename Favorite";
      alert.informativeText = @"Enter a name for this favorite.";
      break;
    case SavedPageField::kSplitPartner:
      alert.messageText = @"Add Split View";
      alert.informativeText = @"Enter an address to open beside a copy of this favorite.";
      break;
  }
  [alert addButtonWithTitle:kind == SavedPageField::kSplitPartner ? @"Open" : @"Save"];
  [alert addButtonWithTitle:@"Cancel"];
  NSTextField* field =
      [[NSTextField alloc] initWithFrame:NSMakeRect(0, 0, 320, 24)];
  field.stringValue = base::SysUTF8ToNSString(initial);
  field.bezeled = YES;
  field.bezelStyle = NSTextFieldRoundedBezel;
  field.usesSingleLineMode = YES;
  field.lineBreakMode = NSLineBreakByTruncatingHead;
  alert.accessoryView = field;
  alert.window.initialFirstResponder = field;

  __block base::OnceCallback<void(std::string)> callback = std::move(on_save);
  [alert beginSheetModalForWindow:window
                completionHandler:^(NSModalResponse response) {
                  if (response == NSAlertFirstButtonReturn && callback) {
                    std::move(callback).Run(
                        base::SysNSStringToUTF8(field.stringValue));
                  }
                }];
}

namespace {

template <typename T>
struct AbiFingerprintType;

#define TANGENT_ABI_TYPE_TAG(type, tag)    \
  template <>                              \
  struct AbiFingerprintType<type> {        \
    static constexpr uint64_t value = tag; \
  }
TANGENT_ABI_TYPE_TAG(uint8_t[16], 1);
TANGENT_ABI_TYPE_TAG(const char*, 2);
TANGENT_ABI_TYPE_TAG(const uint8_t*, 3);
TANGENT_ABI_TYPE_TAG(size_t, 4);
TANGENT_ABI_TYPE_TAG(bool, 5);
TANGENT_ABI_TYPE_TAG(uint32_t, 6);
TANGENT_ABI_TYPE_TAG(float, 7);
TANGENT_ABI_TYPE_TAG(uint8_t, 8);
TANGENT_ABI_TYPE_TAG(int64_t, 9);
TANGENT_ABI_TYPE_TAG(uint32_t[3], 10);
TANGENT_ABI_TYPE_TAG(uint64_t, 11);
TANGENT_ABI_TYPE_TAG(int32_t, 12);
TANGENT_ABI_TYPE_TAG(const TangentSurfaceItem*, 13);
TANGENT_ABI_TYPE_TAG(uint16_t, 14);
#undef TANGENT_ABI_TYPE_TAG

struct GpuiBridgeLoaderState {
  enum class State { kNotStarted, kInFlight, kReady, kFailed };

  std::mutex mu;
  std::condition_variable cv;
  State state = State::kNotStarted;
  std::atomic<bool> ready{false};
  uintptr_t dylib_handle = 0;
  bool ui_services_started = false;
};

GpuiBridgeLoaderState& BridgeLoader() {
  static base::NoDestructor<GpuiBridgeLoaderState> state;
  return *state;
}

std::vector<std::string> BuildGpuiDylibSearchPaths() {
  std::vector<std::string> search_paths;
#if !defined(OFFICIAL_BUILD)
  // Development override for fast iteration: point --tangent-dylib=PATH at a
  // freshly built libtangent_ui.dylib (scripts/run-tangent.sh passes this). A
  // normal install falls through to the bundle-adjacent copies below. Official
  // builds omit this path entirely so a command-line flag cannot inject an
  // arbitrary dylib into the browser process.
  const std::string dev_dylib =
      base::CommandLine::ForCurrentProcess()->GetSwitchValueASCII(
          switches::kTangentDylib);
  if (!dev_dylib.empty()) {
    search_paths.push_back(dev_dylib);
  }
#endif
  // The framework's concrete Versions/<version> directory is the atomic
  // update boundary. Loading from it means an already-running process keeps
  // its old GPUI image mmapped while an updater installs and selects a new
  // version; a loose Contents/Frameworks dylib could instead be replaced
  // underneath the process and fault it with SIGBUS.
  const base::FilePath framework_bundle = base::apple::FrameworkBundlePath();
  if (!framework_bundle.empty()) {
    search_paths.push_back(framework_bundle.Append("Libraries")
                               .Append("libtangent_ui.dylib")
                               .value());
  }

  base::FilePath exe_dir;
  if (base::PathService::Get(base::DIR_EXE, &exe_dir)) {
    // Keep the pre-versioned bundle location and executable-adjacent paths as
    // development fallbacks for existing local builds.
    search_paths.push_back(exe_dir.DirName()
                               .Append("Frameworks")
                               .Append("libtangent_ui.dylib")
                               .value());
    search_paths.push_back(exe_dir.Append("libtangent_ui.dylib").value());
    search_paths.push_back(
        exe_dir.Append("Frameworks/libtangent_ui.dylib").value());
  }
  return search_paths;
}

void EnsureUiServicesStartedOnUiThread() {
  auto& loader = BridgeLoader();
  if (loader.ui_services_started || !gpui_bridge_internal::GpuiBridgeReady()) {
    return;
  }
  loader.ui_services_started = true;
  // The agent endpoint lives in the dylib, so it starts with the bridge;
  // posted, so a window's creation never runs it re-entrantly.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce([] {
        tangent::account::Start(
            gpui_bridge_internal::g_api.account_service());
        if (!TangentAgentSessions::GetInstance()->Start()) {
          LOG(ERROR) << "Tangent agent endpoint is not running";
        }
      }));
}

}  // namespace

namespace gpui_bridge_internal {

TangentGpuiApi g_api;

// Has the bridge loaded? This is NOT the question the old per-symbol null
// checks asked. Those asked "does this dylib carry this symbol", which the
// handshake makes unanswerable-in-the-negative: a bridged dylib matched the
// exact version string AND the exact ABI fingerprint, so it is the build this
// binary was compiled against and every symbol is present.
//
// But a dylib that FAILS that handshake is a real, reachable state -- the
// loader zeroes `g_api`, closes the image, and the browser carries on with the
// stock BrowserView. Every per-WINDOW entry point is already safe, because a
// non-zero window handle can only exist after a successful load. The
// process-global entry points have no handle to stand in for that, so they ask
// here instead. One predicate, one question, asked the same way by all of them.
bool GpuiBridgeReady() {
  return BridgeLoader().ready.load(std::memory_order_acquire);
}

TestHook<void(double)> g_backing_scale_callback_for_testing;
TestHook<void(size_t)> g_tabs_push_callback_for_testing;
TestHook<void(uintptr_t, const std::vector<GpuiSavedTabInfo>&)>
    g_saved_tabs_push_callback_for_testing;
TestHook<void(const std::vector<GpuiDownloadRowInfo>&, size_t)>
    g_downloads_list_push_callback_for_testing;
TestHook<void(const std::vector<GpuiDownloadRowInfo>&)>
    g_active_downloads_push_callback_for_testing;
TestHook<void(size_t)> g_spaces_push_callback_for_testing;
TestHook<void(size_t)> g_profiles_push_callback_for_testing;
TestHook<void(const std::string&, ProfileDeletionRefusal)>
    g_profile_deletion_refused_push_callback_for_testing;
TestHook<void(const ExtensionRefusalFact&)>
    g_extension_refused_push_callback_for_testing;
TestHook<void(uintptr_t)> g_seal_push_callback_for_testing;
TestHook<void(uintptr_t, const std::string&, uint8_t)>
    g_page_push_callback_for_testing;
TestHook<void(uintptr_t, int, bool)> g_run_command_callback_for_testing;
TestHook<void(uintptr_t, int, bool)> g_zoom_push_callback_for_testing;
TestHook<void(uintptr_t, const std::vector<GpuiSurfaceInfo>&)>
    g_surfaces_push_callback_for_testing;
TestHook<void(uintptr_t, const GpuiSiteControls&)>
    g_site_controls_push_callback_for_testing;

}  // namespace gpui_bridge_internal

using gpui_bridge_internal::CallWindow;
using gpui_bridge_internal::GpuiBridgeReady;
using gpui_bridge_internal::HostViewFor;
using gpui_bridge_internal::InstallTestHook;
using gpui_bridge_internal::LoadGpuiBridgeDylib;
using gpui_bridge_internal::LogContentViewOrder;
using gpui_bridge_internal::PositionTrafficLights;
using gpui_bridge_internal::RunTestHook;
using gpui_bridge_internal::TangentGpuiApi;
using gpui_bridge_internal::g_api;
using gpui_bridge_internal::g_backing_scale_callback_for_testing;
using gpui_bridge_internal::g_extension_refused_push_callback_for_testing;
using gpui_bridge_internal::g_page_push_callback_for_testing;
using gpui_bridge_internal::g_profile_deletion_refused_push_callback_for_testing;
using gpui_bridge_internal::g_profiles_push_callback_for_testing;
using gpui_bridge_internal::g_run_command_callback_for_testing;
using gpui_bridge_internal::g_active_downloads_push_callback_for_testing;
using gpui_bridge_internal::g_downloads_list_push_callback_for_testing;
using gpui_bridge_internal::g_saved_tabs_push_callback_for_testing;
using gpui_bridge_internal::g_seal_push_callback_for_testing;
using gpui_bridge_internal::g_site_controls_push_callback_for_testing;
using gpui_bridge_internal::g_spaces_push_callback_for_testing;
using gpui_bridge_internal::g_surfaces_push_callback_for_testing;
using gpui_bridge_internal::g_tabs_push_callback_for_testing;
using gpui_bridge_internal::g_zoom_push_callback_for_testing;

namespace {

// GPUI window handle -> host NSView, for palette-time mouse interception.
NSMutableDictionary<NSValue*, TangentGpuiHostView*>* g_host_views = nil;

id g_tab_selection_escape_monitor = nil;
id g_outside_click_monitor = nil;

NSEvent* OfferEscapeToSidebarSelection(NSEvent* event) {
  constexpr NSEventModifierFlags kChordModifiers =
      NSEventModifierFlagCommand | NSEventModifierFlagControl |
      NSEventModifierFlagOption | NSEventModifierFlagShift;
  if (event.keyCode != kVK_Escape || (event.modifierFlags & kChordModifiers) ||
      !event.window ||
      [NSRunLoop.currentRunLoop.currentMode
          isEqualToString:NSEventTrackingRunLoopMode]) {
    return event;
  }
  // The page may be the first responder. This route only offers Escape to
  // the selection, and leaves the normal keyboard route for every other
  // owner (including editors and native menus).
  for (TangentGpuiHostView* host in g_host_views.allValues) {
    if (host.window == event.window && host.tangentHandle &&
        g_api.window_handle_key(host.tangentHandle, true,
                                "tab-selection-escape", nullptr, 0,
                                event.isARepeat)) {
      return nil;
    }
  }
  return event;
}

uint32_t GpuiModifiersFromNSFlags(NSEventModifierFlags flags) {
  uint32_t modifiers = 0;
  if (flags & NSEventModifierFlagControl) {
    modifiers |= 1;
  }
  if (flags & NSEventModifierFlagOption) {
    modifiers |= 2;
  }
  if (flags & NSEventModifierFlagShift) {
    modifiers |= 4;
  }
  if (flags & NSEventModifierFlagCommand) {
    modifiers |= 8;
  }
  if (flags & NSEventModifierFlagFunction) {
    modifiers |= 16;
  }
  return modifiers;
}

}  // namespace

TangentGpuiHostView* gpui_bridge_internal::HostViewFor(uintptr_t handle) {
  return g_host_views[
      [NSValue valueWithPointer:reinterpret_cast<void*>(handle)]];
}

// A mouse wheel reports no phase of any kind. Its unit is AppKit's tick, as
// web pages read it (ui::GetMouseWheelOffset), unless the mouse reports points.
static std::optional<GpuiWheel> WheelFromNSEvent(NSEvent* event) {
  if (event.type != NSEventTypeScrollWheel ||
      (event.phase | event.momentumPhase) != NSEventPhaseNone) {
    return std::nullopt;
  }
  if (event.hasPreciseScrollingDeltas) {
    return GpuiWheel{kGpuiScrollKindWheelPoints,
                     static_cast<float>(event.scrollingDeltaX),
                     static_cast<float>(event.scrollingDeltaY)};
  }
  return GpuiWheel{kGpuiScrollKindWheelTicks, static_cast<float>(event.deltaX),
                   static_cast<float>(event.deltaY)};
}

std::optional<GpuiWheel> GpuiWheelFromEvent(const ui::Event& event) {
  return event.HasNativeEvent() ? WheelFromNSEvent(event.native_event().Get())
                                : std::nullopt;
}

void HostViewForwardMouse(TangentGpuiHostView* view,
                          NSEvent* event,
                          uint32_t kind,
                          uint32_t button) {
  void* handle = [view tangentHandle];
  if (!handle || view.trackingContextMenu) {
    return;
  }
  NSPoint local = [view convertPoint:[event locationInWindow] fromView:nil];
  // FFI wants view-local logical points with a TOP-LEFT origin; the view is
  // not flipped (flipping would mirror the hosted Metal layer).
  double x = local.x;
  double y = [view bounds].size.height - local.y;
  uint32_t click_count = 0;
  double delta_x = 0;
  double delta_y = 0;
  if (kind == TANGENT_MOUSE_DOWN || kind == TANGENT_MOUSE_UP) {
    click_count = static_cast<uint32_t>([event clickCount]);
  } else if (kind == TANGENT_MOUSE_MOVE && button != UINT32_MAX) {
    click_count = 1;  // drag: tells GPUI which button is held
  } else if (kind == TANGENT_MOUSE_SCROLL || kind == kGpuiScrollKindBegan ||
             kind == kGpuiScrollKindEnded || kind == kGpuiScrollKindMomentum) {
    delta_x = [event scrollingDeltaX];
    delta_y = [event scrollingDeltaY];
  } else if (const std::optional<GpuiWheel> wheel = WheelFromNSEvent(event)) {
    delta_x = wheel->dx;
    delta_y = wheel->dy;
  }
  g_api.window_handle_mouse(handle, kind, x, y, button,
                            GpuiModifiersFromNSFlags([event modifierFlags]),
                            click_count, delta_x, delta_y);
}

// When a non-modal glass popover (Theme Picker, Icon Picker, etc.) is open,
// clicks on Chromium/WebKit web content bypass TangentBrowserView::OnMouseEvent
// because TangentGpuiHostView::hitTest: returns nil outside the panel. Forward
// a non-consuming left-mouse-down notice so Secant's window-level outside-click
// dismissal runs while the click still lands on the page.
NSEvent* NotifyOverlayOutsideMouseDown(NSEvent* event) {
  if (!event.window ||
      [NSRunLoop.currentRunLoop.currentMode
          isEqualToString:NSEventTrackingRunLoopMode]) {
    return event;
  }
  for (TangentGpuiHostView* host in g_host_views.allValues) {
    if (host.window != event.window || !host.tangentHandle ||
        host.interceptEvents) {
      continue;
    }
    NSView* panel = host.overlayGlassPanel;
    if (!panel || [panel isHidden]) {
      continue;
    }
    NSPoint in_panel_super =
        panel.superview
            ? [panel.superview convertPoint:event.locationInWindow fromView:nil]
            : event.locationInWindow;
    if (NSPointInRect(in_panel_super, panel.frame)) {
      continue;
    }
    NSView* content_view = [event.window contentView];
    if (!content_view) {
      continue;
    }
    NSPoint in_content = [content_view convertPoint:event.locationInWindow
                                           fromView:nil];
    NSView* hit = [content_view hitTest:in_content];
    if (hit && hit != host && ![hit isDescendantOf:host] &&
        hit != content_view) {
      HostViewForwardMouse(host, event, TANGENT_MOUSE_DOWN, /*button=*/0);
    }
  }
  return event;
}

// FFI scroll kind for a raw AppKit scroll event, from its NSEvent
// phase/momentumPhase — the same encoding
// TangentBrowserView::OnScrollEvent derives from ui::ScrollEvent, so both
// scroll transports produce one gesture grammar. Momentum wins over phase
// (AppKit never combines them): momentum Began/Changed are fling ticks,
// momentum Ended/Cancelled closes the momentum stream (a second ENDED after
// the fingers-lift one — begins/ends carry zero deltas so it is inert for
// phase-blind listeners). Phaseless events are a mouse wheel's.
uint32_t GpuiScrollKindFromNSEvent(NSEvent* event) {
  if (const std::optional<GpuiWheel> wheel = WheelFromNSEvent(event)) {
    return wheel->kind;
  }
  const NSEventPhase momentum = [event momentumPhase];
  if (momentum & (NSEventPhaseBegan | NSEventPhaseChanged)) {
    return kGpuiScrollKindMomentum;
  }
  if (momentum & (NSEventPhaseEnded | NSEventPhaseCancelled)) {
    return kGpuiScrollKindEnded;
  }
  const NSEventPhase phase = [event phase];
  if (phase & (NSEventPhaseBegan | NSEventPhaseMayBegin)) {
    return kGpuiScrollKindBegan;
  }
  if (phase & (NSEventPhaseEnded | NSEventPhaseCancelled)) {
    return kGpuiScrollKindEnded;
  }
  // NSEventPhaseChanged updates.
  return kGpuiScrollKindUpdate;
}

namespace gpui_bridge_internal {

namespace {

// Loads, verifies, and initializes libtangent_ui.dylib into `out_handle` and
// `out_api`. Safe to run on a ThreadPool worker or the UI thread; called only
// by the single gateway `EnsureGpuiBridgeLoaded`.
bool LoadAndVerifyGpuiDylib(const std::vector<std::string>& search_paths,
                            void** out_handle,
                            TangentGpuiApi* out_api) {
  void* dylib_handle = nullptr;
  for (const auto& path : search_paths) {
    dylib_handle = dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (dylib_handle) {
      VLOG(1) << "Loaded GPUI bridge from: " << path;
      break;
    }
  }
  if (!dylib_handle) {
    LOG(ERROR) << "Failed to load libtangent_ui.dylib: " << dlerror();
    return false;
  }

  // One row per required dylib symbol: name and typed store into api.
  // Member names match the symbol minus the "tangent_gpui_" prefix, so the
  // macro derives the name from the member token.
  struct ApiSymbol {
    const char* name;
    void (*store)(TangentGpuiApi& api, void* fn);
  };
#define TANGENT_GPUI_SYMBOL(member)                                \
  {                                                                \
    "tangent_gpui_" #member,                                       \
        [](TangentGpuiApi& api, void* fn) {                        \
          api.member = reinterpret_cast<decltype(api.member)>(fn); \
        }                                                          \
  },
  static constexpr ApiSymbol kApiSymbols[] = {
      TANGENT_GPUI_FOR_EACH_ENTRY_POINT(TANGENT_GPUI_SYMBOL)};
#undef TANGENT_GPUI_SYMBOL

  TangentGpuiApi local_api;
  // Every failed check below leaves the browser as if no dylib existed.
  const auto fail = [&] {
    local_api = TangentGpuiApi();
    dlclose(dylib_handle);
    dylib_handle = nullptr;
    return false;
  };
  bool all_symbols_resolved = true;
  for (const ApiSymbol& symbol : kApiSymbols) {
    void* fn = dlsym(dylib_handle, symbol.name);
    symbol.store(local_api, fn);
    if (fn) {
      continue;
    }
    LOG(ERROR) << "GPUI bridge missing required symbol: " << symbol.name;
    all_symbols_resolved = false;
  }

  if (!all_symbols_resolved) {
    return fail();
  }

  // The version is part of the fail-closed handshake, not diagnostics: a
  // stale image can preserve the core symbols while changing behavioral
  // contracts that the layout fingerprint does not encode.
  constexpr std::string_view kExpectedVersion = "0.15.0";
  const char* dylib_version = local_api.version();
  if (!dylib_version || dylib_version != kExpectedVersion) {
    LOG(ERROR) << "GPUI bridge version mismatch: dylib reports "
               << (dylib_version ? dylib_version : "(null)")
               << ", browser expects " << kExpectedVersion
               << " (stale libtangent_ui.dylib?); refusing to bridge.";
    return fail();
  }
  VLOG(1) << "GPUI bridge version " << dylib_version;

  // ABI fingerprint handshake: source-schema goldens plus actual named-field
  // offsets/type tags detect same-size semantic drift as well as stride drift.
  // A mismatched pair refuses to bridge before its first state push.
  {
    constexpr uint64_t kAbiSourceSchemaHashes[] = {
        0x750e9fda33db3c6eull, 0x2d3ef324ffbaa933ull,
        0xfb14c15d97d83cffull, 0xa9744c9223a40f24ull,
    };
    uint64_t expected = 0xcbf29ce484222325ull;
    const auto fold = [&expected](uint64_t value) {
      expected ^= value;
      expected *= 0x00000100000001b3ull;
    };
    fold(4);
    for (uint64_t schema_hash : kAbiSourceSchemaHashes) {
      fold(schema_hash);
    }
#define TANGENT_ABI_STRUCT(type) \
  fold(sizeof(type));            \
  fold(alignof(type))
#define TANGENT_ABI_FIELD(type, field) \
  fold(offsetof(type, field));         \
  fold(AbiFingerprintType<decltype(type::field)>::value)
    TANGENT_ABI_STRUCT(TangentTabInfo);
    TANGENT_ABI_FIELD(TangentTabInfo, id);
    TANGENT_ABI_FIELD(TangentTabInfo, title);
    TANGENT_ABI_FIELD(TangentTabInfo, url);
    TANGENT_ABI_FIELD(TangentTabInfo, favicon_png);
    TANGENT_ABI_FIELD(TangentTabInfo, favicon_png_len);
    TANGENT_ABI_FIELD(TangentTabInfo, is_loading);
    TANGENT_ABI_FIELD(TangentTabInfo, is_audible);
    TANGENT_ABI_FIELD(TangentTabInfo, is_muted);
    TANGENT_ABI_FIELD(TangentTabInfo, split_group);
    TANGENT_ABI_FIELD(TangentTabInfo, space_id);
    TANGENT_ABI_FIELD(TangentTabInfo, profile_key);
    TANGENT_ABI_FIELD(TangentTabInfo, capture_flags);
    TANGENT_ABI_FIELD(TangentTabInfo, can_go_back);
    TANGENT_ABI_FIELD(TangentTabInfo, can_go_forward);
    TANGENT_ABI_FIELD(TangentTabInfo, security_level);
    TANGENT_ABI_FIELD(TangentTabInfo, url_bar_color);
    TANGENT_ABI_FIELD(TangentTabInfo, split_stacked);
    TANGENT_ABI_FIELD(TangentTabInfo, in_other_window);
    TANGENT_ABI_STRUCT(TangentSpaceInfo);
    TANGENT_ABI_FIELD(TangentSpaceInfo, id);
    TANGENT_ABI_FIELD(TangentSpaceInfo, name);
    TANGENT_ABI_FIELD(TangentSpaceInfo, icon);
    TANGENT_ABI_FIELD(TangentSpaceInfo, profile_id);
    TANGENT_ABI_FIELD(TangentSpaceInfo, seed_colors);
    TANGENT_ABI_FIELD(TangentSpaceInfo, grain);
    TANGENT_ABI_FIELD(TangentSpaceInfo, appearance);
    TANGENT_ABI_FIELD(TangentSpaceInfo, translucency);
    TANGENT_ABI_FIELD(TangentSpaceInfo, host_bound);
    TANGENT_ABI_STRUCT(TangentSavedTabInfo);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, id);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, title);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, url);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, favicon_png);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, favicon_png_len);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, space_id);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, tab_id);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, is_favorite);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, favorite_index);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, is_folder);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, depth);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, icon);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, profile_key);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, has_peek);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, peek_is_loading);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, peek_favicon_png);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, peek_favicon_png_len);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, split_layout);
    TANGENT_ABI_FIELD(TangentSavedTabInfo, folder_open);
    TANGENT_ABI_STRUCT(TangentPeekInfo);
    TANGENT_ABI_FIELD(TangentPeekInfo, generation);
    TANGENT_ABI_FIELD(TangentPeekInfo, anchor_tab_id);
    TANGENT_ABI_FIELD(TangentPeekInfo, peek_tab_id);
    TANGENT_ABI_FIELD(TangentPeekInfo, profile_key);
    TANGENT_ABI_FIELD(TangentPeekInfo, title);
    TANGENT_ABI_FIELD(TangentPeekInfo, url);
    TANGENT_ABI_FIELD(TangentPeekInfo, favicon_png);
    TANGENT_ABI_FIELD(TangentPeekInfo, favicon_png_len);
    TANGENT_ABI_FIELD(TangentPeekInfo, is_loading);
    TANGENT_ABI_FIELD(TangentPeekInfo, is_audible);
    TANGENT_ABI_FIELD(TangentPeekInfo, is_muted);
    TANGENT_ABI_FIELD(TangentPeekInfo, can_go_back);
    TANGENT_ABI_FIELD(TangentPeekInfo, can_go_forward);
    TANGENT_ABI_FIELD(TangentPeekInfo, has_origin);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_x);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_y);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_width);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_height);
    TANGENT_ABI_FIELD(TangentPeekInfo, is_opening);
    TANGENT_ABI_FIELD(TangentPeekInfo, strip_color_rgba);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_snapshot_png);
    TANGENT_ABI_FIELD(TangentPeekInfo, origin_snapshot_png_len);
    TANGENT_ABI_FIELD(TangentPeekInfo, security_level);
    TANGENT_ABI_STRUCT(TangentReadingListEntryInfo);
    TANGENT_ABI_FIELD(TangentReadingListEntryInfo, url);
    TANGENT_ABI_FIELD(TangentReadingListEntryInfo, title);
    TANGENT_ABI_FIELD(TangentReadingListEntryInfo, is_read);
    TANGENT_ABI_STRUCT(TangentPaletteSuggestion);
    TANGENT_ABI_FIELD(TangentPaletteSuggestion, title);
    TANGENT_ABI_FIELD(TangentPaletteSuggestion, url);
    TANGENT_ABI_FIELD(TangentPaletteSuggestion, kind);
    TANGENT_ABI_STRUCT(TangentExtensionActionInfo);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, id);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, title);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, icon_png);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, icon_png_len);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, badge);
    TANGENT_ABI_FIELD(TangentExtensionActionInfo, pinned);
    TANGENT_ABI_STRUCT(TangentInstalledExtensionInfo);
    TANGENT_ABI_FIELD(TangentInstalledExtensionInfo, id);
    TANGENT_ABI_FIELD(TangentInstalledExtensionInfo, name);
    TANGENT_ABI_FIELD(TangentInstalledExtensionInfo, version);
    TANGENT_ABI_FIELD(TangentInstalledExtensionInfo, description);
    TANGENT_ABI_FIELD(TangentInstalledExtensionInfo, icon_png);
    TANGENT_ABI_FIELD(TangentInstalledExtensionInfo, icon_png_len);
    TANGENT_ABI_FIELD(TangentInstalledExtensionInfo, flags);
    TANGENT_ABI_STRUCT(TangentHistoryEntryInfo);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, url);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, title);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, host);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, visit_time_unix_sec);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, archived_id);
    TANGENT_ABI_FIELD(TangentHistoryEntryInfo, archived_unix_sec);
    TANGENT_ABI_STRUCT(TangentDownloadRowInfo);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, filename);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, kind);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, host);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, time_unix_sec);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, id);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, icon_png);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, icon_png_len);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, received_bytes);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, total_bytes);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, state);
    TANGENT_ABI_FIELD(TangentDownloadRowInfo, actions);
    TANGENT_ABI_STRUCT(TangentMediaPictureInfo);
    TANGENT_ABI_FIELD(TangentMediaPictureInfo, id);
    TANGENT_ABI_FIELD(TangentMediaPictureInfo, png);
    TANGENT_ABI_FIELD(TangentMediaPictureInfo, png_len);
    TANGENT_ABI_STRUCT(TangentProfileInfo);
    TANGENT_ABI_FIELD(TangentProfileInfo, key);
    TANGENT_ABI_FIELD(TangentProfileInfo, name);
    TANGENT_ABI_STRUCT(TangentSurfaceItem);
    TANGENT_ABI_FIELD(TangentSurfaceItem, kind);
    TANGENT_ABI_FIELD(TangentSurfaceItem, flags);
    TANGENT_ABI_FIELD(TangentSurfaceItem, key);
    TANGENT_ABI_FIELD(TangentSurfaceItem, text);
    TANGENT_ABI_FIELD(TangentSurfaceItem, png);
    TANGENT_ABI_FIELD(TangentSurfaceItem, png_len);
    TANGENT_ABI_STRUCT(TangentSurfaceInfo);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, id);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, pane);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, kind);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, flags);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, origin);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, secondary_origin);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, title);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, primary_label);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, secondary_label);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, items);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, item_count);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, icon_png);
    TANGENT_ABI_FIELD(TangentSurfaceInfo, icon_png_len);
    TANGENT_ABI_STRUCT(TangentCommandBindingInfo);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, command);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, key_code);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, modifiers);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, menu);
    TANGENT_ABI_FIELD(TangentCommandBindingInfo, title);
    TANGENT_ABI_STRUCT(TangentFrameTickResult);
    TANGENT_ABI_FIELD(TangentFrameTickResult, alive);
    TANGENT_ABI_FIELD(TangentFrameTickResult, mutated_ca);
    TANGENT_ABI_FIELD(TangentFrameTickResult, wants_next_vsync);
    TANGENT_ABI_FIELD(TangentFrameTickResult, wake_in_ms);
#undef TANGENT_ABI_FIELD
#undef TANGENT_ABI_STRUCT
    const uint64_t actual = local_api.abi_fingerprint();
    if (actual != expected) {
      LOG(ERROR) << "GPUI bridge ABI fingerprint mismatch: dylib reports 0x"
                 << std::hex << actual << ", browser expects 0x" << expected
                 << " — struct layouts disagree (stale libtangent_ui.dylib or "
                    "stale browser build); refusing to bridge.";
      return fail();
    }
    VLOG(1) << "GPUI bridge ABI fingerprint OK";
  }

  if (int32_t result = local_api.init(); result != 0) {
    LOG(ERROR) << "GPUI init failed: " << result;
    return fail();
  }

  *out_handle = dylib_handle;
  *out_api = local_api;
  return true;
}

}  // namespace

// Single gateway for loading libtangent_ui.dylib (prewarm worker or UI thread).
// Waiters join an in-flight load rather than opening a second copy.
bool EnsureGpuiBridgeLoaded(std::vector<std::string> search_paths) {
  auto& loader = BridgeLoader();
  if (loader.ready.load(std::memory_order_acquire)) {
    return true;
  }

  {
    std::unique_lock<std::mutex> lock(loader.mu);
    loader.cv.wait(lock, [&] {
      return loader.state != GpuiBridgeLoaderState::State::kInFlight;
    });
    if (loader.state == GpuiBridgeLoaderState::State::kReady) {
      return true;
    }
    if (loader.state == GpuiBridgeLoaderState::State::kFailed) {
      return false;
    }
    loader.state = GpuiBridgeLoaderState::State::kInFlight;
  }

  void* dylib_handle = nullptr;
  TangentGpuiApi local_api;
  const bool ok =
      LoadAndVerifyGpuiDylib(search_paths, &dylib_handle, &local_api);

  {
    std::lock_guard<std::mutex> lock(loader.mu);
    if (ok) {
      g_api = local_api;
      loader.dylib_handle = reinterpret_cast<uintptr_t>(dylib_handle);
      loader.state = GpuiBridgeLoaderState::State::kReady;
      loader.ready.store(true, std::memory_order_release);
    } else {
      g_api = TangentGpuiApi();
      loader.dylib_handle = 0;
      loader.state = GpuiBridgeLoaderState::State::kFailed;
    }
  }
  loader.cv.notify_all();
  return ok;
}

bool LoadGpuiBridgeDylib() {
  if (!EnsureGpuiBridgeLoaded(BuildGpuiDylibSearchPaths())) {
    return false;
  }
  EnsureUiServicesStartedOnUiThread();
  return true;
}

}  // namespace gpui_bridge_internal

void PrewarmGpuiBridgeMac() {
  auto& loader = BridgeLoader();
  if (loader.ready.load(std::memory_order_acquire)) {
    return;
  }
  std::vector<std::string> search_paths = BuildGpuiDylibSearchPaths();
  base::ThreadPool::PostTask(
      FROM_HERE,
      {base::MayBlock(), base::TaskPriority::USER_BLOCKING,
       base::TaskShutdownBehavior::SKIP_ON_SHUTDOWN},
      base::BindOnce(
          [](std::vector<std::string> paths) {
            gpui_bridge_internal::EnsureGpuiBridgeLoaded(std::move(paths));
          },
          std::move(search_paths)));
  // A crash during an import can leave copies of another browser's files.
  base::ThreadPool::PostTask(
      FROM_HERE,
      {base::MayBlock(), base::TaskPriority::BEST_EFFORT,
       base::TaskShutdownBehavior::SKIP_ON_SHUTDOWN},
      base::BindOnce(&onboarding::DeleteLeftoverImportCopies));
}

namespace {

// Callbacks: user_data is the owning TangentBrowserView.
void OnGpuiEvent(void* user_data, const char* event_json) {
  if (user_data && event_json) {
    static_cast<TangentBrowserView*>(user_data)->OnGpuiEvent(
        std::string(event_json));
  }
}

// The page placement GPUI computed (tangent-ui devtools_dock.rs): the
// island and each pane's page and docked DevTools. A pure re-typing; the
// view places what it is told.
void OnPageLayoutChanged(void* user_data, const TangentPageLayout* layout) {
  if (!user_data || !layout) {
    return;
  }
  GpuiPageLayout typed;
  typed.island = gfx::Rect(layout->island_x, layout->island_y,
                           layout->island_w, layout->island_h);
  typed.corner_radius = layout->corner_radius;
  // The header's pane array as a fixed-extent span: indexing is checked, and
  // the two layouts' pane counts cannot drift apart.
  const base::span<const TangentPaneLayout, 4> from_panes(layout->panes);
  static_assert(from_panes.size() == std::tuple_size_v<decltype(typed.panes)>);
  for (size_t pane = 0; pane < typed.panes.size(); ++pane) {
    const TangentPaneLayout& from = from_panes[pane];
    GpuiPaneLayout& to = typed.panes[pane];
    to.page = gfx::Rect(from.page_x, from.page_y, from.page_w, from.page_h);
    to.devtools = gfx::Rect(from.devtools_x, from.devtools_y,
                            from.devtools_w, from.devtools_h);
    to.page_corners = from.page_corners;
    to.devtools_corners = from.devtools_corners;
  }
  static_cast<TangentBrowserView*>(user_data)->SetGpuiPageLayout(typed);
}

void OnPeekBoundsChanged(void* user_data,
                         int32_t x,
                         int32_t y,
                         int32_t width,
                         int32_t height,
                         int32_t corner_radius) {
  if (!user_data) {
    return;
  }
  static_cast<TangentBrowserView*>(user_data)->peek_presentation().SetBounds(
      gfx::Rect(x, y, width, height), corner_radius);
}

// The Peek's live presentation facts: GPUI owns the recede/growth clocks and
// reports per tick; the host applies layer effects and never interprets. argb
// -> SkColor is a pure re-typing.
void OnPeekPresentationChanged(void* user_data,
                               float recede,
                               uint32_t scrim_argb,
                               int32_t present_x,
                               int32_t present_y,
                               int32_t present_width,
                               int32_t present_height,
                               float snapshot_alpha,
                               uint32_t plate_argb) {
  if (!user_data) {
    return;
  }
  static_cast<TangentBrowserView*>(user_data)
      ->peek_presentation()
      .SetPresentation(
          recede, static_cast<SkColor>(scrim_argb),
          gfx::Rect(present_x, present_y, present_width, present_height),
          snapshot_alpha, static_cast<SkColor>(plate_argb));
}

uint32_t ModifiersFromEventFlags(int flags) {
  uint32_t modifiers = 0;
  if (flags & ui::EF_CONTROL_DOWN) {
    modifiers |= 1;
  }
  if (flags & ui::EF_ALT_DOWN) {
    modifiers |= 2;
  }
  if (flags & ui::EF_SHIFT_DOWN) {
    modifiers |= 4;
  }
  if (flags & ui::EF_COMMAND_DOWN) {
    modifiers |= 8;
  }
  if (flags & ui::EF_FUNCTION_DOWN) {
    modifiers |= 16;
  }
  return modifiers;
}

uint32_t ButtonFromEvent(const ui::MouseEvent& event) {
  if (event.IsRightMouseButton()) {
    return 1;
  }
  if (event.IsMiddleMouseButton()) {
    return 2;
  }
  if (event.IsLeftMouseButton()) {
    return 0;
  }
  return UINT32_MAX;
}

// gpui key name for a key event: named keys for specials, otherwise the
// lowercased base character. Empty string = don't forward.
std::string GpuiKeyName(const ui::KeyEvent& event) {
  switch (event.key_code()) {
    case ui::VKEY_RETURN:
      return "enter";
    case ui::VKEY_ESCAPE:
      return "escape";
    case ui::VKEY_BACK:
      return "backspace";
    case ui::VKEY_TAB:
      return "tab";
    case ui::VKEY_SPACE:
      return "space";
    case ui::VKEY_DELETE:
      return "delete";
    case ui::VKEY_LEFT:
      return "left";
    case ui::VKEY_RIGHT:
      return "right";
    case ui::VKEY_UP:
      return "up";
    case ui::VKEY_DOWN:
      return "down";
    case ui::VKEY_HOME:
      return "home";
    case ui::VKEY_END:
      return "end";
    case ui::VKEY_PRIOR:
      return "pageup";
    case ui::VKEY_NEXT:
      return "pagedown";
    default:
      break;
  }
  if (event.key_code() >= ui::VKEY_F1 && event.key_code() <= ui::VKEY_F12) {
    return "f" + std::to_string(event.key_code() - ui::VKEY_F1 + 1);
  }

  char16_t character = event.GetCharacter();
  if (character < 0x20 || character == 0x7F) {
    return std::string();
  }
  // gpui keys are the base (lowercase) character; shift travels as a modifier.
  std::u16string key(1, character);
  std::string utf8 = base::UTF16ToUTF8(key);
  std::transform(utf8.begin(), utf8.end(), utf8.begin(), ::tolower);
  return utf8;
}


// GPUI window handle -> observer tokens re-pinning the traffic lights after
// AppKit re-derives their frames (resize / key / fullscreen-exit passes).
NSMutableDictionary<NSValue*, NSArray*>* g_traffic_light_observers = nil;
NSMutableDictionary<NSValue*, NSArray*>* g_window_visibility_observers = nil;

// The traffic lights sit on the chrome's one control axis, y = 26: the same
// center line as the sidebar toggle and the page card's back/forward/reload
// toolbar. The left inset is the sidebar's CONTENT axis (16px — where the
// sidebar rows' text begins), not the frame's 8px edge rhythm, so the lights
// align with the column's content instead of hugging the window edge. The
// toggle sits just right of the zoom button at LIGHTS_ROOM (secant_sidebar.rs),
// which is derived from secant_kit's TRAFFIC_LIGHTS_X: that constant must equal
// this inset, and CONTROL_AXIS this center. While the sidebar is collapsed the
// lights are hidden entirely (SetTrafficLightsHiddenGpuiMac, driven by island
// x <= 8 in TangentBrowserView::SetGpuiPageLayout).
constexpr CGFloat kTrafficLightsLeftInset = 16.0;
constexpr CGFloat kTrafficLightsCenterY = 26.0;

// Grows `view` to `height`, keeping its top edge where it is.
void GrowFromTop(NSView* view, CGFloat height) {
  NSRect frame = view.frame;
  if (NSHeight(frame) >= height) {
    return;
  }
  if (!view.superview.isFlipped) {
    frame.origin.y = NSMaxY(frame) - height;
  }
  frame.size.height = height;
  [view setFrame:frame];
}

}  // namespace

// Translates the button cluster so its leading (close) button starts at the
// sidebar content inset and every button centers on the control axis,
// preserving AppKit's own button sizes and inter-button spacing. Idempotent —
// safe to re-apply on every notification.
void gpui_bridge_internal::PositionTrafficLights(NSWindow* window) {
  static bool positioning = false;
  if (positioning || !window) {
    return;
  }
  NSButton* close_button = [window standardWindowButton:NSWindowCloseButton];
  NSButton* miniaturize_button =
      [window standardWindowButton:NSWindowMiniaturizeButton];
  NSButton* zoom_button = [window standardWindowButton:NSWindowZoomButton];
  if (!close_button || !miniaturize_button || !zoom_button) {
    return;
  }
  NSView* container = close_button.superview;
  if (!container || miniaturize_button.superview != container ||
      zoom_button.superview != container) {
    return;
  }
  positioning = true;
  // AppKit's titlebar is 32pt, and a view only receives hits inside its
  // superview: on this axis the buttons' bottom row would be dead. Grow the
  // titlebar by exactly what they need. Fullscreen's titlebar belongs to
  // AppKit's reveal animation, so there the buttons center in it instead.
  const bool fullscreen = window.styleMask & NSWindowStyleMaskFullScreen;
  if (!fullscreen) {
    const CGFloat needed =
        std::ceil(kTrafficLightsCenterY + NSHeight(close_button.frame) / 2);
    GrowFromTop(container.superview, needed);
    GrowFromTop(container, needed);
  }
  const CGFloat center_y =
      fullscreen ? NSHeight(container.bounds) / 2 : kTrafficLightsCenterY;
  // Close is the leading button (LTR); translate the cluster as one unit.
  const CGFloat delta_x = kTrafficLightsLeftInset - NSMinX(close_button.frame);
  for (NSButton* button in @[ close_button, miniaturize_button, zoom_button ]) {
    NSRect frame = button.frame;
    const NSPoint prev = frame.origin;
    frame.origin.x += delta_x;
    // The container (titlebar view) is anchored to the window's top edge, so
    // a y-center measured from the top converts through its own height when
    // its coordinates are unflipped.
    frame.origin.y =
        container.isFlipped
            ? center_y - NSHeight(frame) / 2
            : NSHeight(container.bounds) - center_y - NSHeight(frame) / 2;
    if (std::abs(frame.origin.x - prev.x) >= 0.25 ||
        std::abs(frame.origin.y - prev.y) >= 0.25) {
      [button setFrameOrigin:frame.origin];
    }
  }
  positioning = false;
}

namespace {

void PushBackingScale(void* handle, NSWindow* window) {
  if (!handle || !window) {
    return;
  }
  const double scale = [window backingScaleFactor];
  g_api.window_set_scale(handle, scale);
  RunTestHook(g_backing_scale_callback_for_testing, scale);
}

void InstallTrafficLightPositioner(void* handle, NSWindow* ns_window) {
  PositionTrafficLights(ns_window);
  if (handle && g_api.window_set_window_fullscreen) {
    const bool fs = (ns_window.styleMask & NSWindowStyleMaskFullScreen) != 0;
    g_api.window_set_window_fullscreen(handle, fs);
  }
  if (!g_traffic_light_observers) {
    g_traffic_light_observers = [NSMutableDictionary dictionary];
  }
  NSMutableArray* tokens = [NSMutableArray array];
  for (NSNotificationName name in @[
         NSWindowDidResizeNotification, NSWindowDidBecomeKeyNotification,
         NSWindowDidResignKeyNotification, NSWindowDidBecomeMainNotification,
         NSWindowDidResignMainNotification, NSWindowDidEndSheetNotification,
         NSWindowWillEnterFullScreenNotification,
         NSWindowDidEnterFullScreenNotification,
         NSWindowWillExitFullScreenNotification,
         NSWindowDidExitFullScreenNotification,
         NSWindowDidChangeBackingPropertiesNotification
       ]) {
    id token = [NSNotificationCenter.defaultCenter
        addObserverForName:name
                    object:ns_window
                     queue:nil
                usingBlock:^(NSNotification* notification) {
                  NSWindow* window = notification.object;
                  if (!window) {
                    return;
                  }
                  if ([notification.name
                          isEqualToString:
                              NSWindowDidChangeBackingPropertiesNotification]) {
                    // The opaque GPUI handle is not an Objective-C owner, so
                    // capturing it cannot retain the window.
                    PushBackingScale(handle, window);
                  } else if ([notification.name
                                 isEqualToString:
                                     NSWindowWillEnterFullScreenNotification] ||
                             [notification.name
                                 isEqualToString:
                                     NSWindowDidEnterFullScreenNotification]) {
                    if (handle && g_api.window_set_window_fullscreen) {
                      g_api.window_set_window_fullscreen(handle, true);
                    }
                    RefreshTrafficLightsClipGpuiMac(reinterpret_cast<uintptr_t>(handle));
                    PositionTrafficLights(window);
                  } else if ([notification.name
                                 isEqualToString:
                                     NSWindowWillExitFullScreenNotification] ||
                             [notification.name
                                 isEqualToString:
                                     NSWindowDidExitFullScreenNotification]) {
                    if (handle && g_api.window_set_window_fullscreen) {
                      g_api.window_set_window_fullscreen(handle, false);
                    }
                    RefreshTrafficLightsClipGpuiMac(reinterpret_cast<uintptr_t>(handle));
                    PositionTrafficLights(window);
                  } else {
                    PositionTrafficLights(window);
                  }
                }];
    [tokens addObject:token];
  }
  // AppKit's NSThemeFrame silently re-tiles the titlebar and resets traffic
  // light origins back to y=14pt on title updates (`setTitle:` on every tab
  // switch / navigation), sheet dismissal, and internal layout passes without
  // firing window-resize notifications. Observing frame changes directly on
  // the close button and its titlebar container catches every reset. A button
  // ignores setFrameOrigin: while AppKit itself is moving it, so what doesn't
  // hold at once is put right as soon as AppKit is done, before the window is
  // drawn.
  NSButton* close_button = [ns_window standardWindowButton:NSWindowCloseButton];
  __block bool scheduled = false;
  NSMutableArray<NSView*>* watched_views = [NSMutableArray array];
  if (close_button) {
    [watched_views addObject:close_button];
    if (close_button.superview) {
      [watched_views addObject:close_button.superview];
      if (close_button.superview.superview) {
        [watched_views addObject:close_button.superview.superview];
      }
    }
  }
  for (NSView* watched in watched_views) {
    watched.postsFrameChangedNotifications = YES;
    __weak NSWindow* weak_window = ns_window;
    id token = [NSNotificationCenter.defaultCenter
        addObserverForName:NSViewFrameDidChangeNotification
                    object:watched
                     queue:nil
                usingBlock:^(NSNotification*) {
                  PositionTrafficLights(weak_window);
                  if (scheduled) {
                    return;
                  }
                  scheduled = true;
                  [NSRunLoop.mainRunLoop
                      performInModes:@[ NSRunLoopCommonModes ]
                               block:^{
                                 PositionTrafficLights(weak_window);
                                 // Last, so its own moves schedule nothing.
                                 scheduled = false;
                               }];
                }];
    [tokens addObject:token];
  }
  g_traffic_light_observers[[NSValue valueWithPointer:handle]] = tokens;
}

}  // namespace

uintptr_t InitGpuiBridgeMac(TangentBrowserView* browser_view,
                            views::View* gpui_host) {
  if (!LoadGpuiBridgeDylib() || !browser_view || !gpui_host) {
    return 0;
  }

  views::Widget* widget = gpui_host->GetWidget();
  if (!widget) {
    LOG(ERROR) << "Widget not available yet";
    return 0;
  }

  NSWindow* ns_window = widget->GetNativeWindow().GetNativeNSWindow();
  NSView* content_view = [ns_window contentView];
  if (!content_view) {
    LOG(ERROR) << "Content view not available";
    return 0;
  }

  NSRect frame = [content_view frame];

  // The content view must be layer-backed: it hosts the layer-backed GPUI
  // Metal view and the empty-state NSVisualEffectView backdrop, whose
  // within-window compositing requires a layer-backed common ancestor.
  const BOOL content_view_was_layer_backed = [content_view wantsLayer];
  [content_view setWantsLayer:YES];
  VLOG(1) << "Tangent content-view layer backing before="
          << content_view_was_layer_backed
          << " after=" << [content_view wantsLayer];

  // Colorless blur backdrop for Landing and themed window glass, inserted at
  // the BACK of the content view (below web content and the GPUI host view
  // added below). behindWindow blending samples the desktop behind the whole
  // window and blurs it, so the empty island reads as frosted glass instead of
  // a raw transparent hole (the window is already setOpaque:NO / clear
  // background for the desktop show-through, which behindWindow blending
  // requires).
  //
  // View-order invariant: this MUST stay at the bottom of the stack. It is
  // only visible where everything above it is transparent — translucent GPUI
  // chrome, or the GPUI hole + Landing content layer
  // (SetBackgroundVisible(false)). Real web content is opaque above it, so the
  // effect never sits over page pixels.
  TangentBlurredView* backdrop_view =
      [[TangentBlurredView alloc] initWithFrame:[content_view bounds]];
  [backdrop_view setBlendingMode:NSVisualEffectBlendingModeBehindWindow];
  [backdrop_view
      setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
  // Hidden until the window enters Landing or its active space enables glass;
  // the corresponding setters toggle it. Web content remains opaque above it.
  [backdrop_view setHidden:YES];
  [content_view addSubview:backdrop_view
                positioned:NSWindowBelow
                relativeTo:nil];

  // The GPUI UNDERLAY host: sandwich slot 2 of
  // [backdrop] < underlay < views compositor (every page) < GPUI overlay.
  // Inserted directly above the backdrop — the same slot Chromium's
  // SubviewSorter assigns it on every later re-sort, because the view answers
  // -tangentBelowCompositor (prompts.patch patch to
  // native_widget_ns_window_bridge.mm); a plain NSView here would instead be
  // popped above the pages on the first native-view attach. Per-view setup
  // mirrors the overlay host below (autoresizing + layer-backed): its frame
  // tracks the content view by autoresizing and the Rust side sizes its own
  // surface from the shared window handle's resize pushes, so nothing else
  // host-side ever sizes it. Attached to the GPUI window once create_window
  // has returned a handle (below).
  TangentGpuiUnderlayView* underlay_view =
      [[TangentGpuiUnderlayView alloc] initWithFrame:[content_view bounds]];
  [underlay_view
      setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
  [underlay_view setWantsLayer:YES];
  [content_view addSubview:underlay_view
                positioned:NSWindowAbove
                relativeTo:backdrop_view];
  VLOG(1) << "GPUI underlay view inserted above the backdrop";

  // Dedicated host view for GPUI's CAMetalLayer (wgpu attaches its layer to
  // the view we hand it — giving it the contentView itself would fight the
  // window's own layer). Inserted at the FRONT: GPUI draws all browser
  // chrome above Chrome's compositor and the web-content NSView, leaving a
  // transparent hole where web content shows through. It is click-through
  // (hitTest returns nil); input reaches GPUI via the views tree.
  NSView* gpui_view =
      [[TangentGpuiHostView alloc] initWithFrame:[content_view bounds]];
  [gpui_view setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
  [gpui_view setWantsLayer:YES];
  [content_view addSubview:gpui_view positioned:NSWindowAbove relativeTo:nil];
  VLOG(1) << "GPUI host view inserted at FRONT of content view";

  // One native overlay backdrop per window, directly below GPUI (which draws
  // the panel tint/content) and above Chromium's web-content NSView. Hidden
  // until Rust publishes the frontmost panel's real laid-out bounds.
  NSView* overlay_glass_panel = nil;
  BOOL overlay_uses_glass_effect = NO;
  if (@available(macOS 26.0, *)) {
    TangentOverlayGlassEffectView* glass =
        [[TangentOverlayGlassEffectView alloc] initWithFrame:NSZeroRect];
    // Deliberately do not set tintColor: GPUI is the sole color authority.
    overlay_glass_panel = glass;
    overlay_uses_glass_effect = YES;
  } else {
    overlay_glass_panel =
        [[TangentOverlayBlurredView alloc] initWithFrame:NSZeroRect];
  }
  [overlay_glass_panel setWantsLayer:YES];
  [[overlay_glass_panel layer] setMasksToBounds:YES];
  [overlay_glass_panel setHidden:YES];
  [content_view addSubview:overlay_glass_panel
                positioned:NSWindowBelow
                relativeTo:gpui_view];

  void* handle = g_api.create_window(
      (__bridge void*)gpui_view, frame.size.width, frame.size.height,
      [ns_window backingScaleFactor],
      browser_view->browser()->GetProfile()->IsOffTheRecord(), browser_view,
      OnGpuiEvent, OnPageLayoutChanged);
  if (!handle) {
    LOG(ERROR) << "Failed to create GPUI window";
    [overlay_glass_panel removeFromSuperview];
    [gpui_view removeFromSuperview];
    [underlay_view removeFromSuperview];
    [backdrop_view removeFromSuperview];
    [content_view setWantsLayer:content_view_was_layer_backed];
    return 0;
  }

  // Attach the paint-only underlay surface (shared state, no input, destroyed
  // with the window). Secant's HostLayer::attach creates each CAMetalLayer with
  // direct presentation by default (TANGENT_PRESENT_WITH_TRANSACTION=1
  // opts into transaction-bound presentation), so neither probe-layer cleanup nor post-hoc reconfiguration is
  // needed here.
  g_api.window_attach_underlay(handle, (__bridge void*)underlay_view);

  TangentGpuiHostView* host_view = static_cast<TangentGpuiHostView*>(gpui_view);
  host_view.tangentHandle = handle;
  g_api.window_set_peek_bounds_callback(handle, OnPeekBoundsChanged);
  g_api.window_set_peek_presentation_callback(handle,
                                              OnPeekPresentationChanged);
  host_view.backdropView = backdrop_view;
  host_view.overlayGlassPanel = overlay_glass_panel;
  host_view.overlayUsesGlassEffect = overlay_uses_glass_effect;
  host_view.underlayView = underlay_view;
  host_view.tangentEmpty = NO;
  host_view.themeTranslucency = 0.0;
  if (!g_host_views) {
    g_host_views = [NSMutableDictionary dictionary];
  }
  g_host_views[[NSValue valueWithPointer:handle]] = host_view;
  if (!g_tab_selection_escape_monitor) {
    g_tab_selection_escape_monitor = [NSEvent
        addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
                                     handler:^NSEvent*(NSEvent* event) {
                                       return OfferEscapeToSidebarSelection(
                                           event);
                                     }];
  }
  if (!g_outside_click_monitor) {
    g_outside_click_monitor = [NSEvent
        addLocalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown
                                     handler:^NSEvent*(NSEvent* event) {
                                       return NotifyOverlayOutsideMouseDown(
                                           event);
                                     }];
  }

  [ns_window setOpaque:NO];
  [ns_window setBackgroundColor:[NSColor clearColor]];

  // GPUI owns the whole chrome; hide the native title text and titlebar
  // material (traffic lights stay).
  [ns_window setTitleVisibility:NSWindowTitleHidden];
  [ns_window setTitlebarAppearsTransparent:YES];

  // Pin the traffic lights onto the GPUI top bar's control axis (aligned
  // with the sidebar-collapse button) and keep them pinned across AppKit
  // re-layout passes.
  InstallTrafficLightPositioner(handle, ns_window);

  LogContentViewOrder(content_view, "init");

  return reinterpret_cast<uintptr_t>(handle);
}

bool CarrySettingsSectionGpuiMac(uintptr_t original, uintptr_t replacement) {
  return original && replacement && GpuiBridgeReady() &&
         g_api.window_carry_settings_section(reinterpret_cast<void*>(original),
                                             reinterpret_cast<void*>(replacement));
}

void DestroyGpuiBridgeMac(uintptr_t handle) {
  if (!handle) {
    return;
  }
  NSValue* key = [NSValue valueWithPointer:reinterpret_cast<void*>(handle)];
  for (id token in g_traffic_light_observers[key]) {
    [NSNotificationCenter.defaultCenter removeObserver:token];
  }
  TangentGpuiHostView* welcome_host = HostViewFor(handle);
  [static_cast<TangentWelcomePanel*>(welcome_host.welcomePanel)
      detachRestoringBrowser:NO];
  welcome_host.welcomePanel = nil;
  [g_traffic_light_observers removeObjectForKey:key];
  for (id token in g_window_visibility_observers[key]) {
    [NSNotificationCenter.defaultCenter removeObserver:token];
  }
  [g_window_visibility_observers removeObjectForKey:key];
  TangentGpuiHostView* host_view = g_host_views[key];
  if (host_view) {
    [host_view.overlayGlassPanel removeFromSuperview];
    host_view.overlayGlassPanel = nil;
    host_view.tangentHandle = nullptr;
    [g_host_views removeObjectForKey:key];
    if (!g_host_views.count && g_tab_selection_escape_monitor) {
      [NSEvent removeMonitor:g_tab_selection_escape_monitor];
      g_tab_selection_escape_monitor = nil;
    }
    if (!g_host_views.count && g_outside_click_monitor) {
      [NSEvent removeMonitor:g_outside_click_monitor];
      g_outside_click_monitor = nil;
    }
  }
  g_api.destroy_window(reinterpret_cast<void*>(handle));
  // Symmetric with InitGpuiBridgeMac (insert, then create/attach): the overlay
  // host and the underlay each carry a GPUI-owned CAMetalLayer, so they leave
  // the content view only AFTER destroy_window has dropped those renderers.
  // The backdrop goes with them; the content view then holds nothing of ours.
  if (host_view) {
    [host_view.underlayView removeFromSuperview];
    host_view.underlayView = nil;
    [host_view.backdropView removeFromSuperview];
    host_view.backdropView = nil;
    [host_view removeFromSuperview];
  }
}

TangentFrameTickResult FrameTickGpuiMac(uintptr_t handle) {
  if (!handle) {
    return TangentFrameTickResult{};
  }
  return g_api.window_on_frame_ex(reinterpret_cast<void*>(handle));
}

#if !defined(OFFICIAL_BUILD)
bool TangentTestInput::WelcomePanelIsKey() const {
  return HostViewFor(view_->gpui_handle_).welcomePanel.isKeyWindow;
}
#endif

void SetWelcomePanelGpuiMac(uintptr_t handle, bool visible, bool import_only) {
  TangentGpuiHostView* host = HostViewFor(handle);
  if (visible && host.window && !host.welcomePanel) {
    TangentWelcomePanel* panel = [[TangentWelcomePanel alloc] initWithHost:host
                                                             importOnly:import_only];
    host.welcomePanel = panel;
    [panel present];
  } else if (!visible && host.welcomePanel) {
    TangentWelcomePanel* panel = static_cast<TangentWelcomePanel*>(host.welcomePanel);
    host.welcomePanel = nil;
    [panel detachRestoringBrowser:YES];
  }
}

bool StartOnboardingGpuiMac(uintptr_t handle) {
  return handle &&
         g_api.window_start_onboarding(reinterpret_cast<void*>(handle));
}

void WindowSetVisibleGpuiMac(uintptr_t handle, bool visible) {
  if (handle) {
    g_api.window_set_visible(reinterpret_cast<void*>(handle), visible);
  }
}

void SetFrameWakeGpuiMac(uintptr_t handle,
                         TangentFrameWakeCallback callback,
                         void* context) {
  if (handle) {
    g_api.window_set_wake_callback(reinterpret_cast<void*>(handle), callback,
                                   context);
  }
}

void ObserveWindowVisibilityGpuiMac(
    uintptr_t handle,
    base::RepeatingCallback<void(bool)> on_visibility_changed) {
  TangentGpuiHostView* host_view = HostViewFor(handle);
  NSWindow* ns_window = host_view.window;
  if (!ns_window) {
    return;
  }
  if (!g_window_visibility_observers) {
    g_window_visibility_observers = [NSMutableDictionary dictionary];
  }
  // Follow the rendering view while the tiled Chromium window is ordered out.
  __weak TangentGpuiHostView* weak_host = host_view;
  NSMutableArray* tokens = [NSMutableArray array];
  for (NSNotificationName name in @[
         NSWindowDidChangeOcclusionStateNotification,
         NSWindowDidMiniaturizeNotification,
         NSWindowDidDeminiaturizeNotification
       ]) {
    id token = [NSNotificationCenter.defaultCenter
        addObserverForName:name
                    object:nil
                     queue:nil
                usingBlock:^(NSNotification* notification) {
                  NSWindow* window = notification.object;
                  if (!window || window != weak_host.window) {
                    return;
                  }
                  on_visibility_changed.Run(
                      !window.miniaturized &&
                      (window.occlusionState & NSWindowOcclusionStateVisible));
                }];
    [tokens addObject:token];
  }
  g_window_visibility_observers[[NSValue
      valueWithPointer:reinterpret_cast<void*>(handle)]] = tokens;
  // Sync initial occlusion state so a window opened already occluded (behind
  // another app, on another Space, or under a locked display) enters kOccluded
  // immediately instead of waiting for a change notification that never fires.
  on_visibility_changed.Run(
      !ns_window.miniaturized &&
      (ns_window.occlusionState & NSWindowOcclusionStateVisible));
}

base::OnceClosure PauseContextMenuPointerMac(uintptr_t handle) {
  TangentGpuiHostView* host = HostViewFor(handle);
  host.trackingContextMenu = YES;
  return base::BindOnce([](TangentGpuiHostView* view) {
    view.trackingContextMenu = NO;
  }, host);
}

bool PointsAtControlGpuiMac(uintptr_t handle, const gfx::Point& point) {
  return handle && g_api.window_points_at_control(
                       reinterpret_cast<void*>(handle), point.x(), point.y());
}

namespace {

// Whether the browser window's own pointer is the surface's pointer. During
// setup the surface lives in the setup panel and gets AppKit's events there.
// The window behind it goes on reporting moves and exits, in its own
// coordinates: an exit took the hover off the setup control being pointed at.
bool WindowPointerIsTheSurfaces(uintptr_t handle) {
  if (!handle) {
    return false;
  }
  TangentGpuiHostView* host = HostViewFor(handle);
  return !host.trackingContextMenu && !host.welcomePanel;
}

}  // namespace

bool ForwardMouseEventGpuiMac(uintptr_t handle, const ui::MouseEvent& event) {
  if (!WindowPointerIsTheSurfaces(handle)) {
    return false;
  }

  uint32_t kind;
  double delta_x = 0;
  double delta_y = 0;
  uint32_t click_count = static_cast<uint32_t>(event.GetClickCount());
  switch (event.type()) {
    case ui::EventType::kMousePressed:
      kind = TANGENT_MOUSE_DOWN;
      break;
    case ui::EventType::kMouseReleased:
      kind = TANGENT_MOUSE_UP;
      break;
    case ui::EventType::kMouseDragged:
      // GetClickCount() is only filled for press/release; the Rust side
      // reads (button, click_count>0) as "this button is HELD during the
      // move". Without this a drag forwards as a buttonless hover move and
      // GPUI can never track it. (The Obj-C palette path already does this.)
      kind = TANGENT_MOUSE_MOVE;
      click_count = 1;
      break;
    case ui::EventType::kMouseMoved:
      kind = TANGENT_MOUSE_MOVE;
      break;
    case ui::EventType::kMousewheel: {
      const ui::MouseWheelEvent& offsets = *event.AsMouseWheelEvent();
      const GpuiWheel wheel = GpuiWheelFromEvent(event).value_or(GpuiWheel{
          TANGENT_MOUSE_SCROLL, static_cast<float>(offsets.x_offset()),
          static_cast<float>(offsets.y_offset())});
      kind = wheel.kind;
      delta_x = wheel.dx;
      delta_y = wheel.dy;
      break;
    }
    case ui::EventType::kMouseExited:
      kind = TANGENT_MOUSE_EXITED;
      break;
    default:
      return false;
  }

  return g_api.window_handle_mouse(
      reinterpret_cast<void*>(handle), kind, event.location().x(),
      event.location().y(), ButtonFromEvent(event),
      ModifiersFromEventFlags(event.flags()), click_count, delta_x, delta_y);
}

bool ForwardScrollEventGpuiMac(uintptr_t handle,
                               uint32_t kind,
                               float x,
                               float y,
                               float dx,
                               float dy,
                               int event_flags) {
  if (!WindowPointerIsTheSurfaces(handle)) {
    return false;
  }
  // Same marshalling as ForwardMouseEventGpuiMac's wheel case: buttonless
  // (UINT32_MAX), click_count 0, deltas in the trailing pair; only the kind
  // differs — it carries the gesture phase (kGpuiScrollKind*).
  return g_api.window_handle_mouse(reinterpret_cast<void*>(handle), kind, x, y,
                                   UINT32_MAX,
                                   ModifiersFromEventFlags(event_flags),
                                   /*click_count=*/0, dx, dy);
}

bool ForwardKeyEventGpuiMac(uintptr_t handle, const ui::KeyEvent& event) {
  if (handle == 0) {
    return false;
  }
  if (event.type() != ui::EventType::kKeyPressed &&
      event.type() != ui::EventType::kKeyReleased) {
    return false;
  }

  std::string key = GpuiKeyName(event);
  if (key.empty()) {
    return false;
  }

  // Text the key would type: printable characters without command/control.
  std::string key_char;
  char16_t character = event.GetCharacter();
  bool is_chord =
      (event.flags() & (ui::EF_COMMAND_DOWN | ui::EF_CONTROL_DOWN)) != 0;
  if (!is_chord && character >= 0x20 && character != 0x7F) {
    key_char = base::UTF16ToUTF8(std::u16string(1, character));
  }

  return g_api.window_handle_key(
      reinterpret_cast<void*>(handle),
      event.type() == ui::EventType::kKeyPressed, key.c_str(),
      key_char.empty() ? nullptr : key_char.c_str(),
      ModifiersFromEventFlags(event.flags()), event.is_repeat());
}

void ResizeGpuiBridgeMac(uintptr_t handle,
                         views::Widget* widget,
                         double width,
                         double height) {
  if (handle) {
    g_api.window_resized(reinterpret_cast<void*>(handle), width, height);
  }
  // Keep the resize path as an eager refresh; same-size display moves arrive
  // independently through NSWindowDidChangeBackingPropertiesNotification.
  if (handle && widget) {
    NSWindow* ns_window = widget->GetNativeWindow().GetNativeNSWindow();
    PushBackingScale(reinterpret_cast<void*>(handle), ns_window);
  }
}

void SetBackingScaleCallbackForTesting(
    base::RepeatingCallback<void(double)> callback) {
  InstallTestHook(g_backing_scale_callback_for_testing, std::move(callback));
}

void SetTabsPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  InstallTestHook(g_tabs_push_callback_for_testing, std::move(callback));
}

void SetSavedTabsPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, const std::vector<GpuiSavedTabInfo>&)>
        callback) {
  InstallTestHook(g_saved_tabs_push_callback_for_testing, std::move(callback));
}

void SetDownloadsListPushCallbackForTesting(
    base::RepeatingCallback<void(const std::vector<GpuiDownloadRowInfo>&,
                                 size_t total)> callback) {
  InstallTestHook(g_downloads_list_push_callback_for_testing,
                  std::move(callback));
}

void SetActiveDownloadsPushCallbackForTesting(
    base::RepeatingCallback<void(const std::vector<GpuiDownloadRowInfo>&)>
        callback) {
  InstallTestHook(g_active_downloads_push_callback_for_testing,
                  std::move(callback));
}

void SetSpacesPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  InstallTestHook(g_spaces_push_callback_for_testing, std::move(callback));
}

void SetProfilesPushCallbackForTesting(
    base::RepeatingCallback<void(size_t)> callback) {
  InstallTestHook(g_profiles_push_callback_for_testing, std::move(callback));
}

void SetProfileDeletionRefusedPushCallbackForTesting(
    base::RepeatingCallback<void(const std::string&, ProfileDeletionRefusal)>
        callback) {
  InstallTestHook(g_profile_deletion_refused_push_callback_for_testing,
                  std::move(callback));
}

void SetExtensionRefusedPushCallbackForTesting(
    base::RepeatingCallback<void(const ExtensionRefusalFact&)> callback) {
  InstallTestHook(g_extension_refused_push_callback_for_testing,
                  std::move(callback));
}

void SetSealPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t)> callback) {
  InstallTestHook(g_seal_push_callback_for_testing, std::move(callback));
}

void SetPagePushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, const std::string&, uint8_t)>
        callback) {
  InstallTestHook(g_page_push_callback_for_testing, std::move(callback));
}

void SetZoomPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, int, bool)> callback) {
  InstallTestHook(g_zoom_push_callback_for_testing, std::move(callback));
}

void SetSurfacesPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t,
                                 const std::vector<GpuiSurfaceInfo>&)>
        callback) {
  InstallTestHook(g_surfaces_push_callback_for_testing, std::move(callback));
}

void SetSiteControlsPushCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, const GpuiSiteControls&)>
        callback) {
  InstallTestHook(g_site_controls_push_callback_for_testing,
                  std::move(callback));
}

void SetRunCommandCallbackForTesting(
    base::RepeatingCallback<void(uintptr_t, int, bool)> callback) {
  InstallTestHook(g_run_command_callback_for_testing, std::move(callback));
}
gfx::NativeViewAccessible AttachGpuiAccessibilityMac(
    uintptr_t handle,
    gfx::NativeViewAccessible parent) {
  if (!handle) {
    return gfx::NativeViewAccessible();
  }
  TangentGpuiHostView* host_view = HostViewFor(handle);
  host_view.tangentAccessibilityParent = parent.Get();
  return gfx::NativeViewAccessible(host_view);
}

}  // namespace tangent
