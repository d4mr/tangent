// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/webkit/tangent_webkit_surface.h"

#import <AppKit/AppKit.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>

#include <algorithm>
#include <cmath>
#include <utility>

#include "base/barrier_closure.h"
#include "base/check_is_test.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/strings/strcat.h"
#include "base/strings/string_util.h"
#include "base/strings/stringprintf.h"
#include "base/strings/sys_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "chrome/browser/profiles/profile.h"
#include "components/prefs/pref_change_registrar.h"
#include "components/prefs/pref_service.h"
#include "content/public/browser/storage_partition.h"
#include "net/base/apple/url_conversions.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_constants.h"
#include "net/cookies/cookie_options.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "skia/ext/skia_utils_mac.h"
#include "tangent/browser/webkit/tangent_webkit_content_blocker.h"
#include "tangent/browser/webkit/tangent_webkit_data_stores.h"
#include "tangent/browser/webkit/tangent_webkit_loader.h"
#include "tangent/common/tangent_privacy_prefs.h"
#include "url/origin.h"

// The WebKit API this file calls, declared locally. Its headers are not
// imported: a module import can autolink the framework, and no Tangent target
// may link it (tangent_webkit_loader.h). The enum values mirror WebKit's
// public headers, which are ABI.
namespace {
constexpr NSInteger kWKNavigationActionPolicyCancel = 0;
constexpr NSInteger kWKNavigationActionPolicyAllow = 1;
constexpr NSInteger kWKNavigationResponsePolicyCancel = 0;
constexpr NSInteger kWKNavigationResponsePolicyAllow = 1;
constexpr NSInteger kWKPermissionDecisionDeny = 2;
constexpr NSInteger kWKUserScriptInjectionTimeAtDocumentStart = 0;
constexpr NSInteger kWKMediaPlaybackStatePlaying = 1;
constexpr NSInteger kWKFullscreenStateNotInFullscreen = 0;
// _WKMediaMutedState bit for page audio.
constexpr NSUInteger kWKMediaAudioMuted = 1 << 0;
constexpr double kMinPageZoom = 0.25;
constexpr double kMaxPageZoom = 5.0;
constexpr double kPageZoomStep = 1.1;
constexpr base::TimeDelta kMediaStateCoalesce = base::Milliseconds(100);
// One message name, in Tangent's own content world: the page cannot see it.
NSString* const kMediaStateMessage = @"tangentMediaState";
NSString* const kMediaStateScript =
    @"(() => {"
     "  const post = () => {"
     "    try { webkit.messageHandlers.tangentMediaState.postMessage(0); }"
     "    catch (e) {}"
     "  };"
     "  for (const type of ['play', 'playing', 'pause', 'ended', 'emptied',"
     "                      'volumechange']) {"
     "    document.addEventListener(type, post,"
     "                              {capture: true, passive: true});"
     "  }"
     "})();";
}  // namespace

@protocol TangentWKPreferences <NSObject>
- (void)setElementFullscreenEnabled:(BOOL)enabled;
@end

@protocol TangentWKUserContentController <NSObject>
- (void)addUserScript:(id)userScript;
- (void)addScriptMessageHandler:(id)handler
                   contentWorld:(id)world
                           name:(NSString*)name;
- (void)removeAllScriptMessageHandlers;
@end

@protocol TangentWKConfiguration <NSObject>
- (void)setWebsiteDataStore:(id)store;
- (void)setApplicationNameForUserAgent:(NSString*)name;
- (id<TangentWKPreferences>)preferences;
- (id<TangentWKUserContentController>)userContentController;
@end

@protocol TangentWKContentWorldClass <NSObject>
+ (id)worldWithName:(NSString*)name;
+ (id)pageWorld;
@end

@protocol TangentWKHTTPCookieStore <NSObject>
- (void)getAllCookies:(void (^)(NSArray<NSHTTPCookie*>*))completionHandler;
- (void)setCookie:(NSHTTPCookie*)cookie
    completionHandler:(void (^)(void))completionHandler;
@end

@protocol TangentWKWebsiteDataStore <NSObject>
- (id<TangentWKHTTPCookieStore>)httpCookieStore;
@end

@protocol TangentWKUserScript <NSObject>
- (instancetype)initWithSource:(NSString*)source
                 injectionTime:(NSInteger)injectionTime
              forMainFrameOnly:(BOOL)forMainFrameOnly
                inContentWorld:(id)world;
@end

@protocol TangentWKSnapshotConfiguration <NSObject>
- (void)setAfterScreenUpdates:(BOOL)afterScreenUpdates;
@end

@protocol TangentWKWebView <NSObject>
- (instancetype)initWithFrame:(NSRect)frame configuration:(id)configuration;
- (void)setNavigationDelegate:(id)delegate;
- (void)setUIDelegate:(id)delegate;
- (id)loadRequest:(NSURLRequest*)request;
- (id)reload;
- (id)reloadFromOrigin;
- (void)stopLoading;
- (id)goBack;
- (id)goForward;
- (void)takeSnapshotWithConfiguration:(id)snapshotConfiguration
                    completionHandler:(void (^)(NSImage* snapshotImage,
                                                NSError* error))handler;
- (NSURL*)URL;
- (NSString*)title;
- (BOOL)isLoading;
- (BOOL)canGoBack;
- (BOOL)canGoForward;
- (BOOL)hasOnlySecureContent;
- (NSInteger)fullscreenState;
- (NSColor*)themeColor;
- (NSColor*)underPageBackgroundColor;
- (CGFloat)pageZoom;
- (void)setPageZoom:(CGFloat)pageZoom;
- (NSPrintOperation*)printOperationWithPrintInfo:(NSPrintInfo*)printInfo;
- (void)requestMediaPlaybackStateWithCompletionHandler:
    (void (^)(NSInteger))completionHandler;
- (void)pauseAllMediaPlaybackWithCompletionHandler:
    (void (^)(void))completionHandler;
- (void)closeAllMediaPresentationsWithCompletionHandler:
    (void (^)(void))completionHandler;
- (void)evaluateJavaScript:(NSString*)javaScriptString
         completionHandler:(void (^)(id, NSError*))completionHandler;
// Private; every call is guarded with -respondsToSelector:.
- (void)_setPageMuted:(NSUInteger)state;
- (NSUInteger)_mediaMutedState;
@end

@protocol TangentWKNavigationAction <NSObject>
- (NSURLRequest*)request;
- (id)targetFrame;
- (BOOL)shouldPerformDownload;
@end

@protocol TangentWKNavigationResponse <NSObject>
- (BOOL)canShowMIMEType;
- (BOOL)isForMainFrame;
@end

@protocol TangentWKOpenPanelParameters <NSObject>
- (BOOL)allowsMultipleSelection;
- (BOOL)allowsDirectories;
@end

// Hit-test-transparent subview that carries the Peek scrim layer above the
// WKWebView. Keeping it as an NSView subview positioned above the web view
// guarantees AppKit never re-sorts the web view's backing layer above it.
@interface TangentWebKitScrimView : NSView
@end

@implementation TangentWebKitScrimView

- (instancetype)initWithFrame:(NSRect)frame {
  if ((self = [super initWithFrame:frame])) {
    self.wantsLayer = YES;
    self.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    self.layer.zPosition = 1000;
    self.layer.opacity = 0;
    self.layer.actions = @{
      @"bounds" : NSNull.null,
      @"position" : NSNull.null,
      @"opacity" : NSNull.null,
      @"backgroundColor" : NSNull.null,
    };
  }
  return self;
}

- (NSView*)hitTest:(NSPoint)point {
  return nil;
}

@end

// The container: an unflipped layer-backed view (so its corner mask and recede
// are plain layer geometry) that fills itself with the web view, with the Peek
// scrim view topmost above it.
@interface TangentWebKitSurfaceView : NSView
@property(nonatomic, assign) tangent::webkit::TangentWebKitSurface* owner;
- (void)adoptWebView:(NSView*)webView;
- (void)applyScrim:(SkColor)color;
- (void)finishDeferredRemoval;
@end

static char kFirstResponderContext = 0;

@implementation TangentWebKitSurfaceView {
  NSView* __weak _webView;
  TangentWebKitScrimView* __strong _scrimView;
  NSWindow* __weak _observedWindow;
  NSTimeInterval _lastFocusEventTimestamp;
  BOOL _removalDeferred;
}

@synthesize owner = _owner;

- (void)dealloc {
  [self stopObservingWindow];
}

- (void)stopObservingWindow {
  if (_observedWindow) {
    [_observedWindow removeObserver:self
                         forKeyPath:@"firstResponder"
                            context:&kFirstResponderContext];
    _observedWindow = nil;
  }
}

- (void)viewWillMoveToWindow:(NSWindow*)newWindow {
  [self stopObservingWindow];
  [super viewWillMoveToWindow:newWindow];
}

- (void)viewDidMoveToWindow {
  [super viewDidMoveToWindow];
  if (self.window) {
    _observedWindow = self.window;
    [_observedWindow addObserver:self
                      forKeyPath:@"firstResponder"
                         options:NSKeyValueObservingOptionNew
                         context:&kFirstResponderContext];
  }
}

- (void)observeValueForKeyPath:(NSString*)keyPath
                      ofObject:(id)object
                        change:(NSDictionary<NSKeyValueChangeKey, id>*)change
                       context:(void*)context {
  if (context != &kFirstResponderContext) {
    [super observeValueForKeyPath:keyPath
                         ofObject:object
                           change:change
                          context:context];
    return;
  }
  if (!_owner || !_observedWindow) {
    return;
  }
  NSResponder* responder = _observedWindow.firstResponder;
  if ([responder isKindOfClass:NSView.class] &&
      [(NSView*)responder isDescendantOf:self]) {
    _owner->OnViewFocused();
  }
}

- (NSView*)hitTest:(NSPoint)point {
  NSView* hit = [super hitTest:point];
  if (hit && _owner) {
    NSEvent* event = NSApp.currentEvent;
    if (event &&
        (event.type == NSEventTypeLeftMouseDown ||
         event.type == NSEventTypeRightMouseDown ||
         event.type == NSEventTypeOtherMouseDown) &&
        event.timestamp != _lastFocusEventTimestamp) {
      _lastFocusEventTimestamp = event.timestamp;
      _owner->OnViewFocused();
    }
  }
  return hit;
}

- (instancetype)initWithFrame:(NSRect)frame {
  if ((self = [super initWithFrame:frame])) {
    self.wantsLayer = YES;
    self.layer.masksToBounds = YES;
    self.layer.cornerCurve = kCACornerCurveCircular;
    self.layer.backgroundColor = NSColor.blackColor.CGColor;
    _scrimView = [[TangentWebKitScrimView alloc] initWithFrame:self.bounds];
    [self addSubview:_scrimView];
  }
  return self;
}

- (void)adoptWebView:(NSView*)webView {
  _webView = webView;
  webView.frame = self.bounds;
  webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
  [self addSubview:webView positioned:NSWindowBelow relativeTo:_scrimView];
}

- (void)layout {
  [super layout];
  _scrimView.frame = self.bounds;
}

// AppKit assigns layer.frame, which is undefined under a live transform. The
// recede is presentation and never geometry, so it is lifted around the
// assignment; the layout re-applies the recede for the new frame right after.
- (void)setFrame:(NSRect)frame {
  CALayer* layer = self.layer;
  const CATransform3D live = layer ? layer.transform : CATransform3DIdentity;
  const bool transformed = !CATransform3DIsIdentity(live);
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  if (transformed) {
    layer.transform = CATransform3DIdentity;
  }
  [super setFrame:frame];
  _scrimView.frame = self.bounds;
  if (transformed) {
    layer.transform = live;
  }
  [CATransaction commit];
}

- (void)applyScrim:(SkColor)color {
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  _scrimView.frame = self.bounds;
  const CGFloat alpha = SkColorGetA(color) / 255.0;
  _scrimView.layer.backgroundColor =
      [NSColor colorWithSRGBRed:SkColorGetR(color) / 255.0
                          green:SkColorGetG(color) / 255.0
                           blue:SkColorGetB(color) / 255.0
                          alpha:1.0]
          .CGColor;
  _scrimView.layer.opacity = alpha;
  [CATransaction commit];
}

// While WebKit holds this page in its own fullscreen window, leaving the view
// tree would strand the page there. The container parks hidden instead, and
// leaves when the fullscreen exit lands.
- (void)removeFromSuperview {
  if (_owner && _owner->ShouldDeferRemoval()) {
    _removalDeferred = YES;
    self.hidden = YES;
    return;
  }
  _removalDeferred = NO;
  [super removeFromSuperview];
}

- (void)viewDidMoveToSuperview {
  [super viewDidMoveToSuperview];
  _removalDeferred = NO;
}

- (void)setHidden:(BOOL)hidden {
  if (!hidden) {
    _removalDeferred = NO;
  }
  [super setHidden:hidden];
}

- (void)finishDeferredRemoval {
  if (_removalDeferred) {
    _removalDeferred = NO;
    [super removeFromSuperview];
  }
}

@end

// Every WebKit callback lands here and is forwarded to the C++ surface, which
// nils `surface` first thing in its destructor.
@interface TangentWebKitSurfaceBridge : NSObject
@property(nonatomic, assign) tangent::webkit::TangentWebKitSurface* surface;
- (void)observeWebView:(NSObject*)webView;
- (void)stopObserving;
- (void)dismissSheets;
@end

namespace {

NSArray<NSString*>* ObservedKeys() {
  return @[
    @"URL", @"title", @"loading", @"canGoBack", @"canGoForward",
    @"hasOnlySecureContent", @"fullscreenState", @"themeColor",
    @"underPageBackgroundColor"
  ];
}

void* const kFactsContext = const_cast<void**>(&kFactsContext);

bool g_trust_loopback_certs_for_testing = false;

NSWindow* WindowNear(NSView* view) {
  return view.window ? view.window : NSApp.keyWindow;
}

}  // namespace

@implementation TangentWebKitSurfaceBridge {
  NSObject* __weak _observed;
  NSAlert* __strong _sheet;
}

@synthesize surface = _surface;

- (void)observeWebView:(NSObject*)webView {
  _observed = webView;
  for (NSString* key in ObservedKeys()) {
    [webView addObserver:self
              forKeyPath:key
                 options:NSKeyValueObservingOptionNew
                 context:kFactsContext];
  }
}

- (void)stopObserving {
  NSObject* observed = _observed;
  _observed = nil;
  for (NSString* key in ObservedKeys()) {
    [observed removeObserver:self forKeyPath:key context:kFactsContext];
  }
}

- (void)observeValueForKeyPath:(NSString*)keyPath
                      ofObject:(id)object
                        change:(NSDictionary*)change
                       context:(void*)context {
  if (context != kFactsContext) {
    [super observeValueForKeyPath:keyPath
                         ofObject:object
                           change:change
                          context:context];
    return;
  }
  if (_surface) {
    _surface->OnWebViewFactsChanged();
  }
}

- (void)dismissSheets {
  NSAlert* sheet = _sheet;
  _sheet = nil;
  NSWindow* parent = sheet.window.sheetParent;
  if (parent) {
    [parent endSheet:sheet.window];
  }
}

#pragma mark - WKScriptMessageHandler

- (void)userContentController:(id)controller
      didReceiveScriptMessage:(id)message {
  // A wake-up only. The body is page-reachable input and is never read; the
  // state comes from WebKit.
  if (_surface) {
    _surface->ScheduleMediaStateRead();
  }
}

#pragma mark - WKNavigationDelegate

- (void)webView:(id)webView didCommitNavigation:(id)navigation {
  if (_surface) {
    _surface->OnFirstCommit();
    _surface->OnWebViewFactsChanged();
  }
}

- (void)webView:(id)webView didFinishNavigation:(id)navigation {
  if (_surface) {
    _surface->OnFinishedLoad();
    _surface->OnWebViewFactsChanged();
  }
}

- (void)webView:(id)webView
    didFailProvisionalNavigation:(id)navigation
                       withError:(NSError*)error {
  if (_surface && error.code != NSURLErrorCancelled) {
    _surface->OnLoadFailed(base::SysNSStringToUTF8(error.localizedDescription));
  }
}

- (void)webView:(id)webView
    didReceiveAuthenticationChallenge:(NSURLAuthenticationChallenge*)challenge
                    completionHandler:
                        (void (^)(NSURLSessionAuthChallengeDisposition,
                                  NSURLCredential*))completionHandler {
  NSURLProtectionSpace* space = challenge.protectionSpace;
  if (g_trust_loopback_certs_for_testing &&
      [space.authenticationMethod
          isEqualToString:NSURLAuthenticationMethodServerTrust] &&
      [space.host isEqualToString:@"127.0.0.1"] && space.serverTrust) {
    completionHandler(NSURLSessionAuthChallengeUseCredential,
                      [NSURLCredential credentialForTrust:space.serverTrust]);
    return;
  }
  completionHandler(NSURLSessionAuthChallengePerformDefaultHandling, nil);
}

- (void)webViewWebContentProcessDidTerminate:(id)webView {
  if (_surface) {
    _surface->OnWebProcessTerminated();
  }
}

- (void)webView:(id)webView
    decidePolicyForNavigationAction:(id<TangentWKNavigationAction>)action
                    decisionHandler:(void (^)(NSInteger))decisionHandler {
  if (action.shouldPerformDownload) {
    decisionHandler(kWKNavigationActionPolicyCancel);
    [self refuseDownload];
    return;
  }
  decisionHandler(kWKNavigationActionPolicyAllow);
}

- (void)webView:(id)webView
    decidePolicyForNavigationResponse:(id<TangentWKNavigationResponse>)response
                      decisionHandler:(void (^)(NSInteger))decisionHandler {
  if (response.isForMainFrame && !response.canShowMIMEType) {
    decisionHandler(kWKNavigationResponsePolicyCancel);
    [self refuseDownload];
    return;
  }
  decisionHandler(kWKNavigationResponsePolicyAllow);
}

- (void)refuseDownload {
  if (!_surface) {
    return;
  }
  tangent::webkit::ShowWebKitAlert(
      _surface->native_view(), "Downloads don't work in WebKit tabs",
      "Switch this tab back to Chromium from the site menu to download this "
      "file.");
}

#pragma mark - WKUIDelegate

- (id)webView:(id)webView
    createWebViewWithConfiguration:(id)configuration
               forNavigationAction:(id<TangentWKNavigationAction>)action
                    windowFeatures:(id)features {
  // A new window is a normal Tangent tab; returning nil keeps it out of WebKit.
  const GURL url = net::GURLWithNSURL(action.request.URL);
  if (_surface && url.is_valid() && url.SchemeIsHTTPOrHTTPS()) {
    _surface->OnOpenUrl(url);
  }
  return nil;
}

- (void)webViewDidClose:(id)webView {
  if (_surface) {
    _surface->OnCloseRequested();
  }
}

- (void)webView:(id)webView
    requestMediaCapturePermissionForOrigin:(id)origin
                          initiatedByFrame:(id)frame
                                      type:(NSInteger)type
                           decisionHandler:
                               (void (^)(NSInteger))decisionHandler {
  decisionHandler(kWKPermissionDecisionDeny);
}

// One dialog at a time per page. A second request while one is up gets the
// dismissed answer, as a blocked dialog would.
- (BOOL)beginSheet:(NSAlert*)alert
    completionHandler:(void (^)(NSModalResponse))handler {
  NSWindow* window = _surface ? WindowNear(_surface->native_view()
                                               .GetNativeNSView())
                              : nil;
  if (!window || _sheet ||
      tangent::webkit::TangentWebKitSurface::AlertsSuppressed()) {
    return NO;
  }
  _sheet = alert;
  TangentWebKitSurfaceBridge* __weak weak_self = self;
  [alert beginSheetModalForWindow:window
                completionHandler:^(NSModalResponse response) {
                  TangentWebKitSurfaceBridge* strong_self = weak_self;
                  if (strong_self) {
                    strong_self->_sheet = nil;
                  }
                  handler(response);
                }];
  return YES;
}

- (void)webView:(id)webView
    runJavaScriptAlertPanelWithMessage:(NSString*)message
                      initiatedByFrame:(id)frame
                     completionHandler:(void (^)(void))completionHandler {
  NSAlert* alert = [[NSAlert alloc] init];
  alert.messageText = message;
  [alert addButtonWithTitle:@"OK"];
  if (![self beginSheet:alert
          completionHandler:^(NSModalResponse) {
            completionHandler();
          }]) {
    completionHandler();
  }
}

- (void)webView:(id)webView
    runJavaScriptConfirmPanelWithMessage:(NSString*)message
                        initiatedByFrame:(id)frame
                       completionHandler:(void (^)(BOOL))completionHandler {
  NSAlert* alert = [[NSAlert alloc] init];
  alert.messageText = message;
  [alert addButtonWithTitle:@"OK"];
  [alert addButtonWithTitle:@"Cancel"];
  if (![self beginSheet:alert
          completionHandler:^(NSModalResponse response) {
            completionHandler(response == NSAlertFirstButtonReturn);
          }]) {
    completionHandler(NO);
  }
}

- (void)webView:(id)webView
    runJavaScriptTextInputPanelWithPrompt:(NSString*)prompt
                              defaultText:(NSString*)defaultText
                         initiatedByFrame:(id)frame
                        completionHandler:
                            (void (^)(NSString*))completionHandler {
  NSAlert* alert = [[NSAlert alloc] init];
  alert.messageText = prompt;
  [alert addButtonWithTitle:@"OK"];
  [alert addButtonWithTitle:@"Cancel"];
  NSTextField* field =
      [[NSTextField alloc] initWithFrame:NSMakeRect(0, 0, 260, 24)];
  field.stringValue = defaultText ?: @"";
  alert.accessoryView = field;
  if (![self beginSheet:alert
          completionHandler:^(NSModalResponse response) {
            completionHandler(response == NSAlertFirstButtonReturn
                                  ? field.stringValue
                                  : nil);
          }]) {
    completionHandler(nil);
  }
}

- (void)webView:(id)webView
    runOpenPanelWithParameters:(id<TangentWKOpenPanelParameters>)parameters
              initiatedByFrame:(id)frame
             completionHandler:(void (^)(NSArray<NSURL*>*))completionHandler {
  NSWindow* window = _surface ? WindowNear(_surface->native_view()
                                               .GetNativeNSView())
                              : nil;
  if (!window || tangent::webkit::TangentWebKitSurface::AlertsSuppressed()) {
    completionHandler(nil);
    return;
  }
  NSOpenPanel* panel = [NSOpenPanel openPanel];
  panel.allowsMultipleSelection = parameters.allowsMultipleSelection;
  panel.canChooseDirectories = parameters.allowsDirectories;
  panel.canChooseFiles = YES;
  [panel beginSheetModalForWindow:window
                completionHandler:^(NSModalResponse response) {
                  completionHandler(
                      response == NSModalResponseOK ? panel.URLs : nil);
                }];
}

@end

namespace tangent::webkit {

namespace {

bool g_alerts_suppressed = false;

id<TangentWKWebView> AsWebView(NSView* view) {
  return (id<TangentWKWebView>)view;
}

// Fully opaque colours only: the bar reads as the top of the page, and a
// translucent value says nothing about what the page painted.
std::optional<SkColor> OpaqueColor(NSColor* color) {
  NSColor* srgb = [color colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
  if (!srgb || srgb.alphaComponent < 1.0) {
    return std::nullopt;
  }
  const auto channel = [](CGFloat value) {
    return static_cast<U8CPU>(
        std::lround(std::clamp<CGFloat>(value, 0.0, 1.0) * 255.0));
  };
  return SkColorSetARGB(0xFF, channel(srgb.redComponent),
                        channel(srgb.greenComponent),
                        channel(srgb.blueComponent));
}

// p' = P + T(p - P) + d about the layer's position equals S p + t exactly when
// d = t - P(1 - S).
CATransform3D SurfaceTransform(CALayer* layer,
                               double sx,
                               double sy,
                               double tx,
                               double ty,
                               bool identity) {
  if (identity) {
    return CATransform3DIdentity;
  }
  const CGPoint position = layer.position;
  return CATransform3DConcat(
      CATransform3DMakeScale(sx, sy, 1),
      CATransform3DMakeTranslation(tx - position.x * (1.0 - sx),
                                   ty - position.y * (1.0 - sy), 0));
}

}  // namespace

struct TangentWebKitSurface::ObjCStorage {
  TangentWebKitSurfaceView* __strong view;
  TangentWebKitSurfaceBridge* __strong bridge;
  NSView* __strong web_view;
  NSObject* __strong data_store;
  id __strong content_controller;
  PrefChangeRegistrar pref_registrar;
};

TangentWebKitSurface::StorageHandoff::StorageHandoff() = default;
TangentWebKitSurface::StorageHandoff::StorageHandoff(const StorageHandoff&) =
    default;
TangentWebKitSurface::StorageHandoff::StorageHandoff(StorageHandoff&&) =
    default;
TangentWebKitSurface::StorageHandoff&
TangentWebKitSurface::StorageHandoff::operator=(const StorageHandoff&) =
    default;
TangentWebKitSurface::StorageHandoff&
TangentWebKitSurface::StorageHandoff::operator=(StorageHandoff&&) = default;
TangentWebKitSurface::StorageHandoff::~StorageHandoff() = default;

namespace {

constexpr base::TimeDelta kCookieSeedTimeout = base::Milliseconds(400);
constexpr base::TimeDelta kExportHandoffTimeout = base::Milliseconds(350);
constexpr size_t kMaxStorageHandoffBytes = 512 * 1024;

std::string RegistrableSiteKey(const GURL& url) {
  if (!url.is_valid() || !url.has_host()) {
    return std::string();
  }
  std::string registrable =
      net::registry_controlled_domains::GetDomainAndRegistry(
          url, net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
  if (!registrable.empty()) {
    return base::ToLowerASCII(registrable);
  }
  return base::ToLowerASCII(url.host());
}

bool CookieDomainMatchesSite(std::string_view cookie_domain,
                             std::string_view site_key) {
  if (cookie_domain.empty() || site_key.empty()) {
    return false;
  }
  std::string normalized = base::ToLowerASCII(cookie_domain);
  while (!normalized.empty() && normalized.front() == '.') {
    normalized.erase(normalized.begin());
  }
  if (normalized == site_key) {
    return true;
  }
  if (normalized.size() <= site_key.size()) {
    return false;
  }
  const size_t prefix_len = normalized.size() - site_key.size();
  return normalized[prefix_len - 1] == '.' &&
         normalized.compare(prefix_len, site_key.size(), site_key) == 0;
}

NSHTTPCookie* CanonicalCookieToNSHTTPCookie(
    const net::CanonicalCookie& cookie) {
  if (cookie.Name().empty() || cookie.Domain().empty()) {
    return nil;
  }
  NSMutableDictionary<NSHTTPCookiePropertyKey, id>* props =
      [NSMutableDictionary dictionary];
  props[NSHTTPCookieName] = base::SysUTF8ToNSString(cookie.Name());
  props[NSHTTPCookieValue] = base::SysUTF8ToNSString(cookie.Value());
  props[NSHTTPCookiePath] = base::SysUTF8ToNSString(
      cookie.Path().empty() ? std::string("/") : cookie.Path());
  if (cookie.IsDomainCookie()) {
    props[NSHTTPCookieDomain] = base::SysUTF8ToNSString(cookie.Domain());
  } else {
    // Host-only cookies use OriginURL (not Domain) so Foundation preserves
    // host-only semantics (required for __Host- cookies).
    const std::string origin_str = base::StrCat(
        {cookie.SecureAttribute() ? "https://" : "http://", cookie.Domain()});
    NSURL* origin_url =
        [NSURL URLWithString:base::SysUTF8ToNSString(origin_str)];
    if (!origin_url) {
      return nil;
    }
    props[NSHTTPCookieOriginURL] = origin_url;
  }
  if (cookie.IsPersistent() && !cookie.ExpiryDate().is_null()) {
    props[NSHTTPCookieExpires] = [NSDate
        dateWithTimeIntervalSince1970:cookie.ExpiryDate()
                                          .InSecondsFSinceUnixEpoch()];
  } else {
    props[NSHTTPCookieDiscard] = @"TRUE";
  }
  if (cookie.SecureAttribute()) {
    props[NSHTTPCookieSecure] = @"TRUE";
  }
  if (cookie.IsHttpOnly()) {
    // Foundation's documented property key for HttpOnly cookies.
    props[@"HttpOnly"] = @"TRUE";
  }
  switch (cookie.SameSite()) {
    case net::CookieSameSite::LAX_MODE:
      props[NSHTTPCookieSameSitePolicy] = NSHTTPCookieSameSiteLax;
      break;
    case net::CookieSameSite::STRICT_MODE:
      props[NSHTTPCookieSameSitePolicy] = NSHTTPCookieSameSiteStrict;
      break;
    case net::CookieSameSite::NO_RESTRICTION:
    case net::CookieSameSite::UNSPECIFIED:
      break;
  }
  return [NSHTTPCookie cookieWithProperties:props];
}

std::unique_ptr<net::CanonicalCookie> NSHTTPCookieToCanonicalCookie(
    NSHTTPCookie* cookie,
    GURL* out_source_url) {
  if (!cookie) {
    return nullptr;
  }
  const std::string name = base::SysNSStringToUTF8(cookie.name ?: @"");
  const std::string value = base::SysNSStringToUTF8(cookie.value ?: @"");
  const std::string raw_domain = base::SysNSStringToUTF8(cookie.domain ?: @"");
  const std::string path = base::SysNSStringToUTF8(
      (cookie.path && cookie.path.length > 0) ? cookie.path : @"/");
  if (name.empty() || raw_domain.empty()) {
    return nullptr;
  }
  const bool is_domain_cookie = raw_domain.front() == '.';
  const std::string host =
      is_domain_cookie ? raw_domain.substr(1) : raw_domain;
  if (host.empty()) {
    return nullptr;
  }
  const bool secure = cookie.isSecure;
  const bool http_only = cookie.isHTTPOnly;
  const GURL source_url(
      base::StrCat({secure ? "https://" : "http://", host, path}));
  if (!source_url.is_valid()) {
    return nullptr;
  }
  const base::Time now = base::Time::Now();
  base::Time expiry;
  if (!cookie.isSessionOnly && cookie.expiresDate) {
    expiry = base::Time::FromSecondsSinceUnixEpoch(
        cookie.expiresDate.timeIntervalSince1970);
  }
  net::CookieSameSite same_site = net::CookieSameSite::UNSPECIFIED;
  NSHTTPCookieStringPolicy policy = cookie.sameSitePolicy;
  if (policy) {
    if ([policy isEqualToString:NSHTTPCookieSameSiteStrict]) {
      same_site = net::CookieSameSite::STRICT_MODE;
    } else if ([policy isEqualToString:NSHTTPCookieSameSiteLax]) {
      same_site = net::CookieSameSite::LAX_MODE;
    }
  }
  // Pass empty domain for host-only cookies so Chromium binds the cookie to
  // source_url.host() and accepts __Host- prefixed cookies.
  const std::string canonical_domain =
      is_domain_cookie ? raw_domain : std::string();
  std::unique_ptr<net::CanonicalCookie> canonical =
      net::CanonicalCookie::CreateSanitizedCookie(
          source_url, name, value, canonical_domain, path, now, expiry, now,
          secure, http_only, same_site, net::COOKIE_PRIORITY_DEFAULT,
          /*partition_key=*/std::nullopt, /*status=*/nullptr);
  if (canonical && out_source_url) {
    *out_source_url = source_url;
  }
  return canonical;
}

id<TangentWKHTTPCookieStore> CookieStoreOf(NSObject* data_store) {
  if (!data_store ||
      ![data_store respondsToSelector:@selector(httpCookieStore)]) {
    return nil;
  }
  id store = [(id<TangentWKWebsiteDataStore>)data_store httpCookieStore];
  if (!store || ![store respondsToSelector:@selector(getAllCookies:)] ||
      ![store respondsToSelector:@selector(setCookie:completionHandler:)]) {
    return nil;
  }
  return (id<TangentWKHTTPCookieStore>)store;
}

}  // namespace

// static
std::string TangentWebKitSurface::BuildStorageExtractScript() {
  return base::StringPrintf(
      "(() => {"
      "  const MAX = %zu;"
      "  let bytes = 0;"
      "  const dump = (store) => {"
      "    const out = [];"
      "    try {"
      "      for (let i = 0; i < store.length; i++) {"
      "        const k = store.key(i);"
      "        const v = store.getItem(k);"
      "        if (typeof k !== 'string' || typeof v !== 'string') continue;"
      "        if (bytes + k.length + v.length > MAX) break;"
      "        bytes += k.length + v.length;"
      "        out.push([k, v]);"
      "      }"
      "    } catch (e) {}"
      "    return out;"
      "  };"
      "  try {"
      "    return JSON.stringify({"
      "      origin: window.location.origin,"
      "      local: dump(window.localStorage),"
      "      session: dump(window.sessionStorage)"
      "    });"
      "  } catch (e) { return ''; }"
      "})();",
      kMaxStorageHandoffBytes);
}

// static
std::optional<TangentWebKitSurface::StorageHandoff>
TangentWebKitSurface::ParseStorageHandoffJson(std::string_view json) {
  if (json.empty() || json.size() > kMaxStorageHandoffBytes * 2) {
    return std::nullopt;
  }
  std::optional<base::Value> parsed =
      base::JSONReader::Read(json, base::JSON_PARSE_RFC);
  if (!parsed || !parsed->is_dict()) {
    return std::nullopt;
  }
  const base::DictValue& dict = parsed->GetDict();
  const std::string* origin = dict.FindString("origin");
  if (!origin || origin->empty() || *origin == "null") {
    return std::nullopt;
  }
  StorageHandoff handoff;
  handoff.origin = *origin;
  size_t total_bytes = 0;
  auto read_pairs = [&](const char* key,
                        std::vector<std::pair<std::string, std::string>>* out) {
    const base::ListValue* list = dict.FindList(key);
    if (!list) {
      return;
    }
    for (const base::Value& entry : *list) {
      if (!entry.is_list() || entry.GetList().size() != 2) {
        continue;
      }
      const std::string* k = entry.GetList()[0].GetIfString();
      const std::string* v = entry.GetList()[1].GetIfString();
      if (!k || !v) {
        continue;
      }
      if (total_bytes + k->size() + v->size() > kMaxStorageHandoffBytes) {
        break;
      }
      total_bytes += k->size() + v->size();
      out->emplace_back(*k, *v);
    }
  };
  read_pairs("local", &handoff.local_storage);
  read_pairs("session", &handoff.session_storage);
  if (handoff.empty()) {
    return std::nullopt;
  }
  return handoff;
}

// static
std::string TangentWebKitSurface::BuildStorageInjectScript(
    const StorageHandoff& handoff) {
  base::DictValue root;
  root.Set("origin", handoff.origin);
  auto write_pairs =
      [](const std::vector<std::pair<std::string, std::string>>& pairs) {
        base::ListValue list;
        for (const auto& [k, v] : pairs) {
          base::ListValue pair;
          pair.Append(k);
          pair.Append(v);
          list.Append(std::move(pair));
        }
        return list;
      };
  root.Set("local", write_pairs(handoff.local_storage));
  root.Set("session", write_pairs(handoff.session_storage));
  std::optional<std::string> payload = base::WriteJson(root);
  if (!payload) {
    return std::string();
  }
  // Double-encode as a JSON string literal and pass to JSON.parse so line
  // separators (U+2028/U+2029) or script-closing sequences can never break JS.
  std::optional<std::string> encoded_string =
      base::WriteJson(base::Value(*payload));
  if (!encoded_string) {
    return std::string();
  }
  return base::StrCat(
      {"(() => {"
       "  try {"
       "    const data = JSON.parse(",
       *encoded_string,
       ");"
       "    if (window.location.origin !== data.origin) return;"
       "    if (window.__tangentHandoffApplied === data.origin) return;"
       "    window.__tangentHandoffApplied = data.origin;"
       "    for (const [k, v] of data.local) {"
       "      try { window.localStorage.setItem(k, v); } catch (e) {}"
       "    }"
       "    for (const [k, v] of data.session) {"
       "      try { window.sessionStorage.setItem(k, v); } catch (e) {}"
       "    }"
       "  } catch (e) {}"
       "})();"});
}

// static
void TangentWebKitSurface::SetAlertsSuppressedForTesting(bool suppressed) {
  g_alerts_suppressed = suppressed;
}

// static
void TangentWebKitSurface::SetTrustLoopbackCertsForTesting(bool trust) {
  CHECK_IS_TEST();
  g_trust_loopback_certs_for_testing = trust;
}

// static
bool TangentWebKitSurface::AlertsSuppressed() {
  return g_alerts_suppressed;
}

TangentWebKitSurface::TangentWebKitSurface(Profile* profile, Delegate* delegate)
    : profile_(profile),
      delegate_(delegate),
      objc_(std::make_unique<ObjCStorage>()) {
  objc_->view = [[TangentWebKitSurfaceView alloc]
      initWithFrame:NSMakeRect(0, 0, 800, 600)];
  objc_->bridge = [[TangentWebKitSurfaceBridge alloc] init];
  objc_->view.owner = this;
  objc_->bridge.surface = this;
}

TangentWebKitSurface::~TangentWebKitSurface() {
  objc_->pref_registrar.RemoveAll();
  // Nothing WebKit calls from here on can reach this object.
  objc_->bridge.surface = nullptr;
  objc_->view.owner = nullptr;
  [objc_->bridge dismissSheets];
  if (objc_->web_view) {
    id<TangentWKWebView> web = AsWebView(objc_->web_view);
    [objc_->bridge stopObserving];
    [web setNavigationDelegate:nil];
    [web setUIDelegate:nil];
    [web stopLoading];
    [web closeAllMediaPresentationsWithCompletionHandler:^{
    }];
    [web pauseAllMediaPlaybackWithCompletionHandler:^{
    }];
  }
  [objc_->view removeFromSuperview];
}

gfx::NativeView TangentWebKitSurface::native_view() const {
  return gfx::NativeView(objc_->view);
}

void TangentWebKitSurface::Start(
    const GURL& url,
    std::optional<StorageHandoff> handoff_storage) {
  if (!EnsureWebKitLoaded()) {
    OnLoadFailed("WebKit isn't available on this Mac.");
    return;
  }
  pending_handoff_storage_ = std::move(handoff_storage);
  AcquireWebKitDataStore(
      profile_,
      base::BindOnce(
          [](base::WeakPtr<TangentWebKitSurface> surface, const GURL& url,
             NSObject* store) {
            if (surface) {
              surface->BuildWebView(url, (__bridge void*)store);
            }
          },
          weak_factory_.GetWeakPtr(), url));
}

namespace {

// Safari-compatible application token for WKWebView's User-Agent string
// (e.g. "Version/27.3 Safari/605.1.15"). Without "Version/<v> Safari/605.1.15",
// Google and other sites serve barebones legacy HTML fallbacks to WKWebView.
NSString* SafariCompatibleApplicationName() {
  static NSString* const kAppName = ^{
    NSString* version = nil;
    NSDictionary* plist = [NSDictionary
        dictionaryWithContentsOfFile:
            @"/Applications/Safari.app/Contents/Info.plist"];
    id raw = plist[@"CFBundleShortVersionString"];
    if ([raw isKindOfClass:[NSString class]] && [raw length] > 0) {
      version = raw;
    }
    if (!version) {
      version = @"18.4";
    }
    return [NSString stringWithFormat:@"Version/%@ Safari/605.1.15", version];
  }();
  return kAppName;
}

}  // namespace

void TangentWebKitSurface::BuildWebView(const GURL& url, void* raw_store) {
  NSObject* store = (__bridge NSObject*)raw_store;
  if (!store) {
    OnLoadFailed("This profile's WebKit storage isn't available.");
    return;
  }
  objc_->data_store = store;
  id<TangentWKConfiguration> configuration =
      [[NSClassFromString(@"WKWebViewConfiguration") alloc] init];
  [configuration setWebsiteDataStore:store];
  // Report desktop Safari's application name so WebKit tabs receive modern
  // Safari web experiences (Google Search, etc.) instead of legacy fallbacks.
  [configuration
      setApplicationNameForUserAgent:SafariCompatibleApplicationName()];
  id<TangentWKPreferences> preferences = [configuration preferences];
  if ([preferences respondsToSelector:@selector(setElementFullscreenEnabled:)]) {
    [preferences setElementFullscreenEnabled:YES];
  }

  id world = [(Class<TangentWKContentWorldClass>)NSClassFromString(
      @"WKContentWorld") worldWithName:@"tangent"];
  id<TangentWKUserScript> script =
      [[NSClassFromString(@"WKUserScript") alloc]
            initWithSource:kMediaStateScript
             injectionTime:kWKUserScriptInjectionTimeAtDocumentStart
          forMainFrameOnly:NO
            inContentWorld:world];
  id<TangentWKUserContentController> content =
      [configuration userContentController];
  [content addUserScript:script];
  [content addScriptMessageHandler:objc_->bridge
                      contentWorld:world
                              name:kMediaStateMessage];
  objc_->content_controller = content;
  const bool block_trackers =
      !profile_ || !profile_->GetPrefs() ||
      !profile_->GetPrefs()->FindPreference(
          tangent::privacy::kWebKitContentBlockingPref) ||
      profile_->GetPrefs()->GetBoolean(
          tangent::privacy::kWebKitContentBlockingPref);
  ApplyWebKitContentBlocker(content, block_trackers);
  if (profile_ && profile_->GetPrefs() &&
      profile_->GetPrefs()->FindPreference(
          tangent::privacy::kWebKitContentBlockingPref)) {
    objc_->pref_registrar.RemoveAll();
    objc_->pref_registrar.Init(profile_->GetPrefs());
    objc_->pref_registrar.Add(
        tangent::privacy::kWebKitContentBlockingPref,
        base::BindRepeating(
            [](base::WeakPtr<TangentWebKitSurface> self) {
              if (!self || !self->profile_ || !self->profile_->GetPrefs() ||
                  !self->objc_->content_controller) {
                return;
              }
              ApplyWebKitContentBlocker(
                  self->objc_->content_controller,
                  self->profile_->GetPrefs()->GetBoolean(
                      tangent::privacy::kWebKitContentBlockingPref));
            },
            weak_factory_.GetWeakPtr()));
  }

  // Best-effort same-origin localStorage/sessionStorage seed from Chromium.
  if (pending_handoff_storage_ && !pending_handoff_storage_->empty() &&
      pending_handoff_storage_->origin == url::Origin::Create(url).Serialize()) {
    const std::string inject_js =
        BuildStorageInjectScript(*pending_handoff_storage_);
    Class<TangentWKContentWorldClass> world_class =
        NSClassFromString(@"WKContentWorld");
    if (!inject_js.empty() &&
        [world_class respondsToSelector:@selector(pageWorld)]) {
      id<TangentWKUserScript> storage_script =
          [[NSClassFromString(@"WKUserScript") alloc]
                initWithSource:base::SysUTF8ToNSString(inject_js)
                 injectionTime:kWKUserScriptInjectionTimeAtDocumentStart
              forMainFrameOnly:YES
                inContentWorld:[world_class pageWorld]];
      [content addUserScript:storage_script];
    }
  }
  pending_handoff_storage_.reset();

  NSView* web_view = (NSView*)[[NSClassFromString(@"WKWebView") alloc]
      initWithFrame:objc_->view.bounds
      configuration:configuration];
  if (!web_view) {
    OnLoadFailed("WebKit couldn't create a page.");
    return;
  }
  objc_->web_view = web_view;
  id<TangentWKWebView> web = AsWebView(objc_->web_view);
  [web setNavigationDelegate:objc_->bridge];
  [web setUIDelegate:objc_->bridge];
  [objc_->bridge observeWebView:objc_->web_view];
  [objc_->view adoptWebView:objc_->web_view];
  SyncCookiesFromChromiumAndLoad(url);
}

void TangentWebKitSurface::SyncCookiesFromChromiumAndLoad(const GURL& url) {
  const std::string site_key = RegistrableSiteKey(url);
  id<TangentWKHTTPCookieStore> wk_cookies = CookieStoreOf(objc_->data_store);
  content::StoragePartition* partition =
      profile_ ? profile_->GetDefaultStoragePartition() : nullptr;
  network::mojom::CookieManager* cookie_manager =
      partition ? partition->GetCookieManagerForBrowserProcess() : nullptr;
  if (site_key.empty() || !wk_cookies || !cookie_manager) {
    Load(url);
    return;
  }

  struct SeedGate {
    bool loaded = false;
    base::WeakPtr<TangentWebKitSurface> surface;
    GURL url;
    void Finish() {
      if (loaded) {
        return;
      }
      loaded = true;
      if (surface) {
        surface->Load(url);
      }
    }
  };
  auto gate = std::make_shared<SeedGate>();
  gate->surface = weak_factory_.GetWeakPtr();
  gate->url = url;

  scoped_refptr<base::SequencedTaskRunner> task_runner =
      base::SequencedTaskRunner::GetCurrentDefault();
  task_runner->PostDelayedTask(
      FROM_HERE, base::BindOnce([](std::shared_ptr<SeedGate> g) { g->Finish(); },
                                gate),
      kCookieSeedTimeout);

  cookie_manager->GetAllCookies(base::BindOnce(
      [](std::shared_ptr<SeedGate> gate,
         scoped_refptr<base::SequencedTaskRunner> task_runner,
         std::string site_key,
         const net::CookieList& cookies) {
        if (gate->loaded || !gate->surface) {
          return;
        }
        id<TangentWKHTTPCookieStore> wk_cookies =
            CookieStoreOf(gate->surface->objc_->data_store);
        if (!wk_cookies) {
          gate->Finish();
          return;
        }
        NSMutableArray<NSHTTPCookie*>* to_set = [NSMutableArray array];
        for (const net::CanonicalCookie& cookie : cookies) {
          if (!CookieDomainMatchesSite(cookie.Domain(), site_key)) {
            continue;
          }
          if (NSHTTPCookie* ns_cookie = CanonicalCookieToNSHTTPCookie(cookie)) {
            [to_set addObject:ns_cookie];
          }
        }
        if (to_set.count == 0) {
          gate->Finish();
          return;
        }
        auto remaining = std::make_shared<size_t>(to_set.count);
        for (NSHTTPCookie* ns_cookie in to_set) {
          [wk_cookies setCookie:ns_cookie
              completionHandler:^{
                task_runner->PostTask(
                    FROM_HERE,
                    base::BindOnce(
                        [](std::shared_ptr<SeedGate> g,
                           std::shared_ptr<size_t> rem) {
                          if (*rem > 0) {
                            --(*rem);
                          }
                          if (*rem == 0) {
                            g->Finish();
                          }
                        },
                        gate, remaining));
              }];
        }
      },
      gate, task_runner, site_key));
}

void TangentWebKitSurface::ExportSessionToChromium(
    const GURL& target_url,
    ExportSessionCallback callback) {
  if (!callback) {
    return;
  }
  const GURL active_url = facts_.url.is_valid() ? facts_.url : target_url;
  const std::string primary_key = RegistrableSiteKey(active_url);
  const std::string target_key = RegistrableSiteKey(target_url);
  id<TangentWKHTTPCookieStore> wk_cookies = CookieStoreOf(objc_->data_store);
  content::StoragePartition* partition =
      profile_ ? profile_->GetDefaultStoragePartition() : nullptr;
  network::mojom::CookieManager* cookie_manager =
      partition ? partition->GetCookieManagerForBrowserProcess() : nullptr;

  struct ExportState {
    bool finished = false;
    bool cookies_done = false;
    bool storage_done = false;
    std::optional<StorageHandoff> storage;
    ExportSessionCallback callback;

    void MaybeFinish() {
      if (finished || !cookies_done || !storage_done) {
        return;
      }
      FinishNow();
    }
    void FinishNow() {
      if (finished) {
        return;
      }
      finished = true;
      if (callback) {
        std::move(callback).Run(std::move(storage));
      }
    }
  };

  auto state = std::make_shared<ExportState>();
  state->callback = std::move(callback);
  scoped_refptr<base::SequencedTaskRunner> task_runner =
      base::SequencedTaskRunner::GetCurrentDefault();

  const bool do_cookies =
      wk_cookies && cookie_manager &&
      (!primary_key.empty() || !target_key.empty());
  const bool do_storage =
      objc_->web_view &&
      [objc_->web_view
          respondsToSelector:@selector(evaluateJavaScript:completionHandler:)];

  if (!do_cookies && !do_storage) {
    state->FinishNow();
    return;
  }
  state->cookies_done = !do_cookies;
  state->storage_done = !do_storage;

  task_runner->PostDelayedTask(
      FROM_HERE,
      base::BindOnce([](std::shared_ptr<ExportState> s) { s->FinishNow(); },
                     state),
      kExportHandoffTimeout);

  if (do_cookies) {
    base::WeakPtr<TangentWebKitSurface> weak_self = weak_factory_.GetWeakPtr();
    [wk_cookies getAllCookies:^(NSArray<NSHTTPCookie*>* cookies) {
      // Snapshot the matching NSHTTPCookies into CanonicalCookies right here
      // while ARC owns the array, then write through CookieManager on sequence.
      struct ConvertedCookie {
        std::unique_ptr<net::CanonicalCookie> cookie;
        GURL source_url;
      };
      std::vector<ConvertedCookie> to_write;
      for (NSHTTPCookie* ns_cookie in cookies) {
        const std::string domain =
            base::SysNSStringToUTF8(ns_cookie.domain ?: @"");
        if (!CookieDomainMatchesSite(domain, primary_key) &&
            !CookieDomainMatchesSite(domain, target_key)) {
          continue;
        }
        GURL source_url;
        if (auto canonical =
                NSHTTPCookieToCanonicalCookie(ns_cookie, &source_url)) {
          to_write.push_back({std::move(canonical), std::move(source_url)});
        }
      }
      task_runner->PostTask(
          FROM_HERE,
          base::BindOnce(
              [](base::WeakPtr<TangentWebKitSurface> surface,
                 std::shared_ptr<ExportState> s,
                 std::vector<ConvertedCookie> items) {
                if (s->finished || !surface || !surface->profile_ ||
                    items.empty()) {
                  s->cookies_done = true;
                  s->MaybeFinish();
                  return;
                }
                content::StoragePartition* part =
                    surface->profile_->GetDefaultStoragePartition();
                network::mojom::CookieManager* mgr =
                    part ? part->GetCookieManagerForBrowserProcess() : nullptr;
                if (!mgr) {
                  s->cookies_done = true;
                  s->MaybeFinish();
                  return;
                }
                base::RepeatingClosure barrier = base::BarrierClosure(
                    items.size(),
                    base::BindOnce(
                        [](std::shared_ptr<ExportState> st) {
                          st->cookies_done = true;
                          st->MaybeFinish();
                        },
                        s));
                net::CookieOptions options =
                    net::CookieOptions::MakeAllInclusive();
                for (auto& item : items) {
                  mgr->SetCanonicalCookie(
                      *item.cookie, item.source_url, options,
                      base::BindOnce(
                          [](base::RepeatingClosure done,
                             net::CookieAccessResult) { done.Run(); },
                          barrier));
                }
              },
              weak_self, state, std::move(to_write)));
    }];
  }

  if (do_storage) {
    NSString* js = base::SysUTF8ToNSString(BuildStorageExtractScript());
    [AsWebView(objc_->web_view) evaluateJavaScript:js
                                 completionHandler:^(id result, NSError* err) {
      std::optional<StorageHandoff> extracted;
      if (!err && [result isKindOfClass:[NSString class]]) {
        extracted =
            ParseStorageHandoffJson(base::SysNSStringToUTF8((NSString*)result));
      }
      task_runner->PostTask(
          FROM_HERE,
          base::BindOnce(
              [](std::shared_ptr<ExportState> s,
                 std::optional<StorageHandoff> handoff) {
                s->storage = std::move(handoff);
                s->storage_done = true;
                s->MaybeFinish();
              },
              state, std::move(extracted)));
    }];
  }
}

void TangentWebKitSurface::Load(const GURL& url) {
  if (objc_->web_view && url.is_valid()) {
    [AsWebView(objc_->web_view)
        loadRequest:[NSURLRequest requestWithURL:net::NSURLWithGURL(url)]];
  }
}

void TangentWebKitSurface::Reload(bool from_origin) {
  if (!objc_->web_view) {
    return;
  }
  if (from_origin) {
    [AsWebView(objc_->web_view) reloadFromOrigin];
  } else {
    [AsWebView(objc_->web_view) reload];
  }
}

void TangentWebKitSurface::Stop() {
  [AsWebView(objc_->web_view) stopLoading];
}

void TangentWebKitSurface::GoBack() {
  [AsWebView(objc_->web_view) goBack];
}

void TangentWebKitSurface::GoForward() {
  [AsWebView(objc_->web_view) goForward];
}

void TangentWebKitSurface::Zoom(int direction) {
  if (!objc_->web_view) {
    return;
  }
  zoom_ = direction == 0 ? 1.0
          : direction > 0
              ? std::min(zoom_ * kPageZoomStep, kMaxPageZoom)
              : std::max(zoom_ / kPageZoomStep, kMinPageZoom);
  [AsWebView(objc_->web_view) setPageZoom:zoom_];
}

void TangentWebKitSurface::Print() {
  if (!objc_->web_view || !objc_->view.window || g_alerts_suppressed) {
    return;
  }
  NSPrintOperation* operation = [AsWebView(objc_->web_view)
      printOperationWithPrintInfo:NSPrintInfo.sharedPrintInfo];
  operation.view.frame = objc_->view.bounds;
  [operation runOperationModalForWindow:objc_->view.window
                               delegate:nil
                         didRunSelector:nullptr
                            contextInfo:nullptr];
}

bool TangentWebKitSurface::SetMuted(bool muted) {
  if (!objc_->web_view ||
      ![objc_->web_view respondsToSelector:@selector(_setPageMuted:)] ||
      ![objc_->web_view respondsToSelector:@selector(_mediaMutedState)]) {
    LOG(ERROR) << "tangent: this WebKit has no page mute";
    return false;
  }
  id<TangentWKWebView> web = AsWebView(objc_->web_view);
  // Only the audio bit: capture mutes on the same word are not this toggle's.
  const NSUInteger state = [web _mediaMutedState];
  [web _setPageMuted:muted ? (state | kWKMediaAudioMuted)
                           : (state & ~kWKMediaAudioMuted)];
  const bool applied = ([web _mediaMutedState] & kWKMediaAudioMuted) != 0;
  if (applied != muted) {
    LOG(ERROR) << "tangent: WebKit did not apply the page mute";
    return false;
  }
  facts_.muted = applied;
  if (delegate_) {
    delegate_->OnSurfaceFactsChanged();
  }
  return true;
}

void TangentWebKitSurface::Focus() {
  if (objc_->web_view && objc_->view.window) {
    [objc_->view.window makeFirstResponder:objc_->web_view];
  }
}

bool TangentWebKitSurface::HasFocus() const {
  NSResponder* responder = objc_->view.window.firstResponder;
  return objc_->web_view && [responder isKindOfClass:NSView.class] &&
         [(NSView*)responder isDescendantOf:objc_->web_view];
}

void TangentWebKitSurface::CaptureSnapshot(SnapshotCallback callback) {
  if (!objc_->web_view || !objc_->view.window) {
    std::move(callback).Run(base::apple::ScopedCFTypeRef<IOSurfaceRef>(),
                            gfx::Rect());
    return;
  }
  const NSRect bounds = objc_->web_view.bounds;
  if (NSIsEmptyRect(bounds)) {
    std::move(callback).Run(base::apple::ScopedCFTypeRef<IOSurfaceRef>(),
                            gfx::Rect());
    return;
  }
  Class config_class = NSClassFromString(@"WKSnapshotConfiguration");
  id config = config_class ? [[config_class alloc] init] : nil;
  if (config &&
      [config respondsToSelector:@selector(setAfterScreenUpdates:)]) {
    [(id<TangentWKSnapshotConfiguration>)config setAfterScreenUpdates:NO];
  }
  __block SnapshotCallback cb = std::move(callback);
  [AsWebView(objc_->web_view)
      takeSnapshotWithConfiguration:config
                  completionHandler:^(NSImage* image, NSError* error) {
                    if (!cb) {
                      return;
                    }
                    base::apple::ScopedCFTypeRef<IOSurfaceRef> result_surface;
                    gfx::Rect content_rect;
                    if (!error && image) {
                      CGImageRef cg_image = [image CGImageForProposedRect:nil
                                                                  context:nil
                                                                    hints:nil];
                      const size_t px_w =
                          cg_image ? CGImageGetWidth(cg_image) : 0;
                      const size_t px_h =
                          cg_image ? CGImageGetHeight(cg_image) : 0;
                      if (cg_image && px_w > 0 && px_h > 0) {
                        NSDictionary* attrs = @{
                          (id)kCVPixelBufferIOSurfacePropertiesKey : @{},
                          (id)kCVPixelBufferMetalCompatibilityKey : @YES,
                        };
                        CVPixelBufferRef pixel_buffer = nullptr;
                        if (CVPixelBufferCreate(
                                kCFAllocatorDefault, px_w, px_h,
                                kCVPixelFormatType_32BGRA,
                                (__bridge CFDictionaryRef)attrs,
                                &pixel_buffer) == kCVReturnSuccess &&
                            pixel_buffer) {
                          if (CVPixelBufferLockBaseAddress(pixel_buffer, 0) ==
                              kCVReturnSuccess) {
                            void* base_addr =
                                CVPixelBufferGetBaseAddress(pixel_buffer);
                            const size_t bytes_per_row =
                                CVPixelBufferGetBytesPerRow(pixel_buffer);
                            CGColorSpaceRef cs =
                                CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
                            CGContextRef ctx = CGBitmapContextCreate(
                                base_addr, px_w, px_h, 8, bytes_per_row, cs,
                                static_cast<uint32_t>(
                                    kCGImageAlphaPremultipliedFirst) |
                                    static_cast<uint32_t>(
                                        kCGBitmapByteOrder32Little));
                            if (ctx) {
                              CGContextDrawImage(
                                  ctx, CGRectMake(0, 0, px_w, px_h), cg_image);
                              CGContextRelease(ctx);
                            }
                            if (cs) {
                              CGColorSpaceRelease(cs);
                            }
                            CVPixelBufferUnlockBaseAddress(pixel_buffer, 0);
                            if (IOSurfaceRef io_surface =
                                    CVPixelBufferGetIOSurface(pixel_buffer)) {
                              result_surface.reset(io_surface,
                                                   base::scoped_policy::RETAIN);
                              content_rect = gfx::Rect(
                                  0, 0, static_cast<int>(px_w),
                                  static_cast<int>(px_h));
                            }
                          }
                          CVPixelBufferRelease(pixel_buffer);
                        }
                      }
                    }
                    std::move(cb).Run(std::move(result_surface), content_rect);
                  }];
}

void TangentWebKitSurface::SetCorners(float radius,
                                      bool bottom_left,
                                      bool bottom_right,
                                      bool top_left,
                                      bool top_right) {
  CALayer* layer = objc_->view.layer;
  CACornerMask mask = 0;
  // The container is unflipped, so minY is the bottom edge and maxY is top.
  if (bottom_left) {
    mask |= kCALayerMinXMinYCorner;
  }
  if (bottom_right) {
    mask |= kCALayerMaxXMinYCorner;
  }
  if (top_left) {
    mask |= kCALayerMinXMaxYCorner;
  }
  if (top_right) {
    mask |= kCALayerMaxXMaxYCorner;
  }
  [CATransaction begin];
  [CATransaction setDisableActions:YES];
  layer.cornerCurve = kCACornerCurveCircular;
  layer.maskedCorners = mask;
  layer.cornerRadius = mask ? radius : 0;
  layer.masksToBounds = YES;
  [CATransaction commit];
}

void TangentWebKitSurface::SetScrimColor(SkColor color) {
  [objc_->view applyScrim:color];
}

void TangentWebKitSurface::StopMedia() {
  if (!objc_->web_view) {
    return;
  }
  id<TangentWKWebView> web = AsWebView(objc_->web_view);
  [web pauseAllMediaPlaybackWithCompletionHandler:^{
  }];
  [web closeAllMediaPresentationsWithCompletionHandler:^{
  }];
}

void TangentWebKitSurface::RequestExitFullscreen() {
  if (objc_->web_view) {
    [AsWebView(objc_->web_view) closeAllMediaPresentationsWithCompletionHandler:^{
    }];
  }
}

void TangentWebKitSurface::OnWebViewFactsChanged() {
  if (!objc_->web_view) {
    return;
  }
  id<TangentWKWebView> web = AsWebView(objc_->web_view);
  const bool was_fullscreen = facts_.fullscreen;
  facts_.url = net::GURLWithNSURL([web URL]);
  facts_.title = base::SysNSStringToUTF16([web title] ?: @"");
  facts_.loading = [web isLoading];
  facts_.can_go_back = [web canGoBack];
  facts_.can_go_forward = [web canGoForward];
  facts_.secure =
      facts_.url.SchemeIs(url::kHttpsScheme) && [web hasOnlySecureContent];
  facts_.fullscreen = [web fullscreenState] != kWKFullscreenStateNotInFullscreen;
  facts_.strip_color = OpaqueColor([web themeColor]);
  if (!facts_.strip_color) {
    facts_.strip_color = OpaqueColor([web underPageBackgroundColor]);
  }
  if (was_fullscreen && !facts_.fullscreen) {
    [objc_->view finishDeferredRemoval];
  }
  if (delegate_) {
    delegate_->OnSurfaceFactsChanged();
  }
}

void TangentWebKitSurface::OnFirstCommit() {
  if (std::exchange(committed_, true)) {
    return;
  }
  if (delegate_) {
    delegate_->OnSurfaceCommitted();
  }
}

void TangentWebKitSurface::OnLoadFailed(const std::string& reason) {
  if (committed_) {
    // A later navigation failed: WebKit is still showing the page it had.
    LOG(WARNING) << "tangent: WebKit navigation failed: " << reason;
    OnWebViewFactsChanged();
    return;
  }
  if (delegate_) {
    delegate_->OnSurfaceFailed(reason);
  }
}

void TangentWebKitSurface::OnFinishedLoad() {
  process_deaths_ = 0;
}

void TangentWebKitSurface::OnWebProcessTerminated() {
  constexpr int kMaxReloadsAfterProcessDeath = 2;
  if (committed_ && ++process_deaths_ <= kMaxReloadsAfterProcessDeath) {
    Reload(/*from_origin=*/false);
    return;
  }
  if (delegate_) {
    delegate_->OnSurfaceFailed("The WebKit page stopped unexpectedly.");
  }
}

void TangentWebKitSurface::OnOpenUrl(const GURL& url) {
  if (delegate_) {
    delegate_->OnSurfaceOpenUrl(url);
  }
}

void TangentWebKitSurface::OnCloseRequested() {
  if (delegate_) {
    delegate_->OnSurfaceCloseRequested();
  }
}

void TangentWebKitSurface::OnViewFocused() {
  if (delegate_) {
    delegate_->OnSurfaceFocused();
  }
}

void TangentWebKitSurface::ScheduleMediaStateRead() {
  if (std::exchange(media_read_scheduled_, true)) {
    return;
  }
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(&TangentWebKitSurface::ReadMediaState,
                     weak_factory_.GetWeakPtr()),
      kMediaStateCoalesce);
}

void TangentWebKitSurface::ReadMediaState() {
  media_read_scheduled_ = false;
  if (!objc_->web_view || std::exchange(media_read_running_, true)) {
    return;
  }
  base::WeakPtr<TangentWebKitSurface> weak = weak_factory_.GetWeakPtr();
  [AsWebView(objc_->web_view)
      requestMediaPlaybackStateWithCompletionHandler:^(NSInteger state) {
        TangentWebKitSurface* surface = weak.get();
        if (!surface) {
          return;
        }
        surface->media_read_running_ = false;
        const bool playing = state == kWKMediaPlaybackStatePlaying;
        if (playing != surface->facts_.playing) {
          surface->facts_.playing = playing;
          if (surface->delegate_) {
            surface->delegate_->OnSurfaceFactsChanged();
          }
        }
      }];
}

void ShowWebKitAlert(gfx::NativeView near_view,
                     const std::string& title,
                     const std::string& message) {
  if (g_alerts_suppressed) {
    return;
  }
  NSWindow* window = WindowNear(near_view.GetNativeNSView());
  if (!window) {
    LOG(ERROR) << "tangent: no window for alert: " << title;
    return;
  }
  NSAlert* alert = [[NSAlert alloc] init];
  alert.messageText = base::SysUTF8ToNSString(title);
  alert.informativeText = base::SysUTF8ToNSString(message);
  [alert addButtonWithTitle:@"OK"];
  [alert beginSheetModalForWindow:window completionHandler:nil];
}

void SetWebKitSurfacesRecede(NSView* content_view,
                             double sx,
                             double sy,
                             double tx,
                             double ty,
                             bool identity) {
  for (NSView* subview in content_view.subviews) {
    if ([subview isKindOfClass:TangentWebKitSurfaceView.class]) {
      subview.layer.transform =
          SurfaceTransform(subview.layer, sx, sy, tx, ty, identity);
    }
  }
}

bool VerifyWebKitSurfacesRecede(NSView* content_view,
                                double sx,
                                double sy,
                                double tx,
                                double ty,
                                bool identity,
                                std::string* mismatch) {
  constexpr CGFloat kTolerance = 0.01;
  for (NSView* subview in content_view.subviews) {
    if (![subview isKindOfClass:TangentWebKitSurfaceView.class]) {
      continue;
    }
    const CATransform3D expected =
        SurfaceTransform(subview.layer, sx, sy, tx, ty, identity);
    const CATransform3D actual = subview.layer.transform;
    if (std::abs(actual.m11 - expected.m11) > kTolerance ||
        std::abs(actual.m22 - expected.m22) > kTolerance ||
        std::abs(actual.m41 - expected.m41) > kTolerance ||
        std::abs(actual.m42 - expected.m42) > kTolerance) {
      if (mismatch) {
        *mismatch = base::StringPrintf(
            "WebKit surface transform actual=[%.4f %.4f %.2f %.2f] "
            "expected=[%.4f %.4f %.2f %.2f]",
            actual.m11, actual.m22, actual.m41, actual.m42, expected.m11,
            expected.m22, expected.m41, expected.m42);
      }
      return false;
    }
  }
  return true;
}

}  // namespace tangent::webkit
