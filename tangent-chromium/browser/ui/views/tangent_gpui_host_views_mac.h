// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_HOST_VIEWS_MAC_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_HOST_VIEWS_MAC_H_

#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>

#include <cstdint>

// The AppKit views the GPUI bridge mounts in a window's content view
// (tangent_gpui_host_views_mac.mm). Only the bridge's translation units
// include this header.

// Strips the material tint, chameleon layer and saturation filter
// NSVisualEffectView adds around its blur, recursively.
void StripBlurLayerColor(CALayer* layer);

// The window's behind-window blur. After every AppKit update it holds one
// colorless gaussian, clamped into the displayed theme's luminance band
// (tangent_backdrop_luminance.h). Default: the dark band.
@interface TangentBlurredView : NSVisualEffectView
@property(nonatomic, assign) CGFloat backdropLightness;
@end

// Pre-macOS-26 within-window fallback for floating panels. HUD Window is a
// full gaussian material; Selection is intentionally not used because it is
// a near-zero-blur highlight recipe (see TangentBlurredView above).
@interface TangentOverlayBlurredView : NSVisualEffectView
@end

API_AVAILABLE(macos(26.0))
@interface TangentOverlayGlassEffectView : NSGlassEffectView
@end

// Hosts the GPUI UNDERLAY's CAMetalLayer: the paint-only second GPUI surface of
// the sandwich, slot 2 of [backdrop] < underlay < views compositor (every page)
// < GPUI overlay. Chromium's SubviewSorter (components/remote_cocoa/app_shim/
// native_widget_ns_window_bridge.mm, TangentSubviewOrder — patched in by
// tangent-chromium/patches/prompts.patch) sorts any NSView answering
// -tangentBelowCompositor BELOW ViewsCompositorSuperview and ABOVE the
// background effect views, so the underlay keeps its slot across every
// native-view attach that re-sorts the content view. It paints only what sits
// behind web content (frame fill, island plate and shadow); the overlay
// (TangentGpuiHostView, unaffiliated and therefore frontmost) keeps every input
// claim. Distinct class on purpose: the marker selector must never be reachable
// from the overlay host, or the sorter would sink it too.
@interface TangentGpuiUnderlayView : NSView
@end

// Hosts GPUI's CAMetalLayer at the FRONT of the window's content view, above
// Chrome's compositor and the web-content NSView. All chrome pixels are drawn
// by GPUI; the web-content region is a transparent hole.
//
// Normally the view is fully click-through: input reaches GPUI through the
// views tree (TangentBrowserView::OnMouseEvent / OnKeyEvent forward over
// FFI), never through AppKit hit-testing, so events fall through to the
// views below. While the palette overlay is open (`interceptEvents`), the
// web-content NSView underneath would otherwise swallow clicks on the
// overlay, so the view captures mouse events itself and forwards them raw.
@interface TangentGpuiHostView : NSView
@property(nonatomic, strong) NSPanel* welcomePanel;
@property(nonatomic, strong) NSView* fullscreenTrafficLights;
@property(nonatomic, assign) void* tangentHandle;
@property(nonatomic, assign) BOOL interceptEvents;
// The native menu owns pointer tracking, including synthetic capture loss.
@property(nonatomic, assign) BOOL trackingContextMenu;
// Sidebar-resize handle zone in TOP-DOWN view coordinates (x, y-from-top,
// w, h), straddling BOTH sides of the content island's left edge. Unlike the
// all-or-nothing `interceptEvents`, this rect is claimed by hitTest
// permanently: presses on the island side would otherwise fall through to
// the web-content NSView and a resize drag could never start there. Empty
// while the sidebar is collapsed. Set via SetSidebarResizeZoneGpuiMac.
@property(nonatomic, assign) NSRect resizeZoneTopDown;
// Fullscreen traffic-light cluster in TOP-DOWN view coordinates. Claimed by
// hitTest so the in-content buttons receive their clicks while the window is
// in native full screen. Empty outside that mode.
@property(nonatomic, assign) NSRect trafficLightsRectTopDown;
// Peek input claim in TOP-DOWN view coordinates. While a Peek page is attached,
// hitTest claims every press inside `peekClaimOuterTopDown` (the content
// island): the scrim, the Peek bar, and the margin promote/dismiss controls are
// GPUI paint over the island, and without the claim those presses fall through
// to the web-content NSView underneath and every Peek control is dead. The Peek
// PAGE needs no hole: its native layer is in FRONT of this view, so AppKit
// hit-tests it before this one. Empty while no Peek is attached. Set via
// SetPeekInputClaimGpuiMac.
@property(nonatomic, assign) NSRect peekClaimOuterTopDown;
// Input claims GPUI publishes for interactive paint over web content (owned
// surfaces' cards; docs/surfaces.md), TOP-DOWN view coordinates. GPUI derives
// them from what it laid out and pushes them only on change
// (HostEvent::InputClaims), so a control GPUI paints over the page can never be
// dead the way the Peek controls once were. Empty array: no claims.
@property(nonatomic, copy) NSArray<NSValue*>* inputClaimsTopDown;
// Docked DevTools dividers, TOP-DOWN view coordinates: column dividers show
// the left-right resize cursor, row (bottom-dock) dividers the up-down one.
// GPUI's input claims already route their presses here; these only give the
// cursor an AppKit owner. Over the island the views tree never consults
// TangentBrowserView::GetCursor (RootView asks the pane's NativeViewHost,
// which answers null, i.e. an arrow) and the web views underneath set their
// own cursors, so GPUI's resize cursor lasted until the next move. Set via
// SetDevToolsDividersGpuiMac.
@property(nonatomic, copy) NSArray<NSValue*>* columnDividersTopDown;
@property(nonatomic, copy) NSArray<NSValue*>* rowDividersTopDown;
// The resize cursor of the divider drag in progress: set by a press inside a
// divider, cleared by its release; nil otherwise. AppKit delivers that whole
// drag to this view, which re-asserts the cursor on every step so it holds
// while the pointer sweeps over the page or DevTools.
@property(nonatomic, readonly) NSCursor* dividerDragCursor;
// The composite pool for WindowSetIslandFrameGpuiMac (IOSurface-backed
// CVPixelBuffers) and the next one to draw into. Owned here so it dies with
// the window.
@property(nonatomic, copy) NSArray* islandFrameSurfaces;
@property(nonatomic, assign) NSUInteger islandFrameNext;
// Colorless blur backdrop for Landing and whole-frame space glass. Lives at
// the BACK of the same content view (below this host view and web content), so
// it only ever shows through GPUI transparency (and Landing's transparent
// content layer) — never over live web content. Weak: the content view owns it.
@property(nonatomic, weak) TangentBlurredView* backdropView;
// Colorless, click-through backdrop for the frontmost floating GPUI overlay.
// It is a sibling immediately below this Metal host and above web content.
@property(nonatomic, weak) NSView* overlayGlassPanel;
@property(nonatomic, assign) BOOL overlayUsesGlassEffect;
// The paint-only GPUI underlay host (sandwich slot 2: above the backdrop,
// below the views compositor). Weak: the content view owns it; this view
// only remembers it for symmetric teardown in DestroyGpuiBridgeMac.
@property(nonatomic, weak) TangentGpuiUnderlayView* underlayView;
@property(nonatomic, assign) BOOL tangentEmpty;
@property(nonatomic, assign) CGFloat themeTranslucency;
// The accessible object of the views node standing for this view in
// Chromium's accessibility tree (TangentChromePane's parent). AppKit would
// answer with the superview, Chromium's content view, which the tree never
// passes through; an assistive client walking up from a GPUI control must
// reach the node it walked down from. Weak: the views tree owns it.
@property(nonatomic, weak) id tangentAccessibilityParent;
@end

namespace tangent {

// Forwards an AppKit mouse event the host view captured to its GPUI window.
// Defined in tangent_browser_view_mac.mm.
void HostViewForwardMouse(TangentGpuiHostView* view,
                          NSEvent* event,
                          uint32_t kind,
                          uint32_t button);

// The FFI scroll kind for a raw AppKit scroll event.
uint32_t GpuiScrollKindFromNSEvent(NSEvent* event);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_GPUI_HOST_VIEWS_MAC_H_
