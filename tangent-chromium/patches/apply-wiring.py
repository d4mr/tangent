#!/usr/bin/env python3
"""Wire TangentBrowserView into the Chromium build (Phase 2).

Idempotent, anchored on exact strings from the 150.0.7871.115 tree.
Run only AFTER the stock chrome build launches (Phase 1):

    python3 tangent-chromium/patches/apply-wiring.py chromium/src
    autoninja -C out/Tangent chrome

Revert with:  git checkout -- chrome/browser/ui/BUILD.gn \
    chrome/browser/ui/views/frame/browser_window_factory.cc
"""

import pathlib
import re
import subprocess
import sys

PROJECT_ROOT = pathlib.Path(__file__).resolve().parents[2]

PROFILE_SIGNIN_SYNC_STOCK_PATHS = [
    "chrome/browser/app_controller_mac.mm",
    "chrome/browser/renderer_context_menu/render_view_context_menu.cc",
    "chrome/browser/resources/history/BUILD.gn",
    "chrome/browser/resources/history/app.html.ts",
    "chrome/browser/resources/history/app.ts",
    "chrome/browser/resources/history/browser_service.ts",
    "chrome/browser/resources/history/synced_device_manager.html.ts",
    "chrome/browser/resources/history/synced_device_manager.ts",
    "chrome/browser/resources/settings/ai_page/ai_suggestions_page.html",
    "chrome/browser/resources/settings/ai_page/ai_suggestions_page.ts",
    "chrome/browser/resources/settings/page_visibility.ts",
    "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.html",
    "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
    "chrome/browser/resources/settings/route.ts",
    "chrome/browser/resources/settings/your_saved_info_page/your_saved_info_page.html",
    "chrome/browser/resources/settings/your_saved_info_page/your_saved_info_page.ts",
    "chrome/browser/signin/account_consistency_mode_manager.cc",
    "chrome/browser/signin/signin_promo_util.cc",
    "chrome/browser/ui/browser_command_controller.cc",
    "chrome/browser/ui/cocoa/main_menu_builder.mm",
    "chrome/browser/ui/toolbar/app_menu_model.cc",
    "chrome/browser/ui/views/profiles/profile_picker_view.cc",
    "chrome/browser/ui/views/toolbar/toolbar_view.cc",
    "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
    "chrome/browser/ui/webui/history/browsing_history_handler.cc",
    "chrome/browser/ui/webui/history/history_login_handler.cc",
    "chrome/browser/ui/webui/history/history_login_handler.h",
    "chrome/browser/ui/webui/settings/settings_ui.cc",
    "chrome/browser/ui/webui/settings/settings_ui.h",
    "chrome/test/data/webui/history/history_synced_tabs_test.ts",
    "components/sync/base/command_line_switches.cc",
    "components/sync/base/command_line_switches.h",
    "components/sync/base/sync_util.cc",
]

# Cohesive Chromium-component extensions are kept as normal unified patches
# instead of dozens of string replacements. Each patch has a durable marker,
# is applied exactly once, and fails closed if the pinned upstream tree no
# longer matches. (Currently empty: the saved layer moved onto stock
# BookmarkModel meta_info, retiring the saved-tab-local-metadata fork patch.)
PATCHES = []

# Optional one-way replacements for superseded wiring. Unlike EDITS, a
# transition is also valid on a fresh checkout where the old text never
# existed. This is the factory-tuple pattern: migrate an already-wired tree
# first, then let the current minimal tuple below apply uniformly.
TRANSITIONS = [
    (
        "chrome/browser/ui/views/frame/browser_window_factory.cc",
        "#elif BUILDFLAG(IS_MAC)\n"
        "  // Tangent: only ordinary browser windows are GPUI viewports.\n"
        "  // DevTools, popups, and apps retain their complete stock frame.\n"
        "  view = browser->is_type_normal()\n"
        "             ? static_cast<BrowserView*>(\n"
        "                   new tangent::TangentBrowserView(browser))\n"
        "             : new BrowserView(browser);\n",
        "",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator.cc",
        "  // Tangent: startup opens exactly one visible window — the primary\n"
        "  // profile's (docs/cross-profile-spaces.md rule 5c). Keep Chromium's\n",
        "  // Tangent: startup opens exactly one visible window — the primary\n"
        "  // profile's (docs/tab-model.md startup policy). Keep Chromium's\n",
    ),
    (
        "chrome/test/BUILD.gn",
        '    "//components/saved_tab_groups:unit_tests",\n'
        '    "//tangent/browser/extensions:unit_tests",\n'
        '    "//tangent/browser/saved_tabs:unit_tests",\n'
        '    "//tangent/browser/spaces:unit_tests",\n'
        '    "//tangent/browser/ui/views:unit_tests",\n'
        '    "//tangent/browser/workspace:unit_tests",\n'
        '    "//components/saved_tab_groups:unit_tests",\n'
        '    "//tangent/browser/extensions:unit_tests",\n'
        '    "//tangent/browser/saved_tabs:unit_tests",\n'
        '    "//tangent/browser/spaces:unit_tests",\n'
        '    "//tangent/browser/ui/views:unit_tests",\n'
        '    "//tangent/browser/workspace:unit_tests",\n',
        '    "//components/saved_tab_groups:unit_tests",\n'
        '    "//tangent/browser/extensions:unit_tests",\n'
        '    "//tangent/browser/saved_tabs:unit_tests",\n'
        '    "//tangent/browser/spaces:unit_tests",\n'
        '    "//tangent/browser/ui/views:unit_tests",\n'
        '    "//tangent/browser/workspace:unit_tests",\n',
    ),
    (
        "chrome/browser/devtools/devtools_window_views.cc",
        "void DevToolsWindow::UpdateBrowserWindow() {\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "      ->RequestRefresh(GetInspectedWebContents());\n"
        "}\n",
        "void DevToolsWindow::UpdateBrowserWindow() {\n"
        "  // Resize-drag rate: geometry-only, falling back to the serialized\n"
        "  // topology refresh when the binding is not already in place.\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "      ->RequestGeometryUpdate(GetInspectedWebContents());\n"
        "}\n",
    ),
    (
        "chrome/browser/devtools/devtools_ui_controller.cc",
        '#include "chrome/browser/ui/views/frame/scrim_view.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        '#include "chrome/browser/ui/views/frame/scrim_view.h"\n',
    ),
    (
        "chrome/browser/devtools/devtools_ui_controller.cc",
        "    : can_dock_devtools_(\n"
        "          // TODO(tangent#21): replace forced undocking with docked\n"
        "          // DevTools presentation inside the visible content island.\n"
        "          browser->GetType() ==\n"
        "              BrowserWindowInterface::Type::TYPE_NORMAL &&\n"
        "          !tangent::IsInternalBrowser(browser)),\n",
        "    : can_dock_devtools_(browser->GetType() ==\n"
        "                         BrowserWindowInterface::Type::TYPE_NORMAL),\n",
    ),
    (
        "chrome/browser/ui/web_modal/browser_window_modal_dialog_delegate.cc",
        '#include "content/public/browser/web_contents.h"\n'
        '#include "tangent/browser/ui/views/'
        'tangent_devtools_dock_coordinator.h"\n',
        '#include "content/public/browser/web_contents.h"\n',
    ),
    (
        "chrome/browser/ui/web_modal/browser_window_modal_dialog_delegate.cc",
        "  if (index == TabStripModel::kNoTab) {\n"
        "    // A Tangent dock endpoint is not in the viewport TabStripModel;\n"
        "    // route its modal scrim through the one presentation gateway.\n"
        "    if (tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "            ->SetScrimVisibility(web_contents, blocked)) {\n"
        "      return;\n"
        "    }\n"
        "    // The WebContents may no longer exist in the TabStripModel.\n",
        "  if (index == TabStripModel::kNoTab) {\n"
        "    // The WebContents may no longer exist in the TabStripModel.\n",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "    BrowserWindowInterface* inspected_owner =\n"
        "        GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "            inspected_web_contents);\n"
        "    BrowserWindowInterface* presenting_browser =\n"
        "        tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "            ->PresentationBrowserForContents(inspected_web_contents);\n"
        "    DCHECK(inspected_owner);\n"
        "    DCHECK(presenting_browser);\n"
        "\n"
        "    RegisterModalDialogManager(presenting_browser);\n"
        "\n"
        "    // Model activation stays on the owner; visible show/focus and modal\n"
        "    // parenting use the presenting viewport.\n"
        "    ui::BaseWindow* inspected_window = presenting_browser->GetWindow();\n",
        "    BrowserWindowInterface* inspected_browser =\n"
        "        GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "            inspected_web_contents);\n"
        "    DCHECK(inspected_browser);\n"
        "\n"
        "    RegisterModalDialogManager(inspected_browser);\n"
        "\n"
        "    // Tell inspected browser to update splitter and switch to inspected panel.\n"
        "    ui::BaseWindow* inspected_window = inspected_browser->GetWindow();\n",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "    tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "        ->RequestRefresh();\n",
        "    if (auto* devtools_ui_controller =\n"
        "            DevtoolsUIController::From(inspected_browser)) {\n"
        "      devtools_ui_controller->UpdateDevtools(inspected_web_contents);\n"
        "    }\n",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "    if (inspected_tab) {\n"
        "      // Preserve stock model activation on the owning hidden host,\n"
        "      // then focus the physical Tangent viewport independently.\n"
        "      inspected_tab->GetDelegate()->ActivateContents(inspected_tab);\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->ActivatePresentingViewport(inspected_tab);\n"
        "    }\n",
        "    if (inspected_tab) {\n"
        "      inspected_tab->GetDelegate()->ActivateContents(inspected_tab);\n"
        "    }\n",
    ),
    (
        "chrome/browser/devtools/devtools_window_views.cc",
        "void DevToolsWindow::UpdateBrowserWindow() {\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "      ->RequestRefresh();\n"
        "}\n",
        "void DevToolsWindow::UpdateBrowserWindow() {\n"
        "  content::WebContents* inspected_web_contents = GetInspectedWebContents();\n"
        "  if (!inspected_web_contents) {\n"
        "    return;\n"
        "  }\n"
        "  BrowserWindowInterface* inspected_browser =\n"
        "      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "          inspected_web_contents);\n"
        "  if (!inspected_browser) {\n"
        "    return;\n"
        "  }\n"
        "  if (auto* devtools_ui_controller =\n"
        "          DevtoolsUIController::From(inspected_browser)) {\n"
        "    devtools_ui_controller->UpdateDevtools(inspected_web_contents);\n"
        "  }\n"
        "}\n",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        '#include "ui/events/keycodes/keyboard_codes.h"\n'
        '#include "tangent/browser/ui/views/'
        'tangent_devtools_dock_coordinator.h"\n',
        '#include "ui/events/keycodes/keyboard_codes.h"\n',
    ),
]

EDITS = [
    # (file, anchor, insertion, marker-that-means-already-applied)
    # Sandwich compositing (tangent/docs/sandwich-compositing-eval.md,
    # peek.md 13.12): the GPUI UNDERLAY host view must sort BELOW the views
    # compositor. Stock SubviewSorter sorts every unaffiliated NSView above it
    # on each native-view attach; a selector marker opts the underlay out.
    (
        "components/remote_cocoa/app_shim/native_widget_ns_window_bridge.mm",
        'bool IsBackgroundEffectView(NSView* view) {\n  if ([view isKindOfClass:[NSVisualEffectView class]]) {\n    return true;\n  }\n\n  Class glass_effect_view_class = NSClassFromString(@"NSGlassEffectView");\n  return glass_effect_view_class &&\n         [view isKindOfClass:glass_effect_view_class];\n}\n',
        'bool IsBackgroundEffectView(NSView* view) {\n  if ([view isKindOfClass:[NSVisualEffectView class]]) {\n    return true;\n  }\n\n  Class glass_effect_view_class = NSClassFromString(@"NSGlassEffectView");\n  return glass_effect_view_class &&\n         [view isKindOfClass:glass_effect_view_class];\n}\n\n// Tangent: a host view answering -tangentBelowCompositor is the GPUI\n// UNDERLAY (tangent/docs/peek.md 13.12, the sandwich model). It sorts BELOW\n// the views compositor (web content composites over it) and ABOVE background\n// effect views (the desktop backdrop stays behind it). Without this the\n// generic rule in SubviewSorter sorts every unaffiliated view above the\n// compositor, which is what keeps the GPUI OVERLAY frontmost.\nbool IsTangentUnderlayView(NSView* view) {\n  return [view respondsToSelector:NSSelectorFromString(@"tangentBelowCompositor")];\n}\n',
        "IsTangentUnderlayView(NSView* view)",
    ),
    (
        "components/remote_cocoa/app_shim/native_widget_ns_window_bridge.mm",
        'NSComparisonResult SubviewSorter(__kindof NSView* lhs,\n                                 __kindof NSView* rhs,\n                                 void* rank_as_void) {\n  DCHECK_NE(lhs, rhs);\n\n  // Put background effect views before `ViewsCompositorSuperview`, otherwise\n  // they can cover content displayed by the compositor.\n  if (IsBackgroundEffectView(lhs)) {\n    return NSOrderedAscending;\n  }\n  if ([lhs isKindOfClass:[ViewsCompositorSuperview class]]) {\n    if (IsBackgroundEffectView(rhs)) {\n      return NSOrderedDescending;\n    }\n    return NSOrderedAscending;\n  }\n',
        "NSComparisonResult SubviewSorter(__kindof NSView* lhs,\n                                 __kindof NSView* rhs,\n                                 void* rank_as_void) {\n  DCHECK_NE(lhs, rhs);\n\n  // Put background effect views before `ViewsCompositorSuperview`, otherwise\n  // they can cover content displayed by the compositor. Tangent's GPUI\n  // underlay sits between the two (IsTangentUnderlayView); the comparator is\n  // kept symmetric so AppKit's sort is well-defined whichever side it asks.\n  const bool lhs_background = IsBackgroundEffectView(lhs);\n  const bool rhs_background = IsBackgroundEffectView(rhs);\n  const bool lhs_underlay = IsTangentUnderlayView(lhs);\n  const bool rhs_underlay = IsTangentUnderlayView(rhs);\n  if (lhs_background || lhs_underlay) {\n    if (lhs_background && rhs_underlay) {\n      return NSOrderedAscending;\n    }\n    if (lhs_underlay && rhs_background) {\n      return NSOrderedDescending;\n    }\n    return NSOrderedAscending;\n  }\n  if (rhs_background || rhs_underlay) {\n    return NSOrderedDescending;\n  }\n  if ([lhs isKindOfClass:[ViewsCompositorSuperview class]]) {\n    return NSOrderedAscending;\n  }\n  if ([rhs isKindOfClass:[ViewsCompositorSuperview class]]) {\n    return NSOrderedDescending;\n  }\n",
        "lhs_underlay",
    ),
    # The Peek page LAYER (tangent/docs/peek.md 13.14) sorts ABOVE everything,
    # the GPUI overlay included: the overlay is frontmost only by the stock
    # "unassociated views sort last" rule, and two unassociated views compare
    # NSOrderedSame, so without this marker the Peek layer's place above the
    # overlay would depend on the sort's stability.
    (
        "components/remote_cocoa/app_shim/native_widget_ns_window_bridge.mm",
        'bool IsTangentUnderlayView(NSView* view) {\n  return [view respondsToSelector:NSSelectorFromString(@"tangentBelowCompositor")];\n}\n',
        'bool IsTangentUnderlayView(NSView* view) {\n  return [view respondsToSelector:NSSelectorFromString(@"tangentBelowCompositor")];\n}\n\n// Tangent: a view answering -tangentAboveOverlay is the Peek page LAYER\n// (tangent/docs/peek.md 13.14). It sorts ABOVE every other content subview,\n// the GPUI overlay included.\nbool IsTangentPeekLayerView(NSView* view) {\n  return [view respondsToSelector:NSSelectorFromString(@"tangentAboveOverlay")];\n}\n',
        "IsTangentPeekLayerView(NSView* view)",
    ),
    (
        "components/remote_cocoa/app_shim/native_widget_ns_window_bridge.mm",
        "  const RankMap* rank = static_cast<const RankMap*>(rank_as_void);\n",
        "  // Tangent: the Peek page layer is frontmost, above the GPUI overlay.\n  if (IsTangentPeekLayerView(lhs)) {\n    return NSOrderedDescending;\n  }\n  if (IsTangentPeekLayerView(rhs)) {\n    return NSOrderedAscending;\n  }\n\n  const RankMap* rank = static_cast<const RankMap*>(rank_as_void);\n",
        "IsTangentPeekLayerView(lhs)",
    ),
    # Peek target=_blank needs renderer-owned link/form facts before Chromium
    # creates a normal tab. Carry them through the existing window-creation
    # permission seam; user activation alone cannot distinguish window.open().
    (
        "content/common/frame.mojom",
        "  // Whether new window is created for a form submission.\n"
        "  bool is_form_submission;\n",
        "  // Whether new window is created for a form submission.\n"
        "  bool is_form_submission;\n\n"
        "  // Whether the renderer request came from an actual hyperlink activation.\n"
        "  // Kept distinct from user activation: window.open() may have activation.\n"
        "  bool was_initiated_by_link_click;\n",
        "was_initiated_by_link_click",
    ),
    (
        "content/renderer/render_frame_impl.cc",
        "  params->is_form_submission = request.IsFormSubmission();\n",
        "  params->is_form_submission = request.IsFormSubmission();\n"
        "  params->was_initiated_by_link_click =\n"
        "      request.GetRequestContext() ==\n"
        "      blink::mojom::RequestContextType::HYPERLINK;\n",
        # NOT the bare field name: upstream already writes
        # `begin_params->was_initiated_by_link_click` in this file, and a
        # substring marker matched it and silently skipped this insertion.
        "params->was_initiated_by_link_click =\n"
        "      request.GetRequestContext() ==",
    ),
    (
        "content/browser/renderer_host/render_frame_host_impl.cc",
        "          effective_transient_activation_state, params->opener_suppressed,\n"
        "          &no_javascript_access);\n",
        "          effective_transient_activation_state, params->opener_suppressed,\n"
        "          params->is_form_submission,\n"
        "          params->was_initiated_by_link_click,\n"
        "          &no_javascript_access);\n",
        "params->was_initiated_by_link_click",
    ),
    (
        "content/public/browser/content_browser_client.cc",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool* no_javascript_access)",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool is_form_submission,\n"
        "    bool was_initiated_by_link_click,\n"
        "    bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "content/web_test/browser/web_test_content_browser_client.cc",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool* no_javascript_access)",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool is_form_submission,\n"
        "    bool was_initiated_by_link_click,\n"
        "    bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "android_webview/browser/aw_content_browser_client.cc",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool* no_javascript_access)",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool is_form_submission,\n"
        "    bool was_initiated_by_link_click,\n"
        "    bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "chromecast/browser/cast_content_browser_client.cc",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool* no_javascript_access)",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool is_form_submission,\n"
        "    bool was_initiated_by_link_click,\n"
        "    bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "chrome/browser/chrome_content_browser_client.cc",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool* no_javascript_access)",
        "    bool user_gesture,\n"
        "    bool opener_suppressed,\n"
        "    bool is_form_submission,\n"
        "    bool was_initiated_by_link_click,\n"
        "    bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    # The base declaration wraps its parameters at six spaces; the four
    # overrides align under `bool CanCreateWindow(`. Same edit, two anchors --
    # sharing one anchor silently patched nothing in the base header.
    (
        "content/public/browser/content_browser_client.h",
        "      bool user_gesture,\n"
        "      bool opener_suppressed,\n"
        "      bool* no_javascript_access)",
        "      bool user_gesture,\n"
        "      bool opener_suppressed,\n"
        "      bool is_form_submission,\n"
        "      bool was_initiated_by_link_click,\n"
        "      bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "content/web_test/browser/web_test_content_browser_client.h",
        "                       bool user_gesture,\n"
        "                       bool opener_suppressed,\n"
        "                       bool* no_javascript_access)",
        "                       bool user_gesture,\n"
        "                       bool opener_suppressed,\n"
        "                       bool is_form_submission,\n"
        "                       bool was_initiated_by_link_click,\n"
        "                       bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "android_webview/browser/aw_content_browser_client.h",
        "                       bool user_gesture,\n"
        "                       bool opener_suppressed,\n"
        "                       bool* no_javascript_access)",
        "                       bool user_gesture,\n"
        "                       bool opener_suppressed,\n"
        "                       bool is_form_submission,\n"
        "                       bool was_initiated_by_link_click,\n"
        "                       bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "chromecast/browser/cast_content_browser_client.h",
        "                       bool user_gesture,\n"
        "                       bool opener_suppressed,\n"
        "                       bool* no_javascript_access)",
        "                       bool user_gesture,\n"
        "                       bool opener_suppressed,\n"
        "                       bool is_form_submission,\n"
        "                       bool was_initiated_by_link_click,\n"
        "                       bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "chrome/browser/chrome_content_browser_client.h",
        "                       bool user_gesture,\n"
        "                       bool opener_suppressed,\n"
        "                       bool* no_javascript_access)",
        "                       bool user_gesture,\n"
        "                       bool opener_suppressed,\n"
        "                       bool is_form_submission,\n"
        "                       bool was_initiated_by_link_click,\n"
        "                       bool* no_javascript_access)",
        "bool was_initiated_by_link_click",
    ),
    (
        "chrome/browser/chrome_content_browser_client.cc",
        '#include "content/public/browser/permission_controller.h"\n',
        '#include "content/public/browser/permission_controller.h"\n'
        '#include "tangent/browser/tabs/peek_navigation.h"\n',
        "tangent/browser/tabs/peek_navigation.h",
    ),
    (
        "chrome/browser/chrome_content_browser_client.cc",
        "  *no_javascript_access = false;\n\n"
        "  // This block gives the Contextual Tasks feature",
        "  *no_javascript_access = false;\n\n"
        "  if (tangent::MaybeOpenPeekForNewWindow(\n"
        "          opener, target_url, disposition, user_gesture, is_form_submission,\n"
        "          was_initiated_by_link_click)) {\n"
        "    return false;\n"
        "  }\n\n"
        "  // This block gives the Contextual Tasks feature",
        "MaybeOpenPeekForNewWindow",
    ),
    (
        "chrome/browser/chrome_content_browser_client.cc",
        "  CreateAndAddChromeThrottlesForNavigation(registry);\n}",
        "  CreateAndAddChromeThrottlesForNavigation(registry);\n"
        "  tangent::MaybeAddPeekNavigationThrottle(registry);\n}",
        "MaybeAddPeekNavigationThrottle",
    ),
    (
        "chrome/browser/ui/views/frame/browser_view.h",
        "  gfx::Rect GetFindBarBoundingBox() const;\n",
        "  // TangentBrowserView positions the find bar against its GPUI content\n"
        "  // island instead of Chromium's hidden native toolbar.\n"
        "  virtual gfx::Rect GetFindBarBoundingBox() const;\n",
        "virtual gfx::Rect GetFindBarBoundingBox() const",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.h",
        "  ~JavaScriptTabModalDialogManagerDelegateDesktop() override;\n",
        "  ~JavaScriptTabModalDialogManagerDelegateDesktop() override;\n"
        "\n"
        "  // Tangent: a cross-profile tab transplanted into the active window is\n"
        "  // foremost even though it is absent from that window's TabStripModel.\n"
        "  static void SetContentsTransplanted(content::WebContents* contents,\n"
        "                                       bool transplanted);\n",
        "SetContentsTransplanted(content::WebContents* contents",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        '#include "content/public/browser/navigation_handle.h"\n',
        '#include "chrome/browser/ui/views/frame/browser_view.h"\n'
        '#include "content/public/browser/navigation_handle.h"\n'
        '#include "content/public/browser/web_contents_user_data.h"\n'
        '#include "tangent/browser/tabs/display_context.h"\n'
        '#include "ui/views/widget/widget.h"\n',
        "content/public/browser/web_contents_user_data.h",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        "#if BUILDFLAG(SAFE_BROWSING_AVAILABLE)\n",
        "namespace {\n"
        "\n"
        "// Lifetime-safe marker for WebContents temporarily hosted by Tangent's\n"
        "// visible window. WebContents owns and automatically destroys the flag.\n"
        "class TangentTransplantedContents\n"
        "    : public content::WebContentsUserData<TangentTransplantedContents> {\n"
        " public:\n"
        "  ~TangentTransplantedContents() override = default;\n"
        "\n"
        " private:\n"
        "  explicit TangentTransplantedContents(content::WebContents* contents)\n"
        "      : WebContentsUserData(*contents) {}\n"
        "\n"
        "  friend WebContentsUserData;\n"
        "  WEB_CONTENTS_USER_DATA_KEY_DECL();\n"
        "};\n"
        "\n"
        "WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentTransplantedContents);\n"
        "\n"
        "}  // namespace\n"
        "\n"
        "#if BUILDFLAG(SAFE_BROWSING_AVAILABLE)\n",
        "class TangentTransplantedContents",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        "void JavaScriptTabModalDialogManagerDelegateDesktop::WillRunDialog() {\n",
        "// static\n"
        "void JavaScriptTabModalDialogManagerDelegateDesktop::\n"
        "    SetContentsTransplanted(content::WebContents* contents,\n"
        "                             bool transplanted) {\n"
        "  if (transplanted) {\n"
        "    TangentTransplantedContents::CreateForWebContents(contents);\n"
        "  } else {\n"
        "    contents->RemoveUserData(TangentTransplantedContents::UserDataKey());\n"
        "  }\n"
        "}\n"
        "\n"
        "void JavaScriptTabModalDialogManagerDelegateDesktop::WillRunDialog() {\n",
        "TangentTransplantedContents::CreateForWebContents",
    ),
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        "bool JavaScriptTabModalDialogManagerDelegateDesktop::IsWebContentsForemost() {\n",
        "bool JavaScriptTabModalDialogManagerDelegateDesktop::IsWebContentsForemost() {\n"
        "  if (TangentTransplantedContents::FromWebContents(web_contents_)) {\n"
        "    // Native parentage alone does not make a transplanted pane foremost: a\n"
        "    // background Tangent window may keep its committed attachment. Resolve\n"
        "    // the exact claiming viewport, then require its physical widget to be the\n"
        "    // active/frontmost browser window before allowing page-modal UI.\n"
        "    const tangent::DisplayContext context =\n"
        "        tangent::DisplayContextRegistry::GetInstance()->ForContents(\n"
        "            web_contents_);\n"
        "    BrowserView* viewport_view =\n"
        "        context.viewport_browser\n"
        "            ? BrowserView::GetBrowserViewForBrowser(\n"
        "                  context.viewport_browser)\n"
        "            : nullptr;\n"
        "    return context.contents == web_contents_ && viewport_view &&\n"
        "           viewport_view->GetWidget() &&\n"
        "           viewport_view->GetWidget()->IsActive();\n"
        "  }\n"
        "\n",
        "TangentTransplantedContents::FromWebContents(web_contents_)",
    ),
    (
        "chrome/browser/ui/views/frame/browser_window_factory.cc",
        '#include "ui/views/widget/widget.h"\n',
        '#include "ui/views/widget/widget.h"\n'
        "\n"
        "#if BUILDFLAG(IS_MAC)\n"
        '#include "tangent/browser/ui/views/tangent_browser_view.h"\n'
        "#endif\n",
        "tangent_browser_view.h",
    ),
    (
        "chrome/browser/ui/views/frame/browser_window_factory.cc",
        '#include "chrome/browser/ui/views/frame/browser_view.h"\n',
        '#include "chrome/browser/ui/views/frame/browser_view.h"\n'
        '#include "chrome/browser/profiles/profile.h"\n',
        "chrome/browser/profiles/profile.h",
    ),
    (
        "components/bookmarks/browser/bookmark_model_observer.h",
        "  virtual void OnWillRemoveBookmarks(const BookmarkNode* parent,\n",
        "  // A bounded authority adapter may veto before BookmarkModel mutates.\n"
        "  // This is prevention, not observer rollback: false means no removal\n"
        "  // notification, durable write, or undo entry is produced.\n"
        "  virtual bool CanRemoveBookmarks(const BookmarkNode* parent,\n"
        "                                  size_t old_index,\n"
        "                                  const BookmarkNode* node,\n"
        "                                  const base::Location& location);\n"
        "\n"
        "  virtual void OnWillRemoveBookmarks(const BookmarkNode* parent,\n",
        "virtual bool CanRemoveBookmarks",
    ),
    (
        "components/bookmarks/browser/bookmark_model_observer.h",
        "  virtual void OnWillRemoveAllUserBookmarks(const base::Location& location) {}\n",
        "  // Same pre-mutation veto for the bulk gateway. An observer that owns\n"
        "  // protected durable structure may decline the whole operation.\n"
        "  virtual bool CanRemoveAllUserBookmarks(\n"
        "      const base::Location& location);\n"
        "  virtual void OnWillRemoveAllUserBookmarks(const base::Location& location) {}\n",
        "virtual bool CanRemoveAllUserBookmarks",
    ),
    (
        "components/bookmarks/browser/bookmark_model.cc",
        "  if (notify_observers) {\n"
        "    for (BookmarkModelObserver& observer : observers_) {\n"
        "      observer.OnWillRemoveBookmarks(parent, index, node, location);\n",
        "  if (notify_observers) {\n"
        "    for (BookmarkModelObserver& observer : observers_) {\n"
        "      if (!observer.CanRemoveBookmarks(parent, index, node, location)) {\n"
        "        return;\n"
        "      }\n"
        "    }\n"
        "    for (BookmarkModelObserver& observer : observers_) {\n"
        "      observer.OnWillRemoveBookmarks(parent, index, node, location);\n",
        "observer.CanRemoveBookmarks",
    ),
    (
        "components/bookmarks/browser/bookmark_model.cc",
        "  std::set<GURL> removed_urls;\n"
        "  struct RemoveNodeData {\n",
        "  for (BookmarkModelObserver& observer : observers_) {\n"
        "    if (!observer.CanRemoveAllUserBookmarks(location)) {\n"
        "      return;\n"
        "    }\n"
        "  }\n"
        "\n"
        "  std::set<GURL> removed_urls;\n"
        "  struct RemoveNodeData {\n",
        "observer.CanRemoveAllUserBookmarks",
    ),
    (
        "components/bookmarks/browser/bookmark_model.cc",
        "namespace bookmarks {\n",
        "namespace bookmarks {\n"
        "\n"
        "bool BookmarkModelObserver::CanRemoveBookmarks(\n"
        "    const BookmarkNode* parent,\n"
        "    size_t old_index,\n"
        "    const BookmarkNode* node,\n"
        "    const base::Location& location) {\n"
        "  return true;\n"
        "}\n"
        "\n"
        "bool BookmarkModelObserver::CanRemoveAllUserBookmarks(\n"
        "    const base::Location& location) {\n"
        "  return true;\n"
        "}\n",
        "BookmarkModelObserver::CanRemoveBookmarks",
    ),
    (
        "chrome/browser/ui/views/frame/browser_window_factory.cc",
        "  view = new BrowserViewAsh(browser);\n",
        "  view = new BrowserViewAsh(browser);\n"
        "#elif BUILDFLAG(IS_MAC)\n"
        "  // Tangent: every user-reachable normal Browser, including an\n"
        "  // incognito Browser, uses Tangent chrome. Guest is deleted at its\n"
        "  // entry points and remains excluded here as a final construction\n"
        "  // boundary. DevTools, popups, and apps retain stock frames.\n"
        "  view = browser->is_type_normal() &&\n"
        "                 !browser->profile()->IsGuestSession()\n"
        "             ? static_cast<BrowserView*>(\n"
        "                   new tangent::TangentBrowserView(browser))\n"
        "             : new BrowserView(browser);\n",
        "every user-reachable normal Browser",
    ),
    (
        "chrome/browser/ui/browser_command_controller.cc",
        '#include "chrome/browser/ui/browser_command_controller.h"\n',
        '#include "chrome/browser/ui/browser_command_controller.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent_commands.h",
    ),
    # Guest is not a Tangent product concept. Leave Chromium's implementation
    # compiled, but make every user/startup entry point unreachable.
    (
        "chrome/browser/profiles/profiles_state.cc",
        "bool IsGuestModeRequested(const base::CommandLine& command_line,\n"
        "                          PrefService* local_state,\n"
        "                          bool show_warning) {\n"
        "#if BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_CHROMEOS) || BUILDFLAG(IS_WIN) || \\\n"
        "    BUILDFLAG(IS_MAC)\n"
        "  DCHECK(local_state);\n"
        "\n"
        "  // Check if guest mode enforcement commandline switch or policy are provided.\n"
        "  if (command_line.HasSwitch(switches::kGuest) ||\n"
        "      local_state->GetBoolean(prefs::kBrowserGuestModeEnforced)) {\n"
        "    // Check if guest mode is allowed by policy.\n"
        "    if (local_state->GetBoolean(prefs::kBrowserGuestModeEnabled))\n"
        "      return true;\n"
        "    if (show_warning) {\n"
        "      LOG(WARNING) << \"Guest mode disabled by policy, launching a normal \"\n"
        "                   << \"browser session.\";\n"
        "    }\n"
        "  }\n"
        "#endif\n"
        "  return false;\n"
        "}\n",
        "bool IsGuestModeRequested(const base::CommandLine&,\n"
        "                          PrefService*,\n"
        "                          bool) {\n"
        "  return false;\n"
        "}\n",
        "bool IsGuestModeRequested(const base::CommandLine&,\n",
    ),
    (
        "chrome/browser/profiles/profiles_state.cc",
        "bool IsGuestModeEnabled() {\n"
        "  if (IsGuestModeGloballyDisabledInternal()) {\n"
        "    return false;\n"
        "  }\n"
        "\n"
        "#if BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)\n"
        "  // If there are any supervised profiles, disable guest mode.\n"
        "  if (std::ranges::any_of(g_browser_process->profile_manager()\n"
        "                              ->GetProfileAttributesStorage()\n"
        "                              .GetAllProfilesAttributes(),\n"
        "                          [](const ProfileAttributesEntry* entry) {\n"
        "                            return entry->IsSupervised() && !entry->IsOmitted();\n"
        "                          })) {\n"
        "    return false;\n"
        "  }\n"
        "#endif  // BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)\n"
        "\n"
        "  return true;\n"
        "}\n",
        "bool IsGuestModeEnabled() {\n"
        "  return false;\n"
        "}\n",
        "bool IsGuestModeEnabled() {\n"
        "  return false;",
    ),
    (
        "chrome/browser/profiles/profiles_state.cc",
        "bool IsGuestModeEnabled(const Profile& profile) {\n"
        "#if BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)\n"
        "  ProfileAttributesEntry* profile_attributes =\n"
        "      g_browser_process->profile_manager()\n"
        "          ->GetProfileAttributesStorage()\n"
        "          .GetProfileAttributesWithPath(profile.GetPath());\n"
        "  if (profile_attributes && profile_attributes->IsSupervised()) {\n"
        "    return false;\n"
        "  }\n"
        "#endif  // BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)\n"
        "\n"
        "  return !IsGuestModeGloballyDisabledInternal();\n"
        "}\n",
        "bool IsGuestModeEnabled(const Profile&) {\n"
        "  return false;\n"
        "}\n",
        "bool IsGuestModeEnabled(const Profile&) {\n",
    ),
    (
        "chrome/browser/profiles/profile_window.cc",
        "void SwitchToGuestProfile(base::OnceCallback<void(Browser*)> callback) {\n"
        "  SwitchToProfile(ProfileManager::GetGuestProfilePath(),\n"
        "                  /*always_create=*/false, std::move(callback));\n"
        "}\n",
        "void SwitchToGuestProfile(base::OnceCallback<void(Browser*)> callback) {\n"
        "  // Tangent: Guest is not a product entry.\n"
        "  if (callback) {\n"
        "    std::move(callback).Run(nullptr);\n"
        "  }\n"
        "}\n",
        "Guest is not a product entry",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler.cc",
        '  web_ui()->RegisterMessageCallback(\n'
        '      "launchGuestProfile",\n'
        '      base::BindRepeating(&ProfilePickerHandler::HandleLaunchGuestProfile,\n'
        '                          base::Unretained(this)));\n',
        "  // Tangent: Guest launch message is not registered.\n",
        "Guest launch message is not registered",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler.h",
        "  void HandleLaunchGuestProfile(const base::ListValue& args);\n",
        "  // Tangent: Guest launch handler is not a product entry.\n",
        "Guest launch handler is not a product entry",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler.cc",
        "void ProfilePickerHandler::HandleLaunchGuestProfile(\n"
        "    const base::ListValue& args) {\n"
        "  // TODO(crbug.com/40123459): Add check |IsGuestModeEnabled| once policy\n"
        "  // checking has been added to the UI.\n"
        "  ProfilePicker::PickProfile(\n"
        "      ProfileManager::GetGuestProfilePath(),\n"
        "      ProfilePicker::ProfilePickingArgs{.open_settings = false,\n"
        "                                        .should_record_startup_metrics = false},\n"
        "      base::BindOnce(&ProfilePickerHandler::OnResetPickerButtons,\n"
        "                     weak_factory_.GetWeakPtr()));\n"
        "}\n"
        "\n",
        "// Tangent: Guest launch implementation deleted.\n"
        "\n",
        "Guest launch implementation deleted",
    ),
    (
        "chrome/browser/ui/views/profiles/profile_picker_view_browsertest.cc",
        '  // Simulates a click on "Browse as Guest".\n'
        "  void OpenGuestFromPicker() {\n"
        "    base::ListValue args;\n"
        "    profile_picker_handler()->HandleLaunchGuestProfile(args);\n"
        "  }\n"
        "\n",
        "  // Tangent: Guest picker test helper deleted with the product entry.\n"
        "\n",
        "Guest picker test helper deleted",
    ),
    (
        "chrome/browser/ui/views/profiles/profile_picker_view_browsertest.cc",
        "// Regression test for https://crbug.com/40177639\n"
        "IN_PROC_BROWSER_TEST_F(ProfilePickerCreationFlowBrowserTest,\n"
        "                       OpenProfile_Guest) {\n"
        "  auto scoped_iph_delay =\n"
        "      AvatarToolbarButton::SetScopedIPHMinDelayAfterCreationForTesting(\n"
        "          base::Seconds(0));\n"
        "  ASSERT_EQ(1u, GlobalBrowserCollection::GetInstance()->GetSize());\n"
        "  // Create a second profile.\n"
        "  base::FilePath other_path = CreateNewProfileWithoutBrowser();\n"
        "  // Open the picker.\n"
        "  ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(\n"
        "      ProfilePicker::EntryPoint::kProfileMenuManageProfiles));\n"
        '  WaitForLoadStop(GURL("chrome://profile-picker"));\n'
        "  // Open a Guest profile.\n"
        "  BrowserAddedWaiter browser_waiter(2u, BrowserAddedWaiter::ReturnMode::kNew);\n"
        "  OpenGuestFromPicker();\n"
        "  // Browser for the guest profile is displayed.\n"
        "  BrowserWindowInterface* const new_browser = browser_waiter.Wait();\n"
        '  WaitForBrowserUrl(GURL("chrome://newtab"),\n'
        "                    new_browser->GetTabStripModel()->GetActiveWebContents());\n"
        "  EXPECT_TRUE(new_browser->GetProfile()->IsGuestSession());\n"
        "  WaitForPickerClosed();\n"
        "  // IPH is not shown.\n"
        "  EXPECT_FALSE(ProfileSwitchPromoHasBeenShown(new_browser));\n"
        "}\n"
        "\n",
        "// Tangent: Guest picker browser test deleted with the product entry.\n"
        "\n",
        "Guest picker browser test deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/manage_profiles_browser_proxy.ts",
        "  /** Launches Guest profile. */\n"
        "  launchGuestProfile(): void;\n"
        "\n",
        "  // Tangent: Guest proxy API deleted.\n"
        "\n",
        "Guest proxy API deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/manage_profiles_browser_proxy.ts",
        "  launchGuestProfile() {\n"
        "    chrome.send('launchGuestProfile');\n"
        "  }\n"
        "\n",
        "  // Tangent: Guest proxy implementation deleted.\n"
        "\n",
        "Guest proxy implementation deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/profile_picker_main_view.html.ts",
        '  <cr-button id="browseAsGuestButton"\n'
        '      @click="${this.onLaunchGuestProfileClick_}"\n'
        '      ?hidden="${!this.guestModeEnabled_}"\n'
        '      ?disabled="${this.pickerButtonsDisabled_}">\n'
        '    <cr-icon icon="profiles:account-box" slot="prefix-icon"></cr-icon>\n'
        "    $i18n{browseAsGuestButton}\n"
        "  </cr-button>\n"
        "\n",
        "  <!-- Tangent: Guest picker entry deleted. -->\n"
        "\n",
        "Guest picker entry deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/profile_picker_main_view.css",
        "#browseAsGuestButton {\n"
        "  margin-inline-start: var(--footer-spacing);\n"
        "  padding: 8px 16px;\n"
        "}\n"
        "\n"
        "#browseAsGuestButton > cr-icon {\n"
        "  margin-inline-end: 0;\n"
        "  --iron-icon-height: 20px;\n"
        "  --iron-icon-width: 20px;\n"
        "}\n"
        "\n",
        "/* Tangent: Guest picker styling deleted. */\n"
        "\n",
        "Guest picker styling deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/profile_picker_main_view.ts",
        "    browseAsGuestButton: HTMLElement,\n",
        "    // Tangent: Guest picker element deleted.\n",
        "Guest picker element deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/profile_picker_main_view.ts",
        "      guestModeEnabled_: {type: Boolean},\n",
        "      // Tangent: Guest picker state deleted.\n",
        "Guest picker state deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/profile_picker_main_view.ts",
        "  // Initial value when the page is rendered.\n"
        "  // Potentially updated on profile addition/removal/sign-in.\n"
        "  protected accessor guestModeEnabled_: boolean =\n"
        "      loadTimeData.getBoolean('isGuestModeEnabled');\n",
        "  // Tangent: Guest availability state deleted.\n",
        "Guest availability state deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/profile_picker_main_view.ts",
        "    if (!this.isGlic_) {\n"
        "      this.addWebUiListener(\n"
        "          'guest-mode-availability-updated',\n"
        "          this.maybeUpdateGuestMode_.bind(this));\n"
        "    }\n",
        "    // Tangent: Guest availability listener deleted.\n",
        "Guest availability listener deleted",
    ),
    (
        "chrome/browser/resources/signin/profile_picker/profile_picker_main_view.ts",
        "  protected onLaunchGuestProfileClick_() {\n"
        "    if (!this.guestModeEnabled_) {\n"
        "      return;\n"
        "    }\n"
        "    this.manageProfilesBrowserProxy_.launchGuestProfile();\n"
        "  }\n"
        "\n"
        "  private maybeUpdateGuestMode_(enableGuestMode: boolean) {\n"
        "    if (enableGuestMode === this.guestModeEnabled_) {\n"
        "      return;\n"
        "    }\n"
        "    this.guestModeEnabled_ = enableGuestMode;\n"
        "    if (enableGuestMode) {\n"
        "      this.$.browseAsGuestButton.style.display = '';\n"
        "    } else {\n"
        "      this.$.browseAsGuestButton.style.display = 'none';\n"
        "    }\n"
        "  }\n"
        "\n",
        "  // Tangent: Guest click and availability handlers deleted.\n"
        "\n",
        "Guest click and availability handlers deleted",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_ui.cc",
        '      {"browseAsGuestButton", '
        "IDS_PROFILE_PICKER_BROWSE_AS_GUEST_BUTTON},\n",
        "      // Tangent: Guest picker string deleted.\n",
        "Guest picker string deleted",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_ui.cc",
        '    html_source->AddBoolean("isGuestModeEnabled", false);\n',
        "    // Tangent: Guest picker data deleted.\n",
        "Guest picker data deleted",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_ui.cc",
        '  html_source->AddBoolean("isGuestModeEnabled", '
        "profiles::IsGuestModeEnabled());\n",
        "  // Tangent: Guest picker availability data deleted.\n",
        "Guest picker availability data deleted",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler.h",
        "  // Updates if guest mode is available following a profile addition, removal,\n"
        "  // or changed supervision status.\n"
        "  void MaybeUpdateGuestMode();\n"
        "\n",
        "  // Tangent: Guest availability callback deleted.\n"
        "\n",
        "Guest availability callback deleted",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler.cc",
        "  DCHECK(it_and_whether_inserted.second);\n"
        "\n"
        "  MaybeUpdateGuestMode();\n"
        "  PushProfilesList();\n",
        "  DCHECK(it_and_whether_inserted.second);\n"
        "\n"
        "  // Tangent: Guest availability update deleted.\n"
        "  PushProfilesList();\n",
        "Guest availability update deleted.",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler.cc",
        "  }\n"
        "  MaybeUpdateGuestMode();\n"
        '  FireWebUIListener("profile-removed", '
        "base::FilePathToValue(profile_path));\n",
        "  }\n"
        "  // Tangent: Guest availability update deleted after removal.\n"
        '  FireWebUIListener("profile-removed", '
        "base::FilePathToValue(profile_path));\n",
        "Guest availability update deleted after removal",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler.cc",
        "void ProfilePickerHandler::OnProfileSupervisedUserIdChanged(\n"
        "    const base::FilePath& profile_path) {\n"
        "  MaybeUpdateGuestMode();\n"
        "  PushProfilesList();\n"
        "}\n",
        "void ProfilePickerHandler::OnProfileSupervisedUserIdChanged(\n"
        "    const base::FilePath& profile_path) {\n"
        "  // Tangent: Guest availability update deleted after supervision.\n"
        "  PushProfilesList();\n"
        "}\n",
        "Guest availability update deleted after supervision",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler.cc",
        "void ProfilePickerHandler::MaybeUpdateGuestMode() {\n"
        "  CHECK(IsJavascriptAllowed());\n"
        '  FireWebUIListener("guest-mode-availability-updated",\n'
        "                    base::Value(profiles::IsGuestModeEnabled()));\n"
        "}\n"
        "\n",
        "// Tangent: Guest availability implementation deleted.\n"
        "\n",
        "Guest availability implementation deleted",
    ),
    (
        "chrome/test/data/webui/signin/profile_picker_main_view_test.ts",
        "      isGuestModeEnabled: true,\n",
        "      // Tangent: Guest load-time fixture deleted.\n",
        "Guest load-time fixture deleted",
    ),
    (
        "chrome/test/data/webui/signin/profile_picker_main_view_test.ts",
        "    // Browse as guest.\n"
        "    assertTrue(isVisible(mainViewElement.$.browseAsGuestButton));\n"
        "    // Add profile\n"
        "    assertTrue(isVisible(mainViewElement.$.addProfile));\n"
        "    mainViewElement.$.browseAsGuestButton.click();\n"
        "    await browserProxy.whenCalled('launchGuestProfile');\n"
        "    webUIListenerCallback('reset-picker-buttons');\n"
        "    await microtasksFinished();\n",
        "    // Tangent: Guest picker exercise deleted.\n"
        "    // Add profile\n"
        "    assertTrue(isVisible(mainViewElement.$.addProfile));\n",
        "Guest picker exercise deleted",
    ),
    (
        "chrome/test/data/webui/signin/profile_picker_main_view_test.ts",
        "  test('GuestModeDisabled', async function() {\n"
        "    loadTimeData.overrideValues({\n"
        "      isGuestModeEnabled: false,\n"
        "    });\n"
        "    resetTest();\n"
        "    assertFalse(isVisible(mainViewElement.$.browseAsGuestButton));\n"
        "    await browserProxy.whenCalled('initializeMainView');\n"
        "    await simulateProfilesListChanged(generateProfilesList(2));\n"
        "    assertFalse(isVisible(mainViewElement.$.browseAsGuestButton));\n"
        "  });\n"
        "\n",
        "  // Tangent: Guest-disabled picker test deleted with the entry.\n"
        "\n",
        "Guest-disabled picker test deleted",
    ),
    (
        "chrome/test/data/webui/signin/test_manage_profiles_browser_proxy.ts",
        "      'launchGuestProfile',\n",
        "      // Tangent: Guest proxy fixture deleted.\n",
        "Guest proxy fixture deleted",
    ),
    (
        "chrome/test/data/webui/signin/test_manage_profiles_browser_proxy.ts",
        "  launchGuestProfile() {\n"
        "    this.methodCalled('launchGuestProfile');\n"
        "  }\n"
        "\n",
        "  // Tangent: Guest proxy test implementation deleted.\n"
        "\n",
        "Guest proxy test implementation deleted",
    ),
    (
        "chrome/browser/ui/webui/signin/profile_picker_handler_unittest.cc",
        "  void VerifyIfGuestModeUpdateWasCalled(bool expected_guest_mode) {\n"
        "    auto it = std::ranges::find_if(web_ui()->call_data(), [](auto& data_ptr) {\n"
        '      return data_ptr->function_name() == "cr.webUIListenerCallback" &&\n'
        '             data_ptr->arg1()->GetString() == "guest-mode-availability-updated";\n'
        "    });\n"
        "\n"
        "    std::optional<bool> guest_mode_update_value;\n"
        "    if (it != web_ui()->call_data().end()) {\n"
        "      CHECK(it->get()->arg2()->is_bool());\n"
        "      guest_mode_update_value = it->get()->arg2()->GetBool();\n"
        "    }\n"
        "\n"
        "    EXPECT_EQ(guest_mode_update_value, expected_guest_mode);\n"
        "  }\n",
        "  void VerifyIfGuestModeUpdateWasCalled(bool) {\n"
        "    // Tangent: the historical helper name remains local to this stock\n"
        "    // test, but the deleted product entry must publish no Guest event.\n"
        "    EXPECT_EQ(std::ranges::find_if(\n"
        "                  web_ui()->call_data(), [](auto& data_ptr) {\n"
        "                    return data_ptr->function_name() ==\n"
        '                               "cr.webUIListenerCallback" &&\n'
        "                           data_ptr->arg1()->GetString() ==\n"
        '                               "guest-mode-availability-updated";\n'
        "                  }),\n"
        "              web_ui()->call_data().end());\n"
        "  }\n",
        "deleted product entry must publish no Guest event",
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "void UpdateProfileInUse(Profile* profile) {\n"
        "  if (!profile) {\n"
        "    return;\n"
        "  }\n"
        "  [AppController.sharedController setLastProfile:profile];\n"
        "}\n"
        "\n",
        "// Tangent: Guest profile callback deleted with Guest entry points.\n"
        "\n",
        "Guest profile callback deleted with Guest entry points",
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "void CreateGuestProfileIfNeeded() {\n"
        "  g_browser_process->profile_manager()->CreateProfileAsync(\n"
        "      ProfileManager::GetGuestProfilePath(),\n"
        "      base::BindOnce(&UpdateProfileInUse));\n"
        "}\n",
        "void CreateGuestProfileIfNeeded() {}\n",
        "void CreateGuestProfileIfNeeded() {}",
    ),
    (
        "chrome/browser/ui/browser_command_controller.cc",
        "bool BrowserCommandController::SupportsCommand(int id) const {\n"
        "  return command_updater_.SupportsCommand(id);\n"
        "}\n\n"
        "bool BrowserCommandController::IsCommandEnabled(int id) const {\n"
        "  return command_updater_.IsCommandEnabled(id);\n"
        "}\n",
        "bool BrowserCommandController::SupportsCommand(int id) const {\n"
        "  // Route command capability through the displayed owner too; callers may\n"
        "  // consult support/enablement without attempting execution.\n"
        "  Browser* command_browser =\n"
        "      tangent::BrowserForUnhandledCommand(browser_, id);\n"
        "  if (!command_browser) {\n"
        "    return false;\n"
        "  }\n"
        "  if (command_browser != browser_) {\n"
        "    BrowserCommandController* command_controller =\n"
        "        command_browser->GetFeatures().browser_command_controller();\n"
        "    return command_controller && command_controller->SupportsCommand(id);\n"
        "  }\n"
        "  return command_updater_.SupportsCommand(id);\n"
        "}\n\n"
        "bool BrowserCommandController::IsCommandEnabled(int id) const {\n"
        "  Browser* command_browser =\n"
        "      tangent::BrowserForUnhandledCommand(browser_, id);\n"
        "  if (!command_browser) {\n"
        "    return false;\n"
        "  }\n"
        "  if (command_browser != browser_) {\n"
        "    BrowserCommandController* command_controller =\n"
        "        command_browser->GetFeatures().browser_command_controller();\n"
        "    return command_controller && command_controller->IsCommandEnabled(id);\n"
        "  }\n"
        "  return command_updater_.IsCommandEnabled(id);\n"
        "}\n",
        "Route command capability through the displayed owner too",
    ),
    (
        "chrome/browser/ui/browser_command_controller.cc",
        "  // Doesn't go through the command_updater_ to avoid dealing with having a\n",
        "  // Tangent owns a small set of browser-chrome semantics. Offer those\n"
        "  // before source-window enablement, then route every remaining command\n"
        "  // through the Browser that owns the displayed WebContents.\n"
        "  if (tangent::MaybeHandleBrowserCommand(browser_, id)) {\n"
        "    return true;\n"
        "  }\n"
        "\n"
        "  Browser* command_browser =\n"
        "      tangent::BrowserForUnhandledCommand(browser_, id);\n"
        "  if (!command_browser) {\n"
        "    return false;\n"
        "  }\n"
        "  if (command_browser != browser_) {\n"
        "    chrome::BrowserCommandController* command_controller =\n"
        "        command_browser->GetFeatures().browser_command_controller();\n"
        "    return command_controller &&\n"
        "           command_controller->ExecuteCommandWithDisposition(\n"
        "               id, disposition, time_stamp);\n"
        "  }\n"
        "\n"
        "  // Doesn't go through the command_updater_ to avoid dealing with having a\n",
        "tangent::MaybeHandleBrowserCommand(browser_, id)",
    ),
    (
        "chrome/browser/ui/browser_command_controller.cc",
        "  if (browser_->tab_strip_model()->active_index() == TabStripModel::kNoTab) {\n"
        "    return true;\n"
        "  }\n",
        "  if (browser_->tab_strip_model()->active_index() ==\n"
        "          TabStripModel::kNoTab &&\n"
        "      !tangent::ShouldExecuteWithoutSelectedTab(id)) {\n"
        "    return true;\n"
        "  }\n",
        "ShouldExecuteWithoutSelectedTab(id)",
    ),
    (
        "chrome/browser/ui/browser.cc",
        '#include "chrome/browser/ui/browser.h"\n',
        '#include "chrome/browser/ui/browser.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent_commands.h",
    ),
    # Tangent internal Browser role is a creation-time property. Register it
    # before BrowserWindowFeatures constructs extension controllers; a role
    # applied after Browser::Create returns races windows.onCreated and popup
    # dispatch synchronously.
    (
        "chrome/browser/ui/browser.h",
        "    bool should_trigger_session_restore = true;\n",
        "    bool should_trigger_session_restore = true;\n"
        "\n"
        "    // Tangent infrastructure role. 0 = user-visible Browser, 1 =\n"
        "    // permanent space host, 2 = per-profile favorites host, 3 =\n"
        "    // sealed Incognito viewport, 4 = session-omitted Peek host. Kept as\n"
        "    // an integer so upstream Browser has no dependency on Tangent's\n"
        "    // role enum; tangent_headless_registry.h is the contract.\n"
        "    int32_t tangent_internal_browser_role = 0;\n",
        "tangent_internal_browser_role",
    ),
    (
        "chrome/browser/ui/browser.cc",
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        '#include "tangent/browser/ui/tangent_commands.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/tangent_headless_registry.h",
    ),
    (
        "chrome/browser/ui/browser.h",
        "    int32_t tangent_internal_browser_role = 0;\n",
        "    int32_t tangent_internal_browser_role = 0;\n"
        "    std::string tangent_space_id;\n",
        "std::string tangent_space_id;",
    ),
    (
        "chrome/browser/ui/browser.h",
        "    std::string tangent_space_id;\n",
        "    std::string tangent_space_id;\n"
        "    std::string tangent_peek_anchor_tab_id;\n"
        "    uint64_t tangent_peek_generation = 0;\n",
        "tangent_peek_anchor_tab_id",
    ),
    (
        "chrome/browser/ui/browser.cc",
        "                                            KeepAliveRestartOption::DISABLED)) {\n",
        "                                            KeepAliveRestartOption::DISABLED)) {\n"
        "  // Tangent: publish logical-host identity before features Init.\n"
        "  int32_t tangent_role = params.tangent_internal_browser_role;\n"
        "  if (tangent_role == 0 && params.type == TYPE_NORMAL &&\n"
        "      profile_->IsIncognitoProfile() && !profile_->IsGuestSession()) {\n"
        "    tangent_role = static_cast<int32_t>(\n"
        "        tangent::InternalBrowserRole::kEphemeralViewport);\n"
        "  }\n"
        "  if (tangent_role != 0) {\n"
        "    tangent::RegisterInternalBrowser(\n"
        "        session_id_.id(),\n"
        "        static_cast<tangent::InternalBrowserRole>(tangent_role),\n"
        "        params.tangent_space_id, params.tangent_peek_anchor_tab_id,\n"
        "        params.tangent_peek_generation);\n"
        "  }\n"
        "\n",
        "publish logical-host identity before features Init",
    ),
    (
        "chrome/browser/ui/browser.cc",
        "  profile_pref_registrar_.Reset();\n"
        "}\n"
        "\n"
        "///////////////////////////////////////////////////////////////////////////////\n"
        "// Getters & Setters\n",
        "  profile_pref_registrar_.Reset();\n"
        "\n"
        "  // Keep creation-time infrastructure identity visible through window and\n"
        "  // feature teardown; their destruction can synchronously route events.\n"
        "  tangent::UnregisterInternalBrowser(session_id_.id());\n"
        "}\n"
        "\n"
        "///////////////////////////////////////////////////////////////////////////////\n"
        "// Getters & Setters\n",
        "Keep creation-time infrastructure identity visible",
    ),
    (
        "chrome/browser/ui/browser.cc",
        "void Browser::TabStripEmpty() {\n",
        "void Browser::TabStripEmpty() {\n"
        "  // Tangent: a window whose last tab was taken by another window stays open\n"
        "  // showing a ghost viewport (bring-back UI) instead of closing.\n"
        "  if (tangent::ShouldKeepEmptyWindowOpen(this)) {\n"
        "    return;\n"
        "  }\n",
        "ShouldKeepEmptyWindowOpen",
    ),
    # Browser::TabStripEmpty suppresses physical closure for Tangent's empty
    # viewports and internal ownership containers. UnloadController observes
    # the same model mutation first; it must suppress its pending-close bit as
    # well, or the Browser remains alive but every resolver correctly rejects
    # it as IsAttemptingToCloseBrowser(). Keep the two halves of the lifecycle
    # contract adjacent in this wiring table.
    (
        "chrome/browser/ui/unload_controller.cc",
        '#include "chrome/browser/ui/unload_controller.h"\n',
        '#include "chrome/browser/ui/unload_controller.h"\n'
        '\n'
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent/browser/ui/tangent_commands.h",
    ),
    (
        "chrome/browser/ui/unload_controller.cc",
        "void UnloadController::TabStripEmpty() {\n"
        "  // Set is_attempting_to_close_browser_ here, so that extensions, etc, do not\n",
        "void UnloadController::TabStripEmpty() {\n"
        "  // Tangent: a deliberately empty ownership container is not closing.\n"
        "  // Browser::TabStripEmpty applies the matching keep-open policy.\n"
        "  if (tangent::ShouldKeepEmptyWindowOpen(browser_)) {\n"
        "    return;\n"
        "  }\n"
        "\n"
        "  // Set is_attempting_to_close_browser_ here, so that extensions, etc, do not\n",
        "deliberately empty ownership container is not closing",
    ),
    # Quit must never be vetoed by a Browser whose window cannot show UI. On
    # quit, BrowserCloseManager::TryToCloseBrowsers confirms EVERY Browser
    # (hidden space hosts included) before closing the FIRST window. A tab in
    # a hidden host whose beforeunload handler requests a confirmation parks
    # an app-modal dialog on a never-shown window; RunBeforeUnloadConfirm has
    # already stopped every beforeunload timer and blocked the renderer
    # process, so the quit stalls forever with zero visible effect. Gate the
    # single set-builder every unload decision derives from
    # (TryToCloseWindow, GetBrowserClosingStatus, TabsNeedBeforeUnloadFired,
    # ProcessPendingTabs) so internal Browsers always report "no unload
    # work". docs/tab-model.md: a space host must never keep the process
    # alive; SessionService has persisted its tabs, so skipping handlers has
    # crash-restore data-loss semantics.
    (
        "chrome/browser/ui/unload_controller.cc",
        "UnloadController::UnloadListenerSet\n"
        "UnloadController::GetTabsNeedingBeforeUnloadFired() const {\n",
        "UnloadController::UnloadListenerSet\n"
        "UnloadController::GetTabsNeedingBeforeUnloadFired() const {\n"
        "  // Tangent: a hidden internal Browser must never keep the process alive.\n"
        "  // Its window is never shown, so a beforeunload confirmation would park an\n"
        "  // app-modal dialog on an invisible window and stall Quit forever, before\n"
        "  // any window closes. Report no beforeunload work; the tabs close with\n"
        "  // crash-restore semantics (SessionService has already persisted them).\n"
        "  if (tangent::ShouldSkipUnloadEventsOnClose(browser_)) {\n"
        "    return {};\n"
        "  }\n",
        "must never keep the process alive",
    ),
    # The per-tab twin of the hunk above: TabStripModel consults these two
    # delegate seams while a window (or CloseAllTabs during shutdown) closes
    # individual tabs. Without the gate a hidden host's tab would still
    # dispatch beforeunload from the tab-close path.
    (
        "chrome/browser/ui/unload_controller.cc",
        "bool UnloadController::ShouldRunUnloadListenerBeforeClosing(\n"
        "    content::WebContents* web_contents) {\n"
        "  return !force_skip_warning_user_on_close_ &&\n"
        "         ShouldRunUnloadEventsHelper(web_contents);\n"
        "}\n",
        "bool UnloadController::ShouldRunUnloadListenerBeforeClosing(\n"
        "    content::WebContents* web_contents) {\n"
        "  // Tangent: hidden internal Browsers skip the beforeunload listener check.\n"
        "  return !tangent::ShouldSkipUnloadEventsOnClose(browser_) &&\n"
        "         !force_skip_warning_user_on_close_ &&\n"
        "         ShouldRunUnloadEventsHelper(web_contents);\n"
        "}\n",
        "skip the beforeunload listener check",
    ),
    (
        "chrome/browser/ui/unload_controller.cc",
        "bool UnloadController::RunUnloadListenerBeforeClosing(\n"
        "    content::WebContents* web_contents) {\n"
        "  return !force_skip_warning_user_on_close_ &&\n"
        "         RunUnloadEventsHelper(web_contents);\n"
        "}\n",
        "bool UnloadController::RunUnloadListenerBeforeClosing(\n"
        "    content::WebContents* web_contents) {\n"
        "  // Tangent: hidden internal Browsers skip firing unload events on close.\n"
        "  return !tangent::ShouldSkipUnloadEventsOnClose(browser_) &&\n"
        "         !force_skip_warning_user_on_close_ &&\n"
        "         RunUnloadEventsHelper(web_contents);\n"
        "}\n",
        "skip firing unload events on close",
    ),
    # Persist the stable Tangent identity through Chromium's regular session:
    # TabId as tab extra data (write below + rebuild re-emit), space-host role
    # + SpaceId as window extra data (TangentWindowTagController writes live;
    # the rebuild re-emit below survives command-log compaction). Restoration
    # stamps identity before the WebContents/Browser is observable, so
    # reconciliation is validation, never assignment.
    (
        "chrome/browser/sessions/session_service_base.cc",
        '#include "components/sessions/core/session_types.h"\n',
        '#include "components/sessions/core/session_types.h"\n'
        '#include "components/sessions/core/session_service_commands.h"\n'
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n',
        "tangent/browser/tabs/tangent_tab_id.h",
    ),
    (
        "chrome/browser/sessions/session_service_base.cc",
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n',
        '#include "tangent/browser/session/tangent_window_tag_controller.h"\n'
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/session/tangent_window_tag_controller.h",
    ),
    # Window extra data is an incremental command; a command-log rebuild
    # (compaction) reconstructs the log solely from BuildCommandsForBrowser
    # and would silently drop the space-host tags — the restored host would
    # come back as a visible untagged window. Re-emit them on every rebuild.
    # Regular sessions only: AppSessionService shares this base class but
    # never tracks space hosts.
    (
        "chrome/browser/sessions/session_service_base.cc",
        "  command_storage_manager()->AppendRebuildCommand(\n"
        "      sessions::CreateSetWindowTypeCommand(\n"
        "          browser->session_id(), WindowTypeForBrowserType(browser->type())));\n",
        "  command_storage_manager()->AppendRebuildCommand(\n"
        "      sessions::CreateSetWindowTypeCommand(\n"
        "          browser->session_id(), WindowTypeForBrowserType(browser->type())));\n"
        "\n"
        "  // Tangent: space-host identity must survive command-log compaction\n"
        "  // (an untagged restored host would become a visible window).\n"
        "  if (session_service_type_ == SessionServiceType::kSessionRestore) {\n"
        "    if (const tangent::InternalBrowserInfo* tangent_info =\n"
        "            tangent::GetInternalBrowserInfo(browser->session_id().id());\n"
        "        tangent_info &&\n"
        "        tangent_info->role == tangent::InternalBrowserRole::kSpace &&\n"
        "        !tangent_info->space_id.empty()) {\n"
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->session_id(),\n"
        "              tangent::kSessionWindowRoleKey,\n"
        "              tangent::kSessionWindowRoleSpaceValue));\n"
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->session_id(),\n"
        "              tangent::kSessionWindowSpaceUuidKey,\n"
        "              tangent_info->space_id));\n"
        "    }\n"
        "  }\n",
        "space-host identity must survive command-log compaction",
    ),
    (
        "chrome/browser/sessions/session_service_base.h",
        "  // This is always non-null.\n"
        "  raw_ptr<Profile> profile_;\n",
        "  // This is always non-null.\n"
        "  raw_ptr<Profile> profile_;\n"
        "\n"
        "  // App and regular browser sessions share this base but have independent\n"
        "  // stores and restore policies. Tangent replaces only the regular browser\n"
        "  // topology; app windows remain Chromium-owned.\n"
        "  const SessionServiceType session_service_type_;\n",
        "const SessionServiceType session_service_type_",
    ),
    (
        "chrome/browser/sessions/session_service_base.cc",
        "SessionServiceBase::SessionServiceBase(Profile* profile,\n"
        "                                       SessionServiceType type)\n"
        "    : profile_(profile) {\n",
        "SessionServiceBase::SessionServiceBase(Profile* profile,\n"
        "                                       SessionServiceType type)\n"
        "    : profile_(profile), session_service_type_(type) {\n",
        "session_service_type_(type)",
    ),
    (
        "chrome/browser/sessions/session_service_base.cc",
        "  command_storage_manager()->AppendRebuildCommand(\n"
        "      sessions::CreateSetTabWindowCommand(window_id, session_id));\n",
        "  command_storage_manager()->AppendRebuildCommand(\n"
        "      sessions::CreateSetTabWindowCommand(window_id, session_id));\n"
        "  const base::Uuid& tangent_tab_id =\n"
        "      tangent::TangentTabId::GetOrCreate(tab);\n"
        "  command_storage_manager()->AppendRebuildCommand(\n"
        "      sessions::CreateAddTabExtraDataCommand(\n"
        "          session_id, std::string(tangent::TangentTabId::kExtraDataKey),\n"
        "          tangent_tab_id.AsLowercaseString()));\n",
        "const base::Uuid& tangent_tab_id",
    ),
    (
        "chrome/browser/sessions/session_service_base.cc",
        "  SetTabWindow(session_tab_helper->window_id(),\n"
        "               session_tab_helper->session_id());\n"
        "  std::string app_id = apps::GetAppIdForWebContents(contents);\n",
        "  SetTabWindow(session_tab_helper->window_id(),\n"
        "               session_tab_helper->session_id());\n"
        "  // Tangent: durable identity must enter the incremental command log at the\n"
        "  // same gateway as tab insertion. Waiting for command-log compaction makes a\n"
        "  // clean quit restore the WebContents with a fresh UUID, so a saved favorite\n"
        "  // materializes a duplicate beside its unrecognized restored carrier.\n"
        "  if (session_service_type_ == SessionServiceType::kSessionRestore) {\n"
        "    const base::Uuid& tangent_tab_id =\n"
        "        tangent::TangentTabId::GetOrCreate(contents);\n"
        "    ScheduleCommand(sessions::CreateAddTabExtraDataCommand(\n"
        "        session_tab_helper->session_id(),\n"
        "        std::string(tangent::TangentTabId::kExtraDataKey),\n"
        "        tangent_tab_id.AsLowercaseString()));\n"
        "  }\n"
        "  std::string app_id = apps::GetAppIdForWebContents(contents);\n",
        "durable identity must enter the incremental command log",
    ),
    (
        "chrome/browser/ui/browser_live_tab_context.cc",
        '#include "components/sessions/content/content_platform_specific_tab_data.h"\n',
        '#include "components/sessions/content/content_platform_specific_tab_data.h"\n'
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n',
        "tangent/browser/tabs/tangent_tab_id.h",
    ),
    (
        "chrome/browser/ui/browser_live_tab_context.cc",
        "  glic::PopulateGlicExtraData(tab_strip_model_->GetTabAtIndex(index),\n"
        "                              &extra_data);\n",
        "  glic::PopulateGlicExtraData(tab_strip_model_->GetTabAtIndex(index),\n"
        "                              &extra_data);\n"
        "  tangent::TangentTabId::PopulateExtraData(\n"
        "      tab_strip_model_->GetWebContentsAt(index), &extra_data);\n",
        "TangentTabId::PopulateExtraData",
    ),
    (
        "chrome/browser/ui/browser_tabrestore.cc",
        '#include "ui/gfx/range/range.h"\n',
        '#include "ui/gfx/range/range.h"\n'
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n',
        "tangent/browser/tabs/tangent_tab_id.h",
    ),
    (
        "chrome/browser/ui/browser_tabrestore.cc",
        "  apps::SetAppIdForWebContents(browser->profile(), web_contents.get(),\n"
        "                               extension_app_id);\n\n"
        "  glic::RestoreGlicStateFromExtraData(web_contents.get(), extra_data);\n",
        "  apps::SetAppIdForWebContents(browser->profile(), web_contents.get(),\n"
        "                               extension_app_id);\n\n"
        "  // Tangent identity must exist before this WebContents enters any\n"
        "  // TabStripModel; reconciliation is validation, never assignment.\n"
        "  tangent::TangentTabId::RestoreFromExtraData(web_contents.get(),\n"
        "                                              extra_data);\n"
        "  glic::RestoreGlicStateFromExtraData(web_contents.get(), extra_data);\n",
        "Tangent identity must exist before this WebContents",
    ),
    # Tangent: profiles are backing stores for spaces, never a user-facing
    # launch choice. If every visible browser window somehow disappears while
    # the process remains alive, a Dock click must reopen the primary Tangent
    # window instead of exposing Chromium's multi-profile picker.
    (
        "chrome/browser/app_controller_mac.mm",
        '#include "chrome/browser/ui/browser_window/public/profile_browser_collection.h"\n',
        '#include "chrome/browser/ui/browser_window/public/profile_browser_collection.h"\n'
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent/browser/ui/tangent_commands.h",
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "  return browser &&\n"
        "         browser->GetType() == BrowserWindowInterface::Type::TYPE_NORMAL &&\n"
        "         !browser->GetTabStripModel()->empty();\n",
        "  if (tangent::ShouldUseCloseTabAccelerator(browser)) {\n"
        "    return YES;\n"
        "  }\n"
        "  return browser &&\n"
        "         browser->GetType() == BrowserWindowInterface::Type::TYPE_NORMAL &&\n"
        "         !browser->GetTabStripModel()->empty();\n",
        "ShouldUseCloseTabAccelerator(browser)",
    ),
    # Tangent: suppress native toast bubbles. ToastController anchors its
    # bubble to kTopContainerElementId, which TangentBrowserViewLayout zeroes,
    # so every toast (kClosePinnedTab on Cmd+W over a pinned tab, kLinkCopied
    # on copy-link, ...) collapsed to a ~0px sliver at the window origin.
    # MaybeShowToast is the single entry point (shown AND queued toasts), and
    # returning false is a state every caller already handles (CanShowToast
    # legitimately declines via the kToastAlertLevel pref).
    (
        "chrome/browser/ui/toasts/toast_controller.cc",
        '#include "chrome/browser/ui/toasts/toast_controller.h"\n',
        '#include "chrome/browser/ui/toasts/toast_controller.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_toasts.h"\n',
        "tangent_toasts.h",
    ),
    (
        "chrome/browser/ui/toasts/toast_controller.cc",
        "bool ToastController::MaybeShowToast(ToastParams params) {\n",
        "bool ToastController::MaybeShowToast(ToastParams params) {\n"
        "  // Tangent: GPUI draws all window chrome; the native top container this\n"
        "  // toast would anchor to is hidden (zero-sized), so the bubble collapses\n"
        "  // to a sliver at the window origin. Suppress at the source.\n"
        "  if (tangent::ShouldSuppressNativeToasts(browser_window_interface_)) {\n"
        "    return false;\n"
        "  }\n",
        "ShouldSuppressNativeToasts",
    ),
    (
        "chrome/browser/ui/toasts/BUILD.gn",
        'source_set("impl") {\n'
        "  sources = [\n"
        '    "toast_controller.cc",\n',
        'source_set("impl") {\n'
        "  sources = [\n"
        '    "toast_controller.cc",\n'
        "\n"
        "    # Tangent: native-toast suppression predicate (GPUI owns the chrome).\n"
        '    "//tangent/browser/ui/tangent_toasts.cc",\n'
        '    "//tangent/browser/ui/tangent_toasts.h",\n',
        "tangent_toasts.cc",
    ),
    # Tangent: owned surfaces (docs/owned-surfaces.md). Every permission prompt
    # Chromium decides to show is drawn by Tangent: the one factory the
    # PermissionRequestManager uses returns TangentPermissionPrompt, which
    # publishes the request as a fact of its tab and never builds a view.
    (
        "chrome/browser/permissions/chrome_permissions_client.cc",
        '#include "chrome/browser/permissions/chrome_permissions_client.h"\n',
        '#include "chrome/browser/permissions/chrome_permissions_client.h"\n'
        "\n"
        '#include "tangent/browser/surfaces/tangent_permission_prompt.h"\n',
        "tangent_permission_prompt.h",
    ),
    (
        "chrome/browser/permissions/chrome_permissions_client.cc",
        "    permissions::PermissionPrompt::Delegate* delegate) {\n"
        "  return CreatePermissionPrompt(web_contents, delegate);\n"
        "}\n",
        "    permissions::PermissionPrompt::Delegate* delegate) {\n"
        "  // Tangent: no stock permission UI (bubble, chip, quiet icon, PEPC).\n"
        "  return tangent::surfaces::TangentPermissionPrompt::Create(web_contents,\n"
        "                                                           delegate);\n"
        "}\n",
        "TangentPermissionPrompt::Create",
    ),
    # The surface audit observes every shown Widget through the production
    # AnyWidgetObserver (the breadcrumb logger's mechanism), which is gated by
    # a passkey friend list.
    (
        "ui/views/widget/any_widget_observer.h",
        "namespace breadcrumbs {\n"
        "class ApplicationBreadcrumbsLogger;\n"
        "}\n",
        "namespace breadcrumbs {\n"
        "class ApplicationBreadcrumbsLogger;\n"
        "}\n"
        "\n"
        "namespace tangent::surfaces {\n"
        "class SurfaceAudit;\n"
        "}\n",
        "class SurfaceAudit;",
    ),
    (
        "ui/views/widget/any_widget_observer.h",
        "  friend class breadcrumbs::ApplicationBreadcrumbsLogger;\n",
        "  friend class breadcrumbs::ApplicationBreadcrumbsLogger;\n"
        "  // Tangent: the owned-surface audit (docs/owned-surfaces.md §4).\n"
        "  friend class tangent::surfaces::SurfaceAudit;\n",
        "friend class tangent::surfaces::SurfaceAudit;",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/workspace/tangent_workspace_service.h",\n',
        '      "//tangent/browser/workspace/tangent_workspace_service.h",\n'
        '      "//tangent/browser/surfaces/tangent_permission_prompt.cc",\n'
        '      "//tangent/browser/surfaces/tangent_permission_prompt.h",\n'
        '      "//tangent/browser/surfaces/tangent_surface.h",\n'
        '      "//tangent/browser/surfaces/tangent_surface_audit.cc",\n'
        '      "//tangent/browser/surfaces/tangent_surface_audit.h",\n'
        '      "//tangent/browser/surfaces/tangent_tab_surfaces.cc",\n'
        '      "//tangent/browser/surfaces/tangent_tab_surfaces.h",\n'
        '      "//tangent/browser/ui/views/tangent_surfaces_controller.cc",\n'
        '      "//tangent/browser/ui/views/tangent_surfaces_controller.h",\n',
        "tangent_tab_surfaces.cc",
    ),
    # Extension install / re-enable / permissions prompts become owned
    # surfaces. The stock dialog stays reachable as the adapter's fallback for
    # prompts with no tab or that need input the card does not collect.
    (
        "chrome/browser/ui/views/extensions/extension_install_dialog_view.cc",
        "ExtensionInstallPrompt::GetDefaultShowDialogCallback() {\n"
        "  return base::BindRepeating(&ShowExtensionInstallDialogImpl);\n"
        "}\n",
        "ExtensionInstallPrompt::GetDefaultShowDialogCallback() {\n"
        "  // Tangent: an owned surface; the stock dialog is only the fallback.\n"
        "  return base::BindRepeating(\n"
        "      &tangent::surfaces::ShowExtensionInstallPrompt,\n"
        "      base::BindRepeating(&ShowExtensionInstallDialogImpl));\n"
        "}\n",
        "tangent::surfaces::ShowExtensionInstallPrompt",
    ),
    (
        "chrome/browser/ui/views/extensions/extension_install_dialog_view.cc",
        '#include "chrome/browser/ui/views/extensions/extension_install_dialog_view.h"\n',
        '#include "chrome/browser/ui/views/extensions/extension_install_dialog_view.h"\n'
        "\n"
        '#include "tangent/browser/surfaces/tangent_extension_install_prompt.h"\n',
        "tangent_extension_install_prompt.h",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/surfaces/tangent_permission_prompt.h",\n',
        '      "//tangent/browser/surfaces/tangent_permission_prompt.h",\n'
        '      "//tangent/browser/surfaces/tangent_extension_install_prompt.cc",\n'
        '      "//tangent/browser/surfaces/tangent_extension_install_prompt.h",\n'
        '      "//tangent/browser/surfaces/tangent_surface.cc",\n',
        "tangent_extension_install_prompt.cc",
    ),
    # Tangent: device choosers (WebUSB, Web Bluetooth, WebHID, Web Serial)
    # are owned surfaces. The stock bubble
    # resolves its window through the hidden host and bails when the tab is
    # not that host's active tab, so it often never appeared; it stays
    # reachable only for Chrome App windows.
    (
        "chrome/browser/ui/views/permissions/chooser_bubble_ui.cc",
        "base::OnceClosure ShowDeviceChooserDialog(\n"
        "    content::RenderFrameHost* owner,\n"
        "    std::unique_ptr<permissions::ChooserController> controller) {\n"
        "  auto* contents = content::WebContents::FromRenderFrameHost(owner);\n",
        "static base::OnceClosure ShowStockDeviceChooserDialog(\n"
        "    content::RenderFrameHost* owner,\n"
        "    std::unique_ptr<permissions::ChooserController> controller);\n"
        "\n"
        "base::OnceClosure ShowDeviceChooserDialog(\n"
        "    content::RenderFrameHost* owner,\n"
        "    std::unique_ptr<permissions::ChooserController> controller) {\n"
        "  // Tangent: an owned surface; the stock bubble is only the fallback.\n"
        "  return tangent::surfaces::ShowDeviceChooser(\n"
        "      base::BindOnce(&ShowStockDeviceChooserDialog), owner,\n"
        "      std::move(controller));\n"
        "}\n"
        "\n"
        "static base::OnceClosure ShowStockDeviceChooserDialog(\n"
        "    content::RenderFrameHost* owner,\n"
        "    std::unique_ptr<permissions::ChooserController> controller) {\n"
        "  auto* contents = content::WebContents::FromRenderFrameHost(owner);\n",
        "tangent::surfaces::ShowDeviceChooser",
    ),
    (
        "chrome/browser/ui/views/permissions/chooser_bubble_ui.cc",
        '#include "base/functional/callback_helpers.h"\n',
        '#include "base/functional/callback_helpers.h"\n'
        '#include "tangent/browser/surfaces/tangent_device_chooser.h"\n',
        "tangent_device_chooser.h",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/surfaces/tangent_surface.cc",\n',
        '      "//tangent/browser/surfaces/tangent_surface.cc",\n'
        '      "//tangent/browser/surfaces/tangent_device_chooser.cc",\n'
        '      "//tangent/browser/surfaces/tangent_device_chooser.h",\n',
        "tangent_device_chooser.cc",
    ),
    (
        "chrome/test/BUILD.gn",
        '    "//tangent/browser/spaces:unit_tests",\n',
        '    "//tangent/browser/spaces:unit_tests",\n'
        '    "//tangent/browser/surfaces:unit_tests",\n',
        "//tangent/browser/surfaces:unit_tests",
    ),
    # Tangent: startup window policy (docs/tab-model.md: internal hosts are
    # never visible startup windows; startup opens exactly one visible window).
    # Chromium's StartupBrowserCreator restores a visible window PER entry in
    # Local State's profile.last_active_profiles; a stale entry
    # spawned a second visible window on
    # every launch. Filter the restore set to the primary profile only —
    # Chromium's own primary selection is kept, the OTHER profiles are
    # dropped. An empty filtered set falls into the existing plain-launch
    # branch, which opens the primary's single window (never the picker,
    # never a foreign profile's window).
    (
        "chrome/browser/ui/startup/startup_browser_creator.cc",
        '#include "chrome/browser/ui/startup/startup_browser_creator.h"\n',
        '#include "chrome/browser/ui/startup/startup_browser_creator.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_startup.h"\n',
        "tangent_startup.h",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator.cc",
        "  // `last_opened_profiles` will be empty in the following"
        " circumstances:\n",
        "  // Tangent: startup opens exactly one visible window — the primary\n"
        "  // profile's (docs/tab-model.md startup policy). Keep Chromium's\n"
        "  // own primary selection (`profile`), drop every OTHER profile from\n"
        "  // the restore set: a stale last_active_profiles entry must never\n"
        "  // spawn a second visible window. An empty filtered set falls through\n"
        "  // to the plain launch below, which opens the primary's single window.\n"
        "  const Profiles tangent_startup_profiles =\n"
        "      tangent::FilterStartupProfilesToPrimary(profile,\n"
        "                                              last_opened_profiles);\n"
        "\n"
        "  // `last_opened_profiles` will be empty in the following"
        " circumstances:\n",
        "FilterStartupProfilesToPrimary(profile,",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator.cc",
        "  if (last_opened_profiles.empty() || was_windows_notification_launch)"
        " {\n",
        "  if (tangent_startup_profiles.empty() ||"
        " was_windows_notification_launch) {\n",
        "tangent_startup_profiles.empty()",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator.cc",
        "  ProcessLastOpenedProfiles(command_line, cur_dir, process_startup,\n"
        "                            is_first_run, profile,"
        " last_opened_profiles);\n",
        "  ProcessLastOpenedProfiles(command_line, cur_dir, process_startup,\n"
        "                            is_first_run, profile,\n"
        "                            tangent_startup_profiles);\n",
        "tangent_startup_profiles);",
    ),
    (
        "chrome/browser/ui/startup/BUILD.gn",
        '      "startup_browser_creator.cc",\n',
        '      "startup_browser_creator.cc",\n'
        "\n"
        "      # Tangent: startup window policy (one visible window at launch).\n"
        '      "//tangent/browser/ui/tangent_startup.cc",\n'
        '      "//tangent/browser/ui/tangent_startup.h",\n',
        "tangent_startup.cc",
    ),
    (
        "chrome/browser/ui/views/frame/browser_frame_view_mac.mm",
        '#include "chrome/browser/ui/views/frame/browser_frame_view_mac.h"\n',
        '#include "chrome/browser/ui/views/frame/browser_frame_view_mac.h"\n'
        "\n"
        '#include "tangent/browser/ui/views/tangent_browser_view.h"\n'
        '#include "ui/views/view_utils.h"\n',
        "tangent_browser_view.h",
    ),
    (
        "chrome/browser/ui/views/frame/browser_frame_view_mac.mm",
        "void BrowserFrameViewMac::OnPaint(gfx::Canvas* canvas) {\n",
        "void BrowserFrameViewMac::OnPaint(gfx::Canvas* canvas) {\n"
        "  // Tangent: the GPUI frame renders behind the compositor; painting the\n"
        "  // native frame color here would occlude it.\n"
        "  if (views::IsViewClass<tangent::TangentBrowserView>(GetBrowserView())) {\n"
        "    return;\n"
        "  }\n",
        "IsViewClass<tangent::TangentBrowserView>",
    ),
    # Tangent: re-enable Manifest V2 extensions completely. Neutralize the MV2
    # deprecation subsystem at its single predicate, allow MV2 past the
    # manifest-version policy/feature gate, and suppress the deprecation nag.
    (
        "extensions/browser/mv2_deprecation_impact_checker.cc",
        "  // The extension is an MV2 (or lower) extension; we should warn the user\n"
        "  // about it.\n"
        "  return true;\n",
        "  // Tangent: MV2 is a fully supported manifest version, so no extension is\n"
        "  // ever \"affected\" by the (neutralized) MV2 deprecation. Returning false here\n"
        "  // is the single chokepoint that disables the entire deprecation subsystem:\n"
        "  // the startup auto-disable sweep, install/enable blocking, the\n"
        "  // chrome://extensions deprecation panel, the \"MV2 disabled\" dialog, and\n"
        "  // metrics all route through this method (directly or via\n"
        "  // ManifestV2ExperimentManager). MV2 extensions a prior build auto-disabled\n"
        "  // are re-enabled on the next startup sweep\n"
        "  // (ManifestV2ExperimentManager::MaybeReEnableExtension).\n"
        "  return false;\n",
        "Tangent: MV2 is a fully supported manifest version",
    ),
    (
        "chrome/browser/extensions/extension_management.cc",
        "    Manifest::Type manifest_type) {\n"
        "  bool enabled_by_default =\n"
        "      !base::FeatureList::IsEnabled(\n"
        "          extensions_features::kExtensionsManifestV3Only) ||\n"
        "      manifest_version >= 3;\n",
        "    Manifest::Type manifest_type) {\n"
        "  // Tangent: never gate an extension out on manifest version. MV1/MV2 are\n"
        "  // treated as fully supported regardless of the ExtensionManifestV2Availability\n"
        "  // enterprise policy or the ManifestV3Only feature flag.\n"
        "  if (manifest_version <= 2) {\n"
        "    return true;\n"
        "  }\n"
        "  bool enabled_by_default =\n"
        "      !base::FeatureList::IsEnabled(\n"
        "          extensions_features::kExtensionsManifestV3Only) ||\n"
        "      manifest_version >= 3;\n",
        "Tangent: never gate an extension out on manifest version",
    ),
    (
        "extensions/common/extension.cc",
        "    // Emit a warning for unpacked extensions on Manifest V2 warning that\n"
        "    // MV2 is deprecated.\n"
        "    if (type == Manifest::Type::kExtension && manifest_version == 2 &&\n"
        "        Manifest::IsUnpackedLocation(location) &&\n"
        "        !g_silence_deprecated_manifest_version_warnings) {\n"
        "      *warning = errors::kManifestV2IsDeprecatedWarning;\n"
        "    }\n",
        "    // Tangent: MV2 is fully supported; never surface the deprecated-manifest\n"
        "    // install warning (nag UI) for unpacked MV2 extensions.\n",
        "never surface the deprecated-manifest",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '    "browser_ui_prefs.cc",\n'
        '    "browser_ui_prefs.h",\n',
        '    "browser_ui_prefs.cc",\n'
        '    "browser_ui_prefs.h",\n'
        "\n"
        "    # Tangent: command-line switches (cross-platform).\n"
        '    "//tangent/browser/tangent_switches.cc",\n'
        '    "//tangent/browser/tangent_switches.h",\n',
        "tangent_switches.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "webui/settings/settings_utils_mac.mm",\n',
        '      "webui/settings/settings_utils_mac.mm",\n'
        "\n"
        "      # Tangent: GPUI browser chrome integration.\n"
        '      "//tangent/browser/ui/views/tangent_browser_view.cc",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view.h",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.cc",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.h",\n'
        '      "//tangent/browser/ui/views/tangent_devtools_dock_coordinator.cc",\n'
        '      "//tangent/browser/ui/views/tangent_devtools_dock_coordinator.h",\n'
        '      "//tangent/browser/ui/views/tangent_devtools_dock_presenter.h",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.h",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n'
        '      "//tangent/browser/spaces/space_registry.cc",\n'
        '      "//tangent/browser/spaces/space_registry.h",\n'
        '      "//tangent/browser/tabs/display_context.cc",\n'
        '      "//tangent/browser/tabs/display_context.h",\n'
        '      "//tangent/browser/tabs/tangent_infrastructure_tab.cc",\n'
        '      "//tangent/browser/tabs/tangent_infrastructure_tab.h",\n'
        '      "//tangent/browser/tabs/tangent_presenter_manager.cc",\n'
        '      "//tangent/browser/tabs/tangent_presenter_manager.h",\n'
        '      "//tangent/browser/tabs/tangent_tab_id.cc",\n'
        '      "//tangent/browser/tabs/tangent_tab_id.h",\n'
        '      "//tangent/browser/ui/tangent_commands.cc",\n'
        '      "//tangent/browser/ui/tangent_commands.h",\n'
        '      "//tangent/browser/ui/tangent_event_names.h",\n'
        '      "//tangent/browser/workspace/tangent_workspace_service.cc",\n'
        '      "//tangent/browser/workspace/tangent_workspace_service.h",\n',
        "tangent_browser_view.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '    include_dirs = [ "$target_gen_dir" ]\n',
        '    include_dirs = [\n'
        '      "$target_gen_dir",\n'
        '      get_path_info("//", "abspath") + "/../../tangent-ui/include",\n'
        '    ]\n',
        "tangent-ui/include",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n',
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n'
        '      "//tangent/browser/ui/views/tangent_content_frame_capturer.cc",\n'
        '      "//tangent/browser/ui/views/tangent_content_frame_capturer.h",\n'
        '      "//tangent/browser/ui/views/tangent_content_transplant.h",\n'
        '      "//tangent/browser/ui/views/tangent_content_transplant.mm",\n'
        '      "//tangent/browser/ui/views/tangent_devtools_dock_presenter.mm",\n'
        '      "//tangent/browser/reading_list/reading_list_bridge.cc",\n'
        '      "//tangent/browser/reading_list/reading_list_bridge.h",\n'
        "",
        "tangent_content_frame_capturer.cc",
    ),
    # Dock coordinator/presenter arrived after the main source tuple. Separate
    # markers update an already-wired checkout; a fresh checkout skips these
    # because the main tuple above already contains the files.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.h",\n',
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.h",\n'
        '      "//tangent/browser/ui/views/tangent_devtools_dock_coordinator.cc",\n'
        '      "//tangent/browser/ui/views/tangent_devtools_dock_coordinator.h",\n'
        '      "//tangent/browser/ui/views/tangent_devtools_dock_presenter.h",\n',
        "tangent_devtools_dock_coordinator.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_content_transplant.mm",\n',
        '      "//tangent/browser/ui/views/tangent_content_transplant.mm",\n'
        '      "//tangent/browser/ui/views/tangent_devtools_dock_presenter.mm",\n',
        "tangent_devtools_dock_presenter.mm",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.h",\n',
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.h",\n'
        '      "//tangent/browser/ui/views/tangent_downloads_controller.cc",\n'
        '      "//tangent/browser/ui/views/tangent_downloads_controller.h",\n'
        '      "//tangent/browser/ui/views/tangent_history_controller.cc",\n'
        '      "//tangent/browser/ui/views/tangent_history_controller.h",\n'
        '      "//tangent/browser/ui/views/'
        'tangent_palette_autocomplete_controller.cc",\n'
        '      "//tangent/browser/ui/views/'
        'tangent_palette_autocomplete_controller.h",\n',
        "tangent_downloads_controller.cc",
    ),
    # Separate edit (own marker) so trees wired before the favicon controller
    # existed pick it up idempotently.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_history_controller.h",\n',
        '      "//tangent/browser/ui/views/tangent_history_controller.h",\n'
        '      "//tangent/browser/ui/views/tangent_favicon_controller.cc",\n'
        '      "//tangent/browser/ui/views/tangent_favicon_controller.h",\n',
        "tangent_favicon_controller.cc",
    ),
    # Native Peek scrim layer (sandwich compositing). Own marker so
    # already-wired trees pick it up idempotently.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/'
        'tangent_palette_autocomplete_controller.h",\n',
        '      "//tangent/browser/ui/views/'
        'tangent_palette_autocomplete_controller.h",\n'
        '      "//tangent/browser/ui/views/tangent_peek_scrim_view.cc",\n'
        '      "//tangent/browser/ui/views/tangent_peek_scrim_view.h",\n',
        "tangent_peek_scrim_view.cc",
    ),
    # Transform-free NativeViewHost. Own marker so already-wired
    # trees pick it up idempotently.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_peek_scrim_view.h",\n',
        '      "//tangent/browser/ui/views/tangent_peek_scrim_view.h",\n'
        '      "//tangent/browser/ui/views/tangent_native_view_host.cc",\n'
        '      "//tangent/browser/ui/views/tangent_native_view_host.h",\n',
        "tangent_native_view_host.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_native_view_host.h",\n',
        '      "//tangent/browser/ui/views/tangent_native_view_host.h",\n'
        '      "//tangent/browser/ui/views/tangent_peek_layer_view.h",\n'
        '      "//tangent/browser/ui/views/tangent_peek_layer_view.mm",\n',
        "tangent_peek_layer_view.mm",
    ),
    # Tangent: bound the macOS device-permission refresh rate. Upstream defers
    # the OS permission query (tccd/pasteboard XPC, measured 15-17 ms on the
    # UI thread) off the navigation hot path, but the deferred task still
    # blocks the UI thread on EVERY navigation, per permission context. The
    # value is already cached in last_has_device_permission_result_; a refresh
    # more than once per 10 s per context only re-buys the same answer. OS
    # permission toggles are observed at most 10 s late, which only delays the
    # wildcard observer notification, never a prompt decision.
    (
        "components/permissions/permission_context_base.h",
        "  mutable std::optional<bool> last_has_device_permission_result_ ="
        " std::nullopt;\n",
        "  mutable std::optional<bool> last_has_device_permission_result_ ="
        " std::nullopt;\n"
        "  // Tangent: when the cached result above was last refreshed from"
        " the OS.\n"
        "  mutable base::TimeTicks last_device_permission_refresh_;\n",
        "last_device_permission_refresh_",
    ),
    (
        "components/permissions/permission_context_base.cc",
        "void PermissionContextBase::MaybeUpdateCachedHasDevicePermission(\n"
        "    content::WebContents* web_contents) {\n",
        "void PermissionContextBase::MaybeUpdateCachedHasDevicePermission(\n"
        "    content::WebContents* web_contents) {\n"
        "  // Tangent: the OS query below is a synchronous XPC (15-17 ms on"
        " the UI\n"
        "  // thread, macOS 27) and this refresh runs per navigation per"
        " context.\n"
        "  // The cached value is authoritative between refreshes; bound the"
        " rate.\n"
        "  const base::TimeTicks refresh_now = base::TimeTicks::Now();\n"
        "  if (last_has_device_permission_result_.has_value() &&\n"
        "      !has_device_permission_for_test_.has_value() &&\n"
        "      refresh_now - last_device_permission_refresh_ <"
        " base::Seconds(10)) {\n"
        "    return;\n"
        "  }\n"
        "  last_device_permission_refresh_ = refresh_now;\n",
        "last_device_permission_refresh_ = refresh_now;",
    ),
    # Slow UI-thread task receipts (TANGENT_FRAME_STATS), the attribution half
    # of GPUI's dropped-tick receipts. Own marker for idempotence.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/tangent_event_names.h",\n',
        '      "//tangent/browser/ui/tangent_event_names.h",\n'
        '      "//tangent/browser/ui/tangent_ui_thread_watch.cc",\n'
        '      "//tangent/browser/ui/tangent_ui_thread_watch.h",\n',
        "tangent_ui_thread_watch.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/'
        'tangent_palette_autocomplete_controller.h",\n',
        '      "//tangent/browser/ui/views/'
        'tangent_palette_autocomplete_controller.h",\n'
        '      "//tangent/browser/test/tangent_invariants.cc",\n'
        '      "//tangent/browser/test/tangent_invariants.h",\n',
        "tangent/browser/test/tangent_invariants.cc",
    ),
    # Stable tab identity + physical display context arrived after the main
    # Tangent source-list edit; keep a separate marker so already-wired trees
    # receive them idempotently.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/spaces/space_tab_registry.h",\n',
        '      "//tangent/browser/spaces/space_tab_registry.h",\n'
        '      "//tangent/browser/tabs/display_context.cc",\n'
        '      "//tangent/browser/tabs/display_context.h",\n'
        '      "//tangent/browser/tabs/tangent_presenter_manager.cc",\n'
        '      "//tangent/browser/tabs/tangent_presenter_manager.h",\n'
        '      "//tangent/browser/tabs/tangent_tab_id.cc",\n'
        '      "//tangent/browser/tabs/tangent_tab_id.h",\n',
        "tangent/browser/tabs/display_context.cc",
    ),
    # Profile-scoped SavedTabGroup ownership seam. Keep separate so existing
    # wired checkouts receive it without replaying the main Tangent source list.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/tabs/tangent_infrastructure_tab.h",\n',
        '      "//tangent/browser/tabs/tangent_infrastructure_tab.h",\n'
        '      "//tangent/browser/saved_tabs/tangent_saved_tab_bridge.cc",\n'
        '      "//tangent/browser/saved_tabs/tangent_saved_tab_bridge.h",\n',
        "tangent_saved_tab_bridge.cc",
    ),
    # Presenter ownership is a later layer over DisplayContext. Keep its own
    # marker so an already-wired Chromium checkout receives the new manager.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/tabs/display_context.h",\n',
        '      "//tangent/browser/tabs/display_context.h",\n'
        '      "//tangent/browser/tabs/tangent_presenter_manager.cc",\n'
        '      "//tangent/browser/tabs/tangent_presenter_manager.h",\n',
        "tangent/browser/tabs/tangent_presenter_manager.cc",
    ),
    # Peek's physical hosts live in TangentPresenterManager (one registry for
    # every internal Browser role), so only the navigation gateway is new here.
    # peek_trigger.cc is deliberately ABSENT: it is compiled once, in
    # //tangent/browser/workspace:workspace_core, which this target already
    # deps on. Listing it in both source sets links two copies of
    # tangent::ClassifyPeekTrigger into chrome and fails with duplicate symbols.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/tabs/tangent_presenter_manager.h",\n',
        '      "//tangent/browser/tabs/tangent_presenter_manager.h",\n'
        '      "//tangent/browser/tabs/peek_navigation.cc",\n'
        '      "//tangent/browser/tabs/peek_navigation.h",\n'
        '      "//tangent/browser/tabs/peek_trigger.h",\n',
        "tangent/browser/tabs/peek_navigation.cc",
    ),
    # The extension logical-topology projection is compiled into the UI layer
    # that owns its presentation call sites.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/tabs/tangent_tab_id.h",\n',
        '      "//tangent/browser/tabs/tangent_tab_id.h",\n'
        '      "//tangent/browser/extensions/extension_api_adapter.cc",\n'
        '      "//tangent/browser/extensions/extension_api_adapter.h",\n'
        '      "//tangent/browser/extensions/extension_topology.cc",\n'
        '      "//tangent/browser/extensions/extension_topology.h",\n',
        "tangent/browser/extensions/extension_api_adapter.cc",
    ),
    # SessionService cutover: the window-tag controller is the write side of
    # the space-host session identity.
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/spaces/space_registry.cc",\n',
        '      "//tangent/browser/session/tangent_window_tag_controller.cc",\n'
        '      "//tangent/browser/session/tangent_window_tag_controller.h",\n'
        '      "//tangent/browser/spaces/space_registry.cc",\n',
        "tangent/browser/session/tangent_window_tag_controller.cc",
    ),
    # Space-scoped closed-tab reopen: entries are tagged with the owning
    # space at close-record time; IDC_RESTORE_TAB picks per-space, not
    # globally (TabRestoreService recency spans every host of a profile).
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/session/tangent_window_tag_controller.cc",\n',
        '      "//tangent/browser/session/tangent_tab_restore_scope.cc",\n'
        '      "//tangent/browser/session/tangent_tab_restore_scope.h",\n'
        '      "//tangent/browser/session/tangent_window_tag_controller.cc",\n',
        "tangent/browser/session/tangent_tab_restore_scope.cc",
    ),
    (
        "chrome/browser/ui/browser_live_tab_context.cc",
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n',
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n'
        '#include "tangent/browser/session/tangent_tab_restore_scope.h"\n',
        "tangent/browser/session/tangent_tab_restore_scope.h",
    ),
    (
        "chrome/browser/ui/browser_live_tab_context.cc",
        "  tangent::TangentTabId::PopulateExtraData(\n"
        "      tab_strip_model_->GetWebContentsAt(index), &extra_data);\n",
        "  tangent::TangentTabId::PopulateExtraData(\n"
        "      tab_strip_model_->GetWebContentsAt(index), &extra_data);\n"
        "  tangent::PopulateClosedTabSpace(\n"
        "      tab_strip_model_->GetWebContentsAt(index), &extra_data);\n",
        "tangent::PopulateClosedTabSpace",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '    ":url_identity",\n',
        '    ":url_identity",\n'
        '    "//tangent/browser/ui/views:gpui_boundary",\n'
        '    "//tangent/browser/workspace:workspace_core",\n',
        "tangent/browser/ui/views:gpui_boundary",
    ),
    # Tangent: tagged pool identity (headless home window-id registry). A tiny
    # dependency-free id set the anchored extension-API gates below can query
    # without touching any Tangent view header. Compiled once here; the
    # extensions/ call sites link against it within the same binary.
    (
        "chrome/browser/ui/BUILD.gn",
        '    "//tangent/browser/tangent_switches.cc",\n'
        '    "//tangent/browser/tangent_switches.h",\n',
        '    "//tangent/browser/tangent_switches.cc",\n'
        '    "//tangent/browser/tangent_switches.h",\n'
        '    "//tangent/browser/tangent_headless_registry.cc",\n'
        '    "//tangent/browser/tangent_headless_registry.h",\n',
        "tangent_headless_registry.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '    "//tangent/browser/tangent_headless_registry.h",\n',
        '    "//tangent/browser/tangent_headless_registry.h",\n'
        '    "//tangent/browser/tangent_profile_domain.h",\n',
        "tangent/browser/tangent_profile_domain.h",
    ),
    # Tangent extension-model Stage 0: keep the
    # hidden per-profile home browsers OUT of the extension API's world.
    # Gate 1/3 — the single window-visibility gate. Covers all five
    # IsVisibleToTabsAPIForExtension call sites (windows.getAll/get,
    # tabs.query, windows events, tabGroups).
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        '#include "chrome/browser/extensions/browser_extension_window_controller.h"\n',
        '#include "chrome/browser/extensions/browser_extension_window_controller.h"\n'
        "\n"
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent_headless_registry.h",
    ),
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        '#include "tangent/browser/tangent_headless_registry.h"\n'
        '#include "tangent/browser/extensions/extension_api_adapter.h"\n',
        "tangent/browser/extensions/extension_api_adapter.h",
    ),
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        "int BrowserExtensionWindowController::GetWindowId() const {\n"
        "  return static_cast<int>(session_id_.id());\n"
        "}\n",
        "int BrowserExtensionWindowController::GetWindowId() const {\n"
        "  const int logical_id = tangent::TangentExtensionApi::LogicalWindowId(\n"
        "      const_cast<BrowserExtensionWindowController*>(this));\n"
        "  if (logical_id >= 0) {\n"
        "    return logical_id;\n"
        "  }\n"
        "  return static_cast<int>(session_id_.id());\n"
        "}\n",
        "const int logical_id = tangent::TangentExtensionApi::LogicalWindowId",
    ),
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        "    mojom::ContextType context) const {\n"
        "  base::DictValue dict;\n",
        "    mojom::ContextType context) const {\n"
        "  const int logical_id = tangent::TangentExtensionApi::LogicalWindowId(\n"
        "      const_cast<BrowserExtensionWindowController*>(this));\n"
        "  if (logical_id >= 0) {\n"
        "    return tangent::TangentExtensionApi::CreateWindowValue(\n"
        "        logical_id, extension, populate_tab_behavior, context);\n"
        "  }\n"
        "  base::DictValue dict;\n",
        "TangentExtensionApi::CreateWindowValue",
    ),
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        "base::ListValue BrowserExtensionWindowController::CreateTabList(\n"
        "    const Extension* extension,\n"
        "    mojom::ContextType context) const {\n"
        "  base::ListValue tab_list;\n",
        "base::ListValue BrowserExtensionWindowController::CreateTabList(\n"
        "    const Extension* extension,\n"
        "    mojom::ContextType context) const {\n"
        "  const int logical_id = tangent::TangentExtensionApi::LogicalWindowId(\n"
        "      const_cast<BrowserExtensionWindowController*>(this));\n"
        "  if (logical_id >= 0) {\n"
        "    return tangent::TangentExtensionApi::CreateTabList(logical_id, extension,\n"
        "                                                       context);\n"
        "  }\n"
        "  base::ListValue tab_list;\n",
        "TangentExtensionApi::CreateTabList",
    ),
    (
        "chrome/browser/extensions/browser_extension_window_controller.h",
        "  const api::tabs::WindowType window_type_;\n",
        "  const api::tabs::WindowType window_type_;\n"
        "\n"
        "  // Raw presenter/parking controllers are implementation details.\n"
        "  // They never enter WindowControllerList; Tangent registers one\n"
        "  // logical controller per (viewport, profile) instead.\n"
        "  bool registered_ = false;\n",
        "bool registered_ = false",
    ),
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        "      scoped_data_holder_(browser->GetUnownedUserDataHost(), *this) {\n"
        "  WindowControllerList::GetInstance()->AddExtensionWindow(this);\n"
        "}\n"
        "\n"
        "BrowserExtensionWindowController::~BrowserExtensionWindowController() {\n"
        "  WindowControllerList::GetInstance()->RemoveExtensionWindow(this);\n"
        "}\n",
        "      scoped_data_holder_(browser->GetUnownedUserDataHost(), *this) {\n"
        "  // Tangent-owned logical Browsers have a raw controller for Chrome\n"
        "  // internals, but it is never part of the extension-visible world.\n"
        "  registered_ = !tangent::IsTangentLogicalBrowser(browser);\n"
        "  if (registered_) {\n"
        "    WindowControllerList::GetInstance()->AddExtensionWindow(this);\n"
        "  }\n"
        "}\n"
        "\n"
        "BrowserExtensionWindowController::~BrowserExtensionWindowController() {\n"
        "  if (registered_) {\n"
        "    WindowControllerList::GetInstance()->RemoveExtensionWindow(this);\n"
        "  }\n"
        "}\n",
        "registered_ = !tangent::IsTangentLogicalBrowser(browser)",
    ),
    # Raw physical strip mutations inside internal host Browsers are not
    # extension lifecycle. ExtensionTopology emits logical events after its
    # transaction commits, so re-entrant queries see the new logical state.
    (
        "chrome/browser/extensions/api/tabs/tabs_event_router.cc",
        '#include "chrome/browser/extensions/api/tabs/tabs_event_router.h"\n',
        '#include "chrome/browser/extensions/api/tabs/tabs_event_router.h"\n'
        "\n"
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/tangent_headless_registry.h",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_event_router.cc",
        "bool TabsEventRouter::ShouldTrackBrowser(BrowserWindowInterface& browser) {\n"
        "  return profile_->IsSameOrParent(browser.GetProfile()) &&\n",
        "bool TabsEventRouter::ShouldTrackBrowser(BrowserWindowInterface& browser) {\n"
        "  if (tangent::IsTangentLogicalBrowser(&browser)) {\n"
        "    return false;\n"
        "  }\n"
        "  return profile_->IsSameOrParent(browser.GetProfile()) &&\n",
        "tangent::IsTangentLogicalBrowser(&browser)",
    ),
    # Gate 2/3 — the UNGATED background-page current-window fallback: never
    # resolve it to a hidden home browser.
    (
        "chrome/browser/extensions/chrome_extension_function_details.cc",
        '#include "chrome/browser/extensions/chrome_extension_function_details.h"\n',
        '#include "chrome/browser/extensions/chrome_extension_function_details.h"\n'
        "\n"
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent_headless_registry.h",
    ),
    (
        "chrome/browser/extensions/chrome_extension_function_details.cc",
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        '#include "tangent/browser/tangent_headless_registry.h"\n'
        '#include "tangent/browser/extensions/extension_api_adapter.h"\n',
        "tangent/browser/extensions/extension_api_adapter.h",
    ),
    (
        "chrome/browser/extensions/chrome_extension_function_details.cc",
        "WindowController* ChromeExtensionFunctionDetails::GetCurrentWindowController()\n"
        "    const {\n",
        "WindowController* ChromeExtensionFunctionDetails::GetCurrentWindowController()\n"
        "    const {\n"
        "  Profile* profile = Profile::FromBrowserContext(function_->browser_context());\n"
        "  if (tangent::TangentExtensionApi::CurrentLogicalWindowId(\n"
        "          profile, function_->include_incognito_information()) >= 0) {\n"
        "    return tangent::TangentExtensionApi::ResolveCurrentWindow(\n"
        "        profile, function_->include_incognito_information());\n"
        "  }\n\n",
        "TangentExtensionApi::ResolveCurrentWindow",
    ),
    (
        "chrome/browser/extensions/chrome_extension_function_details.cc",
        "  Profile* profile = Profile::FromBrowserContext(function_->browser_context());\n\n"
        "  WindowController* window_controller = nullptr;\n",
        "  // Tangent current-window profile was resolved at method entry.\n"
        "  WindowController* window_controller = nullptr;\n",
        "Tangent current-window profile was resolved",
    ),
    (
        "chrome/browser/extensions/chrome_extension_function_details.cc",
        "      [&](BrowserWindowInterface* browser) {\n"
        "        if (browser->GetProfile() == profile ||\n",
        "      [&](BrowserWindowInterface* browser) {\n"
        "        // Tangent: never resolve the current-window fallback to an\n"
        "        // internal physical host.\n"
        "        if (tangent::IsInternalBrowser(browser)) {\n"
        "          return true;  // Continue iterating.\n"
        "        }\n"
        "        if (browser->GetProfile() == profile ||\n",
        "tangent::IsInternalBrowser(browser)",
    ),
    # The dispatcher path runs before the fallback above. Extension popups
    # hosted by an internal Browser otherwise return its raw controller and
    # `tabs.create()` injects directly into parking/presenter storage.
    (
        "chrome/browser/extensions/chrome_extension_function_details.cc",
        "      // Only return the found controller if it's not about to be deleted,\n"
        "      // otherwise fall through to finding another one.\n"
        "      if (!window_controller->GetBrowserWindowInterface()\n"
        "               ->IsDeleteScheduled()) {\n"
        "        return window_controller;\n"
        "      }\n",
        "      // Tangent: a popup document may be owned by an internal\n"
        "      // physical host. Never make that raw controller\n"
        "      // the extension's current logical window.\n"
        "      BrowserWindowInterface* associated_browser =\n"
        "          window_controller->GetBrowserWindowInterface();\n"
        "      if (associated_browser &&\n"
        "          !tangent::IsInternalBrowser(associated_browser) &&\n"
        "          !associated_browser->IsDeleteScheduled()) {\n"
        "        return window_controller;\n"
        "      }\n",
        "a popup document may be owned by an internal",
    ),
    # Extension keyboard commands resolve the displayed logical tab rather
    # than whichever physical presenter/parking strip owns the registry.
    (
        "chrome/browser/extensions/extension_keybinding_registry.cc",
        '#include "extensions/common/mojom/context_type.mojom.h"\n',
        '#include "extensions/common/mojom/context_type.mojom.h"\n'
        '#include "tangent/browser/tabs/display_context.h"\n',
        "tangent/browser/tabs/display_context.h",
    ),
    (
        "chrome/browser/extensions/extension_keybinding_registry.cc",
        "  base::Value tab_value;\n"
        "  if (tab_list_interface_) {\n"
        "    auto* active_tab = tab_list_interface_->GetActiveTab();\n"
        "    content::WebContents* web_contents =\n"
        "        active_tab ? active_tab->GetContents() : nullptr;\n",
        "  base::Value tab_value;\n"
        "  content::WebContents* web_contents = nullptr;\n"
        "  bool has_tangent_context = false;\n"
        "  Profile* profile = Profile::FromBrowserContext(browser_context_);\n"
        "  for (const tangent::DisplayContext& context :\n"
        "       tangent::DisplayContextRegistry::GetInstance()->All()) {\n"
        "    if (context.profile_key !=\n"
        "        profile->GetBaseName().AsUTF8Unsafe()) {\n"
        "      continue;\n"
        "    }\n"
        "    has_tangent_context = true;\n"
        "    if (context.focused && context.contents &&\n"
        "        tangent::DisplayContextRegistry::GetInstance()->IsCommitted(\n"
        "            context)) {\n"
        "      web_contents = context.contents;\n"
        "      break;\n"
        "    }\n"
        "    if (!web_contents && context.contents &&\n"
        "        tangent::DisplayContextRegistry::GetInstance()->IsCommitted(\n"
        "            context)) {\n"
        "      web_contents = context.contents;\n"
        "    }\n"
        "  }\n"
        "  if (!web_contents && !has_tangent_context && tab_list_interface_) {\n"
        "    auto* active_tab = tab_list_interface_->GetActiveTab();\n"
        "    content::WebContents* fallback_contents =\n"
        "        active_tab ? active_tab->GetContents() : nullptr;\n"
        "    if (fallback_contents &&\n"
        "        Profile::FromBrowserContext(fallback_contents->GetBrowserContext()) ==\n"
        "            profile) {\n"
        "      web_contents = fallback_contents;\n"
        "    }\n"
        "  }\n"
        "  if (tab_list_interface_) {\n",
        "has_tangent_context",
    ),
    (
        "chrome/browser/extensions/extension_keybinding_registry.cc",
        "    if (web_contents) {\n"
        "      // The action APIs (browserAction, pageAction, action) are only available\n"
        "      // to privileged extension contexts. As such, we deterministically know\n"
        "      // that the right context type here is privileged.\n"
        "      constexpr mojom::ContextType context_type =\n"
        "          mojom::ContextType::kPrivilegedExtension;\n"
        "      ExtensionTabUtil::ScrubTabBehavior scrub_tab_behavior =\n"
        "          ExtensionTabUtil::GetScrubTabBehavior(extension, context_type,\n"
        "                                                web_contents);\n"
        "      tab_value = base::Value(ExtensionTabUtil::CreateTabObject(\n"
        "                                  web_contents, scrub_tab_behavior, extension)\n"
        "                                  .ToValue());\n"
        "    }\n"
        "  }\n\n"
        "  args.Append(std::move(tab_value));\n",
        "  }\n\n"
        "  if (web_contents) {\n"
        "    // The action APIs (browserAction, pageAction, action) are only available\n"
        "    // to privileged extension contexts. As such, we deterministically know\n"
        "    // that the right context type here is privileged.\n"
        "    constexpr mojom::ContextType context_type =\n"
        "        mojom::ContextType::kPrivilegedExtension;\n"
        "    ExtensionTabUtil::ScrubTabBehavior scrub_tab_behavior =\n"
        "        ExtensionTabUtil::GetScrubTabBehavior(extension, context_type,\n"
        "                                              web_contents);\n"
        "    tab_value = base::Value(ExtensionTabUtil::CreateTabObject(\n"
        "                                web_contents, scrub_tab_behavior, extension)\n"
        "                                .ToValue());\n"
        "  }\n\n"
        "  args.Append(std::move(tab_value));\n",
        "\n  }\n\n  if (web_contents) {\n"
        "    // The action APIs",
    ),
    # A Tangent viewport is a stable physical window whose displayed profile
    # and logical tab collection can change. Rebuild Chromium's extension
    # accelerator registry at that display-context seam.
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "class PinnedToolbarActions;\n",
        "class PinnedToolbarActions;\nclass Profile;\n",
        "class Profile;",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "class TabListBridge;\n",
        "class TabListBridge;\nclass TabListInterface;\n",
        "class TabListInterface;",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "namespace ui {\nclass AcceleratorProvider;\n}  // namespace ui\n",
        "namespace ui {\nclass AcceleratorProvider;\n}  // namespace ui\n\n"
        "namespace views {\nclass FocusManager;\n}  // namespace views\n",
        "class FocusManager;",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "  ExtensionKeybindingRegistryViews* extension_keybinding_registry() {\n"
        "    return extension_keybinding_registry_.get();\n"
        "  }\n",
        "  ExtensionKeybindingRegistryViews* extension_keybinding_registry() {\n"
        "    return extension_keybinding_registry_.get();\n"
        "  }\n\n"
        "  // Rebinds extension-command accelerators to the displayed profile. The tab\n"
        "  // list is only a fallback when no Tangent DisplayContext is published and\n"
        "  // must outlive the registry. Tangent therefore passes the stable viewport\n"
        "  // Browser's tab list here, never a transient presenter Browser's. Resetting\n"
        "  // unregisters the previous profile's accelerators before installing the\n"
        "  // displayed profile's commands on this FocusManager.\n"
        "  void RebindExtensionKeybindingRegistry(Profile* profile,\n"
        "                                         TabListInterface* tab_list);\n",
        "void RebindExtensionKeybindingRegistry(Profile* profile",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "  std::unique_ptr<ExtensionKeybindingRegistryViews>\n"
        "      extension_keybinding_registry_;\n",
        "  std::unique_ptr<ExtensionKeybindingRegistryViews>\n"
        "      extension_keybinding_registry_;\n"
        "  raw_ptr<views::FocusManager> extension_keybinding_focus_manager_ = nullptr;\n",
        "extension_keybinding_focus_manager_ = nullptr",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "  // Focus manager can be null in tests.\n"
        "  if (focus_manager) {\n"
        "    extension_keybinding_registry_ =\n"
        "        std::make_unique<ExtensionKeybindingRegistryViews>(\n"
        "            profile, TabListInterface::From(browser),\n"
        "            extensions::ExtensionKeybindingRegistry::ALL_EXTENSIONS,\n"
        "            focus_manager);\n"
        "  }\n",
        "  extension_keybinding_focus_manager_ = focus_manager;\n"
        "  RebindExtensionKeybindingRegistry(profile, TabListInterface::From(browser));\n",
        "RebindExtensionKeybindingRegistry(profile, TabListInterface::From(browser))",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "  accelerator_provider_ = nullptr;\n"
        "  extension_keybinding_registry_.reset();\n",
        "  accelerator_provider_ = nullptr;\n"
        "  extension_keybinding_registry_.reset();\n"
        "  extension_keybinding_focus_manager_ = nullptr;\n",
        "  extension_keybinding_focus_manager_ = nullptr;",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "SidePanelUI* BrowserWindowFeatures::side_panel_ui() {\n",
        "void BrowserWindowFeatures::RebindExtensionKeybindingRegistry(\n"
        "    Profile* profile,\n"
        "    TabListInterface* tab_list) {\n"
        "  extension_keybinding_registry_.reset();\n"
        "  if (!profile || !tab_list || !extension_keybinding_focus_manager_) {\n"
        "    return;\n"
        "  }\n"
        "  extension_keybinding_registry_ =\n"
        "      std::make_unique<ExtensionKeybindingRegistryViews>(\n"
        "          profile, tab_list,\n"
        "          extensions::ExtensionKeybindingRegistry::ALL_EXTENSIONS,\n"
        "          extension_keybinding_focus_manager_);\n"
        "}\n\n"
        "SidePanelUI* BrowserWindowFeatures::side_panel_ui() {\n",
        "void BrowserWindowFeatures::RebindExtensionKeybindingRegistry(\n",
    ),
    # A registry is intentionally absent while a foreign profile loads. Route
    # BrowserView activation through an optional-aware feature method instead
    # of dereferencing the nullable registry, and synchronize a newly rebound
    # registry immediately when the viewport is already active.
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "  void RebindExtensionKeybindingRegistry(Profile* profile,\n"
        "                                         TabListInterface* tab_list);\n",
        "  void RebindExtensionKeybindingRegistry(Profile* profile,\n"
        "                                         TabListInterface* tab_list);\n\n"
        "  // Forwards physical-window activation when a registry is currently bound.\n"
        "  // The registry is intentionally absent while a Tangent viewport waits for\n"
        "  // its displayed profile to load.\n"
        "  void OnExtensionKeybindingRegistryHostActivationChanged(bool active);\n",
        "void OnExtensionKeybindingRegistryHostActivationChanged(bool active)",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "          extensions::ExtensionKeybindingRegistry::ALL_EXTENSIONS,\n"
        "          extension_keybinding_focus_manager_);\n"
        "}\n\n"
        "SidePanelUI* BrowserWindowFeatures::side_panel_ui() {\n",
        "          extensions::ExtensionKeybindingRegistry::ALL_EXTENSIONS,\n"
        "          extension_keybinding_focus_manager_);\n"
        "  OnExtensionKeybindingRegistryHostActivationChanged(browser_->IsActive());\n"
        "}\n\n"
        "void BrowserWindowFeatures::\n"
        "    OnExtensionKeybindingRegistryHostActivationChanged(bool active) {\n"
        "  if (extension_keybinding_registry_) {\n"
        "    extension_keybinding_registry_->OnHostActivationChanged(active);\n"
        "  }\n"
        "}\n\n"
        "SidePanelUI* BrowserWindowFeatures::side_panel_ui() {\n",
        "extension_keybinding_registry_->OnHostActivationChanged(active);",
    ),
    (
        "chrome/browser/ui/views/frame/browser_view.cc",
        "  browser_->GetFeatures()\n"
        "      .extension_keybinding_registry()\n"
        "      ->OnHostActivationChanged(active);\n",
        "  browser_->GetFeatures().OnExtensionKeybindingRegistryHostActivationChanged(\n"
        "      active);\n",
        "OnExtensionKeybindingRegistryHostActivationChanged(\n      active)",
    ),
    # Tangent SessionService cutover, write side: BrowserWindowFeatures owns
    # one TangentWindowTagController per kSpace host (the vertical-tab-strip
    # state-controller ownership pattern). It stamps the host's role + SpaceId
    # into the session window's extra data once the SessionService tracks the
    # window; session_restore.cc reads the tags back.
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "namespace views {\nclass FocusManager;\n}  // namespace views\n",
        "namespace views {\nclass FocusManager;\n}  // namespace views\n\n"
        "namespace tangent {\nclass TangentWindowTagController;\n"
        "}  // namespace tangent\n",
        "class TangentWindowTagController;",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "  std::unique_ptr<ExtensionKeybindingRegistryViews>\n"
        "      extension_keybinding_registry_;\n"
        "  raw_ptr<views::FocusManager> extension_keybinding_focus_manager_ = nullptr;\n",
        "  std::unique_ptr<ExtensionKeybindingRegistryViews>\n"
        "      extension_keybinding_registry_;\n"
        "  raw_ptr<views::FocusManager> extension_keybinding_focus_manager_ = nullptr;\n"
        "\n"
        "  // Tangent: session window tagging for kSpace hosts (null otherwise).\n"
        "  std::unique_ptr<tangent::TangentWindowTagController>\n"
        "      tangent_window_tag_controller_;\n",
        "tangent_window_tag_controller_;",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        '#include "chrome/browser/ui/tabs/vertical_tab_strip_state_controller.h"\n',
        '#include "chrome/browser/ui/tabs/vertical_tab_strip_state_controller.h"\n'
        '#include "tangent/browser/session/tangent_window_tag_controller.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/session/tangent_window_tag_controller.h",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "    if (projects_panel::IsProjectsPanelVisibleForProfile(profile)) {\n",
        "    // Tangent: space hosts stamp their session-window identity (write\n"
        "    // side of the SessionService cutover; session_restore.cc reads it\n"
        "    // back into CreateParams).\n"
        "    if (tangent::GetInternalBrowserRole(browser->GetSessionID().id()) ==\n"
        "        tangent::InternalBrowserRole::kSpace) {\n"
        "      tangent_window_tag_controller_ =\n"
        "          std::make_unique<tangent::TangentWindowTagController>(\n"
        "              browser, SessionServiceFactory::GetForProfile(profile));\n"
        "    }\n"
        "\n"
        "    if (projects_panel::IsProjectsPanelVisibleForProfile(profile)) {\n",
        "tangent_window_tag_controller_ =",
    ),
    # Tangent extension-model Stage 1: all extension-visible identity and
    # lookup flows through ExtensionTopology. Physical host controllers remain
    # mutation executors but their SessionIDs never escape.
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        '#include "chrome/browser/extensions/extension_tab_util.h"\n',
        '#include "chrome/browser/extensions/extension_tab_util.h"\n'
        "\n"
        '#include "tangent/browser/extensions/extension_api_adapter.h"\n',
        "tangent/browser/extensions/extension_api_adapter.h",
    ),
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        "  if (window_id == extension_misc::kCurrentWindowId) {\n",
        "  if (window_id == extension_misc::kCurrentWindowId) {\n"
        "    Profile* profile = Profile::FromBrowserContext(\n"
        "        details.function()->browser_context());\n"
        "    if (tangent::TangentExtensionApi::CurrentLogicalWindowId(\n"
        "            profile,\n"
        "            details.function()->include_incognito_information()) >= 0) {\n"
        "      return tangent::TangentExtensionApi::ResolveCurrentWindow(\n"
        "          profile,\n"
        "          details.function()->include_incognito_information());\n"
        "    }\n",
        "TangentExtensionApi::ResolveCurrentWindow",
    ),
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        "    std::string* error_message) {\n"
        "  const Profile* incognito_profile =\n",
        "    std::string* error_message) {\n"
        "  if (WindowController* controller =\n"
        "          tangent::TangentExtensionApi::ResolveWindow(\n"
        "              profile, window_id, also_match_incognito_profile)) {\n"
        "    return controller;\n"
        "  }\n"
        "  const Profile* incognito_profile =\n",
        "TangentExtensionApi::ResolveWindow",
    ),
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        "int ExtensionTabUtil::GetWindowId(BrowserWindowInterface* browser) {\n"
        "  return WindowControllerFromBrowser(browser)->GetWindowId();\n"
        "}\n\n"
        "int ExtensionTabUtil::GetTabId(const WebContents* web_contents) {\n"
        "  return sessions::SessionTabHelper::IdForTab(web_contents).id();\n"
        "}\n\n"
        "int ExtensionTabUtil::GetWindowIdOfTab(const WebContents* web_contents) {\n"
        "  return sessions::SessionTabHelper::IdForWindowContainingTab(web_contents)\n"
        "      .id();\n"
        "}\n",
        "int ExtensionTabUtil::GetWindowId(BrowserWindowInterface* browser) {\n"
        "  WindowController* controller = WindowControllerFromBrowser(browser);\n"
        "  const int logical_id =\n"
        "      tangent::TangentExtensionApi::LogicalWindowId(controller);\n"
        "  return logical_id >= 0 ? logical_id : controller->GetWindowId();\n"
        "}\n\n"
        "int ExtensionTabUtil::GetTabId(const WebContents* web_contents) {\n"
        "  const int logical_id = tangent::TangentExtensionApi::LogicalTabId(\n"
        "      const_cast<WebContents*>(web_contents));\n"
        "  if (logical_id >= 0) {\n"
        "    return logical_id;\n"
        "  }\n"
        "  return sessions::SessionTabHelper::IdForTab(web_contents).id();\n"
        "}\n\n"
        "int ExtensionTabUtil::GetWindowIdOfTab(const WebContents* web_contents) {\n"
        "  const int logical_id = tangent::TangentExtensionApi::LogicalWindowId(\n"
        "      const_cast<WebContents*>(web_contents));\n"
        "  if (logical_id >= 0) {\n"
        "    return logical_id;\n"
        "  }\n"
        "  return sessions::SessionTabHelper::IdForWindowContainingTab(web_contents)\n"
        "      .id();\n"
        "}\n",
        "TangentExtensionApi::LogicalTabId",
    ),
    # ExtensionAction values are extension-visible per-tab facts. Tangent
    # stores them under the logical tab id emitted by ExtensionTabUtil, so
    # every consumer and cleanup path must read through that same gateway.
    (
        "chrome/browser/extensions/extension_action_runner.cc",
        "  int tab_id = sessions::SessionTabHelper::IdForTab(web_contents()).id();\n",
        "  // Tangent: ExtensionAction values use extension-visible tab identity.\n"
        "  int tab_id = ExtensionTabUtil::GetTabId(web_contents());\n",
        "Tangent: ExtensionAction values use extension-visible tab identity",
    ),
    (
        "chrome/browser/extensions/extension_action_dispatcher.cc",
        "  const SessionID tab_id = sessions::SessionTabHelper::IdForTab(web_contents);\n"
        "  content::BrowserContext* browser_context = web_contents->GetBrowserContext();\n",
        "  const int tab_id = ExtensionTabUtil::GetTabId(web_contents);\n"
        "  content::BrowserContext* browser_context = web_contents->GetBrowserContext();\n",
        "const int tab_id = ExtensionTabUtil::GetTabId(web_contents)",
    ),
    (
        "chrome/browser/extensions/extension_action_dispatcher.cc",
        "      extension_action->ClearAllValuesForTab(tab_id.id());\n",
        "      extension_action->ClearAllValuesForTab(tab_id);\n",
        "ClearAllValuesForTab(tab_id);",
    ),
    (
        "chrome/browser/extensions/extension_action_dispatcher.cc",
        "        extension_action->ClearDeclarativeValuesForTab(tab_id.id());\n",
        "        extension_action->ClearDeclarativeValuesForTab(tab_id);\n",
        "ClearDeclarativeValuesForTab(tab_id);",
    ),
    (
        "chrome/browser/extensions/extension_context_menu_model.cc",
        "             extension_action_->HasPopup(\n"
        "                 sessions::SessionTabHelper::IdForTab(web_contents).id()) &&\n",
        "             extension_action_->HasPopup(\n"
        "                 ExtensionTabUtil::GetTabId(web_contents)) &&\n",
        "ExtensionTabUtil::GetTabId(web_contents))",
    ),
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        "  ScrubTabForExtension(extension, contents, &tab_object, scrub_tab_behavior);\n",
        "  tangent::TangentExtensionApi::OverrideTab(contents, &tab_object);\n"
        "  ScrubTabForExtension(extension, contents, &tab_object, scrub_tab_behavior);\n",
        "TangentExtensionApi::OverrideTab",
    ),
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        "  return WindowControllerFromBrowser(&browser)->CreateWindowValueForExtension(\n"
        "      extension, populate_tab_behavior, context);\n"
        "}\n\n"
        "// static\n"
        "ExtensionTabUtil::ScrubTabBehavior ExtensionTabUtil::GetScrubTabBehavior(\n",
        "  WindowController* controller = WindowControllerFromBrowser(&browser);\n"
        "  const int logical_id =\n"
        "      tangent::TangentExtensionApi::LogicalWindowId(controller);\n"
        "  if (logical_id >= 0) {\n"
        "    return tangent::TangentExtensionApi::CreateWindowValue(\n"
        "        logical_id, extension, populate_tab_behavior, context);\n"
        "  }\n"
        "  return controller->CreateWindowValueForExtension(\n"
        "      extension, populate_tab_behavior, context);\n"
        "}\n\n"
        "// static\n"
        "ExtensionTabUtil::ScrubTabBehavior ExtensionTabUtil::GetScrubTabBehavior(\n",
        "return tangent::TangentExtensionApi::CreateWindowValue(\n"
        "        logical_id, extension, populate_tab_behavior, context)",
    ),
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        "  Profile* incognito_profile =\n"
        "      include_incognito\n"
        "          ? (profile ? profile->GetPrimaryOTRProfile(/*create_if_needed=*/false)\n"
        "                     : nullptr)\n"
        "          : nullptr;\n\n"
        "  for (WindowController* window : *WindowControllerList::GetInstance()) {\n",
        "  Profile* incognito_profile =\n"
        "      include_incognito\n"
        "          ? (profile ? profile->GetPrimaryOTRProfile(/*create_if_needed=*/false)\n"
        "                     : nullptr)\n"
        "          : nullptr;\n\n"
        "  if (tangent::TangentExtensionApi::ResolveTab(\n"
        "          tab_id, browser_context, include_incognito, out_window, out_contents,\n"
        "          out_tab_index)) {\n"
        "    return true;\n"
        "  }\n\n"
        "  for (WindowController* window : *WindowControllerList::GetInstance()) {\n",
        "TangentExtensionApi::ResolveTab",
    ),
    (
        "chrome/browser/extensions/api/tabs/windows_util.cc",
        '#include "url/gurl.h"\n',
        '#include "url/gurl.h"\n'
        '#include "tangent/browser/extensions/extension_api_adapter.h"\n',
        "tangent/browser/extensions/extension_api_adapter.h",
    ),
    (
        "chrome/browser/extensions/api/tabs/windows_util.cc",
        "  *out_controller = nullptr;\n"
        "  if (window_id == extension_misc::kCurrentWindowId) {\n",
        "  *out_controller = nullptr;\n"
        "  Profile* profile =\n"
        "      Profile::FromBrowserContext(function->browser_context());\n"
        "  if (window_id == extension_misc::kCurrentWindowId) {\n"
        "    if (tangent::TangentExtensionApi::CurrentLogicalWindowId(\n"
        "            profile, function->include_incognito_information()) >= 0) {\n"
        "      extensions::WindowController* window_controller =\n"
        "          tangent::TangentExtensionApi::ResolveCurrentWindow(\n"
        "              profile, function->include_incognito_information());\n"
        "      if (window_controller && window_controller->MatchesFilter(filter)) {\n"
        "        *out_controller = window_controller;\n"
        "        return true;\n"
        "      }\n"
        "      return false;\n"
        "    }\n",
        "TangentExtensionApi::ResolveCurrentWindow",
    ),
    (
        "chrome/browser/extensions/api/tabs/windows_util.cc",
        "  } else {\n"
        "    if (extensions::WindowController* window_controller =\n"
        "            extensions::WindowControllerList::GetInstance()\n",
        "  } else {\n"
        "    if (extensions::WindowController* window_controller =\n"
        "            tangent::TangentExtensionApi::ResolveWindow(\n"
        "                profile, window_id,\n"
        "                function->include_incognito_information());\n"
        "        window_controller && window_controller->MatchesFilter(filter)) {\n"
        "      *out_controller = window_controller;\n"
        "      return true;\n"
        "    }\n"
        "    if (extensions::WindowController* window_controller =\n"
        "            extensions::WindowControllerList::GetInstance()\n",
        "TangentExtensionApi::ResolveWindow",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        '#include "chrome/browser/extensions/api/tabs/tabs_api.h"\n',
        '#include "chrome/browser/extensions/api/tabs/tabs_api.h"\n'
        '\n'
        '#include "tangent/browser/extensions/extension_api_adapter.h"\n'
        '#include "tangent/browser/extensions/extension_topology.h"\n',
        "tangent/browser/extensions/extension_api_adapter.h",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  base::DictValue windows = window_controller->CreateWindowValueForExtension(\n"
        "      extension(), populate_tab_behavior, source_context_type());\n"
        "  return RespondNow(WithArguments(std::move(windows)));\n"
        "}\n\n"
        "ExtensionFunction::ResponseAction WindowsGetCurrentFunction::Run() {\n",
        "  base::DictValue windows;\n"
        "  if (params->window_id >= 0 &&\n"
        "      tangent::ExtensionTopology::GetInstance()->WindowById(\n"
        "          tangent::LogicalWindowId(params->window_id))) {\n"
        "    windows = tangent::TangentExtensionApi::CreateWindowValue(\n"
        "        params->window_id, extension(), populate_tab_behavior,\n"
        "        source_context_type());\n"
        "  } else {\n"
        "    windows = window_controller->CreateWindowValueForExtension(\n"
        "        extension(), populate_tab_behavior, source_context_type());\n"
        "  }\n"
        "  return RespondNow(WithArguments(std::move(windows)));\n"
        "}\n\n"
        "ExtensionFunction::ResponseAction WindowsGetCurrentFunction::Run() {\n",
        "params->window_id >= 0 &&",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  base::DictValue windows = window_controller->CreateWindowValueForExtension(\n"
        "      extension(), populate_tab_behavior, source_context_type());\n"
        "  return RespondNow(WithArguments(std::move(windows)));\n"
        "}\n\n"
        "ExtensionFunction::ResponseAction WindowsGetLastFocusedFunction::Run() {\n",
        "  const int logical_window_id =\n"
        "      tangent::TangentExtensionApi::LogicalWindowId(window_controller);\n"
        "  base::DictValue windows =\n"
        "      logical_window_id >= 0\n"
        "          ? tangent::TangentExtensionApi::CreateWindowValue(\n"
        "                logical_window_id, extension(), populate_tab_behavior,\n"
        "                source_context_type())\n"
        "          : window_controller->CreateWindowValueForExtension(\n"
        "                extension(), populate_tab_behavior, source_context_type());\n"
        "  return RespondNow(WithArguments(std::move(windows)));\n"
        "}\n\n"
        "ExtensionFunction::ResponseAction WindowsGetLastFocusedFunction::Run() {\n",
        "logical_window_id >= 0",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  tabs_internal::ApiParameterExtractor<windows::GetCurrent::Params> extractor(\n"
        "      params);\n"
        "  WindowController* window_controller = nullptr;\n",
        "  tabs_internal::ApiParameterExtractor<windows::GetCurrent::Params> extractor(\n"
        "      params);\n"
        "  const int current_logical_window_id =\n"
        "      tangent::TangentExtensionApi::CurrentLogicalWindowId(\n"
        "          Profile::FromBrowserContext(browser_context()),\n"
        "          include_incognito_information());\n"
        "  if (current_logical_window_id >= 0) {\n"
        "    WindowController::PopulateTabBehavior populate_tab_behavior =\n"
        "        extractor.populate_tabs() ? WindowController::kPopulateTabs\n"
        "                                  : WindowController::kDontPopulateTabs;\n"
        "    return RespondNow(\n"
        "        WithArguments(tangent::TangentExtensionApi::CreateWindowValue(\n"
        "            current_logical_window_id, extension(), populate_tab_behavior,\n"
        "            source_context_type())));\n"
        "  }\n"
        "  WindowController* window_controller = nullptr;\n",
        "current_logical_window_id =",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  tabs_internal::ApiParameterExtractor<windows::GetLastFocused::Params>\n"
        "      extractor(params);\n\n"
        "  BrowserWindowInterface* last_focused_browser = nullptr;\n",
        "  tabs_internal::ApiParameterExtractor<windows::GetLastFocused::Params>\n"
        "      extractor(params);\n\n"
        "  const int current_logical_window_id =\n"
        "      tangent::TangentExtensionApi::CurrentLogicalWindowId(\n"
        "          Profile::FromBrowserContext(browser_context()),\n"
        "          include_incognito_information());\n"
        "  if (current_logical_window_id >= 0) {\n"
        "    WindowController::PopulateTabBehavior populate_tab_behavior =\n"
        "        extractor.populate_tabs() ? WindowController::kPopulateTabs\n"
        "                                  : WindowController::kDontPopulateTabs;\n"
        "    return RespondNow(\n"
        "        WithArguments(tangent::TangentExtensionApi::CreateWindowValue(\n"
        "            current_logical_window_id, extension(), populate_tab_behavior,\n"
        "            source_context_type())));\n"
        "  }\n\n"
        "  BrowserWindowInterface* last_focused_browser = nullptr;\n",
        "GetLastFocused::Params>\n"
        "      extractor(params);\n\n"
        "  const int current_logical_window_id",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  base::ListValue window_list;\n"
        "  WindowController::PopulateTabBehavior populate_tab_behavior =\n"
        "      extractor.populate_tabs() ? WindowController::kPopulateTabs\n"
        "                                : WindowController::kDontPopulateTabs;\n"
        "  for (WindowController* controller : *WindowControllerList::GetInstance()) {\n",
        "  Profile* profile = Profile::FromBrowserContext(browser_context());\n"
        "  WindowController::PopulateTabBehavior populate_tab_behavior =\n"
        "      extractor.populate_tabs() ? WindowController::kPopulateTabs\n"
        "                                : WindowController::kDontPopulateTabs;\n"
        "  base::ListValue window_list =\n"
        "      tangent::TangentExtensionApi::CreateAllWindowValues(\n"
        "          profile, include_incognito_information(), extension(),\n"
        "          populate_tab_behavior, source_context_type());\n"
        "  for (WindowController* controller : *WindowControllerList::GetInstance()) {\n",
        "CreateAllWindowValues(\n          profile",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "      continue;\n"
        "    }\n"
        "    window_list.Append(ExtensionTabUtil::CreateWindowValueForExtension(\n",
        "      continue;\n"
        "    }\n"
        "    // Normal Tangent windows are represented by the logical list above.\n"
        "    // Preserve Chromium's stock app/devtools/popup windows alongside it.\n"
        "    if (controller->GetWindowTypeText() == \"normal\" &&\n"
        "        !tangent::ExtensionTopology::GetInstance()\n"
        "             ->WindowsForProfile(controller->profile())\n"
        "             .empty()) {\n"
        "      continue;\n"
        "    }\n"
        "    window_list.Append(ExtensionTabUtil::CreateWindowValueForExtension(\n",
        "Normal Tangent windows are represented by the logical list",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "ExtensionFunction::ResponseAction TabsGetSelectedFunction::Run() {\n"
        "  // windowId defaults to \"current\" window.\n"
        "  int window_id = extension_misc::kCurrentWindowId;\n\n"
        "  std::optional<tabs::GetSelected::Params> params =\n"
        "      tabs::GetSelected::Params::Create(args());\n"
        "  EXTENSION_FUNCTION_VALIDATE(params);\n"
        "  if (params->window_id) {\n"
        "    window_id = *params->window_id;\n"
        "  }\n\n"
        "  std::string error;\n"
        "  WindowController* window_controller =\n"
        "      ExtensionTabUtil::GetControllerFromWindowID(\n"
        "          ChromeExtensionFunctionDetails(this), window_id, &error);\n"
        "  if (!window_controller) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n\n"
        "  BrowserWindowInterface* browser =\n"
        "      window_controller->GetBrowserWindowInterface();\n",
        "ExtensionFunction::ResponseAction TabsGetSelectedFunction::Run() {\n"
        "  // windowId defaults to \"current\" window.\n"
        "  int window_id = extension_misc::kCurrentWindowId;\n\n"
        "  std::optional<tabs::GetSelected::Params> params =\n"
        "      tabs::GetSelected::Params::Create(args());\n"
        "  EXTENSION_FUNCTION_VALIDATE(params);\n"
        "  if (params->window_id) {\n"
        "    window_id = *params->window_id;\n"
        "  }\n\n"
        "  std::string error;\n"
        "  WindowController* window_controller =\n"
        "      ExtensionTabUtil::GetControllerFromWindowID(\n"
        "          ChromeExtensionFunctionDetails(this), window_id, &error);\n"
        "  if (!window_controller) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n\n"
        "  const int logical_window_id =\n"
        "      window_id >= 0\n"
        "          ? window_id\n"
        "          : tangent::TangentExtensionApi::LogicalWindowId(window_controller);\n"
        "  if (auto logical_window =\n"
        "          tangent::ExtensionTopology::GetInstance()->WindowById(\n"
        "              tangent::LogicalWindowId(logical_window_id));\n"
        "      logical_window && logical_window->active_tab) {\n"
        "    auto logical_tab =\n"
        "        tangent::ExtensionTopology::GetInstance()->TabByExtensionId(\n"
        "            *logical_window->active_tab);\n"
        "    if (logical_tab && logical_tab->contents) {\n"
        "      return RespondNow(ArgumentList(\n"
        "          tabs::Get::Results::Create(tabs_internal::CreateTabObjectHelper(\n"
        "              logical_tab->contents.get(), extension(), source_context_type(),\n"
        "              nullptr, static_cast<int>(logical_tab->index)))));\n"
        "    }\n"
        "  }\n\n"
        "  BrowserWindowInterface* browser =\n"
        "      window_controller->GetBrowserWindowInterface();\n",
        "logical_window && logical_window->active_tab",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  return RespondNow(WithArguments(\n"
        "      window_controller->CreateTabList(extension(), source_context_type())));\n"
        "}\n\n"
        "ExtensionFunction::ResponseAction TabsQueryFunction::Run() {\n",
        "  const int logical_window_id =\n"
        "      window_id >= 0\n"
        "          ? window_id\n"
        "          : tangent::TangentExtensionApi::LogicalWindowId(window_controller);\n"
        "  if (tangent::ExtensionTopology::GetInstance()->WindowById(\n"
        "          tangent::LogicalWindowId(logical_window_id))) {\n"
        "    return RespondNow(WithArguments(tangent::TangentExtensionApi::CreateTabList(\n"
        "        logical_window_id, extension(), source_context_type())));\n"
        "  }\n\n"
        "  return RespondNow(WithArguments(\n"
        "      window_controller->CreateTabList(extension(), source_context_type())));\n"
        "}\n\n"
        "ExtensionFunction::ResponseAction TabsQueryFunction::Run() {\n",
        "CreateTabList(\n        logical_window_id",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "    int tab_index) {\n"
        "  base::ListValue result;\n"
        "  // Historically, we queried browsers in creation order. Maintain that behavior\n",
        "    int tab_index) {\n"
        "  base::ListValue result;\n"
        "  Profile* profile = Profile::FromBrowserContext(browser_context());\n"
        "  std::vector<tangent::LogicalWindowSnapshot> logical_windows =\n"
        "      tangent::ExtensionTopology::GetInstance()->WindowsForProfile(profile);\n"
        "  if (!logical_windows.empty()) {\n"
        "    const int current_window_id =\n"
        "        tangent::TangentExtensionApi::CurrentLogicalWindowId(\n"
        "            profile, include_incognito_information());\n"
        "    for (const tangent::LogicalWindowSnapshot& window : logical_windows) {\n"
        "      if (window_id >= 0 && window.id.value() != window_id) {\n"
        "        continue;\n"
        "      }\n"
        "      const bool is_current = window.id.value() == current_window_id;\n"
        "      if (window_id == extension_misc::kCurrentWindowId && !is_current) {\n"
        "        continue;\n"
        "      }\n"
        "      if (!MatchesBool(query_info_.current_window, is_current) ||\n"
        "          !MatchesBool(query_info_.last_focused_window, window.focused) ||\n"
        "          (!window_type.empty() && window_type != \"normal\")) {\n"
        "        continue;\n"
        "      }\n"
        "      for (const tangent::LogicalTabSnapshot& logical_tab :\n"
        "           tangent::ExtensionTopology::GetInstance()->TabsForWindow(\n"
        "               window.id)) {\n"
        "        if (tab_index > -1 &&\n"
        "            logical_tab.index != static_cast<size_t>(tab_index)) {\n"
        "          continue;\n"
        "        }\n"
        "        content::WebContents* contents = logical_tab.contents.get();\n"
        "        ::tabs::TabInterface* tab =\n"
        "            contents ? ::tabs::TabInterface::MaybeGetFromContents(contents)\n"
        "                     : nullptr;\n"
        "        if (!tab || !MatchesTab(tab, url_patterns)) {\n"
        "          continue;\n"
        "        }\n"
        "        result.Append(tabs_internal::CreateTabObjectHelper(\n"
        "                          contents, extension(), source_context_type(), nullptr,\n"
        "                          static_cast<int>(logical_tab.index))\n"
        "                          .ToValue());\n"
        "      }\n"
        "    }\n"
        "    return result;\n"
        "  }\n"
        "  // Historically, we queried browsers in creation order. Maintain that behavior\n",
        "std::vector<tangent::LogicalWindowSnapshot> logical_windows",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  if (!MatchesBool(query_info_.highlighted, candidate_tab->IsSelected())) {\n"
        "    return false;\n"
        "  }\n\n"
        "  if (!MatchesBool(query_info_.active, candidate_tab->IsActivated())) {\n"
        "    return false;\n"
        "  }\n\n"
        "  if (!MatchesBool(query_info_.pinned, candidate_tab->IsPinned())) {\n",
        "  std::optional<tangent::LogicalTabSnapshot> logical_tab =\n"
        "      tangent::ExtensionTopology::GetInstance()->TabForContents(web_contents);\n\n"
        "  if (!MatchesBool(query_info_.highlighted,\n"
        "                   logical_tab ? logical_tab->highlighted\n"
        "                               : candidate_tab->IsSelected())) {\n"
        "    return false;\n"
        "  }\n\n"
        "  if (!MatchesBool(query_info_.active, logical_tab\n"
        "                                           ? logical_tab->active\n"
        "                                           : candidate_tab->IsActivated())) {\n"
        "    return false;\n"
        "  }\n\n"
        "  if (!MatchesBool(query_info_.pinned, logical_tab\n"
        "                                           ? logical_tab->pinned\n"
        "                                           : candidate_tab->IsPinned())) {\n",
        "TabForContents(web_contents)",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  if (query_info_.group_id.has_value()) {\n"
        "    std::optional<tab_groups::TabGroupId> group = candidate_tab->GetGroup();\n"
        "    if (query_info_.group_id.value() == -1) {\n"
        "      if (group.has_value()) {\n"
        "        return false;\n"
        "      }\n"
        "    } else if (!group.has_value()) {\n"
        "      return false;\n"
        "    } else if (ExtensionTabUtil::GetGroupId(group.value()) !=\n"
        "               query_info_.group_id.value()) {\n"
        "      return false;\n"
        "    }\n"
        "  }\n",
        "  if (query_info_.group_id.has_value()) {\n"
        "    if (logical_tab) {\n"
        "      if (query_info_.group_id.value() != logical_tab->group_id.value_or(-1)) {\n"
        "        return false;\n"
        "      }\n"
        "    } else {\n"
        "      std::optional<tab_groups::TabGroupId> group = candidate_tab->GetGroup();\n"
        "      if (query_info_.group_id.value() == -1) {\n"
        "        if (group.has_value()) {\n"
        "          return false;\n"
        "        }\n"
        "      } else if (!group.has_value()) {\n"
        "        return false;\n"
        "      } else if (ExtensionTabUtil::GetGroupId(group.value()) !=\n"
        "                 query_info_.group_id.value()) {\n"
        "        return false;\n"
        "      }\n"
        "    }\n"
        "  }\n",
        "logical_tab->group_id.value_or(-1)",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  if (query_info_.split_view_id.has_value()) {\n"
        "    std::optional<split_tabs::SplitTabId> split = candidate_tab->GetSplit();\n"
        "    if (query_info_.split_view_id.value() == -1) {\n"
        "      if (split.has_value()) {\n"
        "        return false;\n"
        "      }\n"
        "    } else if (!split.has_value() ||\n"
        "               ExtensionTabUtil::GetSplitId(split.value()) !=\n"
        "                   query_info_.split_view_id.value()) {\n"
        "      return false;\n"
        "    }\n"
        "  }\n",
        "  if (query_info_.split_view_id.has_value()) {\n"
        "    if (logical_tab) {\n"
        "      if (query_info_.split_view_id.value() !=\n"
        "          logical_tab->split_id.value_or(-1)) {\n"
        "        return false;\n"
        "      }\n"
        "    } else {\n"
        "      std::optional<split_tabs::SplitTabId> split = candidate_tab->GetSplit();\n"
        "      if (query_info_.split_view_id.value() == -1) {\n"
        "        if (split.has_value()) {\n"
        "          return false;\n"
        "        }\n"
        "      } else if (!split.has_value() ||\n"
        "                 ExtensionTabUtil::GetSplitId(split.value()) !=\n"
        "                     query_info_.split_view_id.value()) {\n"
        "        return false;\n"
        "      }\n"
        "    }\n"
        "  }\n",
        "logical_tab->split_id.value_or(-1)",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  CHECK_LT(tab_index, tab_list.GetTabCount());\n"
        "  if (tab_list.GetActiveIndex() != tab_index) {\n",
        "  if (std::optional<bool> tangent_activated =\n"
        "          tangent::TangentExtensionApi::ActivateLogicalTab(\n"
        "              tab_list.GetTab(tab_index)->GetContents(), &profile,\n"
        "              include_incognito_information(), &error)) {\n"
        "    return *tangent_activated;\n"
        "  }\n\n"
        "  CHECK_LT(tab_index, tab_list.GetTabCount());\n"
        "  if (tab_list.GetActiveIndex() != tab_index) {\n",
        "TangentExtensionApi::ActivateLogicalTab",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  EXTENSION_FUNCTION_VALIDATE(params);\n\n"
        "  int new_index = params->move_properties.index;\n",
        "  EXTENSION_FUNCTION_VALIDATE(params);\n\n"
        "  // A cross-window move detaches then inserts synchronously. Hold the\n"
        "  // Tangent projection barrier for the whole request so extensions\n"
        "  // observe stable detach/attach identity, never remove/create.\n"
        "  const tangent::ExtensionTopologyMutationBarrier\n"
        "      tangent_topology_mutation_barrier;\n\n"
        "  int new_index = params->move_properties.index;\n",
        "tangent_topology_mutation_barrier",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "                               const std::optional<int>& window_id,\n"
        "                               std::string* error) {\n"
        "  WindowController* source_window = nullptr;\n",
        "                               const std::optional<int>& window_id,\n"
        "                               std::string* error) {\n"
        "  if (std::optional<bool> moved =\n"
        "          tangent::TangentExtensionApi::MoveWithinLogicalWindow(\n"
        "              tab_id, browser_context(), include_incognito_information(),\n"
        "              window_id, *new_index)) {\n"
        "    if (!*moved) {\n"
        "      *error = ExtensionTabUtil::kTabStripNotEditableError;\n"
        "      return false;\n"
        "    }\n"
        "    content::WebContents* logical_contents = nullptr;\n"
        "    ExtensionTabUtil::GetTabById(tab_id, browser_context(),\n"
        "                                 include_incognito_information(), nullptr,\n"
        "                                 &logical_contents, nullptr);\n"
        "    if (has_callback() && logical_contents) {\n"
        "      tab_values.Append(tabs_internal::CreateTabObjectHelper(\n"
        "                            logical_contents, extension(),\n"
        "                            source_context_type(), nullptr, *new_index)\n"
        "                            .ToValue());\n"
        "    }\n"
        "    ++*new_index;\n"
        "    return true;\n"
        "  }\n"
        "  // Only non-Tangent ids reach the stock move path; every recognized\n"
        "  // logical move returned an explicit coordinator outcome above.\n\n"
        "  WindowController* source_window = nullptr;\n",
        "Only non-Tangent ids reach the stock move path",
    ),
    # Array requests validate every Tangent tab before the first physical
    # mutation. In particular, a late favorite/invalid id cannot turn an error
    # response into a partially committed move.
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  size_t num_tabs = 0;\n"
        "  std::string error;\n"
        "  if (params->tab_ids.as_integers) {\n",
        "  size_t num_tabs = 0;\n"
        "  std::string error;\n"
        "  if (params->tab_ids.as_integers) {\n"
        "    if (std::optional<bool> preflight =\n"
        "            tangent::TangentExtensionApi::PreflightLogicalTabMoves(\n"
        "                *params->tab_ids.as_integers, browser_context(),\n"
        "                include_incognito_information(), window_id, &error);\n"
        "        preflight && !*preflight) {\n"
        "      return RespondNow(Error(std::move(error)));\n"
        "    }\n",
        "PreflightLogicalTabMoves",
    ),
    # A logical window can validly exist before its first physical host.
    # tabs.create is the explicit host-materialization gateway for that state;
    # the API response waits for profile restore, checked host creation, and
    # the coordinator's binding receipt.
    (
        "chrome/browser/extensions/api/tabs/tabs_api.h",
        "  // Called after a new browser window has been created.\n"
        "  void OnBrowserWindowCreated(BrowserWindowInterface* browser);\n",
        "  // Called after a new browser window has been created.\n"
        "  void OnBrowserWindowCreated(BrowserWindowInterface* browser);\n"
        "  void OnTangentLogicalWindowMaterialized(int window_id, bool success);\n",
        "OnTangentLogicalWindowMaterialized",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  // We didn't find a browser. Bail.\n"
        "  // TODO(https://crbug.com/468223125): This isn't consistent, since sometimes\n"
        "  // we *will* create a new browser below.\n"
        "  if (!browser) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n",
        "  // A hostless Tangent space is still a real logical window. Creating\n"
        "  // its first tab waits for the sole checked host-materialization\n"
        "  // transaction instead of falling through to a visible stock window.\n"
        "  const int requested_window_id = create_properties.window_id.value_or(\n"
        "      extension_misc::kCurrentWindowId);\n"
        "  if (!browser && !opener &&\n"
        "      tangent::TangentExtensionApi::MaterializeLogicalWindow(\n"
        "          Profile::FromBrowserContext(browser_context()),\n"
        "          requested_window_id, include_incognito_information(),\n"
        "          base::BindOnce(\n"
        "              &TabsCreateFunction::OnTangentLogicalWindowMaterialized,\n"
        "              this, requested_window_id))) {\n"
        "    return RespondLater();\n"
        "  }\n\n"
        "  // We didn't find a browser. Bail.\n"
        "  // TODO(https://crbug.com/468223125): This isn't consistent, since sometimes\n"
        "  // we *will* create a new browser below.\n"
        "  if (!browser) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n",
        "MaterializeLogicalWindow",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "void TabsCreateFunction::OnBrowserWindowCreated(\n"
        "    BrowserWindowInterface* browser) {\n",
        "void TabsCreateFunction::OnTangentLogicalWindowMaterialized(\n"
        "    int window_id,\n"
        "    bool success) {\n"
        "  WindowController* controller =\n"
        "      success ? tangent::TangentExtensionApi::ResolveWindow(\n"
        "                    Profile::FromBrowserContext(browser_context()), window_id,\n"
        "                    include_incognito_information())\n"
        "              : nullptr;\n"
        "  BrowserWindowInterface* browser =\n"
        "      controller ? controller->GetBrowserWindowInterface() : nullptr;\n"
        "  if (!browser) {\n"
        "    Respond(Error(ExtensionTabUtil::kNoCurrentWindowError));\n"
        "    return;\n"
        "  }\n"
        "  OpenTabInBrowser(*browser, /*opener_tab=*/nullptr);\n"
        "}\n\n"
        "void TabsCreateFunction::OnBrowserWindowCreated(\n"
        "    BrowserWindowInterface* browser) {\n",
        "void TabsCreateFunction::OnTangentLogicalWindowMaterialized(",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  content::WebContents* web_contents = nullptr;\n"
        "  if (!tabs_internal::GetTabById(tab_id, browser_context(),\n",
        "  content::WebContents* web_contents = nullptr;\n"
        "  if (tangent::TangentExtensionApi::"
        "ShouldRejectFavoriteTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        '          "duplicate", &error)) {\n'
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n"
        "  if (!tabs_internal::GetTabById(tab_id, browser_context(),\n",
        '"duplicate", &error',
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  } else {\n"
        "    tab_id = *params->tab_id;\n"
        "  }\n"
        "\n"
        "  int tab_index = -1;\n"
        "  WindowController* window = nullptr;\n"
        "  if (!tabs_internal::GetTabById(tab_id, browser_context(),\n",
        "  } else {\n"
        "    tab_id = *params->tab_id;\n"
        "  }\n"
        "\n"
        "  if (params->update_properties.pinned &&\n"
        "      tangent::TangentExtensionApi::"
        "ShouldRejectFavoriteTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        '          "pin", &error)) {\n'
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n"
        "  if (params->update_properties.highlighted &&\n"
        "      tangent::TangentExtensionApi::"
        "ShouldRejectFavoriteTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        '          "highlight", &error)) {\n'
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n"
        "\n"
        "  int tab_index = -1;\n"
        "  WindowController* window = nullptr;\n"
        "  if (!tabs_internal::GetTabById(tab_id, browser_context(),\n",
        '"highlight", &error',
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "                               std::string* error) {\n"
        "  if (std::optional<bool> moved =\n"
        "          tangent::TangentExtensionApi::MoveWithinLogicalWindow(\n",
        "                               std::string* error) {\n"
        "  if (tangent::TangentExtensionApi::"
        "ShouldRejectFavoriteTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),"
        ' "move",\n'
        "          error)) {\n"
        "    return false;\n"
        "  }\n"
        "  if (std::optional<bool> moved =\n"
        "          tangent::TangentExtensionApi::MoveWithinLogicalWindow(\n",
        '"move",\n          error',
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  for (int tab_id : tab_ids) {\n"
        "    WindowController* tab_window = nullptr;\n",
        "  for (int tab_id : tab_ids) {\n"
        "    if (tangent::TangentExtensionApi::"
        "ShouldRejectFavoriteTopologyMutation(\n"
        "            tab_id, browser_context(), include_incognito_information(),\n"
        '            "group", &error)) {\n'
        "      return RespondNow(Error(std::move(error)));\n"
        "    }\n"
        "    WindowController* tab_window = nullptr;\n",
        '"group", &error',
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "bool TabsUngroupFunction::UngroupTab(int tab_id, std::string* error) {\n"
        "  WindowController* window = nullptr;\n",
        "bool TabsUngroupFunction::UngroupTab(int tab_id, std::string* error) {\n"
        "  if (tangent::TangentExtensionApi::"
        "ShouldRejectFavoriteTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        '          "ungroup", error)) {\n'
        "    return false;\n"
        "  }\n"
        "  WindowController* window = nullptr;\n",
        '"ungroup", error',
    ),
    # Gate 3/3 — chrome.tabs/windows calls targeting a windowId must never
    # resolve a hidden home browser: tabs.create into the pool is a space-
    # partition corruption vector (Reconcile would sweep the injected tab
    # into a space).
    # Tangent: fresh-profile startup must never show the NTP (there is no
    # NTP). One predicate — tangent::ShouldStartWithZeroTabs — gates every
    # place Chromium injects a chrome://newtab startup tab; a zero-tab
    # window lands on the space's empty-state Landing
    # (ShouldKeepEmptyWindowOpen + UpdateSpaceEmptyState already support it).
    (
        "chrome/browser/ui/startup/startup_browser_creator_impl.cc",
        '#include "chrome/browser/ui/startup/startup_browser_creator_impl.h"\n',
        '#include "chrome/browser/ui/startup/startup_browser_creator_impl.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_startup.h"\n',
        "tangent_startup.h",
    ),
    # Tangent has no infobar/bubble chrome. Post-crash recovery therefore
    # cannot be OFFERED — it is performed: the persisted session is the only
    # recovery source, so restore it directly where stock Chromium would have
    # shown the session-crashed bubble. Stock crash recovery machinery
    # (SessionRestore::RestoreSessionAfterCrash) owns the actual restore.
    (
        "chrome/browser/ui/startup/infobar_utils.cc",
        '#include "chrome/browser/ui/startup/infobar_utils.h"\n',
        '#include "chrome/browser/ui/startup/infobar_utils.h"\n'
        "\n"
        '#include "chrome/browser/sessions/session_restore.h"\n'
        '#include "tangent/browser/ui/tangent_startup.h"\n',
        "tangent/browser/ui/tangent_startup.h",
    ),
    (
        "chrome/browser/ui/startup/infobar_utils.cc",
        "  if (should_display_bubble) {\n"
        "    SessionCrashedBubble::ShowIfNotOffTheRecordProfile(\n"
        "        browser,\n"
        "        /*skip_tab_checking=*/false);\n"
        "  }\n",
        "  if (should_display_bubble) {\n"
        "    if (tangent::ShouldStartWithZeroTabs(browser->GetProfile())) {\n"
        "      // Tangent: no bubble UI exists to offer recovery, and the\n"
        "      // persisted session is the only recovery source — restore it\n"
        "      // directly. The one-visible-viewport startup reduction closes\n"
        "      // the extra fresh shell once the restored one materializes.\n"
        "      SessionRestore::RestoreSessionAfterCrash(\n"
        "          browser->GetBrowserForMigrationOnly());\n"
        "    } else {\n"
        "      SessionCrashedBubble::ShowIfNotOffTheRecordProfile(\n"
        "          browser,\n"
        "          /*skip_tab_checking=*/false);\n"
        "    }\n"
        "  }\n",
        "no bubble UI exists to offer recovery",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator_impl.cc",
        "  if (whats_new_enabled && (launch_result == LaunchResult::kWithGivenUrls ||\n",
        "  // Tangent: the restored session already contains every persisted tab;\n"
        "  // promo/onboarding surfaces (What's New, privacy notices) have no\n"
        "  // Tangent chrome. Only explicit launch URLs are additive.\n"
        "  if (tangent::ShouldStartWithZeroTabs(profile_)) {\n"
        "    return {std::move(tabs), launch_result};\n"
        "  }\n"
        "\n"
        "  if (whats_new_enabled && (launch_result == LaunchResult::kWithGivenUrls ||\n",
        "promo/onboarding surfaces (What's New, privacy notices)",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator_impl.cc",
        "  if (is_incognito_or_guest || is_post_crash_launch) {\n"
        "    if (!tabs.empty()) {\n"
        "      return {std::move(tabs), launch_result};\n"
        "    }\n"
        "\n"
        "    return {StartupTabs({StartupTab(chrome::ChromeUINewTabURLAsGURL"
        "())}),\n"
        "            launch_result};\n"
        "  }\n",
        "  if (is_incognito_or_guest || is_post_crash_launch) {\n"
        "    if (!tabs.empty()) {\n"
        "      return {std::move(tabs), launch_result};\n"
        "    }\n"
        "\n"
        "    // Tangent: no NTP — a POST-CRASH launch with no tabs also opens\n"
        "    // the zero-tab empty-state Landing (regular profiles only;\n"
        "    // incognito/guest keep their real NTP). Without this, any\n"
        "    // unclean exit resurrected chrome://newtab on the next launch.\n"
        "    if (tangent::ShouldStartWithZeroTabs(profile_)) {\n"
        "      return {StartupTabs(), launch_result};\n"
        "    }\n"
        "\n"
        "    return {StartupTabs({StartupTab(chrome::ChromeUINewTabURLAsGURL"
        "())}),\n"
        "            launch_result};\n"
        "  }\n",
        "POST-CRASH launch with no tabs",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator_impl.cc",
        "  DCHECK(!tabs.empty());\n",
        "  // Tangent: an empty `tabs` is legal under the no-NTP startup policy\n"
        "  // (tangent::ShouldStartWithZeroTabs) — the browser opens with zero\n"
        "  // tabs and shows the empty-state Landing. Upstream DCHECKed\n"
        "  // non-empty here.\n",
        "empty `tabs` is legal",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator_impl.cc",
        "    if (prefs_tabs_originally_empty) {\n"
        "      AppendTabs(provider.GetNewTabPageTabs(*command_line_, profile_),"
        " &tabs);\n"
        "    }\n",
        "    // Tangent: there IS no New Tab Page. A launch that produces no\n"
        "    // tabs opens a zero-tab window showing the space's Landing.\n"
        "    if (prefs_tabs_originally_empty &&\n"
        "        !tangent::ShouldStartWithZeroTabs(profile_)) {\n"
        "      AppendTabs(provider.GetNewTabPageTabs(*command_line_, profile_),"
        " &tabs);\n"
        "    }\n",
        "prefs_tabs_originally_empty &&",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator_impl.cc",
        "  browser = OpenTabsInBrowser(\n"
        "      browser, process_startup,\n"
        "      (tabs.empty()\n"
        "           ? StartupTabs({StartupTab(chrome::ChromeUINewTabURLAsGURL"
        "())})\n"
        "           : tabs),\n",
        "  // Tangent: a failed/absent restore must not fall back to the NTP —\n"
        "  // launch with zero tabs (empty-state Landing) instead.\n"
        "  StartupTabs tangent_launch_tabs = tabs;\n"
        "  if (tangent_launch_tabs.empty() &&\n"
        "      !tangent::ShouldStartWithZeroTabs(profile_)) {\n"
        "    tangent_launch_tabs =\n"
        "        StartupTabs({StartupTab(chrome::ChromeUINewTabURLAsGURL())});\n"
        "  }\n"
        "  browser = OpenTabsInBrowser(\n"
        "      browser, process_startup, tangent_launch_tabs,\n",
        "tangent_launch_tabs",
    ),
    (
        "chrome/browser/ui/startup/startup_browser_creator_impl.cc",
        "    // TODO(sky): this is a work around for 110909. Figure out why"
        " it's needed.\n"
        "    if (!browser->tab_strip_model()->count()) {\n"
        "      chrome::AddTabAt(browser, GURL(), -1, true);\n"
        "    } else {\n",
        "    // TODO(sky): this is a work around for 110909. Figure out why"
        " it's needed.\n"
        "    if (!browser->tab_strip_model()->count()) {\n"
        "      // Tangent: zero startup tabs stay zero — an empty AddTabAt\n"
        "      // would resurrect the NTP over the Landing.\n"
        "      if (!tangent::ShouldStartWithZeroTabs(browser->profile())) {\n"
        "        chrome::AddTabAt(browser, GURL(), -1, true);\n"
        "      }\n"
        "    } else {\n",
        "zero startup tabs stay zero",
    ),
    # SessionRestore's always-create-tabbed-browser fallback is the FIFTH NTP
    # injection site — and on macOS the DEFAULT path: kSetDefaultToContinue-
    # Session makes the default startup type LAST, so a no-session launch
    # rides SYNCHRONOUS_RESTORE into FinishedTabCreation, which opens its own
    # chrome://newtab when nothing restored.
    (
        "chrome/browser/sessions/session_restore.cc",
        '#include "chrome/browser/sessions/session_restore.h"\n',
        '#include "chrome/browser/sessions/session_restore.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_startup.h"\n',
        "tangent_startup.h",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "        // No tab browsers were created and no URLs were supplied on"
        " the command\n"
        "        // line, or only the What's New page is specified at startup"
        " and may or\n"
        "        // may not add a tab. Open the new tab page.\n"
        "        startup_tabs_.emplace_back(chrome::ChromeUINewTabURLAsGURL());"
        "\n",
        "        // No tab browsers were created and no URLs were supplied on"
        " the command\n"
        "        // line, or only the What's New page is specified at startup"
        " and may or\n"
        "        // may not add a tab. Open the new tab page.\n"
        "        // Tangent: no NTP — a restore that produced nothing opens a\n"
        "        // ZERO-tab window on the space Landing instead. (On macOS\n"
        "        // this is the DEFAULT no-session startup path:\n"
        "        // kSetDefaultToContinueSession => startup type LAST.)\n"
        "        if (!tangent::ShouldStartWithZeroTabs(profile_)) {\n"
        "          startup_tabs_.emplace_back("
        "chrome::ChromeUINewTabURLAsGURL());\n"
        "        }\n",
        "restore that produced nothing",
    ),
    # SessionService cutover, read side: tagged kSpace session windows restore as hidden internal
    # Browsers — creation-time role/SpaceId in CreateParams before
    # Browser::Create, no visibility promotion, no merge into an existing
    # visible browser, never shown/activated, and handed to the workspace
    # service for catalog validation + adoption after their tabs exist.
    (
        "chrome/browser/sessions/session_restore.cc",
        '#include "tangent/browser/ui/tangent_startup.h"\n',
        '#include "tangent/browser/session/tangent_window_tag_controller.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n'
        '#include "tangent/browser/ui/tangent_startup.h"\n',
        "tangent/browser/session/tangent_window_tag_controller.h",
    ),
    # a. A hidden host must never count as (or be promoted to) the visible
    #    startup window.
    (
        "chrome/browser/sessions/session_restore.cc",
        "    bool has_visible_browser = false;\n"
        "    for (const auto& window : *windows) {\n"
        "      if (window->show_state != ui::mojom::WindowShowState::kMinimized ||\n"
        "          window->window_id == active_window_id) {\n"
        "        has_visible_browser = true;\n"
        "      }\n"
        "    }\n",
        "    bool has_visible_browser = false;\n"
        "    for (const auto& window : *windows) {\n"
        "      // Tangent: hidden space hosts never participate in visible-window\n"
        "      // bookkeeping.\n"
        "      if (tangent::IsSpaceSessionWindow(window->extra_data)) {\n"
        "        continue;\n"
        "      }\n"
        "      if (window->show_state != ui::mojom::WindowShowState::kMinimized ||\n"
        "          window->window_id == active_window_id) {\n"
        "        has_visible_browser = true;\n"
        "      }\n"
        "    }\n",
        "hidden space hosts never participate in visible-window",
    ),
    # b. Never merge a space host's tabs into the pre-existing visible browser.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      if (is_first_window && is_normal_window &&\n"
        "          ShouldRestoreToExistingBrowser()) {\n"
        "        // The first set of tabs is added to the existing browser.\n"
        "        browser = browser_;\n",
        "      if (is_first_window && is_normal_window &&\n"
        "          !tangent::IsSpaceSessionWindow(window->extra_data) &&\n"
        "          ShouldRestoreToExistingBrowser()) {\n"
        "        // The first set of tabs is added to the existing browser.\n"
        "        browser = browser_;\n",
        # Marker matches BOTH the space-only edit and the favorites-host
        # generalization applied further below (b2).
        "SessionWindow(window->extra_data) &&\n"
        "          ShouldRestoreToExistingBrowser()",
    ),
    # c. Never promote a hidden host to WindowShowState::kNormal when no other
    #    window is visible; the fallback below creates the visible shell.
    (
        "chrome/browser/sessions/session_restore.cc",
        "        ui::mojom::WindowShowState show_state = window->show_state;\n"
        "        if (!has_visible_browser) {\n"
        "          show_state = ui::mojom::WindowShowState::kNormal;\n"
        "          has_visible_browser = true;\n"
        "        }\n",
        "        ui::mojom::WindowShowState show_state = window->show_state;\n"
        "        if (!has_visible_browser &&\n"
        "            !tangent::IsSpaceSessionWindow(window->extra_data)) {\n"
        "          show_state = ui::mojom::WindowShowState::kNormal;\n"
        "          has_visible_browser = true;\n"
        "        }\n",
        # Marker matches BOTH the space-only edit and the favorites-host
        # generalization applied further below (c2).
        "!has_visible_browser &&\n"
        "            !tangent::Is",
    ),
    # d. Creation-time identity: role + SpaceId enter CreateParams before
    #    Browser::Create (mirrors the vertical-tab-strip extra-data block), so
    #    the headless registry, extension gates, and keep-open policies see
    #    the host from its first instruction.
    (
        "chrome/browser/sessions/session_restore.cc",
        "    base::TimeTicks now = base::TimeTicks::Now();\n"
        "    Browser* browser = Browser::Create(params);\n",
        "    if (tangent::IsSpaceSessionWindow(extra_data)) {\n"
        "      params.tangent_internal_browser_role =\n"
        "          static_cast<int32_t>(tangent::InternalBrowserRole::kSpace);\n"
        "      params.tangent_space_id =\n"
        "          tangent::SpaceUuidForSessionWindow(extra_data);\n"
        "    }\n"
        "\n"
        "    base::TimeTicks now = base::TimeTicks::Now();\n"
        "    Browser* browser = Browser::Create(params);\n",
        "params.tangent_space_id =\n"
        "          tangent::SpaceUuidForSessionWindow(extra_data)",
    ),
    # e. A hidden host is never the restore's \"normal browser\" result: it
    #    must not receive startup URLs, must not be the browser returned to
    #    StartupBrowserCreator, and must not suppress the visible-shell
    #    fallback when only hidden hosts were restored.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      // 2. Track TYPE_NORMAL browsers.\n"
        "      if (is_normal_window) {\n"
        "        has_normal_browser = true;\n"
        "        last_normal_browser = browser;\n"
        "        browser->SetWindowUserTitle(window->user_title);\n"
        "      }\n",
        "      // 2. Track TYPE_NORMAL browsers.\n"
        "      // Tangent: hidden space hosts are internal — never the returned\n"
        "      // normal browser, never a startup-URL target, and they must not\n"
        "      // suppress the visible-shell fallback.\n"
        "      if (is_normal_window && !tangent::IsInternalBrowser(browser)) {\n"
        "        has_normal_browser = true;\n"
        "        last_normal_browser = browser;\n"
        "        browser->SetWindowUserTitle(window->user_title);\n"
        "      }\n",
        "if (is_normal_window && !tangent::IsInternalBrowser(browser))",
    ),
    # f. Never activate a hidden host, even if a stale record marked it active.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      if (window->window_id == active_window_id) {\n"
        "        browser_to_activate = browser;\n"
        "      }\n",
        "      if (window->window_id == active_window_id &&\n"
        "          !tangent::IsInternalBrowser(browser)) {\n"
        "        browser_to_activate = browser;\n"
        "      }\n",
        "window->window_id == active_window_id &&\n"
        "          !tangent::IsInternalBrowser(browser)",
    ),
    # g. Restored space hosts stay hidden: activate the selected tab (loads
    #    it) but never Show() the window.
    (
        "chrome/browser/sessions/session_restore.cc",
        "    if (browser_ == browser) {\n"
        "      return;\n"
        "    }\n"
        "\n"
        "    browser->window()->Show();\n"
        "    browser->set_is_session_restore(false);\n",
        "    if (browser_ == browser) {\n"
        "      return;\n"
        "    }\n"
        "\n"
        "    // Tangent: internal space hosts restore hidden — never Show().\n"
        "    if (tangent::IsInternalBrowser(browser)) {\n"
        "      browser->set_is_session_restore(false);\n"
        "      return;\n"
        "    }\n"
        "\n"
        "    browser->window()->Show();\n"
        "    browser->set_is_session_restore(false);\n",
        "internal space hosts restore hidden",
    ),
    # h. Hand-over seam: after a window's tabs exist, a tagged host is
    #    validated against the workspace catalog and adopted (or closed) by
    #    the workspace service — an explicit callback, never a BrowserList
    #    scan.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      // Sanity check: A restored browser should have an active tab.\n"
        "      // TODO(crbug.com/40662817): Change to DCHECK once we understand\n"
        "      // why some browsers don't have an active tab on startup.\n"
        "      CHECK(browser->tab_strip_model()->GetActiveWebContents());\n"
        "    }\n",
        "      // Sanity check: A restored browser should have an active tab.\n"
        "      // TODO(crbug.com/40662817): Change to DCHECK once we understand\n"
        "      // why some browsers don't have an active tab on startup.\n"
        "      CHECK(browser->tab_strip_model()->GetActiveWebContents());\n"
        "\n"
        "      // Tangent: hand restored hidden space hosts to the workspace\n"
        "      // layer for catalog validation and adoption; a deleted/rebound/\n"
        "      // duplicate record is closed there (deterministic discard).\n"
        "      tangent::MaybeAdoptRestoredSpaceHost(window->extra_data, browser);\n"
        "    }\n",
        "MaybeAdoptRestoredSpaceHost(window->extra_data, browser)",
    ),
    # i. Completion half of the restore gate: adoption above is per-window;
    #    PrepareSpace may materialize only after the entire profile restore
    #    completed successfully.
    (
        "chrome/browser/sessions/session_restore.cc",
        "    SessionRestore::on_session_restored_callbacks()->Notify(\n"
        "        profile_, static_cast<int>(restored_tabs.size()));\n"
        "    return result;\n",
        "    SessionRestore::on_session_restored_callbacks()->Notify(\n"
        "        profile_, static_cast<int>(restored_tabs.size()));\n"
        "    // Tangent: every restored window has now passed the hidden-host adoption\n"
        "    // hand-over above. Only this completion opens the per-profile PrepareSpace\n"
        "    // gate; a read failure leaves it retryable.\n"
        "    tangent::CompleteTangentSessionRestore(profile_, !read_error_);\n"
        "    return result;\n",
        "CompleteTangentSessionRestore(profile_, !read_error_)",
    ),
    # Cmd+N (File > New Window) rides OpenEmptyWindow, which injects the same
    # NTP tab: gate it through the same predicate so a new window opens on
    # the empty-state Landing.
    (
        "chrome/browser/ui/browser_commands.cc",
        '#include "chrome/browser/ui/browser_commands.h"\n',
        '#include "chrome/browser/ui/browser_commands.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_startup.h"\n',
        "tangent_startup.h",
    ),
    (
        "chrome/browser/ui/browser_commands.cc",
        "  if (browser->tab_strip_model()->empty()) {\n"
        "    AddTabAt(browser, GURL(), -1, true);\n"
        "  }\n",
        "  // Tangent: no NTP — a new empty window (Cmd+N) opens with zero\n"
        "  // tabs and shows the active space's empty-state Landing.\n"
        "  if (browser->tab_strip_model()->empty() &&\n"
        "      !tangent::ShouldStartWithZeroTabs(profile)) {\n"
        "    AddTabAt(browser, GURL(), -1, true);\n"
        "  }\n",
        "Cmd+N) opens with zero",
    ),
    # Tangent's focused unit suites (workspace coordinator/state, saved-tab
    # bridge, extension topology) join Chromium's existing unit_tests binary
    # as registered source_set targets, without adding test-only sources to
    # chrome/browser/ui.
    (
        "chrome/test/BUILD.gn",
        '    "//chrome/browser/diagnostics:unit_tests",\n',
        '    "//chrome/browser/diagnostics:unit_tests",\n'
        '    "//components/saved_tab_groups:unit_tests",\n'
        '    "//tangent/browser/extensions:unit_tests",\n'
        '    "//tangent/browser/saved_tabs:unit_tests",\n'
        '    "//tangent/browser/spaces:unit_tests",\n'
        '    "//tangent/browser/ui/views:unit_tests",\n'
        '    "//tangent/browser/workspace:unit_tests",\n',
        "//tangent/browser/extensions:unit_tests",
    ),
    # Tangent's minimal real-BrowserView harness (authority-restoration-plan
    # Phase 1.0): an InProcessBrowserTest-class binary over the production
    # TangentBrowserView/internal-host code, without building the full
    # browser_tests suite. The GPUI dylib is absent under the harness;
    # InitGpuiBridgeMac returns 0 and gpui-gated paths no-op by design.
    (
        "chrome/test/BUILD.gn",
        'if (!is_android) {\n  static_library("webrtc_browser_tests_base") {\n',
        "if (!is_android) {\n"
        '  test("tangent_browser_tests") {\n'
        "    use_xvfb = use_xvfb_in_this_config\n"
        '    configs += [ ":disable_thinlto_cache_flags" ]\n'
        '    defines = [ "HAS_OUT_OF_PROC_TEST_RUNNER" ]\n'
        "    deps = [\n"
        '      ":browser_tests_runner",\n'
        '      ":test_support",\n'
        '      ":test_support_ui",\n'
        '      "//chrome:packed_resources",\n'
        '      "//chrome:resources",\n'
        '      "//chrome:strings",\n'
        '      "//tangent/browser/test:browser_tests",\n'
        "    ]\n"
        "  }\n"
        "\n"
        '  static_library("webrtc_browser_tests_base") {\n',
        'test("tangent_browser_tests")',
    ),
    # Phase 1 steal-prevention seam: internal (hidden) host BrowserViews never bind
    # tab contents into their contents views. One virtual predicate guards
    # the activation bind and all four split-state functions (each before
    # its CHECK); a second hook lets TangentBrowserView own the suppressed
    # contents' visibility (the claims-aware hider, plan 1.2).
    (
        "chrome/browser/ui/views/frame/browser_view.h",
        "  void OnTabDetached(content::WebContents* contents, bool was_active) override;\n",
        "  void OnTabDetached(content::WebContents* contents, bool was_active) override;\n"
        "  // Tangent presentation seam: a window that never presents contents\n"
        "  // (internal hidden hosts) returns false and receives the suppressed\n"
        "  // hook instead of the ContentsWebView bind (docs/tab-model.md §3).\n"
        "  virtual bool ShouldBindActiveContentsToBrowserView();\n"
        "  virtual void OnActiveContentsBindSuppressed(\n"
        "      content::WebContents* new_contents);\n",
        "ShouldBindActiveContentsToBrowserView();",
    ),
    (
        "chrome/browser/ui/views/frame/browser_view.cc",
        "void BrowserView::OnTabDetached(content::WebContents* contents,\n",
        "bool BrowserView::ShouldBindActiveContentsToBrowserView() {\n"
        "  return true;\n"
        "}\n"
        "\n"
        "void BrowserView::OnActiveContentsBindSuppressed(\n"
        "    content::WebContents* new_contents) {}\n"
        "\n"
        "void BrowserView::OnTabDetached(content::WebContents* contents,\n",
        "bool BrowserView::ShouldBindActiveContentsToBrowserView()",
    ),
    (
        "chrome/browser/ui/views/frame/browser_view.cc",
        "    const tabs::TabInterface* active_tab =\n"
        "        tabs::TabInterface::GetFromContents(new_contents);\n"
        "    if (active_tab->IsSplit()) {\n"
        "      ShowSplitView(/*focus_active_view=*/false);\n"
        "    } else {\n",
        "    const tabs::TabInterface* active_tab =\n"
        "        tabs::TabInterface::GetFromContents(new_contents);\n"
        "    // Tangent: internal hidden hosts never bind contents into their\n"
        "    // contents views; the suppressed hook owns visibility instead.\n"
        "    if (!ShouldBindActiveContentsToBrowserView()) {\n"
        "      OnActiveContentsBindSuppressed(new_contents);\n"
        "    } else if (active_tab->IsSplit()) {\n"
        "      ShowSplitView(/*focus_active_view=*/false);\n"
        "    } else {\n",
        "OnActiveContentsBindSuppressed(new_contents);",
    ),
    (
        "chrome/browser/ui/views/frame/browser_view.cc",
        "void BrowserView::ShowSplitView(bool focus_active_view) {\n",
        "void BrowserView::ShowSplitView(bool focus_active_view) {\n"
        "  if (!ShouldBindActiveContentsToBrowserView()) {\n"
        "    // Tangent: a hidden host's MultiContentsView never enters split\n"
        "    // state (docs/tab-model.md §4).\n"
        "    return;\n"
        "  }\n",
        "never enters split",
    ),
    (
        "chrome/browser/ui/views/frame/browser_view.cc",
        "void BrowserView::UpdateActiveTabInSplitView() {\n"
        "  CHECK(multi_contents_view_->IsInSplitView());\n",
        "void BrowserView::UpdateActiveTabInSplitView() {\n"
        "  if (!ShouldBindActiveContentsToBrowserView()) {\n"
        "    return;  // Tangent: hidden hosts hold no split view state.\n"
        "  }\n"
        "  CHECK(multi_contents_view_->IsInSplitView());\n",
        "hidden hosts hold no split view state.",
    ),
    (
        "chrome/browser/ui/views/frame/browser_view.cc",
        "    const std::vector<std::pair<tabs::TabInterface*, int>>& new_tabs) {\n"
        "  CHECK(multi_contents_view_->IsInSplitView());\n",
        "    const std::vector<std::pair<tabs::TabInterface*, int>>& new_tabs) {\n"
        "  if (!ShouldBindActiveContentsToBrowserView()) {\n"
        "    return;  // Tangent: hidden hosts never update split contents.\n"
        "  }\n"
        "  CHECK(multi_contents_view_->IsInSplitView());\n",
        "hidden hosts never update split contents.",
    ),
    (
        "chrome/browser/ui/views/frame/browser_view.cc",
        "bool BrowserView::MaybeUpdateSplitView(content::WebContents* contents) {\n",
        "bool BrowserView::MaybeUpdateSplitView(content::WebContents* contents) {\n"
        "  if (!ShouldBindActiveContentsToBrowserView()) {\n"
        "    return false;  // Tangent: hidden hosts never flip split state.\n"
        "  }\n",
        "hidden hosts never flip split state.",
    ),
    # Dock capability is content-aware and immutable for the DevToolsWindow
    # lifetime. The superseded blanket CanDockDevtools=false tuple is removed
    # by TRANSITIONS above; this decision runs once at Create through the
    # process presentation gateway.
    (
        "chrome/browser/devtools/devtools_window.cc",
        '#include "services/metrics/public/cpp/ukm_source_id.h"\n',
        '#include "services/metrics/public/cpp/ukm_source_id.h"\n'
        '#include "tangent/browser/ui/views/'
        'tangent_devtools_dock_coordinator.h"\n',
        "tangent_devtools_dock_coordinator.h",
    ),
    (
        "chrome/browser/devtools/devtools_ui_controller.cc",
        '#include "chrome/browser/ui/views/frame/scrim_view.h"\n',
        '#include "chrome/browser/ui/views/frame/scrim_view.h"\n'
        '#include "tangent/browser/ui/views/'
        'tangent_devtools_dock_coordinator.h"\n',
        "tangent_devtools_dock_coordinator.h",
    ),
    (
        "chrome/browser/devtools/devtools_ui_controller.cc",
        "  if (it != devtools_web_view_controllers_.end()) {\n"
        "    ContentsContainerView* container_view = it->first;\n"
        "    container_view->devtools_scrim_view()->SetVisible(visible);\n"
        "  }\n"
        "}\n"
        "\n"
        "DevtoolsUIController::DevtoolsWebViewController::DevtoolsWebViewController(\n",
        "  if (it != devtools_web_view_controllers_.end()) {\n"
        "    ContentsContainerView* container_view = it->first;\n"
        "    container_view->devtools_scrim_view()->SetVisible(visible);\n"
        "    return;\n"
        "  }\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "      ->SetScrimVisibility(web_contents, visible);\n"
        "}\n"
        "\n"
        "DevtoolsUIController::DevtoolsWebViewController::DevtoolsWebViewController(\n",
        "->SetScrimVisibility(web_contents, visible)",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "    DevtoolsUIController* devtools_ui_controller =\n"
        "        browser ? DevtoolsUIController::From(browser) : nullptr;\n"
        "    if (!devtools_ui_controller || !devtools_ui_controller->CanDockDevtools()) {\n"
        "      can_dock = false;\n"
        "    }\n",
        "    DevtoolsUIController* devtools_ui_controller =\n"
        "        browser ? DevtoolsUIController::From(browser) : nullptr;\n"
        "    if (!devtools_ui_controller ||\n"
        "        !devtools_ui_controller->CanDockDevtools() ||\n"
        "        !tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "             ->CanDock(inspected_web_contents)) {\n"
        "      can_dock = false;\n"
        "    }\n",
        "->CanDock(inspected_web_contents)",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "#if BUILDFLAG(IS_MAC)\n"
        "    if (browser) {\n"
        "      inspected_browser_session_id = browser->GetSessionID();\n"
        "    }\n"
        "#endif  // BUILDFLAG(IS_MAC)\n",
        "#if BUILDFLAG(IS_MAC)\n"
        "    BrowserWindowInterface* presentation_browser =\n"
        "        tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "            ->PresentationBrowserForContents(inspected_web_contents);\n"
        "    if (presentation_browser) {\n"
        "      inspected_browser_session_id = presentation_browser->GetSessionID();\n"
        "    }\n"
        "#endif  // BUILDFLAG(IS_MAC)\n",
        "presentation_browser->GetSessionID()",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "    BrowserWindowInterface* inspected_browser =\n"
        "        GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "            inspected_web_contents);\n"
        "    DCHECK(inspected_browser);\n"
        "\n"
        "    RegisterModalDialogManager(inspected_browser);\n"
        "\n"
        "    // Tell inspected browser to update splitter and switch to inspected panel.\n"
        "    ui::BaseWindow* inspected_window = inspected_browser->GetWindow();\n",
        "    BrowserWindowInterface* inspected_owner =\n"
        "        GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "            inspected_web_contents);\n"
        "    BrowserWindowInterface* presenting_browser =\n"
        "        tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "            ->PresentationBrowserForContents(inspected_web_contents);\n"
        "    DCHECK(inspected_owner);\n"
        "    if (!presenting_browser || !presenting_browser->GetWindow()) {\n"
        "      // A still-docked frontend with no presenting viewport remains\n"
        "      // hidden; never synthesize an undocked browser as recovery.\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->RequestRefresh(inspected_web_contents);\n"
        "      return;\n"
        "    }\n"
        "\n"
        "    RegisterModalDialogManager(presenting_browser);\n"
        "\n"
        "    // Model activation stays on the owner; visible show/focus and modal\n"
        "    // parenting use the presenting viewport.\n"
        "    ui::BaseWindow* inspected_window = presenting_browser->GetWindow();\n",
        "Model activation stays on the owner",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "    if (auto* devtools_ui_controller =\n"
        "            DevtoolsUIController::From(inspected_browser)) {\n"
        "      devtools_ui_controller->UpdateDevtools(inspected_web_contents);\n"
        "    }\n",
        "    tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "        ->RequestRefresh(inspected_web_contents);\n",
        "TangentDevToolsDockCoordinator::GetInstance()\n"
        "        ->RequestRefresh(inspected_web_contents);",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "  if (!is_docked_ && inspected_browser_session_id_.is_valid()) {\n"
        "    BrowserWindowInterface* const browser =\n"
        "        GlobalBrowserCollection::GetInstance()->FindBrowserWithID(\n"
        "            inspected_browser_session_id_);\n"
        "    if (browser && browser->GetWindow()) {\n"
        "      browser->GetWindow()->Activate();\n"
        "    }\n"
        "  }\n",
        "  if (!is_docked_) {\n"
        "    BrowserWindowInterface* browser =\n"
        "        tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "            ->PresentationBrowserForContents(GetInspectedWebContents());\n"
        "    if (!browser && inspected_browser_session_id_.is_valid()) {\n"
        "      browser = GlobalBrowserCollection::GetInstance()->FindBrowserWithID(\n"
        "          inspected_browser_session_id_);\n"
        "    }\n"
        "    if (browser && browser->GetWindow()) {\n"
        "      browser->GetWindow()->Activate();\n"
        "    }\n"
        "  }\n",
        "PresentationBrowserForContents(GetInspectedWebContents())",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "    if (inspected_tab) {\n"
        "      inspected_tab->GetDelegate()->ActivateContents(inspected_tab);\n"
        "    }\n",
        "    if (inspected_tab) {\n"
        "      // Activate only the owning model; Browser::ActivateContents would\n"
        "      // also focus the hidden owner window before the viewport.\n"
        "      ActivateInspectedTab();\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->ActivatePresentingViewport(inspected_tab);\n"
        "    }\n",
        "ActivatePresentingViewport(inspected_tab)",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "  BrowserWindowInterface* browser =\n"
        "      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "          inspected_contents);\n",
        "  BrowserWindowInterface* browser =\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->PresentationBrowserForContents(inspected_contents);\n",
        "->PresentationBrowserForContents(inspected_contents)",
    ),
    (
        "chrome/browser/devtools/devtools_window_views.cc",
        '#include "content/public/browser/render_process_host.h"\n',
        '#include "content/public/browser/render_process_host.h"\n'
        '#include "tangent/browser/ui/views/'
        'tangent_devtools_dock_coordinator.h"\n',
        "tangent_devtools_dock_coordinator.h",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "BrowserWindow* DevToolsToolboxDelegate::GetInspectedBrowserWindow() {\n"
        "  if (!inspected_web_contents_) {\n"
        "    return nullptr;\n"
        "  }\n"
        "  BrowserWindowInterface* browser =\n"
        "      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "          inspected_web_contents_.get());\n"
        "  return browser ? browser->GetBrowserForMigrationOnly()->window() : nullptr;\n"
        "}\n",
        "BrowserWindow* DevToolsToolboxDelegate::GetInspectedBrowserWindow() {\n"
        "  if (!inspected_web_contents_) {\n"
        "    return nullptr;\n"
        "  }\n"
        "  BrowserWindowInterface* browser =\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->PresentationBrowserForContents(inspected_web_contents_.get());\n"
        "  return browser ? browser->GetBrowserForMigrationOnly()->window() : nullptr;\n"
        "}\n",
        "PresentationBrowserForContents(inspected_web_contents_.get())",
    ),
    (
        "chrome/browser/devtools/devtools_window_views.cc",
        "BrowserWindow* DevToolsWindow::GetInspectedBrowserWindow() {\n"
        "  content::WebContents* inspected_web_contents = GetInspectedWebContents();\n"
        "  if (!inspected_web_contents) {\n"
        "    return nullptr;\n"
        "  }\n"
        "  BrowserWindowInterface* browser =\n"
        "      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "          inspected_web_contents);\n"
        "  return browser ? browser->GetBrowserForMigrationOnly()->window() : nullptr;\n"
        "}\n",
        "BrowserWindow* DevToolsWindow::GetInspectedBrowserWindow() {\n"
        "  content::WebContents* inspected_web_contents = GetInspectedWebContents();\n"
        "  if (!inspected_web_contents) {\n"
        "    return nullptr;\n"
        "  }\n"
        "  BrowserWindowInterface* browser =\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->PresentationBrowserForContents(inspected_web_contents);\n"
        "  return browser ? browser->GetBrowserForMigrationOnly()->window() : nullptr;\n"
        "}\n",
        "PresentationBrowserForContents(inspected_web_contents);",
    ),
    (
        "chrome/browser/devtools/devtools_window_views.cc",
        "void DevToolsWindow::UpdateBrowserWindow() {\n"
        "  content::WebContents* inspected_web_contents = GetInspectedWebContents();\n"
        "  if (!inspected_web_contents) {\n"
        "    return;\n"
        "  }\n"
        "  BrowserWindowInterface* inspected_browser =\n"
        "      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(\n"
        "          inspected_web_contents);\n"
        "  if (!inspected_browser) {\n"
        "    return;\n"
        "  }\n"
        "  if (auto* devtools_ui_controller =\n"
        "          DevtoolsUIController::From(inspected_browser)) {\n"
        "    devtools_ui_controller->UpdateDevtools(inspected_web_contents);\n"
        "  }\n"
        "}\n",
        "void DevToolsWindow::UpdateBrowserWindow() {\n"
        "  // Resize-drag rate: geometry-only, falling back to the serialized\n"
        "  // topology refresh when the binding is not already in place.\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "      ->RequestGeometryUpdate(GetInspectedWebContents());\n"
        "}\n",
        "->RequestGeometryUpdate(GetInspectedWebContents());",
    ),
    (
        "chrome/browser/devtools/devtools_window_testing.h",
        "  void SetInspectedPageBounds(const gfx::Rect& bounds);\n",
        "  void SetInspectedPageBounds(const gfx::Rect& bounds);\n"
        "  void SetIsDocked(bool is_docked);\n",
        "void SetIsDocked(bool is_docked);",
    ),
    (
        "chrome/browser/devtools/devtools_window_testing.cc",
        "void DevToolsWindowTesting::SetInspectedPageBounds(const gfx::Rect& bounds) {\n"
        "  devtools_window_->SetInspectedPageBounds(bounds);\n"
        "}\n",
        "void DevToolsWindowTesting::SetInspectedPageBounds(const gfx::Rect& bounds) {\n"
        "  devtools_window_->SetInspectedPageBounds(bounds);\n"
        "}\n"
        "\n"
        "void DevToolsWindowTesting::SetIsDocked(bool is_docked) {\n"
        "  devtools_window_->SetIsDocked(is_docked);\n"
        "}\n",
        "void DevToolsWindowTesting::SetIsDocked(bool is_docked)",
    ),
    # Logical windows are spaces. Physical creation and bounds/focus mutation
    # have no defined Tangent transition, so reject before stock code creates
    # or commands a Browser window.
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  EXTENSION_FUNCTION_VALIDATE(params);\n\n"
        "  DCHECK(extension() || source_context_type() == mojom::ContextType::kWebUi ||\n",
        "  EXTENSION_FUNCTION_VALIDATE(params);\n\n"
        "  if (extension()) {\n"
        "    std::string tangent_error;\n"
        "    if (tangent::TangentExtensionApi::ShouldRejectWindowCreate(\n"
        "            Profile::FromBrowserContext(browser_context()),\n"
        "            &tangent_error)) {\n"
        "      return RespondNow(Error(std::move(tangent_error)));\n"
        "    }\n"
        "  }\n\n"
        "  DCHECK(extension() || source_context_type() == mojom::ContextType::kWebUi ||\n",
        "ShouldRejectWindowCreate",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  EXTENSION_FUNCTION_VALIDATE(params);\n\n"
        "  WindowController* window_controller = nullptr;\n"
        "  std::string error;\n",
        "  EXTENSION_FUNCTION_VALIDATE(params);\n\n"
        "  std::string error;\n"
        "  if (extension() &&\n"
        "      tangent::TangentExtensionApi::ShouldRejectWindowUpdate(\n"
        "          Profile::FromBrowserContext(browser_context()),\n"
        "          params->window_id, include_incognito_information(),\n"
        "          &error)) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n\n"
        "  WindowController* window_controller = nullptr;\n",
        "ShouldRejectWindowUpdate",
    ),
    # Tangent: windows.remove on a logical SPACE window is rejected
    # — space lifecycle belongs to
    # Tangent's UI, never to an extension call. Without this guard the wired
    # ResolveWindow hands WindowsRemoveFunction the hidden space host and
    # Close() would tear it down.
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "ExtensionFunction::ResponseAction WindowsRemoveFunction::Run() {\n"
        "  std::optional<windows::Remove::Params> params =\n"
        "      windows::Remove::Params::Create(args());\n"
        "  EXTENSION_FUNCTION_VALIDATE(params);\n",
        "ExtensionFunction::ResponseAction WindowsRemoveFunction::Run() {\n"
        "  std::optional<windows::Remove::Params> params =\n"
        "      windows::Remove::Params::Create(args());\n"
        "  EXTENSION_FUNCTION_VALIDATE(params);\n"
        "\n"
        "  {\n"
        "    // Tangent: a logical SPACE window may not be removed by an\n"
        "    // extension (extension-model.md §4).\n"
        "    std::string tangent_error;\n"
        "    if (tangent::TangentExtensionApi::ShouldRejectWindowRemove(\n"
        "            Profile::FromBrowserContext(browser_context()),\n"
        "            params->window_id, include_incognito_information(),\n"
        "            &tangent_error)) {\n"
        "      return RespondNow(Error(std::move(tangent_error)));\n"
        "    }\n"
        "  }\n",
        "ShouldRejectWindowRemove",
    ),
    # Tangent: nil-hitTest draggable regions swallow scrollWheel too — AppKit
    # routes scrolls through the same hitTest that enables native drag, so the
    # space-switch swipe (a phase-encoded scroll stream forwarded to GPUI) died
    # wherever the drag zones live.
    # Same shape as the right-click forwarding above: manually forward scrolls
    # through the content view so the full Began/Changed/Ended/momentum stream
    # reaches the views pipeline while left-drag stays native.
    (
        "components/remote_cocoa/app_shim/native_widget_mac_nswindow.mm",
        "  // Draggable regions only respond to left-click dragging, but the system will\n",
        "  // Tangent: draggable regions must not swallow scroll/swipe phases — the\n"
        "  // space-switch swipe is a scroll stream that must reach the views\n"
        "  // pipeline (and GPUI) even where hitTest returns nil for native drag.\n"
        "  if (type == NSEventTypeScrollWheel &&\n"
        "      NSPointInRect(event.locationInWindow, self.contentLayoutRect) &&\n"
        "      [[self contentView] hitTest:event.locationInWindow] == nil) {\n"
        "    [[self contentView] scrollWheel:event];\n"
        "    return;\n"
        "  }\n"
        "\n"
        "  // Draggable regions only respond to left-click dragging, but the system will\n",
        "must not swallow scroll/swipe phases",
    ),
    # Permanent space hosts are real normal Browsers for Chromium ownership,
    # but they are not user-visible windows and must never leak into session
    # sync or stock recently-closed state.
    (
        "chrome/browser/ui/sync/browser_synced_window_delegate.cc",
        '#include "components/sync/base/features.h"\n',
        '#include "components/sync/base/features.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/tangent_headless_registry.h",
    ),
    (
        "chrome/browser/ui/sync/browser_synced_window_delegate.cc",
        "bool BrowserSyncedWindowDelegate::ShouldSync() const {\n",
        "bool BrowserSyncedWindowDelegate::ShouldSync() const {\n"
        "  if (tangent::IsInternalBrowser(&*browser_)) {\n"
        "    return false;\n"
        "  }\n",
        "tangent::IsInternalBrowser(&*browser_)",
    ),
    (
        "chrome/browser/ui/sync/browser_synced_window_delegates_getter.cc",
        '#include "components/sync_sessions/synced_window_delegate.h"\n',
        '#include "components/sync_sessions/synced_window_delegate.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/tangent_headless_registry.h",
    ),
    (
        "chrome/browser/ui/sync/browser_synced_window_delegates_getter.cc",
        "        if (browser->GetProfile() != profile_) {\n",
        "        if (browser->GetProfile() != profile_ ||\n"
        "            tangent::IsInternalBrowser(browser)) {\n",
        "tangent::IsInternalBrowser(browser)",
    ),
    (
        "chrome/browser/ui/browser_tab_strip_model_delegate.cc",
        '#include "chrome/browser/ui/browser_tab_strip_model_delegate.h"\n',
        '#include "chrome/browser/ui/browser_tab_strip_model_delegate.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/tangent_headless_registry.h",
    ),
    (
        "chrome/browser/ui/browser_tab_strip_model_delegate.cc",
        "  return browser_->profile() && !browser_->profile()->IsOffTheRecord();\n",
        "  // Tangent: permanent space hosts DO record closed tabs — stock\n"
        "  // TabRestoreService is the closed-tab journal after the SessionService\n"
        "  // cutover (docs/tab-model.md). Parking/legacy internal containers stay\n"
        "  // excluded.\n"
        "  const tangent::InternalBrowserRole tangent_role =\n"
        "      tangent::GetInternalBrowserRole(browser_->session_id().id());\n"
        "  return browser_->profile() && !browser_->profile()->IsOffTheRecord() &&\n"
        "         (tangent_role == tangent::InternalBrowserRole::kNone ||\n"
        "          tangent_role == tangent::InternalBrowserRole::kSpace);\n",
        "stock\n  // TabRestoreService is the closed-tab journal",
    ),
    (
        "chrome/browser/ui/browser.cc",
        "  if (tab_restore_service && notify_restore_service) {\n",
        "  if (tab_restore_service && notify_restore_service &&\n"
        "      !tangent::IsInternalBrowser(this) &&\n"
        "      !tangent::IsEphemeralViewportBrowser(this)) {\n",
        "notify_restore_service &&\n"
        "      !tangent::IsInternalBrowser(this) &&\n"
        "      !tangent::IsEphemeralViewportBrowser(this)",
    ),
    # ---- Per-profile favorites host ----
    # The hunks below extend the ALREADY-APPLIED SessionService-cutover edits
    # above (they anchor on that patched text, so they apply cleanly to both
    # a freshly wired tree and one carrying the earlier markers). A hidden
    # kFavoritesHost Browser per profile persists/restores exactly like a
    # kSpace host: tagged window extra data, hidden restore, hand-over to the
    # workspace layer for adoption.
    # a2. Hidden-window bookkeeping covers every session-tagged internal
    # role. The replacement RETAINS the original hunk's applied-marker phrase
    # ("hidden space hosts never participate in visible-window") so re-runs
    # keep skipping the space hunk above.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      // Tangent: hidden space hosts never participate in visible-window\n"
        "      // bookkeeping.\n"
        "      if (tangent::IsSpaceSessionWindow(window->extra_data)) {\n",
        "      // Tangent: hidden space hosts never participate in visible-window\n"
        "      // bookkeeping — nor favorites hosts (any session-tagged internal\n"
        "      // role).\n"
        "      if (tangent::IsTangentInternalSessionWindow(window->extra_data)) {\n",
        "nor favorites hosts (any session-tagged internal",
    ),
    # b2. Never merge any internal host's tabs into the visible browser.
    (
        "chrome/browser/sessions/session_restore.cc",
        "          !tangent::IsSpaceSessionWindow(window->extra_data) &&\n"
        "          ShouldRestoreToExistingBrowser()) {\n",
        "          !tangent::IsTangentInternalSessionWindow(window->extra_data) &&\n"
        "          ShouldRestoreToExistingBrowser()) {\n",
        "!tangent::IsTangentInternalSessionWindow(window->extra_data) &&\n"
        "          ShouldRestoreToExistingBrowser()",
    ),
    # c2. Never promote any internal host to a visible show state.
    (
        "chrome/browser/sessions/session_restore.cc",
        "        if (!has_visible_browser &&\n"
        "            !tangent::IsSpaceSessionWindow(window->extra_data)) {\n",
        "        if (!has_visible_browser &&\n"
        "            !tangent::IsTangentInternalSessionWindow(window->extra_data)) {\n",
        "!has_visible_browser &&\n"
        "            !tangent::IsTangentInternalSessionWindow(window->extra_data)",
    ),
    # d2. Creation-time identity for restored favorites hosts (no SpaceId —
    #     the owning profile IS the identity).
    (
        "chrome/browser/sessions/session_restore.cc",
        "    if (tangent::IsSpaceSessionWindow(extra_data)) {\n"
        "      params.tangent_internal_browser_role =\n"
        "          static_cast<int32_t>(tangent::InternalBrowserRole::kSpace);\n"
        "      params.tangent_space_id =\n"
        "          tangent::SpaceUuidForSessionWindow(extra_data);\n"
        "    }\n",
        "    if (tangent::IsSpaceSessionWindow(extra_data)) {\n"
        "      params.tangent_internal_browser_role =\n"
        "          static_cast<int32_t>(tangent::InternalBrowserRole::kSpace);\n"
        "      params.tangent_space_id =\n"
        "          tangent::SpaceUuidForSessionWindow(extra_data);\n"
        "    } else if (tangent::IsFavoritesSessionWindow(extra_data)) {\n"
        "      params.tangent_internal_browser_role = static_cast<int32_t>(\n"
        "          tangent::InternalBrowserRole::kFavoritesHost);\n"
        "    }\n",
        "tangent::InternalBrowserRole::kFavoritesHost);",
    ),
    # Rebuild re-emit for the favorites-host tag (same compaction hazard as
    # the space-host tags: an untagged restored host becomes a visible
    # window). Anchored on the tail of the applied space-host block, INSIDE
    # the same kSessionRestore gate.
    (
        "chrome/browser/sessions/session_service_base.cc",
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->session_id(),\n"
        "              tangent::kSessionWindowSpaceUuidKey,\n"
        "              tangent_info->space_id));\n"
        "    }\n"
        "  }\n",
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->session_id(),\n"
        "              tangent::kSessionWindowSpaceUuidKey,\n"
        "              tangent_info->space_id));\n"
        "    }\n"
        "    if (const tangent::InternalBrowserInfo* tangent_info =\n"
        "            tangent::GetInternalBrowserInfo(browser->session_id().id());\n"
        "        tangent_info &&\n"
        "        tangent_info->role ==\n"
        "            tangent::InternalBrowserRole::kFavoritesHost) {\n"
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->session_id(),\n"
        "              tangent::kSessionWindowRoleKey,\n"
        "              tangent::kSessionWindowRoleFavoritesValue));\n"
        "    }\n"
        "  }\n",
        "tangent::kSessionWindowRoleFavoritesValue));",
    ),
    # Write side: BrowserWindowFeatures owns a TangentWindowTagController for
    # BOTH session-persisted internal roles (the controller itself picks the
    # tangent.role value from the registry).
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "    if (tangent::GetInternalBrowserRole(browser->GetSessionID().id()) ==\n"
        "        tangent::InternalBrowserRole::kSpace) {\n"
        "      tangent_window_tag_controller_ =\n",
        "    if (const tangent::InternalBrowserRole tangent_role =\n"
        "            tangent::GetInternalBrowserRole(browser->GetSessionID().id());\n"
        "        tangent_role == tangent::InternalBrowserRole::kSpace ||\n"
        "        tangent_role == tangent::InternalBrowserRole::kFavoritesHost) {\n"
        "      tangent_window_tag_controller_ =\n",
        "tangent_role == tangent::InternalBrowserRole::kFavoritesHost",
    ),
    # Chromium's signer enumerates nested dylibs explicitly and provides no
    # CodeSignConfig extension point for this local list. Keep the sole
    # unavoidable stock delta declarative here: an unsigned GPUI dylib would
    # fail library validation/notarisation even though GN put it in the
    # correct atomic-update directory.
    (
        "chrome/installer/mac/signing/parts.py",
        "    dylibs = [\n"
        "        'libEGL.dylib',\n"
        "        'libGLESv2.dylib',\n"
        "        'libvk_swiftshader.dylib',\n"
        "    ]\n",
        "    dylibs = [\n"
        "        'libEGL.dylib',\n"
        "        'libGLESv2.dylib',\n"
        "        'libvk_swiftshader.dylib',\n"
        "        # Tangent's GPUI chrome lives in the versioned framework so\n"
        "        # its code signature and update lifetime match Chromium's\n"
        "        # other private dylibs.\n"
        "        'libtangent_ui.dylib',\n"
        "    ]\n",
        "'libtangent_ui.dylib'",
    ),
    # Bundle data propagates through every transitive dependency of a
    # create_bundle target, so attaching this to a shared browser library
    # would also copy the dylib into helper apps. The framework bundle is the
    # one atomic-update owner and therefore the one explicit consumer.
    (
        "chrome/BUILD.gn",
        '      "//components/privacy_sandbox/privacy_sandbox_attestations/preload:component_bundle",\n'
        "    ]\n",
        '      "//components/privacy_sandbox/privacy_sandbox_attestations/preload:component_bundle",\n'
        '      "//tangent/browser/ui/views:tangent_ui_bundle_data",\n'
        "    ]\n",
        "//tangent/browser/ui/views:tangent_ui_bundle_data",
    ),
    # Crashpad endpoint: the config is applied only to the macOS chrome_dll
    # target that compiles ChromeCrashReporterClient. Merely compiling the URL
    # does not enable upload; consent remains a separate D9 build arg.
    (
        "chrome/BUILD.gn",
        '  target(_dll_target_type, "chrome_dll") {\n'
        "    visibility = [\n",
        '  target(_dll_target_type, "chrome_dll") {\n'
        '    configs += [ "//tangent/crash:client_config" ]\n'
        "\n"
        "    visibility = [\n",
        "//tangent/crash:client_config",
    ),
    (
        "chrome/app/chrome_crash_reporter_client.h",
        "  bool GetCollectStatsConsent() override;\n",
        "  bool GetCollectStatsConsent() override;\n"
        "\n"
        "  // Tangent: Crashpad upload destination. The independently gated\n"
        "  // consent method below remains authoritative for whether it is used.\n"
        "  std::string GetUploadUrl() override;\n",
        "Tangent: Crashpad upload destination",
    ),
    (
        "chrome/app/chrome_crash_reporter_client.cc",
        '#elif BUILDFLAG(IS_MAC)\n'
        '  product_info->product_name = "Chrome_Mac";\n'
        '#elif BUILDFLAG(IS_WIN)\n'
        '  product_info->product_name = "Chrome";\n'
        '#else\n'
        '  NOTREACHED();\n'
        '#endif\n'
        '\n'
        '  product_info->version = UpdaterVersion();\n',
        '#elif BUILDFLAG(IS_MAC)\n'
        '#if defined(TANGENT_CRASH_REPORT_URL)\n'
        '  product_info->product_name = "Tangent_Mac";\n'
        '#else\n'
        '  product_info->product_name = "Chrome_Mac";\n'
        '#endif\n'
        '#elif BUILDFLAG(IS_WIN)\n'
        '  product_info->product_name = "Chrome";\n'
        '#else\n'
        '  NOTREACHED();\n'
        '#endif\n'
        '\n'
        '#if defined(TANGENT_RELEASE_VERSION)\n'
        '  product_info->version = TANGENT_RELEASE_VERSION;\n'
        '#else\n'
        '  product_info->version = UpdaterVersion();\n'
        '#endif\n',
        'product_info->product_name = "Tangent_Mac"',
    ),
    (
        "chrome/app/chrome_crash_reporter_client.cc",
        "bool ChromeCrashReporterClient::GetCollectStatsConsent() {\n",
        "std::string ChromeCrashReporterClient::GetUploadUrl() {\n"
        "#if defined(TANGENT_CRASH_REPORT_URL)\n"
        "  return TANGENT_CRASH_REPORT_URL;\n"
        "#else\n"
        "  return crash_reporter::CrashReporterClient::GetUploadUrl();\n"
        "#endif\n"
        "}\n"
        "\n"
        "bool ChromeCrashReporterClient::GetCollectStatsConsent() {\n"
        "#if defined(TANGENT_CRASH_REPORTING_ENABLED)\n"
        "  // This macro may be defined only after the project accepts\n"
        "  // Chromium's existing combined usage-statistics/crash consent UX.\n"
        "  return GoogleUpdateSettings::GetCollectStatsConsent();\n"
        "#endif\n",
        "std::string ChromeCrashReporterClient::GetUploadUrl()",
    ),
]


def reflowed_marker_present(marker: str, text: str) -> bool:
    """Whether `marker` is present once line wrapping is ignored.

    A wired tree gets clang-formatted, and the formatter reflows our inserted
    calls: `"group", &error` becomes `"group",\\n            &error`. An exact
    containment test then reports NOT-applied on a tree that is in fact fully
    wired, and since the anchor is gone too the run dies with a misleading
    "Upstream changed". That made this script single-shot -- it could wire a
    pristine checkout but not re-run to add newly captured hunks, which is
    exactly what you do after pulling wiring from another branch.

    This is deliberately consulted ONLY when the exact marker is absent AND the
    anchor is absent. Several markers are quotations of stock code that the
    replacement merely relocates, so a whitespace-insensitive test applied
    up front matches pristine input and silently skips real work -- exactly
    the false "already applied" that would leave a hunk unwired. Anchors are
    always matched exactly, because insertion is a literal substitution.
    """
    collapse = lambda value: re.sub(r"\s+", " ", value).strip()
    return collapse(marker) in collapse(text)


def main() -> int:
    if len(sys.argv) > 2:
        print(f"usage: {pathlib.Path(sys.argv[0]).name} [chromium-src]", file=sys.stderr)
        return 2

    src = (
        pathlib.Path(sys.argv[1]).resolve()
        if len(sys.argv) == 2
        else PROJECT_ROOT / "chromium/src"
    )
    if not (src / "chrome").is_dir():
        print(f"ERROR: Chromium source not found at {src}", file=sys.stderr)
        return 1

    for patch_name, marker_path, applied_marker in PATCHES:
        if applied_marker in (src / marker_path).read_text():
            print(f"already applied: {patch_name} ({applied_marker})")
            continue
        patch_path = pathlib.Path(__file__).resolve().parent / patch_name
        result = subprocess.run(
            ["git", "apply", "--whitespace=nowarn", str(patch_path)],
            cwd=src,
            text=True,
            capture_output=True,
        )
        if result.returncode != 0:
            print(f"ERROR: failed to apply {patch_name}")
            if result.stdout:
                print(result.stdout)
            if result.stderr:
                print(result.stderr, file=sys.stderr)
            print("Upstream changed; refresh the tracked patch.")
            return 1
        print(f"patched: {patch_name}")

    for rel_path, old_text, new_text in TRANSITIONS:
        path = src / rel_path
        text = path.read_text()
        if old_text not in text:
            print(f"transition not needed: {rel_path}")
            continue
        path.write_text(text.replace(old_text, new_text, 1))
        print(f"transitioned: {rel_path}")

    for rel_path, anchor, insertion, applied_marker in EDITS:
        path = src / rel_path
        text = path.read_text()
        if applied_marker in text:
            print(f"already applied: {rel_path} ({applied_marker})")
            continue
        if anchor not in text:
            if reflowed_marker_present(applied_marker, text):
                print(f"already applied (reflowed): {rel_path} "
                      f"({applied_marker})")
                continue
            print(f"ERROR: anchor not found in {rel_path}:\n{anchor!r}")
            print("Upstream changed; update this script's anchors.")
            return 1
        path.write_text(text.replace(anchor, insertion, 1))
        print(f"patched: {rel_path}")

    removal_script = pathlib.Path(__file__).resolve().parent / (
        "remove-profile-signin-sync-surfaces.py")
    result = subprocess.run(
        [sys.executable, str(removal_script), str(src)],
        text=True,
        capture_output=True,
    )
    if result.returncode != 0:
        print(result.stdout, end="")
        print(result.stderr, end="", file=sys.stderr)
        return result.returncode
    print(result.stdout, end="")

    surface_removal_script = pathlib.Path(__file__).resolve().parent / (
        "remove-bookmark-ntp-download-surfaces.py")
    result = subprocess.run(
        [sys.executable, str(surface_removal_script), str(src)],
        text=True,
        capture_output=True,
    )
    if result.returncode != 0:
        print(result.stdout, end="")
        print(result.stderr, end="", file=sys.stderr)
        return result.returncode
    print(result.stdout, end="")
    print("done — rebuild with: autoninja -C out/Tangent chrome")
    return 0


if __name__ == "__main__":
    sys.exit(main())
