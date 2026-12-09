// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/webkit/tangent_webkit_surface.h"

#import <AppKit/AppKit.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>

#include <algorithm>
#include <cmath>
#include <utility>

#include "base/check_is_test.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/strings/stringprintf.h"
#include "base/strings/sys_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "net/base/apple/url_conversions.h"
#include "skia/ext/skia_utils_mac.h"
#include "tangent/browser/webkit/tangent_webkit_data_stores.h"
#include "tangent/browser/webkit/tangent_webkit_loader.h"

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
};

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

void TangentWebKitSurface::Start(const GURL& url) {
  if (!EnsureWebKitLoaded()) {
    OnLoadFailed("WebKit isn't available on this Mac.");
    return;
  }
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
  Load(url);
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
