#!/usr/bin/env python3
"""Wire TangentBrowserView into the Chromium build (Phase 2).

Idempotent, anchored on exact strings from the 156.0.8078.74 tree.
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
#
# Emptied at every Chromium pin bump: a bump re-pins from a pristine tree
# (docs/chromium-upgrade.md), so no already-wired tree is left to migrate.
TRANSITIONS = [
    # The docked split's geometry is GPUI's: UpdateBrowserWindow no longer
    # carries a stock resizing strategy to the presenter.
    (
        "chrome/browser/devtools/devtools_window_views.cc",
        "  // Resize-drag rate: geometry-only, falling back to the serialized\n"
        "  // topology refresh when the binding is not already in place.\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "      ->RequestGeometryUpdate(GetInspectedWebContents());\n",
        "  // Dock topology only: in a Tangent viewport the split's geometry is\n"
        "  // GPUI's, and no stock strategy reaches the presenter.\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "      ->RequestRefresh(GetInspectedWebContents());\n",
    ),
    # the viewport key is read for every restored record, not only
    # the tabless ones.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      // Tangent: a viewport shell record restores its window and the\n"
        "      // space it showed; it never holds tabs, so the tab steps below do\n"
        "      // not apply (the load kept it only for its viewport key).\n"
        "      if (window->tabs.empty()) {\n"
        "        tangent::RestoreViewportShell(window->extra_data,\n"
        "                                      tangent::BrowserForInterface(browser));\n"
        "        if (browser != browser_) {\n",
        "      // Tangent: every record's viewport key is read, whether or not it\n"
        "      // holds tabs, so a shell that held a tab keeps its space.\n"
        "      tangent::RestoreViewportShell(window->extra_data,\n"
        "                                    tangent::BrowserForInterface(browser));\n"
        "      // A viewport shell record restores its window and the space it\n"
        "      // showed; it never holds tabs, so the tab steps below do not apply\n"
        "      // (the load kept it only for its viewport key).\n"
        "      if (window->tabs.empty()) {\n"
        "        if (browser != browser_) {\n",
    ),
    # restored identities pass the admission rule, not a bare attach.
    (
        "chrome/browser/ui/browser_tabrestore.cc",
        '#include "ui/gfx/range/range.h"\n'
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n',
        '#include "ui/gfx/range/range.h"\n'
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n'
        '#include "tangent/browser/session/tangent_tab_restore_scope.h"\n',
    ),
    (
        "chrome/browser/ui/browser_tabrestore.cc",
        "  // TabStripModel; reconciliation is validation, never assignment.\n"
        "  tangent::TangentTabId::RestoreFromExtraData(web_contents.get(),\n"
        "                                              extra_data);\n",
        "  // TabStripModel; reconciliation is validation, never assignment.\n"
        "  // A favorite's identity is admitted only into the favorites host.\n"
        "  tangent::AdmitRestoredTabIdentity(browser, web_contents.get(),\n"
        "                                    extra_data);\n",
    ),
    # SF-JS: a transplanted pane is foremost while its viewport is the last
    # active browser, as a stock tab is; the dialog's own sheet takes key.
    (
        "chrome/browser/ui/javascript_dialogs/javascript_tab_modal_dialog_manager_delegate_desktop.cc",
        "    // the exact claiming viewport, then require its physical widget to be the\n"
        "    // active/frontmost browser window before allowing page-modal UI.\n"
        "    const tangent::DisplayContext context =\n"
        "        tangent::DisplayContextRegistry::GetInstance()->ForContents(\n"
        "            web_contents_);\n"
        "    BrowserView* viewport_view =\n"
        "        context.viewport_browser\n"
        "            ? BrowserView::GetBrowserViewForBrowser(\n"
        "                  context.viewport_browser.get())\n"
        "            : nullptr;\n"
        "    return context.contents == web_contents_ && viewport_view &&\n"
        "           viewport_view->GetWidget() &&\n"
        "           viewport_view->GetWidget()->IsActive();\n",
        "    // the exact claiming viewport and require it to be the last active\n"
        "    // browser, as below for a stock tab. Not the active one: the dialog's\n"
        "    // own sheet takes key from it, and so does another app, and neither\n"
        "    // switches the user away from the tab.\n"
        "    const tangent::DisplayContext context =\n"
        "        tangent::DisplayContextRegistry::GetInstance()->ForContents(\n"
        "            web_contents_);\n"
        "    return context.contents == web_contents_ && context.viewport_browser &&\n"
        "           static_cast<BrowserWindowInterface*>(\n"
        "               context.viewport_browser.get()) ==\n"
        "               GetLastActiveBrowserWindowInterfaceWithAnyProfile();\n",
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
        "  if ([view.identifier\n"
        "          isEqualToString:remote_cocoa::kOpaqueFrameBackgroundViewIdentifier]) {\n"
        "    return true;\n"
        "  }\n"
        "\n"
        "  return false;\n"
        "}\n"
        "\n"
        "}  // namespace\n",
        "  if ([view.identifier\n"
        "          isEqualToString:remote_cocoa::kOpaqueFrameBackgroundViewIdentifier]) {\n"
        "    return true;\n"
        "  }\n"
        "\n"
        "  return false;\n"
        "}\n"
        "\n"
        "// Tangent: a host view answering -tangentBelowCompositor is the GPUI\n"
        "// UNDERLAY (tangent/docs/peek.md 13.12, the sandwich model). It sorts BELOW\n"
        "// the views compositor (web content composites over it) and ABOVE background\n"
        "// effect views (the desktop backdrop stays behind it). Without this the\n"
        "// generic rule in SubviewSorter sorts every unaffiliated view above the\n"
        "// compositor, which is what keeps the GPUI OVERLAY frontmost.\n"
        "bool IsTangentUnderlayView(NSView* view) {\n"
        '  return [view respondsToSelector:NSSelectorFromString(@"tangentBelowCompositor")];\n'
        "}\n"
        "\n"
        "}  // namespace\n",
        "IsTangentUnderlayView(NSView* view)",
    ),
    (
        "components/remote_cocoa/app_shim/native_widget_ns_window_bridge.mm",
        "  if (lhs_is_bg != rhs_is_bg) {\n"
        "    return lhs_is_bg ? NSOrderedAscending : NSOrderedDescending;\n"
        "  }\n",
        "  if (lhs_is_bg != rhs_is_bg) {\n"
        "    return lhs_is_bg ? NSOrderedAscending : NSOrderedDescending;\n"
        "  }\n"
        "  // Tangent: the GPUI underlay (IsTangentUnderlayView) sorts between the\n"
        "  // background effect views and the compositor, in the same symmetric form.\n"
        "  bool lhs_underlay = IsTangentUnderlayView(lhs);\n"
        "  bool rhs_underlay = IsTangentUnderlayView(rhs);\n"
        "  if (lhs_underlay != rhs_underlay) {\n"
        "    return lhs_underlay ? NSOrderedAscending : NSOrderedDescending;\n"
        "  }\n",
        "bool lhs_underlay = IsTangentUnderlayView(lhs);",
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
        "  if (web_contents->IsPrivileged()) {\n"
        "    return false;\n"
        "  }\n"
        "\n"
        "  // This block gives the Contextual Tasks feature",
        "  if (web_contents->IsPrivileged()) {\n"
        "    return false;\n"
        "  }\n"
        "\n"
        "  if (tangent::MaybeOpenPeekForNewWindow(\n"
        "          opener, target_url, disposition, user_gesture, is_form_submission,\n"
        "          was_initiated_by_link_click)) {\n"
        "    return false;\n"
        "  }\n"
        "\n"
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
    # Retired: TangentBrowserView no longer overrides GetFindBarBoundingBox
    # (find in page is an owned surface, TangentFindBar, so no FindBarHost is
    # created). Drop this tuple at the next pin bump, which re-pins from a
    # pristine tree; until then it stays so the wired tree needs no
    # transition, which would recompile everything that includes
    # browser_view.h.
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
        '#include "chrome/browser/ui/browser.h"\n'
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
        "    // the exact claiming viewport and require it to be the last active\n"
        "    // browser, as below for a stock tab. Not the active one: the dialog's\n"
        "    // own sheet takes key from it, and so does another app, and neither\n"
        "    // switches the user away from the tab.\n"
        "    const tangent::DisplayContext context =\n"
        "        tangent::DisplayContextRegistry::GetInstance()->ForContents(\n"
        "            web_contents_);\n"
        "    return context.contents == web_contents_ && context.viewport_browser &&\n"
        "           static_cast<BrowserWindowInterface*>(\n"
        "               context.viewport_browser.get()) ==\n"
        "               GetLastActiveBrowserWindowInterfaceWithAnyProfile();\n"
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
        "  view = browser->GetType() == BrowserWindowInterface::TYPE_NORMAL &&\n"
        "                 !browser->GetProfile()->IsGuestSession()\n"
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
        '#include "tangent/browser/tangent_browser_for_interface.h"\n'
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
        "void SwitchToGuestProfile(\n"
        "    base::OnceCallback<void(BrowserWindowInterface*)> callback) {\n"
        "  SwitchToProfile(ProfileManager::GetGuestProfilePath(),\n"
        "                  /*always_create=*/false, std::move(callback));\n"
        "}\n",
        "void SwitchToGuestProfile(\n"
        "    base::OnceCallback<void(BrowserWindowInterface*)> callback) {\n"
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
        "    <cr-icon\n"
        '        icon="${this.webuiRoundedIconsEnabled_\n'
        "            ? 'profiles:account-box'\n"
        '            : \'profiles:account-box-old\'}" slot="prefix-icon"></cr-icon>\n'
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
        "  return command_updater_->SupportsCommand(id);\n"
        "}\n"
        "\n"
        "bool BrowserCommandController::IsCommandEnabled(int id) const {\n"
        "  return command_updater_->IsCommandEnabled(id);\n"
        "}\n",
        "bool BrowserCommandController::SupportsCommand(int id) const {\n"
        "  // Tangent's own commands (Rust's command table) run in its chrome,\n"
        "  // and only a Browser with one supports them.\n"
        "  if (tangent::IsTangentOwnCommand(id)) {\n"
        "    return tangent::RunsTangentCommands(\n"
        "        tangent::BrowserForInterface(browser_));\n"
        "  }\n"
        "  // Route command capability through the displayed owner too; callers may\n"
        "  // consult support/enablement without attempting execution.\n"
        "  Browser* const browser = tangent::BrowserForInterface(browser_);\n"
        "  Browser* command_browser = tangent::BrowserForUnhandledCommand(browser, id);\n"
        "  if (!command_browser) {\n"
        "    return false;\n"
        "  }\n"
        "  if (command_browser != browser) {\n"
        "    const BrowserCommandController* command_controller =\n"
        "        BrowserCommandController::From(command_browser);\n"
        "    return command_controller && command_controller->SupportsCommand(id);\n"
        "  }\n"
        "  return command_updater_->SupportsCommand(id);\n"
        "}\n"
        "\n"
        "bool BrowserCommandController::IsCommandEnabled(int id) const {\n"
        "  if (tangent::IsTangentOwnCommand(id)) {\n"
        "    return tangent::RunsTangentCommands(\n"
        "        tangent::BrowserForInterface(browser_));\n"
        "  }\n"
        "  Browser* const browser = tangent::BrowserForInterface(browser_);\n"
        "  Browser* command_browser = tangent::BrowserForUnhandledCommand(browser, id);\n"
        "  if (!command_browser) {\n"
        "    return false;\n"
        "  }\n"
        "  if (command_browser != browser) {\n"
        "    const BrowserCommandController* command_controller =\n"
        "        BrowserCommandController::From(command_browser);\n"
        "    return command_controller && command_controller->IsCommandEnabled(id);\n"
        "  }\n"
        "  return command_updater_->IsCommandEnabled(id);\n"
        "}\n",
        "Route command capability through the displayed owner too",
    ),
    (
        "chrome/browser/ui/browser_command_controller.cc",
        "    std::optional<actions::ActionInvocationContext> context,\n"
        "    base::TimeTicks time_stamp) {\n"
        "  if (!SupportsCommand(id) || !IsCommandEnabled(id)) {\n",
        "    std::optional<actions::ActionInvocationContext> context,\n"
        "    base::TimeTicks time_stamp) {\n"
        "  // Tangent owns a small set of browser-chrome semantics. Offer those\n"
        "  // before source-window enablement, then route every remaining command\n"
        "  // through the Browser that owns the displayed WebContents.\n"
        "  Browser* const browser = tangent::BrowserForInterface(browser_);\n"
        "  if (tangent::MaybeHandleBrowserCommand(browser, id)) {\n"
        "    return true;\n"
        "  }\n"
        "  // A Tangent command no Tangent window took has no Chromium meaning.\n"
        "  if (tangent::IsTangentOwnCommand(id)) {\n"
        "    return false;\n"
        "  }\n"
        "\n"
        "  Browser* command_browser = tangent::BrowserForUnhandledCommand(browser, id);\n"
        "  if (!command_browser) {\n"
        "    return false;\n"
        "  }\n"
        "  if (command_browser != browser) {\n"
        "    BrowserCommandController* command_controller =\n"
        "        BrowserCommandController::From(command_browser);\n"
        "    return command_controller &&\n"
        "           command_controller->ExecuteCommandWithDisposition(\n"
        "               id, disposition, std::move(context), time_stamp);\n"
        "  }\n"
        "\n"
        "  if (!SupportsCommand(id) || !IsCommandEnabled(id)) {\n",
        "tangent::MaybeHandleBrowserCommand(browser, id)",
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
        "chrome/browser/ui/browser_window/public/create_browser_window.h",
        "  bool should_trigger_session_restore = true;\n",
        "  bool should_trigger_session_restore = true;\n"
        "\n"
        "  // Tangent infrastructure role. 0 = user-visible Browser, 1 =\n"
        "  // permanent space host, 2 = per-profile favorites host, 3 =\n"
        "  // sealed Incognito viewport, 4 = session-omitted Peek host. Kept as\n"
        "  // an integer so upstream Browser has no dependency on Tangent's\n"
        "  // role enum; tangent_headless_registry.h is the contract.\n"
        "  int32_t tangent_internal_browser_role = 0;\n"
        "  std::string tangent_space_id;\n"
        "  std::string tangent_peek_anchor_tab_id;\n"
        "  uint64_t tangent_peek_generation = 0;\n",
        "int32_t tangent_internal_browser_role = 0;",
    ),
    (
        "chrome/browser/ui/browser.cc",
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        '#include "tangent/browser/ui/tangent_commands.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/tangent_headless_registry.h",
    ),
    (
        "chrome/browser/ui/browser_window/internal/create_browser_window_non_android.cc",
        "  clone.focused_tab_group_id = focused_tab_group_id;\n",
        "  clone.focused_tab_group_id = focused_tab_group_id;\n"
        "  clone.tangent_internal_browser_role = tangent_internal_browser_role;\n"
        "  clone.tangent_space_id = tangent_space_id;\n"
        "  clone.tangent_peek_anchor_tab_id = tangent_peek_anchor_tab_id;\n"
        "  clone.tangent_peek_generation = tangent_peek_generation;\n",
        "clone.tangent_internal_browser_role",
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
        "  if (service) {\n"
        "    service->WindowClosed(session_id_);\n"
        "  }\n"
        "}\n",
        "  if (service) {\n"
        "    service->WindowClosed(session_id_);\n"
        "  }\n"
        "\n"
        "  // Keep creation-time infrastructure identity visible through window and\n"
        "  // feature teardown; their destruction can synchronously route events.\n"
        "  tangent::UnregisterInternalBrowser(session_id_.id());\n"
        "}\n",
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
        '#include "tangent/browser/tangent_browser_for_interface.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n'
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent/browser/ui/tangent_commands.h",
    ),
    (
        "chrome/browser/ui/unload_controller.cc",
        "void UnloadController::TabStripEmpty() {\n"
        "  // Set state_ here, so that extensions, etc, do not attempt to add tabs to the\n",
        "void UnloadController::TabStripEmpty() {\n"
        "  // Tangent: a deliberately empty ownership container is not closing.\n"
        "  // Browser::TabStripEmpty applies the matching keep-open policy.\n"
        "  if (tangent::ShouldKeepEmptyWindowOpen(\n"
        "          tangent::BrowserForInterface(browser_))) {\n"
        "    return;\n"
        "  }\n"
        "  // Set state_ here, so that extensions, etc, do not attempt to add tabs to the\n",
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
        "  if (tangent::ShouldSkipUnloadEventsOnClose(\n"
        "          tangent::BrowserForInterface(browser_))) {\n"
        "    return {};\n"
        "  }\n",
        "must never keep the process alive",
    ),
    # Profile deletion. Chromium's deletion closes every window of the
    # profile, Tangent's hidden space hosts included, before any observer
    # hears of it, so a space bound to the profile would move to a surviving
    # profile without its open tabs. MaybeScheduleProfileForDeletion is the
    # one function every deletion of a live profile goes through (the profile
    # picker and settings via webui::DeleteProfileAtPath, and
    # AccountsPolicyManager directly), so the Tangent gateway is asked first
    # here, before the directory is marked. It moves the spaces, open tabs
    # and saved folder, and re-enters this function once every move
    # committed. A hook here rather than at each caller: the accounts-policy
    # route calls the helper directly from a policy flow Tangent has no UI to
    # route, and one choke point cannot miss a future caller.
    (
        "chrome/browser/profiles/delete_profile_helper.cc",
        '#include "chrome/browser/profiles/delete_profile_helper.h"\n',
        '#include "chrome/browser/profiles/delete_profile_helper.h"\n'
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent/browser/ui/tangent_commands.h",
    ),
    (
        "chrome/browser/profiles/delete_profile_helper.cc",
        "void DeleteProfileHelper::MaybeScheduleProfileForDeletion(\n"
        "    const base::FilePath& profile_dir,\n"
        "    ProfileLoadedCallback callback,\n"
        "    ProfileMetrics::ProfileDelete deletion_source) {\n",
        "void DeleteProfileHelper::MaybeScheduleProfileForDeletion(\n"
        "    const base::FilePath& profile_dir,\n"
        "    ProfileLoadedCallback callback,\n"
        "    ProfileMetrics::ProfileDelete deletion_source) {\n"
        "  // Tangent: spaces bound to this profile move first, open tabs\n"
        "  // included; the gateway re-enters here once they all moved.\n"
        "  if (tangent::DivertProfileDeletion(profile_dir, callback,\n"
        "                                     deletion_source)) {\n"
        "    return;\n"
        "  }\n",
        "spaces bound to this profile move first",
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
        "  return !tangent::ShouldSkipUnloadEventsOnClose(\n"
        "             tangent::BrowserForInterface(browser_)) &&\n"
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
        "  return !tangent::ShouldSkipUnloadEventsOnClose(\n"
        "             tangent::BrowserForInterface(browser_)) &&\n"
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
        "          browser->GetSessionID(),\n"
        "          WindowTypeForBrowserType(browser->GetType())));\n",
        "  command_storage_manager()->AppendRebuildCommand(\n"
        "      sessions::CreateSetWindowTypeCommand(\n"
        "          browser->GetSessionID(),\n"
        "          WindowTypeForBrowserType(browser->GetType())));\n"
        "\n"
        "  // Tangent: space-host identity must survive command-log compaction\n"
        "  // (an untagged restored host would become a visible window).\n"
        "  if (session_service_type_ == SessionServiceType::kSessionRestore) {\n"
        "    if (const tangent::InternalBrowserInfo* tangent_info =\n"
        "            tangent::GetInternalBrowserInfo(browser->GetSessionID().id());\n"
        "        tangent_info &&\n"
        "        tangent_info->role == tangent::InternalBrowserRole::kSpace &&\n"
        "        !tangent_info->space_id.empty()) {\n"
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->GetSessionID(),\n"
        "              tangent::kSessionWindowRoleKey,\n"
        "              tangent::kSessionWindowRoleSpaceValue));\n"
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->GetSessionID(),\n"
        "              tangent::kSessionWindowSpaceUuidKey,\n"
        "              tangent_info->space_id));\n"
        "    }\n"
        "    if (const tangent::InternalBrowserInfo* tangent_info =\n"
        "            tangent::GetInternalBrowserInfo(browser->GetSessionID().id());\n"
        "        tangent_info &&\n"
        "        tangent_info->role ==\n"
        "            tangent::InternalBrowserRole::kFavoritesHost) {\n"
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->GetSessionID(),\n"
        "              tangent::kSessionWindowRoleKey,\n"
        "              tangent::kSessionWindowRoleFavoritesValue));\n"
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
        '#include "tangent/browser/tabs/tangent_tab_id.h"\n'
        '#include "tangent/browser/session/tangent_tab_restore_scope.h"\n',
        "tangent/browser/session/tangent_tab_restore_scope.h",
    ),
    (
        "chrome/browser/ui/browser_tabrestore.cc",
        "  apps::SetAppIdForWebContents(browser->GetProfile(), web_contents.get(),\n"
        "                               extension_app_id);\n"
        "\n"
        "  glic::RestoreGlicStateFromExtraData(web_contents.get(), extra_data);\n",
        "  apps::SetAppIdForWebContents(browser->GetProfile(), web_contents.get(),\n"
        "                               extension_app_id);\n"
        "\n"
        "  // Tangent identity must exist before this WebContents enters any\n"
        "  // TabStripModel; reconciliation is validation, never assignment.\n"
        "  // A favorite's identity is admitted only into the favorites host.\n"
        "  tangent::AdmitRestoredTabIdentity(browser, web_contents.get(),\n"
        "                                    extra_data);\n"
        "  glic::RestoreGlicStateFromExtraData(web_contents.get(), extra_data);\n",
        "tangent::AdmitRestoredTabIdentity",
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
    # Extension uninstall confirmations (the extension menu's Remove, the
    # Extensions page, chrome.management with a confirmation) ask in
    # Tangent's own alert, a native sheet; the
    # stock Views dialog is never shown.
    (
        "chrome/browser/ui/extensions/extension_uninstall_dialog_impl.cc",
        "                                             Delegate* delegate) {\n"
        "  return std::make_unique<ExtensionUninstallDialogImpl>(profile, parent,\n"
        "                                                        delegate);\n"
        "}\n",
        "                                             Delegate* delegate) {\n"
        "  // Tangent: a native sheet, never the stock dialog.\n"
        "  return tangent::surfaces::CreateExtensionUninstallDialog(\n"
        "      profile, parent, delegate);\n"
        "}\n",
        "tangent::surfaces::CreateExtensionUninstallDialog",
    ),
    (
        "chrome/browser/ui/extensions/extension_uninstall_dialog_impl.cc",
        '#include "chrome/browser/extensions/extension_uninstall_dialog.h"\n',
        '#include "chrome/browser/extensions/extension_uninstall_dialog.h"\n'
        '#include "tangent/browser/surfaces/tangent_extension_dialogs.h"\n',
        "tangent_extension_dialogs.h",
    ),
    # Reloading a page so extensions granted it on a click can run asks in
    # Tangent's own alert too, never the stock Views dialog. Desktop's
    # dialog model and its title are replaced; Android's message stays.
    (
        "chrome/browser/ui/extensions/reload_page_dialog_controller.cc",
        '#include "chrome/browser/ui/extensions/extension_dialog_utils.h"\n',
        '#include "chrome/browser/ui/extensions/extension_dialog_utils.h"\n'
        '#include "tangent/browser/surfaces/tangent_extension_dialogs.h"\n',
        "tangent_extension_dialogs.h",
    ),
    (
        "chrome/browser/ui/extensions/reload_page_dialog_controller.cc",
        "std::u16string GetTitle(\n",
        "// Tangent: Android's only; desktop asks in Tangent's own alert.\n"
        "[[maybe_unused]] std::u16string GetTitle(\n",
        "[[maybe_unused]] std::u16string GetTitle(",
    ),
    (
        "chrome/browser/ui/extensions/reload_page_dialog_controller.cc",
        "      extension_info.id = extension->id();\n"
        "      extensions_info_.push_back(extension_info);\n",
        "      extension_info.id = extension->id();\n"
        "      // Tangent: the alert names them.\n"
        "      extension_info.name = extension->name();\n"
        "      extensions_info_.push_back(extension_info);\n",
        "      // Tangent: the alert names them.\n",
    ),
    (
        "chrome/browser/ui/extensions/reload_page_dialog_controller.cc",
        "  ui::DialogModel::Builder dialog_builder;\n"
        "  dialog_builder.SetTitle(GetTitle(extensions_info_))\n"
        "      .AddOkButton(base::BindOnce(&ReloadPageDialogController::OnAcceptSelected,\n"
        "                                  weak_ptr_factory_.GetWeakPtr()),\n"
        "                   ui::DialogModel::Button::Params()\n"
        "                       .SetLabel(l10n_util::GetStringUTF16(\n"
        "                           IDS_EXTENSION_RELOAD_PAGE_BUBBLE_OK_BUTTON))\n"
        "                       .SetId(kReloadPageDialogOkButtonElementId))\n"
        "      .AddCancelButton(base::DoNothing(),\n"
        "                       ui::DialogModel::Button::Params().SetId(\n"
        "                           kReloadPageDialogCancelButtonElementId));\n"
        "\n"
        "  int extensions_count = extensions_info_.size();\n"
        "\n"
        "  if (base::FeatureList::IsEnabled(\n"
        "          extensions_features::kExtensionsMenuAccessControl)) {\n"
        "    if (extensions_count == 1) {\n"
        "      dialog_builder.SetIcon(\n"
        "          ui::ImageModel::FromImage(extensions_info_[0].icon));\n"
        "    } else {\n"
        "      for (auto extension_info : extensions_info_) {\n"
        "        dialog_builder.AddMenuItem(\n"
        "            ui::ImageModel::FromImage(extension_info.icon),\n"
        "            ui_util::GetFixupExtensionNameForUIDisplay(extension_info.name),\n"
        "            base::DoNothing(),\n"
        "            ui::DialogModelMenuItem::Params().SetIsEnabled(false));\n"
        "      }\n"
        "    }\n"
        "  }\n"
        "\n"
        "  std::vector<ExtensionId> extension_ids;\n"
        "  extension_ids.reserve(extensions_info_.size());\n"
        "  for (const auto& info : extensions_info_) {\n"
        "    extension_ids.push_back(info.id);\n"
        "  }\n"
        "\n"
        "  ShowDialog(web_contents_->GetTopLevelNativeWindow(), extension_ids,\n"
        "             dialog_builder.Build());\n",
        "  // Tangent: asks in Tangent's own alert, never the stock dialog.\n"
        "  std::vector<std::string> names;\n"
        "  for (const auto& info : extensions_info_) {\n"
        "    names.push_back(info.name);\n"
        "  }\n"
        "  tangent::surfaces::ConfirmReloadForExtensions(\n"
        "      web_contents_, std::move(names),\n"
        "      base::BindOnce(&ReloadPageDialogController::OnAcceptSelected,\n"
        "                     weak_ptr_factory_.GetWeakPtr()));\n",
        "tangent::surfaces::ConfirmReloadForExtensions",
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
        "  content::WeakDocumentPtr weak_document = owner->GetWeakDocumentPtr();\n"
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
        "  content::WeakDocumentPtr weak_document = owner->GetWeakDocumentPtr();\n"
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
    # Tangent: HTTP auth (server and proxy) is an owned surface
    #. Every LoginHandler is built by this one
    # factory, so the adapter is the only prompt; the stock web-modal dialog
    # stays reachable only for Chrome App windows.
    (
        "chrome/browser/ui/views/login_handler_views.cc",
        "// static\n"
        "std::unique_ptr<LoginHandler> LoginHandler::Create(\n"
        "    const net::AuthChallengeInfo& auth_info,\n"
        "    content::WebContents* web_contents,\n"
        "    content::LoginDelegate::LoginAuthRequiredCallback auth_required_callback) {\n"
        "  return std::make_unique<LoginHandlerViews>(auth_info, web_contents,\n"
        "                                             std::move(auth_required_callback));\n"
        "}\n",
        "// static\n"
        "std::unique_ptr<LoginHandler> LoginHandler::Create(\n"
        "    const net::AuthChallengeInfo& auth_info,\n"
        "    content::WebContents* web_contents,\n"
        "    content::LoginDelegate::LoginAuthRequiredCallback auth_required_callback) {\n"
        "  // Tangent: an owned surface; the stock dialog is only the fallback.\n"
        "  return tangent::surfaces::CreateLoginHandler(\n"
        "      base::BindOnce(\n"
        "          [](const net::AuthChallengeInfo& auth_info,\n"
        "             content::WebContents* web_contents,\n"
        "             content::LoginDelegate::LoginAuthRequiredCallback callback)\n"
        "              -> std::unique_ptr<LoginHandler> {\n"
        "            return std::make_unique<LoginHandlerViews>(\n"
        "                auth_info, web_contents, std::move(callback));\n"
        "          }),\n"
        "      auth_info, web_contents, std::move(auth_required_callback));\n"
        "}\n",
        "tangent::surfaces::CreateLoginHandler",
    ),
    (
        "chrome/browser/ui/views/login_handler_views.cc",
        '#include "chrome/browser/ui/views/login_view.h"\n',
        '#include "chrome/browser/ui/views/login_view.h"\n'
        '#include "tangent/browser/surfaces/tangent_login_handler.h"\n',
        "tangent_login_handler.h",
    ),
    # Tangent: download warnings (dangerous, suspicious, insecure) are owned
    # surfaces; the stock bubble's toolbar button
    # is zeroed. One watcher per profile, started where Chromium creates the
    # profile's DownloadManager, so no window has to be showing the profile.
    (
        "chrome/browser/download/download_core_service_impl.cc",
        "  download_ui_ = std::make_unique<DownloadUIController>(\n"
        "      manager, std::unique_ptr<DownloadUIController::Delegate>());\n",
        "  download_ui_ = std::make_unique<DownloadUIController>(\n"
        "      manager, std::unique_ptr<DownloadUIController::Delegate>());\n"
        "  tangent::surfaces::WatchDownloadWarnings(manager);\n",
        "tangent::surfaces::WatchDownloadWarnings",
    ),
    (
        "chrome/browser/download/download_core_service_impl.cc",
        '#include "chrome/browser/download/download_core_service_impl.h"\n',
        '#include "chrome/browser/download/download_core_service_impl.h"\n'
        "\n"
        '#include "tangent/browser/surfaces/tangent_download_warning.h"\n',
        "tangent_download_warning.h",
    ),
    # Tangent: infobars are owned surfaces; the
    # layout zeroes InfoBarContainerView. There is no global infobar
    # observer, so each tab's watcher starts right after its manager.
    (
        "chrome/browser/ui/tab_helpers.cc",
        "  infobars::ContentInfoBarManager::CreateForWebContents(web_contents);\n",
        "  infobars::ContentInfoBarManager::CreateForWebContents(web_contents);\n"
        "  tangent::surfaces::WatchInfoBars(web_contents);\n",
        "tangent::surfaces::WatchInfoBars",
    ),
    (
        "chrome/browser/ui/tab_helpers.cc",
        '#include "chrome/browser/ui/tab_helpers.h"\n',
        '#include "chrome/browser/ui/tab_helpers.h"\n'
        "\n"
        '#include "tangent/browser/surfaces/tangent_infobars.h"\n',
        "tangent_infobars.h",
    ),
    # Tangent: the password manager's save / update prompt is an owned
    # surface. ManagePasswordsUIController shows
    # and hides every password bubble through this one seam; any other
    # password bubble stays stock.
    (
        "chrome/browser/ui/views/tab_dialogs_views.cc",
        "    PasswordBubbleViewBase::CloseCurrentBubble();\n"
        "  }\n"
        "  PasswordBubbleViewBase::ShowBubble(\n",
        "    PasswordBubbleViewBase::CloseCurrentBubble();\n"
        "  }\n"
        "  if (tangent::surfaces::ShowPasswordSave(web_contents_, user_action)) {\n"
        "    return;\n"
        "  }\n"
        "  PasswordBubbleViewBase::ShowBubble(\n",
        "tangent::surfaces::ShowPasswordSave",
    ),
    (
        "chrome/browser/ui/views/tab_dialogs_views.cc",
        "void TabDialogsViews::HideManagePasswordsBubble() {\n",
        "void TabDialogsViews::HideManagePasswordsBubble() {\n"
        "  tangent::surfaces::HidePasswordSave(web_contents_);\n",
        "tangent::surfaces::HidePasswordSave",
    ),
    (
        "chrome/browser/ui/views/tab_dialogs_views.cc",
        '#include "content/public/browser/web_contents.h"\n',
        '#include "content/public/browser/web_contents.h"\n'
        '#include "tangent/browser/surfaces/tangent_password_save.h"\n',
        "tangent_password_save.h",
    ),
    # Tangent: JavaScript alert / confirm / prompt are owned surfaces, shown
    # as native alerts. TabModalDialogManager
    # builds every tab-modal dialog through this one factory; the stock body
    # stays as the fallback for Chrome App windows.
    (
        "chrome/browser/ui/views/javascript_tab_modal_dialog_view_views.cc",
        "  return (new JavaScriptTabModalDialogViewViews(\n"
        "              web_contents_, alerting_web_contents, title, dialog_type,\n"
        "              message_text, default_prompt_text, std::move(dialog_callback),\n"
        "              std::move(dialog_force_closed_callback)))\n"
        "      ->weak_factory_.GetWeakPtr();\n",
        "  // Tangent: an owned surface; the stock dialog is only the fallback.\n"
        "  return tangent::surfaces::CreateJavaScriptDialog(\n"
        "      base::BindOnce(\n"
        "          [](content::WebContents* parent_web_contents,\n"
        "             content::WebContents* alerting_web_contents,\n"
        "             const std::u16string& title,\n"
        "             content::JavaScriptDialogType dialog_type,\n"
        "             const std::u16string& message_text,\n"
        "             const std::u16string& default_prompt_text,\n"
        "             content::JavaScriptDialogManager::DialogClosedCallback\n"
        "                 dialog_callback,\n"
        "             base::OnceClosure dialog_force_closed_callback)\n"
        "              -> base::WeakPtr<javascript_dialogs::TabModalDialogView> {\n"
        "            return (new JavaScriptTabModalDialogViewViews(\n"
        "                        parent_web_contents, alerting_web_contents, title,\n"
        "                        dialog_type, message_text, default_prompt_text,\n"
        "                        std::move(dialog_callback),\n"
        "                        std::move(dialog_force_closed_callback)))\n"
        "                ->weak_factory_.GetWeakPtr();\n"
        "          },\n"
        "          base::Unretained(web_contents_.get()),\n"
        "          base::Unretained(alerting_web_contents), title, dialog_type,\n"
        "          message_text, default_prompt_text),\n"
        "      web_contents_, title, dialog_type, message_text, default_prompt_text,\n"
        "      std::move(dialog_callback), std::move(dialog_force_closed_callback));\n",
        "tangent::surfaces::CreateJavaScriptDialog",
    ),
    (
        "chrome/browser/ui/views/javascript_tab_modal_dialog_view_views.cc",
        '#include "content/public/browser/javascript_dialog_manager.h"\n',
        '#include "content/public/browser/javascript_dialog_manager.h"\n'
        '#include "tangent/browser/surfaces/tangent_javascript_dialog.h"\n',
        "tangent_javascript_dialog.h",
    ),
    # Tangent: the Sad Tab is an owned surface.
    # SadTabHelper installs every sad tab through this one factory; the stock
    # SadTabController looks for the tab in its host Browser's window, which
    # nobody sees.
    (
        "chrome/browser/ui/sad_tab_controller.cc",
        "std::unique_ptr<SadTab> SadTab::Create(content::WebContents* web_contents,\n"
        "                                       SadTabKind kind) {\n"
        "  return std::make_unique<SadTabController>(web_contents, kind);\n"
        "}\n",
        "std::unique_ptr<SadTab> SadTab::Create(content::WebContents* web_contents,\n"
        "                                       SadTabKind kind) {\n"
        "  // Tangent: an owned surface of the tab.\n"
        "  return tangent::surfaces::CreateSadTab(web_contents, kind);\n"
        "}\n",
        "tangent::surfaces::CreateSadTab",
    ),
    (
        "chrome/browser/ui/sad_tab_controller.cc",
        '#include "content/public/browser/web_contents.h"\n',
        '#include "content/public/browser/web_contents.h"\n'
        '#include "tangent/browser/surfaces/tangent_sad_tab.h"\n',
        "tangent_sad_tab.h",
    ),
    # Tangent: the blocked pop-ups chip is an owned surface
    #. Every content-setting change refreshes the
    # location bar's icons through this one function; the stock icons resolve
    # the tab's host Browser, which nobody sees.
    (
        "chrome/browser/content_settings/chrome_content_settings_utils.cc",
        "void UpdateLocationBarUiForWebContents(content::WebContents* web_contents) {\n"
        "#if !BUILDFLAG(IS_ANDROID)\n",
        "void UpdateLocationBarUiForWebContents(content::WebContents* web_contents) {\n"
        "#if !BUILDFLAG(IS_ANDROID)\n"
        "  // Tangent: owned surfaces of the tab.\n"
        "  tangent::surfaces::UpdateContentChips(web_contents);\n",
        "tangent::surfaces::UpdateContentChips",
    ),
    (
        "chrome/browser/content_settings/chrome_content_settings_utils.cc",
        '#include "content/public/browser/web_contents.h"\n',
        '#include "content/public/browser/web_contents.h"\n'
        '#include "tangent/browser/surfaces/tangent_content_chips.h"\n',
        "tangent_content_chips.h",
    ),
    # Tangent: relaunch continues the session. The
    # default startup type is the ONE authority every reader consults:
    # StartupBrowserCreator, SessionService, exit-time data clearing. Chromium
    # 156 ships continue_session off, so the default was DEFAULT, startup never
    # restored, and the primary profile fell to the workspace service's lazy
    # restore, whose stale-window sweep closed the restored viewports and left
    # no window. Stock symbols only: the tree is shared.
    (
        "chrome/browser/prefs/session_startup_pref.cc",
        "  if (features::kSetDefaultToContinueSession.Get()) {\n",
        "  // Tangent: relaunch continues the session, every window on its own\n"
        "  // space (docs/tab-model.md PX-4).\n"
        "  if (BUILDFLAG(IS_MAC) || features::kSetDefaultToContinueSession.Get())"
        " {\n",
        "Tangent: relaunch continues the session, every window",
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
    # deprecation subsystem at its single predicate and suppress the
    # deprecation nag. (Chromium 156 deleted the manifest-version policy and
    # feature gate in extension_management.cc, so nothing else gates MV2.)
    (
        "extensions/browser/manifest_v2_util.cc",
        "  // The extension is an MV2 (or lower) extension; we should warn the user\n"
        "  // about it.\n"
        "  return true;\n",
        "  // Tangent: MV2 is a fully supported manifest version, so no extension is\n"
        '  // ever "affected" by the MV2 deprecation. Returning false here is the\n'
        "  // single chokepoint that disables the entire deprecation subsystem: every\n"
        "  // ManifestV2Handler decision (install blocking, enable blocking, the\n"
        "  // startup auto-disable sweep, metrics) and the chrome://extensions\n"
        "  // deprecation panel route through this function. MV2 extensions a prior\n"
        "  // build auto-disabled are re-enabled on the next startup sweep\n"
        "  // (ManifestV2Handler::MaybeReEnableExtension).\n"
        "  return false;\n",
        "Tangent: MV2 is a fully supported manifest version",
    ),
    (
        "extensions/common/extension.cc",
        "    // Emit a warning for unpacked extensions on Manifest V2 warning that\n"
        "    // MV2 is deprecated.\n"
        "    if (type == Manifest::Type::kExtension && manifest_version == 2 &&\n"
        "        Manifest::IsUnpackedLocation(location)) {\n"
        "      *warning = errors::kManifestV2IsDeprecatedWarning;\n"
        "    }\n",
        "    // Tangent: MV2 is fully supported; never surface the deprecated-manifest\n"
        "    // install warning (nag UI) for unpacked MV2 extensions.\n",
        "never surface the deprecated-manifest",
    ),
    # The one seam into //chrome/browser/ui:ui. Every Tangent source compiled
    # into that target, its Tangent deps, and the GPUI C ABI include path live
    # in //tangent/sources.gni; adding a Tangent file never touches this tuple.
    # The anchor is in the target's is_mac block: Tangent ships on macOS only.
    (
        "chrome/browser/ui/BUILD.gn",
        '    include_dirs = [ "$target_gen_dir" ]\n',
        '    include_dirs = [ "$target_gen_dir" ]\n'
        "\n"
        "    # Tangent: the one seam into this target. Every Tangent source\n"
        "    # compiled here is listed in //tangent/sources.gni.\n"
        '    import("//tangent/sources.gni")\n'
        "    sources += tangent_ui_sources\n"
        "    deps += tangent_ui_deps\n"
        "    include_dirs += tangent_ui_include_dirs\n",
        'import("//tangent/sources.gni")',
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
    # can change. Chromium 156 made the extension accelerator registry
    # window-scoped user data bound to the window's own profile; Tangent adds
    # one constructor that binds it to the displayed profile instead, and
    # BrowserWindowFeatures rebuilds it at the display-context seam.
    (
        "chrome/browser/ui/views/extensions/extension_keybinding_registry_views.h",
        "  // Constructs a window-scoped registry, reachable through From(`browser`).\n"
        "  ExtensionKeybindingRegistryViews(BrowserWindowInterface* browser,\n"
        "                                   ExtensionFilter extension_filter,\n"
        "                                   views::FocusManager* focus_manager);\n",
        "  // Constructs a window-scoped registry, reachable through From(`browser`).\n"
        "  ExtensionKeybindingRegistryViews(BrowserWindowInterface* browser,\n"
        "                                   ExtensionFilter extension_filter,\n"
        "                                   views::FocusManager* focus_manager);\n"
        "  // Tangent: a window-scoped registry bound to `profile`, the profile the\n"
        "  // window currently displays, instead of the window's own profile.\n"
        "  ExtensionKeybindingRegistryViews(BrowserWindowInterface* browser,\n"
        "                                   Profile* profile,\n"
        "                                   ExtensionFilter extension_filter,\n"
        "                                   views::FocusManager* focus_manager);\n",
        "  // Tangent: a window-scoped registry bound to `profile`",
    ),
    (
        "chrome/browser/ui/views/extensions/extension_keybinding_registry_views.cc",
        "  scoped_unowned_user_data_.emplace(browser->GetUnownedUserDataHost(), *this);\n"
        "}\n"
        "\n"
        "// static\n",
        "  scoped_unowned_user_data_.emplace(browser->GetUnownedUserDataHost(), *this);\n"
        "}\n"
        "\n"
        "ExtensionKeybindingRegistryViews::ExtensionKeybindingRegistryViews(\n"
        "    BrowserWindowInterface* browser,\n"
        "    Profile* profile,\n"
        "    ExtensionFilter extension_filter,\n"
        "    views::FocusManager* focus_manager)\n"
        "    : ExtensionKeybindingRegistryViews(profile,\n"
        "                                       TabListInterface::From(browser),\n"
        "                                       extension_filter,\n"
        "                                       focus_manager) {\n"
        "  scoped_unowned_user_data_.emplace(browser->GetUnownedUserDataHost(), *this);\n"
        "}\n"
        "\n"
        "// static\n",
        "    Profile* profile,\n"
        "    ExtensionFilter extension_filter,",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "class ProfileMenuCoordinator;\n",
        "class Profile;\n"
        "class ProfileMenuCoordinator;\n",
        "class Profile;\n"
        "class ProfileMenuCoordinator;",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "namespace web_app {\n"
        "class AppBrowserController;\n"
        "}  // namespace web_app\n",
        "namespace tangent {\n"
        "class TangentWindowTagController;\n"
        "}  // namespace tangent\n"
        "\n"
        "namespace views {\n"
        "class FocusManager;\n"
        "}  // namespace views\n"
        "\n"
        "namespace web_app {\n"
        "class AppBrowserController;\n"
        "}  // namespace web_app\n",
        "namespace tangent {\n"
        "class TangentWindowTagController;\n"
        "}  // namespace tangent\n"
        "\n"
        "namespace views {\n"
        "class FocusManager;",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "  void TearDownPreBrowserWindowDestruction();\n",
        "  void TearDownPreBrowserWindowDestruction();\n"
        "\n"
        "  // Tangent: rebinds extension-command accelerators to `profile`, the\n"
        "  // profile this viewport currently displays. A space switch does not\n"
        "  // recreate the Browser, so the window-scoped registry (reachable through\n"
        "  // ExtensionKeybindingRegistryViews::From) is replaced instead. Resetting\n"
        "  // unregisters the previous profile's accelerators before installing the\n"
        "  // displayed profile's commands on this window's FocusManager. A null\n"
        "  // profile leaves the registry absent while the viewport waits for its\n"
        "  // displayed profile to load.\n"
        "  void RebindExtensionKeybindingRegistry(Profile* profile);\n",
        "void RebindExtensionKeybindingRegistry(Profile* profile);",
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
        "            browser, extensions::ExtensionKeybindingRegistry::ALL_EXTENSIONS,\n"
        "            focus_manager);\n"
        "  }\n",
        "  // Tangent: the registry follows the displayed profile; see\n"
        "  // RebindExtensionKeybindingRegistry. Focus manager can be null in tests.\n"
        "  extension_keybinding_focus_manager_ = focus_manager;\n"
        "  RebindExtensionKeybindingRegistry(profile);\n",
        "  RebindExtensionKeybindingRegistry(profile);\n",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "  extension_side_panel_manager_.reset();\n"
        "  extension_keybinding_registry_.reset();\n",
        "  extension_side_panel_manager_.reset();\n"
        "  extension_keybinding_registry_.reset();\n"
        "  extension_keybinding_focus_manager_ = nullptr;\n",
        "  extension_keybinding_focus_manager_ = nullptr;",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "void BrowserWindowFeatures::TearDownPreBrowserWindowDestruction() {\n",
        "void BrowserWindowFeatures::RebindExtensionKeybindingRegistry(\n"
        "    Profile* profile) {\n"
        "  extension_keybinding_registry_.reset();\n"
        "  if (!profile || !extension_keybinding_focus_manager_) {\n"
        "    return;\n"
        "  }\n"
        "  extension_keybinding_registry_ =\n"
        "      std::make_unique<ExtensionKeybindingRegistryViews>(\n"
        "          browser_, profile,\n"
        "          extensions::ExtensionKeybindingRegistry::ALL_EXTENSIONS,\n"
        "          extension_keybinding_focus_manager_);\n"
        "  extension_keybinding_registry_->OnHostActivationChanged(\n"
        "      browser_->IsActive());\n"
        "}\n"
        "\n"
        "void BrowserWindowFeatures::TearDownPreBrowserWindowDestruction() {\n",
        "void BrowserWindowFeatures::RebindExtensionKeybindingRegistry(\n",
    ),
    # A registry is intentionally absent while a foreign profile loads. Route
    # BrowserView activation through an optional-aware feature method instead
    # of dereferencing the nullable registry, and synchronize a newly rebound
    # registry immediately when the viewport is already active.
    (
        "chrome/browser/ui/views/frame/browser_view.cc",
        "  ExtensionKeybindingRegistryViews::From(browser_)->OnHostActivationChanged(\n"
        "      active);\n",
        "  // Tangent: the registry is absent while a viewport waits for its\n"
        "  // displayed profile (BrowserWindowFeatures::RebindExtensionKeybindingRegistry).\n"
        "  if (ExtensionKeybindingRegistryViews* const registry =\n"
        "          ExtensionKeybindingRegistryViews::From(browser_)) {\n"
        "    registry->OnHostActivationChanged(active);\n"
        "  }\n",
        "ExtensionKeybindingRegistryViews* const registry =\n"
        "          ExtensionKeybindingRegistryViews::From(browser_)) {",
    ),
    # Tangent SessionService cutover, write side: BrowserWindowFeatures owns
    # one TangentWindowTagController per kSpace host (the vertical-tab-strip
    # state-controller ownership pattern). It stamps the host's role + SpaceId
    # into the session window's extra data once the SessionService tracks the
    # window; session_restore.cc reads the tags back.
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
        '#include "chrome/browser/ui/tabs/vertical_tab_strip_state_controller_impl.h"\n',
        '#include "chrome/browser/ui/tabs/vertical_tab_strip_state_controller_impl.h"\n'
        '#include "tangent/browser/session/tangent_window_tag_controller.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/session/tangent_window_tag_controller.h",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "    // This relies on the vertical tab strip state controller.\n"
        "    if (organizer_panel::IsOrganizerPanelFeatureEnabled()) {\n",
        "    // Tangent: space and favorites hosts stamp their session-window\n"
        "    // identity (write side of the SessionService cutover;\n"
        "    // session_restore.cc reads it back into BrowserWindowCreateParams).\n"
        "    if (const tangent::InternalBrowserRole tangent_role =\n"
        "            tangent::GetInternalBrowserRole(browser->GetSessionID().id());\n"
        "        tangent_role == tangent::InternalBrowserRole::kSpace ||\n"
        "        tangent_role == tangent::InternalBrowserRole::kFavoritesHost) {\n"
        "      tangent_window_tag_controller_ =\n"
        "          std::make_unique<tangent::TangentWindowTagController>(\n"
        "              browser, SessionServiceFactory::GetForProfile(profile));\n"
        "    }\n"
        "\n"
        "    // This relies on the vertical tab strip state controller.\n"
        "    if (organizer_panel::IsOrganizerPanelFeatureEnabled()) {\n",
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
        "  // No windowId means the current logical window, resolved now so the\n"
        "  // tab lands in that space even if focus moves while its host is made.\n"
        "  int requested_window_id = create_properties.window_id.value_or(\n"
        "      extension_misc::kCurrentWindowId);\n"
        "  if (requested_window_id == extension_misc::kCurrentWindowId) {\n"
        "    requested_window_id =\n"
        "        tangent::TangentExtensionApi::CurrentLogicalWindowId(\n"
        "            Profile::FromBrowserContext(browser_context()),\n"
        "            include_incognito_information());\n"
        "  }\n"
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
        "  if (tangent::TangentExtensionApi::ShouldRejectTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        "          tangent::TabListMutation::kDuplicateTab, &error)) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n"
        "  if (!tabs_internal::GetTabById(tab_id, browser_context(),\n",
        "tangent::TabListMutation::kDuplicateTab, &error",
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
        "  // Tangent: refuse before tabs.update applies its first property.\n"
        "  if (params->update_properties.pinned &&\n"
        "      tangent::TangentExtensionApi::ShouldRejectTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        "          *params->update_properties.pinned\n"
        "              ? tangent::TabListMutation::kPinTab\n"
        "              : tangent::TabListMutation::kUnpinTab,\n"
        "          &error)) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n"
        "  if (params->update_properties.highlighted &&\n"
        "      tangent::TangentExtensionApi::ShouldRejectTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        "          tangent::TabListMutation::kHighlightActiveOnly, &error)) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n"
        "\n"
        "  int tab_index = -1;\n"
        "  WindowController* window = nullptr;\n"
        "  if (!tabs_internal::GetTabById(tab_id, browser_context(),\n",
        "tangent::TabListMutation::kHighlightActiveOnly, &error",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "                               std::string* error) {\n"
        "  if (std::optional<bool> moved =\n"
        "          tangent::TangentExtensionApi::MoveWithinLogicalWindow(\n",
        "                               std::string* error) {\n"
        "  if (tangent::TangentExtensionApi::ShouldRejectTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        "          tangent::TabListMutation::kMoveTab, error)) {\n"
        "    return false;\n"
        "  }\n"
        "  if (std::optional<bool> moved =\n"
        "          tangent::TangentExtensionApi::MoveWithinLogicalWindow(\n",
        "tangent::TabListMutation::kMoveTab, error",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  for (int tab_id : tab_ids) {\n"
        "    WindowController* tab_window = nullptr;\n",
        "  for (int tab_id : tab_ids) {\n"
        "    if (tangent::TangentExtensionApi::ShouldRejectTopologyMutation(\n"
        "            tab_id, browser_context(), include_incognito_information(),\n"
        "            tangent::TabListMutation::kAddTabsToGroup, &error)) {\n"
        "      return RespondNow(Error(std::move(error)));\n"
        "    }\n"
        "    WindowController* tab_window = nullptr;\n",
        "tangent::TabListMutation::kAddTabsToGroup, &error",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "bool TabsUngroupFunction::UngroupTab(int tab_id, std::string* error) {\n"
        "  WindowController* window = nullptr;\n",
        "bool TabsUngroupFunction::UngroupTab(int tab_id, std::string* error) {\n"
        "  if (tangent::TangentExtensionApi::ShouldRejectTopologyMutation(\n"
        "          tab_id, browser_context(), include_incognito_information(),\n"
        "          tangent::TabListMutation::kUngroup, error)) {\n"
        "    return false;\n"
        "  }\n"
        "  WindowController* window = nullptr;\n",
        "tangent::TabListMutation::kUngroup, error",
    ),
    # interception where extension code resolves a tab list. Every
    # Tangent logical Browser registers TangentTabListGateway as its
    # TabListInterface instead of the stock TabListBridge, so each mutation
    # any tabs.*/windows.* function (current or future) makes through
    # TabListInterface::From(host) is classified: delegated to the host
    # model, translated to the workspace gateway, or refused with an
    # extension error. scripts/check-extension-contract-wiring.py holds the
    # inventory of extension call sites that reach a host another way.
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "class TabListBridge;\n",
        "class TabListBridge;\n"
        "class TabListInterface;\n",
        "class TabListInterface;\n",
    ),
    (
        "chrome/browser/ui/browser_window/public/browser_window_features.h",
        "  std::unique_ptr<TabListBridge> tab_list_bridge_;\n",
        "  // Tangent: a TangentTabListGateway on Tangent logical Browsers, the\n"
        "  // stock TabListBridge otherwise. Either registers itself as the\n"
        "  // Browser's TabListInterface.\n"
        "  std::unique_ptr<TabListInterface> tab_list_bridge_;\n",
        "std::unique_ptr<TabListInterface> tab_list_bridge_;",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        '#include "tangent/browser/extensions/tangent_tab_list_gateway.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/extensions/tangent_tab_list_gateway.h",
    ),
    (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        "  tab_list_bridge_ = std::make_unique<TabListBridge>(\n"
        "      *tab_strip_model_, browser->GetUnownedUserDataHost());\n",
        "  // Tangent: hidden space, favorites, Incognito-viewport and Peek hosts\n"
        "  // expose their tab list only through the gateway.\n"
        "  if (tangent::IsTangentLogicalBrowser(browser)) {\n"
        "    tab_list_bridge_ = std::make_unique<tangent::TangentTabListGateway>(\n"
        "        *browser, *tab_strip_model_, browser->GetUnownedUserDataHost());\n"
        "  } else {\n"
        "    tab_list_bridge_ = std::make_unique<TabListBridge>(\n"
        "        *tab_strip_model_, browser->GetUnownedUserDataHost());\n"
        "  }\n",
        "std::make_unique<tangent::TangentTabListGateway>(",
    ),
    # The stock bridge's cross-window moves downcast the destination's tab
    # list to TabListBridge ("the only implementation on these platforms").
    # A Tangent destination is a TangentTabListGateway: refuse before the
    # cast instead of inserting into a hidden host behind the workspace.
    (
        "chrome/browser/ui/tabs/tab_list_bridge.cc",
        '#include "content/public/browser/web_contents.h"\n',
        '#include "content/public/browser/web_contents.h"\n'
        '#include "tangent/browser/extensions/tangent_tab_list_gateway.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/extensions/tangent_tab_list_gateway.h",
    ),
    (
        "chrome/browser/ui/tabs/tab_list_bridge.cc",
        "  int source_index = GetIndexOfTab(tab);\n"
        "  CHECK_NE(source_index, tab_list::kNoTabIndex);\n"
        "\n"
        "  BrowserWindowInterface* target_window =\n"
        "      GetBrowserWithSessionId(destination_window_id, tab_strip_->profile());\n"
        "  CHECK(target_window);\n",
        "  int source_index = GetIndexOfTab(tab);\n"
        "  CHECK_NE(source_index, tab_list::kNoTabIndex);\n"
        "\n"
        "  BrowserWindowInterface* target_window =\n"
        "      GetBrowserWithSessionId(destination_window_id, tab_strip_->profile());\n"
        "  CHECK(target_window);\n"
        "  if (tangent::IsTangentLogicalBrowser(target_window)) {\n"
        "    tangent::TangentTabListGateway::RefuseForeignInsertion();\n"
        "    return;\n"
        "  }\n",
        "    tangent::TangentTabListGateway::RefuseForeignInsertion();\n"
        "    return;\n",
    ),
    (
        "chrome/browser/ui/tabs/tab_list_bridge.cc",
        "                                         int destination_index) {\n"
        "  BrowserWindowInterface* target_window =\n"
        "      GetBrowserWithSessionId(destination_window_id, tab_strip_->profile());\n"
        "  CHECK(target_window);\n",
        "                                         int destination_index) {\n"
        "  BrowserWindowInterface* target_window =\n"
        "      GetBrowserWithSessionId(destination_window_id, tab_strip_->profile());\n"
        "  CHECK(target_window);\n"
        "  if (tangent::IsTangentLogicalBrowser(target_window)) {\n"
        "    tangent::TangentTabListGateway::RefuseForeignInsertion();\n"
        "    return false;\n"
        "  }\n",
        "    tangent::TangentTabListGateway::RefuseForeignInsertion();\n"
        "    return false;\n",
    ),
    # A gateway refusal is a void/nullopt return to stock code that may still
    # report success. The refusal attaches to the extension function whose
    # Run() is on the stack and replaces whatever that function responds, so
    # the extension always sees Tangent's error and never a false success.
    (
        "extensions/browser/extension_function.h",
        "  // Whether this function has responded.\n"
        "  bool did_respond() const {\n",
        "  // Tangent: records `error` as the response of the function whose Run()\n"
        "  // is on the stack (the first refusal wins) and returns that function.\n"
        "  // Returns null when no function is running, so the caller can log the\n"
        "  // refusal instead.\n"
        "  static ExtensionFunction* RecordEmbedderRefusal(std::string error);\n"
        "\n"
        "  // Whether this function has responded.\n"
        "  bool did_respond() const {\n",
        "static ExtensionFunction* RecordEmbedderRefusal(std::string error);",
    ),
    (
        "extensions/browser/extension_function.h",
        "  bool did_run_ = false;\n",
        "  bool did_run_ = false;\n"
        "\n"
        "  // Tangent: see RecordEmbedderRefusal().\n"
        "  std::optional<std::string> embedder_refusal_;\n",
        "std::optional<std::string> embedder_refusal_;",
    ),
    (
        "extensions/browser/extension_function.cc",
        '#include "base/dcheck_is_on.h"\n',
        '#include "base/auto_reset.h"\n'
        '#include "base/dcheck_is_on.h"\n',
        '#include "base/auto_reset.h"\n',
    ),
    (
        "extensions/browser/extension_function.cc",
        "ExtensionFunction::ResponseAction ExtensionFunction::RunWithValidation() {\n",
        "namespace {\n"
        "\n"
        "// Tangent: the function whose Run() is on the stack (UI thread only).\n"
        "ExtensionFunction*& RunningFunctionForEmbedderRefusal() {\n"
        "  static ExtensionFunction* running = nullptr;\n"
        "  return running;\n"
        "}\n"
        "\n"
        "}  // namespace\n"
        "\n"
        "// static\n"
        "ExtensionFunction* ExtensionFunction::RecordEmbedderRefusal(\n"
        "    std::string error) {\n"
        "  ExtensionFunction* const running = RunningFunctionForEmbedderRefusal();\n"
        "  if (running && !running->embedder_refusal_) {\n"
        "    running->embedder_refusal_ = std::move(error);\n"
        "  }\n"
        "  return running;\n"
        "}\n"
        "\n"
        "ExtensionFunction::ResponseAction ExtensionFunction::RunWithValidation() {\n",
        "ExtensionFunction* ExtensionFunction::RecordEmbedderRefusal(\n",
    ),
    (
        "extensions/browser/extension_function.cc",
        "  return Run();\n"
        "}\n"
        "\n"
        "bool ExtensionFunction::ShouldSkipQuotaLimiting() const {\n",
        "  base::AutoReset<ExtensionFunction*> running(\n"
        "      &RunningFunctionForEmbedderRefusal(), this);\n"
        "  return Run();\n"
        "}\n"
        "\n"
        "bool ExtensionFunction::ShouldSkipQuotaLimiting() const {\n",
        "      &RunningFunctionForEmbedderRefusal(), this);\n",
    ),
    # SendResponseImpl is the one sink: RespondNow() binds it directly and
    # the asynchronous Respond() calls it, so the refusal is applied here and
    # neither path can answer past it.
    (
        "extensions/browser/extension_function.cc",
        "void ExtensionFunction::SendResponseImpl(bool success) {\n"
        "  DCHECK(!response_callback_.is_null());\n"
        "  DCHECK(!did_respond()) << name_;\n",
        "void ExtensionFunction::SendResponseImpl(bool success) {\n"
        "  DCHECK(!response_callback_.is_null());\n"
        "  DCHECK(!did_respond()) << name_;\n"
        "\n"
        "  // Tangent: an embedder refusal replaces the function's own response.\n"
        "  if (embedder_refusal_) {\n"
        "    results_.reset();\n"
        "    error_ = std::move(*embedder_refusal_);\n"
        "    embedder_refusal_.reset();\n"
        "    success = false;\n"
        "  }\n",
        "  // Tangent: an embedder refusal replaces the function's own response.\n",
    ),
    # tabs.create does not reach TabListInterface: OpenTabHelper calls
    # Navigate() with NEW_FOREGROUND_TAB, which would activate a tab in the
    # hidden host behind the workspace. Into a Tangent host the tab is
    # inserted in the background and presented through the activation
    # gateway; a refused creation (favorites/Peek, splits) creates nothing.
    (
        "chrome/browser/extensions/open_tab_helper.cc",
        '#include "url/gurl.h"\n',
        '#include "url/gurl.h"\n'
        "\n"
        '#include "tangent/browser/extensions/extension_api_adapter.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/extensions/extension_api_adapter.h",
    ),
    (
        "chrome/browser/extensions/open_tab_helper.cc",
        "  base::WeakPtr<content::NavigationHandle> handle = Navigate(&navigate_params);\n",
        "  const bool tangent_host = tangent::IsTangentLogicalBrowser(&browser);\n"
        "  if (tangent_host) {\n"
        "    std::string error;\n"
        "    if (tangent::TangentExtensionApi::ShouldRejectTabCreation(\n"
        "            browser, split_tab != nullptr, &error)) {\n"
        "      return base::unexpected(std::move(error));\n"
        "    }\n"
        "    navigate_params.disposition = WindowOpenDisposition::NEW_BACKGROUND_TAB;\n"
        "    navigate_params.tabstrip_add_types &= ~AddTabTypes::ADD_ACTIVE;\n"
        "  }\n"
        "\n"
        "  base::WeakPtr<content::NavigationHandle> handle = Navigate(&navigate_params);\n",
        "TangentExtensionApi::ShouldRejectTabCreation(",
    ),
    (
        "chrome/browser/extensions/open_tab_helper.cc",
        "  if (active) {\n"
        "    new_contents->SetInitialFocus();\n"
        "  }\n"
        "\n"
        "  return new_contents;\n",
        "  if (tangent_host && active) {\n"
        "    std::string error;\n"
        "    if (!tangent::TangentExtensionApi::PresentCreatedTab(new_contents,\n"
        "                                                         &error)) {\n"
        "      tab_list->CloseTab(\n"
        "          tabs::TabInterface::GetFromContents(new_contents)->GetHandle());\n"
        "      return base::unexpected(std::move(error));\n"
        "    }\n"
        "  }\n"
        "\n"
        "  if (active) {\n"
        "    new_contents->SetInitialFocus();\n"
        "  }\n"
        "\n"
        "  return new_contents;\n",
        "TangentExtensionApi::PresentCreatedTab(new_contents,",
    ),
    # Extension code that mutated a resolved Browser's TabStripModel directly
    # (the inventory in scripts/check-extension-contract-wiring.py). Both now
    # reach a Tangent host only through its tab-list gateway.
    (
        "chrome/browser/extensions/api/developer_private/developer_private_functions.cc",
        '#include "chrome/browser/ui/tabs/tab_strip_model.h"\n',
        '#include "chrome/browser/ui/tabs/tab_strip_model.h"\n'
        '#include "chrome/browser/tab_list/tab_list_interface.h"\n'
        '#include "components/tabs/public/tab_interface.h"\n',
        '#include "chrome/browser/tab_list/tab_list_interface.h"\n'
        '#include "components/tabs/public/tab_interface.h"\n',
    ),
    (
        "chrome/browser/extensions/api/developer_private/developer_private_functions.cc",
        "  TabStripModel* tab_strip = browser->GetTabStripModel();\n"
        "  tab_strip->ActivateTabAt(tab_strip->GetIndexOfWebContents(\n"
        "      web_contents));  // Not through direct user gesture.\n",
        "  // Tangent: activate through the tab list; on a Tangent host that is\n"
        "  // the workspace's activation gateway, not the hidden host model.\n"
        "  TabListInterface* tab_list = TabListInterface::From(browser);\n"
        "  ::tabs::TabInterface* tab =\n"
        "      ::tabs::TabInterface::MaybeGetFromContents(web_contents);\n"
        "  if (tab_list && tab) {\n"
        "    tab_list->ActivateTab(tab->GetHandle());\n"
        "  }\n",
        "    tab_list->ActivateTab(tab->GetHandle());\n",
    ),
    (
        "chrome/browser/extensions/api/bookmark_manager_private/bookmark_manager_private_api.cc",
        '#include "chrome/browser/extensions/api/bookmark_manager_private/bookmark_manager_private_api.h"\n',
        '#include "chrome/browser/extensions/api/bookmark_manager_private/bookmark_manager_private_api.h"\n'
        "\n"
        '#include "tangent/browser/extensions/extension_api_adapter.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/extensions/extension_api_adapter.h",
    ),
    (
        "chrome/browser/extensions/api/bookmark_manager_private/bookmark_manager_private_api.cc",
        "  base::expected<content::WebContents*, std::string> result =\n"
        "      OpenTabHelper::OpenTab(validated_url, *maybe_browser.value(), *this,\n"
        "                             options);\n",
        "  // Tangent: the split below edits the TabStripModel directly. A Tangent\n"
        "  // host refuses splits, so fail before any tab is created.\n"
        "  if (params->params && params->params->split &&\n"
        "      tangent::IsTangentLogicalBrowser(maybe_browser.value()) &&\n"
        "      tangent::TangentExtensionApi::ShouldRejectTabCreation(\n"
        "          *maybe_browser.value(), /*split=*/true, &error)) {\n"
        "    return RespondNow(Error(std::move(error)));\n"
        "  }\n"
        "  base::expected<content::WebContents*, std::string> result =\n"
        "      OpenTabHelper::OpenTab(validated_url, *maybe_browser.value(), *this,\n"
        "                             options);\n",
        "*maybe_browser.value(), /*split=*/true, &error)) {",
    ),
    # "the active tab" of a Tangent window is its logical window's
    # (the displayed favorite, else the host's active tab), never a hidden
    # host's physical active index. Every no-tabId read (tabs.update,
    # reload, executeScript/insertCSS, detectLanguage, getSelected,
    # captureVisibleTab) resolves through WindowController::GetActiveTab.
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        "content::WebContents* BrowserExtensionWindowController::GetActiveTab() const {\n",
        "content::WebContents* BrowserExtensionWindowController::GetActiveTab() const {\n"
        "  const int logical_id = tangent::TangentExtensionApi::LogicalWindowId(\n"
        "      const_cast<BrowserExtensionWindowController*>(this));\n"
        "  if (logical_id >= 0) {\n"
        "    return tangent::TangentExtensionApi::LogicalActiveContents(logical_id);\n"
        "  }\n",
        "TangentExtensionApi::LogicalActiveContents(logical_id);",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "    return RespondNow(Error(ExtensionTabUtil::kTabStripNotEditableError));\n"
        "  }\n"
        "  ::tabs::TabInterface* tab = tab_list->GetActiveTab();\n"
        "  if (!tab) {\n"
        "    return RespondNow(Error(tabs_constants::kNoSelectedTabError));\n"
        "  }\n",
        "    return RespondNow(Error(ExtensionTabUtil::kTabStripNotEditableError));\n"
        "  }\n"
        "  // Tangent: the window's logical active tab, not the host's.\n"
        "  content::WebContents* const active_contents =\n"
        "      window_controller->GetActiveTab();\n"
        "  ::tabs::TabInterface* tab =\n"
        "      active_contents\n"
        "          ? ::tabs::TabInterface::MaybeGetFromContents(active_contents)\n"
        "          : nullptr;\n"
        "  if (!tab) {\n"
        "    return RespondNow(Error(tabs_constants::kNoSelectedTabError));\n"
        "  }\n",
        "  // Tangent: the window's logical active tab, not the host's.\n"
        "  content::WebContents* const active_contents =\n",
    ),
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  ::tabs::TabInterface* tab = tab_list->GetActiveTab();\n"
        "  if (!tab) {\n"
        '    *error = "No active web contents to capture";\n'
        "    return nullptr;\n"
        "  }\n",
        "  // Tangent: capture the logical active tab (what the window shows),\n"
        "  // not the hidden host's physical active tab.\n"
        "  content::WebContents* const active_contents =\n"
        "      window_controller->GetActiveTab();\n"
        "  ::tabs::TabInterface* tab =\n"
        "      active_contents\n"
        "          ? ::tabs::TabInterface::MaybeGetFromContents(active_contents)\n"
        "          : nullptr;\n"
        "  if (!tab) {\n"
        '    *error = "No active web contents to capture";\n'
        "    return nullptr;\n"
        "  }\n",
        "  // Tangent: capture the logical active tab (what the window shows),\n",
    ),
    # a tab group's windowId went straight to the holding Browser's
    # SessionID, leaking a hidden host's physical id. Resolve it through the
    # window controller like every other windowId.
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        "int GetWindowIdOfGroup(const tab_groups::TabGroupId& id) {\n"
        "  if (BrowserWindowInterface* const browser = FindBrowserWithGroup(id);\n"
        "      browser) {\n"
        "    return browser->GetSessionID().id();\n"
        "  }\n",
        "int GetWindowIdOfGroup(const tab_groups::TabGroupId& id) {\n"
        "  if (BrowserWindowInterface* const browser = FindBrowserWithGroup(id);\n"
        "      browser) {\n"
        "    // Tangent: the logical window id, never a hidden host's SessionID.\n"
        "    return ExtensionTabUtil::GetWindowId(browser);\n"
        "  }\n",
        "    return ExtensionTabUtil::GetWindowId(browser);\n",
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
        "      SessionRestore::RestoreSessionAfterCrash(browser);\n"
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
        "    // TODO(sky): this is a work around for 110909. Figure out why it's needed.\n"
        "    if (!browser->GetTabStripModel()->count()) {\n"
        "      chrome::AddTabAt(browser, GURL(), -1, true);\n"
        "    } else {\n",
        "    // TODO(sky): this is a work around for 110909. Figure out why it's needed.\n"
        "    if (!browser->GetTabStripModel()->count()) {\n"
        "      // Tangent: zero startup tabs stay zero — an empty AddTabAt\n"
        "      // would resurrect the NTP over the Landing.\n"
        "      if (!tangent::ShouldStartWithZeroTabs(browser->GetProfile())) {\n"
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
    # SessionService cutover, read side: tagged kSpace and kFavoritesHost session windows restore as
    # hidden internal Browsers — creation-time role/SpaceId in
    # BrowserWindowCreateParams before CreateBrowserWindow, no visibility
    # promotion, no merge into an existing visible browser, never
    # shown/activated, and handed to the workspace service for catalog
    # validation + adoption after their tabs exist. A favorites host has no
    # SpaceId: the owning profile IS its identity.
    (
        "chrome/browser/sessions/session_restore.cc",
        '#include "tangent/browser/ui/tangent_startup.h"\n',
        '#include "tangent/browser/session/tangent_window_tag_controller.h"\n'
        '#include "tangent/browser/tangent_browser_for_interface.h"\n'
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
        "      // Tangent: hidden space and favorites hosts (any session-tagged\n"
        "      // internal role) never participate in visible-window bookkeeping.\n"
        "      if (tangent::IsTangentInternalSessionWindow(window->extra_data)) {\n"
        "        continue;\n"
        "      }\n"
        "      if (window->show_state != ui::mojom::WindowShowState::kMinimized ||\n"
        "          window->window_id == active_window_id) {\n"
        "        has_visible_browser = true;\n"
        "      }\n"
        "    }\n",
        "never participate in visible-window bookkeeping.",
    ),
    # a2. A malformed Tangent record (a truncated session file, a role with no
    #     SpaceId) is skipped before anything is created: it can be neither
    #     adopted nor shown, and creating it would reach the identity CHECKs
    #     in RegisterInternalBrowser on every launch (a crash loop).
    (
        "chrome/browser/sessions/session_restore.cc",
        "    for (const std::unique_ptr<sessions::SessionWindow>& window : *windows) {\n"
        "      ++(*window_count);\n",
        "    for (const std::unique_ptr<sessions::SessionWindow>& window : *windows) {\n"
        "      if (tangent::ParseRestoredWindowIdentity(window->extra_data).kind ==\n"
        "          tangent::RestoredWindowIdentity::Kind::kMalformed) {\n"
        "        LOG(WARNING) << \"Tangent: skipping a malformed internal session \"\n"
        "                        \"window record\";\n"
        "        continue;\n"
        "      }\n"
        "      ++(*window_count);\n",
        "Tangent: skipping a malformed internal session",
    ),
    # b. Never merge an internal host's tabs into the pre-existing visible
    #    browser.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      if (is_first_window && is_normal_window &&\n"
        "          ShouldRestoreToExistingBrowser()) {\n",
        "      if (is_first_window && is_normal_window &&\n"
        "          !tangent::IsTangentInternalSessionWindow(window->extra_data) &&\n"
        "          ShouldRestoreToExistingBrowser()) {\n",
        "!tangent::IsTangentInternalSessionWindow(window->extra_data) &&\n"
        "          ShouldRestoreToExistingBrowser()",
    ),
    # c. Never promote a hidden host to WindowShowState::kNormal when no other
    #    window is visible; the fallback below creates the visible shell.
    (
        "chrome/browser/sessions/session_restore.cc",
        "        if (!has_visible_browser) {\n"
        "          show_state = ui::mojom::WindowShowState::kNormal;\n",
        "        if (!has_visible_browser &&\n"
        "            !tangent::IsTangentInternalSessionWindow(window->extra_data)) {\n"
        "          show_state = ui::mojom::WindowShowState::kNormal;\n",
        "!has_visible_browser &&\n"
        "            !tangent::IsTangentInternalSessionWindow(window->extra_data)",
    ),
    # d. Creation-time identity: role + SpaceId enter BrowserWindowCreateParams
    #    before CreateBrowserWindow (mirrors the vertical-tab-strip extra-data
    #    block), so the headless registry, extension gates, and keep-open
    #    policies see the host from its first instruction.
    (
        "chrome/browser/sessions/session_restore.cc",
        "    base::TimeTicks now = base::TimeTicks::Now();\n"
        "    BrowserWindowInterface* browser_window =\n"
        "        CreateBrowserWindow(std::move(params));\n",
        "    if (const tangent::RestoredWindowIdentity tangent_identity =\n"
        "            tangent::ParseRestoredWindowIdentity(extra_data);\n"
        "        tangent_identity.kind ==\n"
        "        tangent::RestoredWindowIdentity::Kind::kSpaceHost) {\n"
        "      params.tangent_internal_browser_role =\n"
        "          static_cast<int32_t>(tangent::InternalBrowserRole::kSpace);\n"
        "      params.tangent_space_id = tangent_identity.space_id;\n"
        "    } else if (tangent_identity.kind ==\n"
        "               tangent::RestoredWindowIdentity::Kind::kFavoritesHost) {\n"
        "      params.tangent_internal_browser_role = static_cast<int32_t>(\n"
        "          tangent::InternalBrowserRole::kFavoritesHost);\n"
        "    }\n"
        "\n"
        "    base::TimeTicks now = base::TimeTicks::Now();\n"
        "    BrowserWindowInterface* browser_window =\n"
        "        CreateBrowserWindow(std::move(params));\n",
        "tangent::ParseRestoredWindowIdentity(extra_data);",
    ),
    # e. A hidden host is never the restore's \"normal browser\" result: it
    #    must not receive startup URLs, must not be the browser returned to
    #    StartupBrowserCreator, and must not suppress the visible-shell
    #    fallback when only hidden hosts were restored.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      // 2. Track TYPE_NORMAL browsers.\n"
        "      if (is_normal_window) {\n",
        "      // 2. Track TYPE_NORMAL browsers.\n"
        "      // Tangent: hidden space hosts are internal — never the returned\n"
        "      // normal browser, never a startup-URL target, and they must not\n"
        "      // suppress the visible-shell fallback.\n"
        "      if (is_normal_window && !tangent::IsInternalBrowser(browser)) {\n",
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
        "    browser->GetWindow()->Show();\n",
        "    if (browser_ == browser) {\n"
        "      return;\n"
        "    }\n"
        "\n"
        "    // Tangent: internal space hosts restore hidden — never Show().\n"
        "    if (tangent::IsInternalBrowser(browser)) {\n"
        "      BrowserInitState::From(browser)->set_is_session_restore(false);\n"
        "      return;\n"
        "    }\n"
        "\n"
        "    browser->GetWindow()->Show();\n",
        "internal space hosts restore hidden",
    ),
    # h. Hand-over seam: after a window's tabs exist, a tagged host is
    #    validated against the workspace catalog and adopted (or closed) by
    #    the workspace service — an explicit callback, never a BrowserList
    #    scan.
    (
        "chrome/browser/sessions/session_restore.cc",
        "      CHECK(browser->GetTabStripModel()->GetActiveWebContents());\n"
        "    }\n",
        "      CHECK(browser->GetTabStripModel()->GetActiveWebContents());\n"
        "\n"
        "      // Tangent: hand restored hidden space hosts to the workspace\n"
        "      // layer for catalog validation and adoption; a deleted/rebound/\n"
        "      // duplicate record is closed there (deterministic discard).\n"
        "      tangent::MaybeAdoptRestoredSpaceHost(\n"
        "          window->extra_data, tangent::BrowserForInterface(browser));\n"
        "    }\n",
        "tangent::MaybeAdoptRestoredSpaceHost(\n"
        "          window->extra_data,",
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
        "    // gate, and it is final: a read error is logged, never replayed.\n"
        "    tangent::CompleteTangentSessionRestore(profile_, !read_error_);\n"
        "    return result;\n",
        "CompleteTangentSessionRestore(profile_, !read_error_)",
    ),
    # i2. Every restorer exit answers the gate. An async restorer whose browser
    #     closes mid-restore deletes itself in OnBrowserClosed without reaching
    #     the completion seam above, which left PrepareSpace waiting forever
    #. The destructor sees every exit; after the seam it is a no-op.
    #     The restorer's ScopedProfileKeepAlive keeps profile_ valid here.
    (
        "chrome/browser/sessions/session_restore.cc",
        "  ~SessionRestoreImpl() override { GetActiveSessionRestorers().erase(this); }\n",
        "  ~SessionRestoreImpl() override {\n"
        "    // Tangent: answers the per-profile PrepareSpace gate from every exit.\n"
        "    tangent::AbandonTangentSessionRestore(profile_);\n"
        "    GetActiveSessionRestorers().erase(this);\n"
        "  }\n",
        "tangent::AbandonTangentSessionRestore(profile_)",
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
        "  if (browser->GetTabStripModel()->empty()) {\n"
        "    AddTabAt(browser, GURL(), -1, true);\n"
        "  }\n",
        "  // Tangent: no NTP — a new empty window (Cmd+N) opens with zero\n"
        "  // tabs and shows the active space's empty-state Landing.\n"
        "  if (browser->GetTabStripModel()->empty() &&\n"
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
        '    "//tangent/browser/session:unit_tests",\n'
        '    "//tangent/browser/spaces:unit_tests",\n'
        '    "//tangent/browser/surfaces:unit_tests",\n'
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
        'if (!is_android) {\n  test("browser_tests") {\n',
        "if (!is_android) {\n"
        '  test("tangent_browser_tests") {\n'
        "    use_xvfb = use_xvfb_in_this_config\n"
        '    configs += [ ":disable_thinlto_cache_flags" ]\n'
        '    defines = [ "HAS_OUT_OF_PROC_TEST_RUNNER" ]\n'
        "    deps = [\n"
        '      ":test_support",\n'
        '      ":test_support_ui",\n'
        '      "//chrome:packed_resources",\n'
        '      "//chrome:resources",\n'
        '      "//chrome:strings",\n'
        '      "//chrome/test/base:browser_tests_runner",\n'
        '      "//tangent/browser/test:browser_tests",\n'
        "    ]\n"
        "  }\n"
        "}\n"
        "\n"
        "if (!is_android) {\n"
        '  test("browser_tests") {\n',
        'test("tangent_browser_tests")',
    ),
    # Phase 1 steal-prevention seam: internal (hidden) host BrowserViews never bind
    # tab contents into their contents views. One virtual predicate guards
    # the activation bind and all four split-state paths (ShowSplitView,
    # UpdateActiveTabInSplitView, the kContentsChanged swap, and
    # MaybeUpdateSplitView); a second hook lets TangentBrowserView own the suppressed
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
    # Zoom: Tangent's GPUI indicator follows the page's ZoomController
    # (TangentBrowserView::SyncZoomToGpui), on the window bar or an attached
    # Peek's bar. BrowserView's zoom callback drives the location bar's zoom
    # icon and raises ZoomBubbleView, on a hidden host for every Tangent
    # page; the virtual lets TangentBrowserView own it (owned-surfaces.md,
    # Zoom).
    (
        "chrome/browser/ui/views/frame/browser_view.h",
        "  // Called by BrowserWindowZoomObserver when zoom changes on the active tab.\n"
        "  void ZoomChangedForActiveTab(bool can_show_bubble);\n",
        "  // Called by BrowserWindowZoomObserver when zoom changes on the active tab.\n"
        "  // Tangent: virtual so TangentBrowserView owns the zoom indicator.\n"
        "  virtual void ZoomChangedForActiveTab(bool can_show_bubble);\n",
        "TangentBrowserView owns the zoom indicator.",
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
        "      if (active_tab->GetSplit() == change.split_id) {\n"
        "        multi_contents_view_->SwapContentsInSplitView();\n"
        "      }\n",
        "      // Tangent: hidden hosts never update split contents.\n"
        "      if (ShouldBindActiveContentsToBrowserView() &&\n"
        "          active_tab->GetSplit() == change.split_id) {\n"
        "        multi_contents_view_->SwapContentsInSplitView();\n"
        "      }\n",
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
        "  return browser ? BrowserWindow::FromBrowser(browser) : nullptr;\n"
        "}\n",
        "BrowserWindow* DevToolsToolboxDelegate::GetInspectedBrowserWindow() {\n"
        "  if (!inspected_web_contents_) {\n"
        "    return nullptr;\n"
        "  }\n"
        "  BrowserWindowInterface* browser =\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->PresentationBrowserForContents(inspected_web_contents_.get());\n"
        "  return browser ? BrowserWindow::FromBrowser(browser) : nullptr;\n"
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
        "  return browser ? BrowserWindow::FromBrowser(browser) : nullptr;\n"
        "}\n",
        "BrowserWindow* DevToolsWindow::GetInspectedBrowserWindow() {\n"
        "  content::WebContents* inspected_web_contents = GetInspectedWebContents();\n"
        "  if (!inspected_web_contents) {\n"
        "    return nullptr;\n"
        "  }\n"
        "  BrowserWindowInterface* browser =\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->PresentationBrowserForContents(inspected_web_contents);\n"
        "  return browser ? BrowserWindow::FromBrowser(browser) : nullptr;\n"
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
        "  // Dock topology only: in a Tangent viewport the split's geometry is\n"
        "  // GPUI's, and no stock strategy reaches the presenter.\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "      ->RequestRefresh(GetInspectedWebContents());\n"
        "}\n",
        "the split's geometry is\n"
        "  // GPUI's",
    ),
    # Tangent draws the docked split where a Tangent viewport presents the
    # inspected tab (docs/tab-model.md "Docked DevTools split"). The
    # frontend loads with can_dock and tangent_split, decided once at
    # Create: it keeps its dock state (kebab, close button, Cmd+Shift+D) but
    # lays out no split of its own (the AdvancedApp gate below). Its dock
    # state is a projection of the presenting window's dock side: read at
    # load (GetPreferences), pushed in on every change (setDockSide), and
    # every change it asks for (setIsDocked) is routed to that window's
    # gateway, whose side, not the request, is then applied.
    (
        "chrome/browser/devtools/devtools_window.cc",
        "  GURL url(GetDevToolsURL(profile, frontend_type, frontend_url, can_dock, panel,\n"
        "                          has_other_clients, browser_connection));\n",
        "  GURL url(GetDevToolsURL(profile, frontend_type, frontend_url, can_dock, panel,\n"
        "                          has_other_clients, browser_connection));\n"
        "  const bool tangent_split =\n"
        "      can_dock && frontend_type == kFrontendDefault &&\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()\n"
        "          ->HostsNativeSplit(inspected_web_contents);\n"
        "  if (tangent_split) {\n"
        "    url = GURL(url.spec() + \"&tangent_split=true\");\n"
        "  }\n",
        "url = GURL(url.spec() + \"&tangent_split=true\");",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "  return new DevToolsWindow(frontend_type, profile,\n"
        "                            std::move(main_web_contents), bindings,\n"
        "                            inspected_web_contents, can_dock, opened_by,\n"
        "                            inspected_browser_session_id);\n"
        "}\n",
        "  DevToolsWindow* window = new DevToolsWindow(\n"
        "      frontend_type, profile, std::move(main_web_contents), bindings,\n"
        "      inspected_web_contents, can_dock, opened_by,\n"
        "      inspected_browser_session_id);\n"
        "  window->tangent_split_ = tangent_split;\n"
        "  return window;\n"
        "}\n",
        "window->tangent_split_ = tangent_split;",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "void DevToolsWindow::SetIsDocked(bool dock_requested) {\n"
        "  if (life_stage_ == kClosing) {\n"
        "    return;\n"
        "  }\n",
        "void DevToolsWindow::SetIsDocked(bool dock_requested) {\n"
        "  TangentApplyDocked(\n"
        "      tangent::TangentDevToolsDockCoordinator::GetInstance()->DockRequested(\n"
        "          this, dock_requested, life_stage_ == kLoadCompleted));\n"
        "}\n"
        "\n"
        "void DevToolsWindow::TangentConverge(bool docked, std::string_view side) {\n"
        "  if (life_stage_ != kLoadCompleted) {\n"
        "    return;  // Its first setIsDocked decides, from the side it loaded.\n"
        "  }\n"
        "  if (is_docked_ != docked) {\n"
        "    TangentApplyDocked(docked);\n"
        "  }\n"
        "  if (tangent_split_) {\n"
        "    bindings_->CallClientMethod(\"DevToolsAPI\", \"setDockSide\",\n"
        "                                base::Value(side));\n"
        "  }\n"
        "}\n"
        "\n"
        "void DevToolsWindow::TangentApplyDocked(bool dock_requested) {\n"
        "  if (life_stage_ == kClosing) {\n"
        "    return;\n"
        "  }\n",
        "void DevToolsWindow::TangentApplyDocked(bool dock_requested) {",
    ),
    (
        "chrome/browser/devtools/devtools_ui_bindings.cc",
        '#include "ui/shell_dialogs/select_file_dialog.h"\n',
        '#include "ui/shell_dialogs/select_file_dialog.h"\n'
        '#include "tangent/browser/ui/views/'
        'tangent_devtools_dock_coordinator.h"\n',
        "tangent_devtools_dock_coordinator.h",
    ),
    (
        "chrome/browser/devtools/devtools_ui_bindings.cc",
        "      key == \"hasOtherClients\" || key == \"uiDevTools\" ||\n"
        "      key == \"browserConnection\") {\n",
        "      key == \"hasOtherClients\" || key == \"uiDevTools\" ||\n"
        "      key == \"browserConnection\" || key == \"tangent_split\") {\n",
        "key == \"browserConnection\" || key == \"tangent_split\") {",
    ),
    (
        "chrome/browser/devtools/devtools_ui_bindings.cc",
        "void DevToolsUIBindings::GetPreferences(DispatchCallback callback) {\n"
        "  base::Value settings = base::Value(settings_.Get());\n",
        "void DevToolsUIBindings::GetPreferences(DispatchCallback callback) {\n"
        "  base::Value settings = base::Value(settings_.Get());\n"
        "  tangent::TangentDevToolsDockCoordinator::GetInstance()->ProjectDockSide(\n"
        "      web_contents_, settings.GetDict());\n",
        "->ProjectDockSide(\n"
        "      web_contents_, settings.GetDict());",
    ),
    (
        "chrome/browser/devtools/devtools_window.cc",
        "      prefs::kDevToolsGoogleDeveloperProgramProfileAvailability,\n"
        "      /* enabled */ 0);\n"
        "}\n",
        "      prefs::kDevToolsGoogleDeveloperProgramProfileAvailability,\n"
        "      /* enabled */ 0);\n"
        "  tangent::RegisterDevToolsDockPrefs(registry);\n"
        "}\n",
        "tangent::RegisterDevToolsDockPrefs(registry);",
    ),
    # The presenting window's hooks (tangent_devtools_dock_coordinator): its
    # divider menu's Close, whether the frontend loaded with tangent_split,
    # its toolbox (device toolbar and page placeholder, placed beneath the
    # page), the stock docking body, and converging on the window's side:
    # the docked state it decides, and the side pushed into the frontend.
    (
        "chrome/browser/devtools/devtools_window.h",
        "  void SetLoadCompletedCallback(base::OnceClosure closure);\n",
        "  void SetLoadCompletedCallback(base::OnceClosure closure);\n"
        "\n"
        "  // Tangent: see tangent_devtools_dock_coordinator.h.\n"
        "  void TangentCloseDocked() { CloseWindow(); }\n"
        "  bool tangent_split() const { return tangent_split_; }\n"
        "  content::WebContents* tangent_toolbox() const {\n"
        "    return toolbox_web_contents_.get();\n"
        "  }\n"
        "  void TangentApplyDocked(bool docked);\n"
        "  void TangentConverge(bool docked, std::string_view side);\n",
        "void TangentConverge(bool docked, std::string_view side);",
    ),
    (
        "chrome/browser/devtools/devtools_window.h",
        "  const bool can_dock_;\n",
        "  const bool can_dock_;\n"
        "  bool tangent_split_ = false;\n",
        "bool tangent_split_ = false;",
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
    # The frontend in a Tangent viewport (docs/tab-model.md "DevTools"). The
    # browser loads it with can_dock and tangent_split: its dock state stays
    # live (kebab, close button, Cmd+Shift+D) but is a projection of the
    # presenting window's dock side, pushed in through setDockSide, and every
    # change it asks for reaches that window's gateway. It never lays out a
    # split of its own: the device toolbar and page placeholder live in the
    # toolbox window, which the browser places beneath the page.
    (
        "third_party/devtools-frontend/src/front_end/panels/emulation/AdvancedApp.ts",
        "let appInstance: AdvancedApp|null = null;\n",
        "let appInstance: AdvancedApp|null = null;\n"
        "\n"
        "// Tangent: the browser draws the split; see the comment in apply-wiring.py.\n"
        "const tangentSplit = new URLSearchParams(window.location.search).has('tangent_split');\n",
        "const tangentSplit = new URLSearchParams(",
    ),
    (
        "third_party/devtools-frontend/src/front_end/panels/emulation/AdvancedApp.ts",
        "    if (event.data.to !== UI.DockController.DockState.UNDOCKED) {\n"
        "      return;\n"
        "    }\n",
        "    if (event.data.to !== UI.DockController.DockState.UNDOCKED && !tangentSplit) {\n"
        "      return;\n"
        "    }\n",
        "DockState.UNDOCKED && !tangentSplit) {",
    ),
    (
        "third_party/devtools-frontend/src/front_end/panels/emulation/AdvancedApp.ts",
        "    if (event.data.to === UI.DockController.DockState.UNDOCKED && this.toolboxRootView) {\n",
        "    if (!tangentSplit && event.data.to === UI.DockController.DockState.UNDOCKED && this.toolboxRootView) {\n",
        "if (!tangentSplit && event.data.to ===",
    ),
    (
        "third_party/devtools-frontend/src/front_end/panels/emulation/AdvancedApp.ts",
        "    if (toDockSide === UI.DockController.DockState.UNDOCKED) {\n",
        "    if (tangentSplit || toDockSide === UI.DockController.DockState.UNDOCKED) {\n",
        "if (tangentSplit || toDockSide ===",
    ),
    (
        "third_party/devtools-frontend/src/front_end/panels/emulation/AdvancedApp.ts",
        "    if (event.data.from && event.data.from === UI.DockController.DockState.UNDOCKED) {\n",
        "    if (!tangentSplit && event.data.from && event.data.from === UI.DockController.DockState.UNDOCKED) {\n",
        "if (!tangentSplit && event.data.from &&",
    ),
    (
        "third_party/devtools-frontend/src/front_end/panels/emulation/AdvancedApp.ts",
        "    return UI.DockController.DockController.instance().dockSide() !== UI.DockController.DockState.UNDOCKED;\n",
        "    return !tangentSplit &&\n"
        "        UI.DockController.DockController.instance().dockSide() !== UI.DockController.DockState.UNDOCKED;\n",
        "return !tangentSplit &&",
    ),
    (
        "third_party/devtools-frontend/src/front_end/panels/emulation/AdvancedApp.ts",
        "    this.onDockSideChange();\n",
        "    this.onDockSideChange();\n"
        "    if (tangentSplit) {\n"
        "      Host.InspectorFrontendHost.InspectorFrontendHostInstance.events.addEventListener(\n"
        "          Host.InspectorFrontendHostAPI.Events.SetDockSide,\n"
        "          event => UI.DockController.DockController.instance().setDockSide(\n"
        "              event.data as UI.DockController.DockState));\n"
        "    }\n",
        "Host.InspectorFrontendHostAPI.Events.SetDockSide,",
    ),
    (
        "third_party/devtools-frontend/src/front_end/core/host/InspectorFrontendHostAPI.ts",
        "  SetUseSoftMenu = 'setUseSoftMenu',\n",
        "  SetUseSoftMenu = 'setUseSoftMenu',\n"
        "  SetDockSide = 'setDockSide',\n",
        "SetDockSide = 'setDockSide',",
    ),
    (
        "third_party/devtools-frontend/src/front_end/core/host/InspectorFrontendHostAPI.ts",
        "  [Events.SetUseSoftMenu, ['useSoftMenu']],\n",
        "  [Events.SetUseSoftMenu, ['useSoftMenu']],\n"
        "  [Events.SetDockSide, ['dockSide']],\n",
        "[Events.SetDockSide, ['dockSide']],",
    ),
    (
        "third_party/devtools-frontend/src/front_end/core/host/InspectorFrontendHostAPI.ts",
        "  [Events.SetUseSoftMenu]: boolean;\n",
        "  [Events.SetUseSoftMenu]: boolean;\n"
        "  [Events.SetDockSide]: string;\n",
        "[Events.SetDockSide]: string;",
    ),
    (
        "third_party/devtools-frontend/src/front_end/devtools_compatibility.js",
        "    setUseSoftMenu(useSoftMenu) {\n"
        "      this._dispatchOnInspectorFrontendAPI('setUseSoftMenu', [useSoftMenu]);\n"
        "    }\n",
        "    setUseSoftMenu(useSoftMenu) {\n"
        "      this._dispatchOnInspectorFrontendAPI('setUseSoftMenu', [useSoftMenu]);\n"
        "    }\n"
        "\n"
        "    /**\n"
        "     * Tangent: the presenting window's dock side.\n"
        "     * @param {string} dockSide\n"
        "     */\n"
        "    setDockSide(dockSide) {\n"
        "      this._dispatchOnInspectorFrontendAPI('setDockSide', [dockSide]);\n"
        "    }\n",
        "this._dispatchOnInspectorFrontendAPI('setDockSide', [dockSide]);",
    ),
    # Logical windows are spaces. windows.create may make a popup/panel
    # window (a stock popup Browser with a stock frame, the same home as a
    # page's window.open popup: password-manager pop-outs, wallet prompts).
    # A normal window, a tab moved out of its space, or an Incognito window
    # is refused before stock code changes anything (an Incognito request
    # creates the OTR profile further down). Bounds/focus mutation of a space
    # window has no defined Tangent transition and is refused below.
    (
        "chrome/browser/extensions/api/tabs/tabs_api.cc",
        "  EXTENSION_FUNCTION_VALIDATE(params);\n\n"
        "  DCHECK(extension() || source_context_type() == mojom::ContextType::kWebUi ||\n",
        "  EXTENSION_FUNCTION_VALIDATE(params);\n\n"
        "  if (extension()) {\n"
        "    const bool tangent_popup =\n"
        "        params->create_data &&\n"
        "        (params->create_data->type == windows::CreateType::kPopup ||\n"
        "         params->create_data->type == windows::CreateType::kPanel);\n"
        "    const bool tangent_moves_tab =\n"
        "        params->create_data && params->create_data->tab_id.has_value();\n"
        "    const bool tangent_incognito =\n"
        "        params->create_data &&\n"
        "        params->create_data->incognito.value_or(false);\n"
        "    std::string tangent_error;\n"
        "    if (tangent::TangentExtensionApi::ShouldRejectWindowCreate(\n"
        "            *this, tangent_popup, tangent_moves_tab, tangent_incognito,\n"
        "            &tangent_error)) {\n"
        "      return RespondNow(Error(std::move(tangent_error)));\n"
        "    }\n"
        "  }\n\n"
        "  DCHECK(extension() || source_context_type() == mojom::ContextType::kWebUi ||\n",
        "*this, tangent_popup, tangent_moves_tab, tangent_incognito,",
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
        '#include "tangent/browser/session/tangent_tab_restore_scope.h"\n',
        "tangent/browser/session/tangent_tab_restore_scope.h",
    ),
    (
        "chrome/browser/ui/browser_tab_strip_model_delegate.cc",
        "  return browser_->GetProfile() && !browser_->GetProfile()->IsOffTheRecord();\n",
        "  // Tangent: which Tangent containers record closed tabs, and when, is\n"
        "  // one policy (tangent_tab_restore_scope.h).\n"
        "  return browser_->GetProfile() && !browser_->GetProfile()->IsOffTheRecord() &&\n"
        "         tangent::BrowserRecordsClosedTabs(browser_);\n",
        "tangent::BrowserRecordsClosedTabs(browser_);",
    ),
    (
        "chrome/browser/ui/unload_controller.cc",
        "  if (tab_restore_service && notify_restore_service) {\n",
        "  if (tab_restore_service && notify_restore_service &&\n"
        "      !tangent::IsInternalBrowser(browser_) &&\n"
        "      !tangent::IsEphemeralViewportBrowser(browser_)) {\n",
        "notify_restore_service &&\n"
        "      !tangent::IsInternalBrowser(browser_) &&\n"
        "      !tangent::IsEphemeralViewportBrowser(browser_)",
    ),
    # Chromium's signer enumerates nested dylibs explicitly and provides no
    # CodeSignConfig extension point for this local list. Keep the sole
    # unavoidable stock delta declarative here: an unsigned GPUI dylib would
    # fail library validation/notarisation even though GN put it in the
    # correct atomic-update directory.
    (
        "chrome/installer/mac/signing/parts.py",
        "    dylibs = [\n"
        "        'libaperitif.dylib',\n"
        "        'libvk_swiftshader.dylib',\n"
        "        'libvulkan.dylib',\n"
        "    ]\n",
        "    dylibs = [\n"
        "        'libaperitif.dylib',\n"
        "        'libvk_swiftshader.dylib',\n"
        "        'libvulkan.dylib',\n"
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
        "#elif BUILDFLAG(IS_MAC)\n"
        '  product_name = "Chrome_Mac";\n'
        "#elif BUILDFLAG(IS_WIN)\n"
        '  product_name = "Chrome";\n'
        "#else\n"
        "  NOTREACHED();\n"
        "#endif\n"
        "\n"
        "#if BUILDFLAG(IS_ANDROID)\n"
        "  std::string_view version = version_info::GetVersionNumber();\n"
        "#else\n"
        "  std::string_view version = UpdaterVersion();\n"
        "#endif\n",
        "#elif BUILDFLAG(IS_MAC)\n"
        "#if defined(TANGENT_CRASH_REPORT_URL)\n"
        '  product_name = "Tangent_Mac";\n'
        "#else\n"
        '  product_name = "Chrome_Mac";\n'
        "#endif\n"
        "#elif BUILDFLAG(IS_WIN)\n"
        '  product_name = "Chrome";\n'
        "#else\n"
        "  NOTREACHED();\n"
        "#endif\n"
        "\n"
        "#if BUILDFLAG(IS_ANDROID)\n"
        "  std::string_view version = version_info::GetVersionNumber();\n"
        "#elif defined(TANGENT_RELEASE_VERSION)\n"
        "  std::string_view version = TANGENT_RELEASE_VERSION;\n"
        "#else\n"
        "  std::string_view version = UpdaterVersion();\n"
        "#endif\n",
        'product_name = "Tangent_Mac"',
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
    # TM-4. Every closed-entry restore goes through the Tangent gateway
    # (tangent_tab_restore_scope.h), which restores into the entry's own
    # space host and presents the tab in a viewport.
    #   - TabRestorer (History › Recently Closed, Cmd+Shift+T with no
    #     window) used FindTabbedBrowser: a hidden space host or a viewport
    #     shell.
    #   - chrome::RestoreTab (IDC_RESTORE_TAB reaching a Browser, the
    #     restore-tab action) restored into the Browser it was given.
    #   - A space host's window is never shown by a restore.
    #   - The History menu follows the displayed space's profile, so other
    #     profiles' closed tabs are listed while their spaces are shown.
    (
        "chrome/browser/app_controller_mac.mm",
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        '#include "tangent/browser/ui/tangent_commands.h"\n'
        '#include "tangent/browser/session/tangent_tab_restore_scope.h"\n',
        "tangent/browser/session/tangent_tab_restore_scope.h",
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "void TabRestorer::DoRestoreTab(Profile* profile, SessionID session_id) {\n"
        "  DCHECK(profile);\n"
        "  auto* service = TabRestoreServiceFactory::GetForProfile(profile);\n"
        "  if (!service)\n"
        "    return;\n"
        "  BrowserWindowInterface* browser =\n"
        "      ProfileBrowserCollection::GetForProfile(profile)->FindTabbedBrowser();\n"
        "  sessions::LiveTabContext* context =\n"
        "      browser ? BrowserLiveTabContext::From(browser) : nullptr;\n"
        "  if (session_id.is_valid()) {\n"
        "    service->RestoreEntryById(context, session_id,\n"
        "                              WindowOpenDisposition::UNKNOWN);\n"
        "  } else {\n"
        "    service->RestoreMostRecentEntry(context);\n"
        "  }\n"
        "}\n",
        "void TabRestorer::DoRestoreTab(Profile* profile, SessionID session_id) {\n"
        "  DCHECK(profile);\n"
        "  // Tangent: the closed entry restores into its own space's host and is\n"
        "  // shown in a viewport.\n"
        "  tangent::RestoreClosedEntry(profile, session_id);\n"
        "}\n",
        "tangent::RestoreClosedEntry(profile, session_id);",
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "  Profile* profile = browser->GetProfile();\n"
        "\n"
        "  _lastActiveBrowser = browser->GetWeakPtr();\n"
        "  [self setLastProfile:profile];\n",
        "  // Tangent: the app menus act for the displayed space's profile.\n"
        "  Profile* profile = tangent::AppMenuProfileForWindow(browser);\n"
        "\n"
        "  _lastActiveBrowser = browser->GetWeakPtr();\n"
        "  [self setLastProfile:profile];\n",
        "tangent::AppMenuProfileForWindow(browser)",
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "- (void)initMenuState {\n",
        "- (void)initMenuState {\n"
        "  // Tangent: a space switch in the main window rebinds the app menus.\n"
        "  tangent::SetAppMenuProfileFollower(base::BindRepeating(\n"
        "      [](Profile* profile) {\n"
        "        [AppController.sharedController setLastProfile:profile];\n"
        "      }));\n",
        "tangent::SetAppMenuProfileFollower",
    ),
    (
        "chrome/browser/ui/browser_tab_restorer.cc",
        '#include "components/sessions/core/tab_restore_service_observer.h"\n',
        '#include "components/sessions/core/tab_restore_service_observer.h"\n'
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent/browser/ui/tangent_commands.h",
    ),
    (
        "chrome/browser/ui/browser_tab_restorer.cc",
        "void RestoreTab(BrowserWindowInterface* browser) {\n"
        '  base::RecordAction(base::UserMetricsAction("RestoreTab"));\n',
        "void RestoreTab(BrowserWindowInterface* browser) {\n"
        '  base::RecordAction(base::UserMetricsAction("RestoreTab"));\n'
        "  if (tangent::RestoreClosedEntryForBrowser(browser)) {\n"
        "    return;\n"
        "  }\n",
        "tangent::RestoreClosedEntryForBrowser(browser)",
    ),
    (
        "chrome/browser/ui/browser_live_tab_context.cc",
        '#include "tangent/browser/session/tangent_tab_restore_scope.h"\n',
        '#include "tangent/browser/session/tangent_tab_restore_scope.h"\n'
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent/browser/tangent_headless_registry.h",
    ),
    (
        "chrome/browser/ui/browser_live_tab_context.cc",
        "void BrowserLiveTabContext::ShowBrowserWindow() {\n"
        "  base_window_->Show();\n"
        "}\n",
        "void BrowserLiveTabContext::ShowBrowserWindow() {\n"
        "  // Tangent: a restore into a hidden host never shows it; the restore\n"
        "  // gateway presents the tab in a viewport.\n"
        "  if (tangent::IsInternalBrowser(&*browser_)) {\n"
        "    return;\n"
        "  }\n"
        "  base_window_->Show();\n"
        "}\n",
        "tangent::IsInternalBrowser(&*browser_)",
    ),
    # relaunch restores every window, each on its own space
    # (docs/tab-model.md "Persistence and restore"). A viewport shell holds no
    # tabs, and Chromium drops a tabless window at the load, the rebuild and
    # the restore. Each seam admits one only when it carries the viewport
    # key. components/sessions cannot depend on Tangent, so the load spells
    # the key out; it is tangent::kSessionWindowViewportSpaceKey.
    (
        "components/sessions/core/session_service_commands.cc",
        "    if (window->tabs.empty() || window->is_constrained) {\n"
        "      discarded_window_ids->insert(window->window_id);\n",
        "    // Tangent: a viewport shell holds no tabs and is kept for its window\n"
        "    // and the space it showed (\"tangent.viewport_space\").\n"
        "    const bool tangent_viewport_shell =\n"
        "        window->extra_data.contains(\"tangent.viewport_space\");\n"
        "    if ((window->tabs.empty() && !tangent_viewport_shell) ||\n"
        "        window->is_constrained) {\n"
        "      discarded_window_ids->insert(window->window_id);\n",
        "const bool tangent_viewport_shell =",
    ),
    (
        "components/sessions/core/session_service_commands.cc",
        "  for (const auto& window : *valid_windows) {\n"
        "    DCHECK(!window->tabs.empty());\n",
        "  for (const auto& window : *valid_windows) {\n"
        "    // Tangent: a viewport shell is the one tabless window kept.\n"
        "    DCHECK(!window->tabs.empty() ||\n"
        "           window->extra_data.contains(\"tangent.viewport_space\"));\n",
        "the one tabless window kept",
    ),
    (
        "chrome/browser/sessions/session_service_base.cc",
        "        if (ShouldTrackBrowser(browser) &&\n"
        "            browser->GetTabStripModel()->count() && browser->GetWindow()) {\n",
        "        // Tangent: a viewport shell holds no tabs but is kept for its\n"
        "        // window and the space it showed.\n"
        "        if (ShouldTrackBrowser(browser) &&\n"
        "            (browser->GetTabStripModel()->count() ||\n"
        "             tangent::ViewportSessionSpace(browser)) &&\n"
        "            browser->GetWindow()) {\n",
        "tangent::ViewportSessionSpace(browser)) &&",
    ),
    (
        "chrome/browser/sessions/session_service_base.cc",
        "              tangent::kSessionWindowRoleFavoritesValue));\n"
        "    }\n"
        "  }\n",
        "              tangent::kSessionWindowRoleFavoritesValue));\n"
        "    }\n"
        "    // Tangent: a viewport shell's SpaceId survives compaction too.\n"
        "    if (const std::optional<std::string> viewport_space =\n"
        "            tangent::ViewportSessionSpace(browser)) {\n"
        "      command_storage_manager()->AppendRebuildCommand(\n"
        "          sessions::CreateAddWindowExtraDataCommand(\n"
        "              browser->GetSessionID(),\n"
        "              tangent::kSessionWindowViewportSpaceKey,\n"
        "              *viewport_space));\n"
        "    }\n"
        "  }\n",
        "a viewport shell's SpaceId survives compaction too",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "      if (window->window_id == active_window_id &&\n"
        "          !tangent::IsInternalBrowser(browser)) {\n"
        "        browser_to_activate = browser;\n"
        "      }\n",
        "      if (window->window_id == active_window_id &&\n"
        "          !tangent::IsInternalBrowser(browser)) {\n"
        "        browser_to_activate = browser;\n"
        "      }\n"
        "\n"
        "      // Tangent: every record's viewport key is read, whether or not it\n"
        "      // holds tabs, so a shell that held a tab keeps its space.\n"
        "      tangent::RestoreViewportShell(window->extra_data,\n"
        "                                    tangent::BrowserForInterface(browser));\n"
        "      // A viewport shell record restores its window and the space it\n"
        "      // showed; it never holds tabs, so the tab steps below do not apply\n"
        "      // (the load kept it only for its viewport key).\n"
        "      if (window->tabs.empty()) {\n"
        "        if (browser != browser_) {\n"
        "          browser->GetWindow()->Show();\n"
        "          BrowserInitState::From(browser)->set_is_session_restore(false);\n"
        "        }\n"
        "        continue;\n"
        "      }\n",
        "a shell that held a tab keeps its space",
    ),
    # A restore ends if a session service it reads is destroyed under the
    # read. The service drops the
    # reply, so the restorer used to wait forever, holding its keep-alive,
    # and quit hung.
    (
        "chrome/browser/sessions/session_restore.cc",
        "#include \"chrome/browser/sessions/session_service.h\"\n",
        "#include \"chrome/browser/sessions/session_service.h\"\n"
        "#include \"base/scoped_multi_source_observation.h\"\n"
        "#include \"chrome/browser/sessions/session_service_base_observer.h\"\n",
        "#include \"chrome/browser/sessions/session_service_base_observer.h\"",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "class SessionRestoreImpl : public BrowserCollectionObserver {\n",
        "class SessionRestoreImpl : public BrowserCollectionObserver,\n"
        "                           public SessionServiceBaseObserver {\n",
        "public SessionServiceBaseObserver {",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "      CHECK(service);\n"
        "      service->GetLastSession(",
        "      CHECK(service);\n"
        "      tangent_read_sources_.AddObservation(service);\n"
        "      service->GetLastSession(",
        "tangent_read_sources_.AddObservation(service);",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "      CHECK(app_service);\n",
        "      CHECK(app_service);\n"
        "      tangent_read_sources_.AddObservation(app_service);\n",
        "tangent_read_sources_.AddObservation(app_service);",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "        quit_closure_for_sync_restore_ = base::OnceClosure();\n"
        "      }\n",
        "        quit_closure_for_sync_restore_ = base::OnceClosure();\n"
        "      }\n"
        "      // Tangent: a read whose service was destroyed under it restores\n"
        "      // nothing.\n"
        "      if (tangent_read_lost_) {\n"
        "        delete this;\n"
        "        return nullptr;\n"
        "      }\n",
        "if (tangent_read_lost_) {",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "    SortWindowsByWindowId();\n",
        "    // Tangent: every read is in; no service destruction can lose one now.\n"
        "    tangent_read_sources_.RemoveAllObservations();\n"
        "    SortWindowsByWindowId();\n",
        "every read is in; no service destruction can lose one now",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "  Profile* profile() { return profile_; }\n",
        "  // SessionServiceBaseObserver:\n"
        "  // Tangent: a service destroyed under an outstanding read (quit during a\n"
        "  // lazy restore) never answers it, so the restore ends here. The\n"
        "  // destructor abandons the Tangent gate and drops the keep-alives.\n"
        "  void OnDestroying(SessionServiceBase* service) override {\n"
        "    tangent_read_sources_.RemoveAllObservations();\n"
        "    tangent_read_lost_ = true;\n"
        "    if (synchronous_) {\n"
        "      if (quit_closure_for_sync_restore_) {\n"
        "        std::move(quit_closure_for_sync_restore_).Run();\n"
        "      }\n"
        "      return;\n"
        "    }\n"
        "    // Posted: this runs inside the service's destructor. Nothing can\n"
        "    // delete this restorer before the task runs.\n"
        "    browser_collection_observation_.Reset();\n"
        "    base::SingleThreadTaskRunner::GetCurrentDefault()->DeleteSoon(FROM_HERE,\n"
        "                                                                  this);\n"
        "  }\n"
        "\n"
        "  Profile* profile() { return profile_; }\n",
        "void OnDestroying(SessionServiceBase* service) override {",
    ),
    (
        "chrome/browser/sessions/session_restore.cc",
        "  base::OnceClosure quit_closure_for_sync_restore_;\n",
        "  base::OnceClosure quit_closure_for_sync_restore_;\n"
        "\n"
        "  // Tangent: the session services with a read outstanding, and whether one\n"
        "  // was destroyed under its read.\n"
        "  base::ScopedMultiSourceObservation<SessionServiceBase,\n"
        "                                     SessionServiceBaseObserver>\n"
        "      tangent_read_sources_{this};\n"
        "  bool tangent_read_lost_ = false;\n",
        "tangent_read_sources_{this};",
    ),
    # Quit runs beforeunload for every tab that has one, hidden spaces
    # included, through one gateway. The shutdown scan admits hidden
    # hosts' tabs; each is shown in a window before its handler runs, or
    # skipped when no window can show it. Window close and tab close keep
    # the hidden-host gate above.
    (
        "chrome/browser/ui/unload_controller.cc",
        "  tabs_needing_before_unload_fired_ = GetTabsNeedingBeforeUnloadFired();\n"
        "  if (tabs_needing_before_unload_fired_.empty()) {\n"
        "    return false;\n"
        "  }\n"
        "\n"
        "  on_close_confirmed_ = on_close_confirmed;\n",
        "  {\n"
        "    // Tangent: quit asks every tab with a beforeunload, hidden ones too.\n"
        "    tangent::ScopedQuitBeforeUnloadScan quit_scan;\n"
        "    tabs_needing_before_unload_fired_ = GetTabsNeedingBeforeUnloadFired();\n"
        "  }\n"
        "  if (tabs_needing_before_unload_fired_.empty()) {\n"
        "    return false;\n"
        "  }\n"
        "\n"
        "  on_close_confirmed_ = on_close_confirmed;\n",
        "tangent::ScopedQuitBeforeUnloadScan quit_scan;",
    ),
    (
        "chrome/browser/ui/unload_controller.cc",
        "    // Null check render_view_host here as this gets called on a PostTask and\n"
        "    // the tab's render_view_host may have been nulled out.\n"
        "    if (web_contents->GetPrimaryMainFrame()->GetRenderViewHost()) {\n"
        "      // If there's a devtools window attached to |web_contents|,\n",
        "    // Null check render_view_host here as this gets called on a PostTask and\n"
        "    // the tab's render_view_host may have been nulled out.\n"
        "    if (web_contents->GetPrimaryMainFrame()->GetRenderViewHost()) {\n"
        "      // Tangent: a tab in a hidden space is shown in a window first, so\n"
        "      // its confirmation has somewhere to appear (the one gateway).\n"
        "      switch (tangent::PresentHiddenTabForBeforeUnload(\n"
        "          tangent::BrowserForInterface(browser_), web_contents,\n"
        "          base::BindOnce(&UnloadController::ProcessPendingTabs,\n"
        "                         weak_factory_.GetWeakPtr(), false))) {\n"
        "        case tangent::BeforeUnloadPresentation::kDispatch:\n"
        "          break;\n"
        "        case tangent::BeforeUnloadPresentation::kDeferred:\n"
        "          return;\n"
        "        case tangent::BeforeUnloadPresentation::kSkip:\n"
        "          ClearUnloadState(web_contents, true);\n"
        "          return;\n"
        "      }\n"
        "      // If there's a devtools window attached to |web_contents|,\n",
        "tangent::PresentHiddenTabForBeforeUnload(",
    ),
    # A browser still asking beforeunload can cancel and keeps every tab, so
    # Tangent may still present them. Only a committed close
    # (unload running or done) makes a host unpresentable. Chromium's own
    # fact, read where it lives (tangent::IsCloseCommitted).
    (
        "chrome/browser/ui/unload_controller.h",
        "  bool is_attempting_to_close_browser() const { return state_ != State::kIdle; }\n",
        "  bool is_attempting_to_close_browser() const { return state_ != State::kIdle; }\n"
        "\n"
        "  // Tangent: the close can no longer be cancelled (unload handlers are\n"
        "  // running or done). Until then every tab survives a cancel.\n"
        "  bool is_close_committed() const {\n"
        "    return state_ == State::kRunningUnload ||\n"
        "           state_ == State::kUnloadCompleted;\n"
        "  }\n",
        "bool is_close_committed() const {",
    ),
    # Contract: windowless open gateway.
    # Opens that name no window (docs/tab-model.md). Stock code that opens a
    # tab for a profile without naming a window chose the window by profile:
    # a viewport shell (which holds no tabs) or a hidden space host (whose
    # tabs are never seen). Every such open now goes through ONE gateway,
    # tangent::RouteWindowlessOpen: the space a window shows for that
    # profile, inserted in the background, presented by the workspace. With
    # no such window the open is refused, never given a new window.
    (
        "chrome/browser/ui/navigator/browser_navigator.cc",
        '#include "chrome/browser/ui/web_applications/web_app_tabbed_utils.h"\n',
        '#include "chrome/browser/ui/web_applications/web_app_tabbed_utils.h"\n'
        '#include "tangent/browser/workspace/windowless_open.h"\n',
        "tangent/browser/workspace/windowless_open.h",
    ),
    # An Incognito open of a page Incognito cannot show reopens it for the
    # regular profile: a windowless open of that profile, routed below, not
    # a window found or created here.
    (
        "chrome/browser/ui/navigator/browser_navigator.cc",
        "    params->disposition = WindowOpenDisposition::SINGLETON_TAB;\n"
        "    params->browser = GetOrCreateBrowser(\n"
        "        profile, params->user_gesture, params->should_trigger_session_restore);\n",
        "    params->disposition = WindowOpenDisposition::SINGLETON_TAB;\n"
        "    // Tangent: the regular profile's open goes through the windowless-open\n"
        "    // gateway in NavigateImpl.\n"
        "    params->initiating_profile = profile;\n"
        "    params->browser = nullptr;\n",
        "the regular profile's open goes through the windowless-open",
    ),
    (
        "chrome/browser/ui/navigator/browser_navigator.cc",
        "  if (!AdjustNavigateParamsForURL(params)) {\n"
        "    return nullptr;\n"
        "  }\n",
        "  if (!AdjustNavigateParamsForURL(params)) {\n"
        "    return nullptr;\n"
        "  }\n"
        "\n"
        "  // Tangent: a tab open whose window stock would choose by profile (no\n"
        "  // Browser, a viewport shell, or one that cannot hold tabs) goes through\n"
        "  // the one windowless-open gateway. It re-enters Navigate() with the\n"
        "  // space's host, which is not routed again.\n"
        "  if (tangent::IsWindowlessTabOpen(*params, WindowCanOpenTabs(*params))) {\n"
        "    return tangent::RouteWindowlessOpen(params);\n"
        "  }\n",
        "tangent::RouteWindowlessOpen(params);",
    ),
    # Searching by Browser profile, the window finders never pick a space
    # host or a viewport shell. On macOS IsOnCurrentWorkspace() is true for a
    # hidden host, so the stock filter never skipped one.
    (
        "chrome/browser/ui/browser_window/internal/profile_browser_collection.cc",
        '#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"\n',
        '#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"\n'
        '#include "tangent/browser/workspace/windowless_open.h"\n',
        "tangent/browser/workspace/windowless_open.h",
    ),
    (
        "chrome/browser/ui/browser_window/internal/profile_browser_collection.cc",
        "    if (browser->GetType() != BrowserWindowInterface::TYPE_NORMAL ||\n"
        "        browser->IsDeleteScheduled()) {\n"
        "      return true;\n"
        "    }\n",
        "    if (browser->GetType() != BrowserWindowInterface::TYPE_NORMAL ||\n"
        "        browser->IsDeleteScheduled() ||\n"
        "        tangent::IsNeverATabTarget(browser)) {\n"
        "      return true;\n"
        "    }\n",
        "tangent::IsNeverATabTarget(browser)) {",
    ),
    (
        "chrome/browser/extensions/browser_window_util.cc",
        '#include "extensions/buildflags/buildflags.h"\n',
        '#include "extensions/buildflags/buildflags.h"\n'
        '#include "tangent/browser/workspace/windowless_open.h"\n',
        "tangent/browser/workspace/windowless_open.h",
    ),
    (
        "chrome/browser/extensions/browser_window_util.cc",
        "  if (restrict_to_normal_browsers &&\n"
        "      browser.GetType() != BrowserWindowInterface::TYPE_NORMAL) {\n"
        "    return false;\n"
        "  }\n",
        "  if (restrict_to_normal_browsers &&\n"
        "      (browser.GetType() != BrowserWindowInterface::TYPE_NORMAL ||\n"
        "       tangent::IsNeverATabTarget(&browser))) {\n"
        "    return false;\n"
        "  }\n",
        "tangent::IsNeverATabTarget(&browser))) {",
    ),
    # Contract: profile's window shows it (FindTabbedBrowser, GetLastActiveNormalBrowserWithProfile).
    # A profile's window is the window that SHOWS it: a viewport shell found
    # by its committed space's profile (tab work sent to it goes through the
    # gateway). Only then the stock search, which skips hosts and shells.
    (
        "chrome/browser/ui/browser_window/internal/profile_browser_collection.cc",
        "BrowserWindowInterface* ProfileBrowserCollection::FindTabbedBrowser(\n"
        "    bool match_original_profiles) {\n",
        "BrowserWindowInterface* ProfileBrowserCollection::FindTabbedBrowser(\n"
        "    bool match_original_profiles) {\n"
        '  // Tangent: the window that shows this profile (docs/tab-model.md "Opens\n'
        '  // that name no window").\n'
        "  if (BrowserWindowInterface* shown = tangent::WindowShowingProfile(\n"
        "          &*profile_, match_original_profiles)) {\n"
        "    return shown;\n"
        "  }\n",
        "tangent::WindowShowingProfile(\n"
"          &*profile_, match_original_profiles)",
    ),
    (
        "chrome/browser/extensions/browser_window_util.cc",
        "BrowserWindowInterface* GetLastActiveNormalBrowserWithProfile(\n"
        "    Profile& profile,\n"
        "    bool include_incognito_or_parent) {\n",
        "BrowserWindowInterface* GetLastActiveNormalBrowserWithProfile(\n"
        "    Profile& profile,\n"
        "    bool include_incognito_or_parent) {\n"
        '  // Tangent: the window that shows this profile (docs/tab-model.md "Opens\n'
        '  // that name no window").\n'
        "  if (BrowserWindowInterface* shown = tangent::WindowShowingProfile(\n"
        "          &profile, include_incognito_or_parent)) {\n"
        "    return shown;\n"
        "  }\n",
        "tangent::WindowShowingProfile(\n"
"          &profile, include_incognito_or_parent)",
    ),
    # Contract: windowless open gateway (window.open).
    # window.open from an extension page with no window showing its profile:
    # Navigate() chooses, so a tab is refused by the gateway and a popup or a
    # new window is Navigate()'s own. No window is created to hold a tab.
    (
        "chrome/browser/extensions/chrome_extension_host_delegate.cc",
        '#include "chrome/browser/ui/prefs/prefs_tab_helper.h"\n',
        '#include "chrome/browser/ui/prefs/prefs_tab_helper.h"\n'
        '#include "tangent/browser/workspace/windowless_open.h"\n',
        "tangent/browser/workspace/windowless_open.h",
    ),
    (
        "chrome/browser/extensions/chrome_extension_host_delegate.cc",
        "  // Otherwise we need to create a browser.\n"
        "  if (GetBrowserWindowCreationStatusForProfile(*profile) !=\n"
        "      BrowserWindowInterface::CreationStatus::kOk) {\n"
        "    // No active browser and can't create a new one. Bail.\n"
        "    return;\n"
        "  }\n"
        "\n"
        "  BrowserWindowCreateParams params(BrowserWindowInterface::TYPE_NORMAL,\n"
        "                                   *profile, user_gesture);\n"
        "#if BUILDFLAG(IS_ANDROID)\n"
        "  // Android creates windows asynchronously.\n"
        "  auto callback = base::BindOnce(\n"
        "      &ChromeExtensionHostDelegate::NavigateBrowser, weak_factory_.GetWeakPtr(),\n"
        "      /*browser_created=*/true, std::move(web_contents), target_url,\n"
        "      extension_id, disposition, window_features, user_gesture);\n"
        "  CreateBrowserWindow(std::move(params), std::move(callback));\n"
        "  return;\n"
        "#else\n"
        "  // Other platforms create windows synchronously.\n"
        "  browser = CreateBrowserWindow(std::move(params));\n"
        "  CHECK(browser);\n"
        "  NavigateBrowser(/*browser_created=*/true, std::move(web_contents), target_url,\n"
        "                  extension_id, disposition, window_features, user_gesture,\n"
        "                  browser);\n"
        "#endif  // BUILDFLAG(IS_ANDROID)\n"
        "}\n",
        "  // Tangent: no window is created to hold an extension page's window.open.\n"
        "  // Navigate() chooses: a tab goes through the windowless-open gateway\n"
        '  // (docs/tab-model.md "Opens that name no window"), and a popup or new\n'
        "  // window is created by Navigate() itself.\n"
        "  if (GetBrowserWindowCreationStatusForProfile(*profile) !=\n"
        "      BrowserWindowInterface::CreationStatus::kOk) {\n"
        "    return;\n"
        "  }\n"
        "#if BUILDFLAG(IS_ANDROID)\n"
        "  BrowserWindowCreateParams params(BrowserWindowInterface::TYPE_NORMAL,\n"
        "                                   *profile, user_gesture);\n"
        "  auto callback = base::BindOnce(\n"
        "      &ChromeExtensionHostDelegate::NavigateBrowser, weak_factory_.GetWeakPtr(),\n"
        "      /*browser_created=*/true, std::move(web_contents), target_url,\n"
        "      extension_id, disposition, window_features, user_gesture);\n"
        "  CreateBrowserWindow(std::move(params), std::move(callback));\n"
        "#else\n"
        "  NavigateParams params(static_cast<BrowserWindowInterface*>(nullptr),\n"
        "                        std::move(web_contents));\n"
        "  params.initiating_profile = profile;\n"
        "  if (disposition == WindowOpenDisposition::NEW_POPUP) {\n"
        "    params.app_id = extension_id;\n"
        "  }\n"
        "  params.disposition = disposition;\n"
        "  params.window_features = window_features;\n"
        "  params.window_action = NavigateParams::WindowAction::kShowWindow;\n"
        "  params.user_gesture = user_gesture;\n"
        "  Navigate(&params);\n"
        "#endif  // BUILDFLAG(IS_ANDROID)\n"
        "}\n",
        "no window is created to hold an extension page",
    ),
    # Contract: windowless open gateway (openOptionsPage).
    # runtime.openOptionsPage with no window showing the profile goes through
    # the gateway (Navigate()), which opens a window on the profile's
    # last-used space for it. Stock creates no window here.
    (
        "chrome/browser/extensions/api/runtime/chrome_runtime_api_delegate.cc",
        '#include "chrome/browser/extensions/browser_window_util.h"\n',
        '#include "chrome/browser/extensions/browser_window_util.h"\n'
        '#include "tangent/browser/workspace/windowless_open.h"\n',
        "tangent/browser/workspace/windowless_open.h",
    ),
    (
        "chrome/browser/extensions/api/runtime/chrome_runtime_api_delegate.cc",
        "#else\n"
        "    // Other platforms create windows synchronously. Fallthrough and open\n"
        "    // the options page afterwards.\n"
        "    browser = CreateBrowserWindow(std::move(params));\n"
        "    CHECK(browser);\n"
        "#endif\n"
        "  }\n",
        "#else\n"
        "    // Tangent: no window is created for an options page here. Its open\n"
        "    // goes through the windowless-open gateway, which opens a window on\n"
        "    // `profile`'s last-used space when none shows it (docs/tab-model.md\n"
        '    // "Opens that name no window").\n'
        "    NavigateParams tangent_params(\n"
        "        profile, extensions::OptionsPageInfo::GetOptionsPage(extension),\n"
        "        ui::PAGE_TRANSITION_LINK);\n"
        "    tangent_params.disposition = WindowOpenDisposition::SINGLETON_TAB;\n"
        "    Navigate(&tangent_params);\n"
        "    std::move(callback).Run(true);\n"
        "    return;\n"
        "#endif\n"
        "  }\n",
        "no window is created for an options page here. Its open",
    ),
    # Contract: windowless open gateway (options page from Incognito).
    # An Incognito window's options page for a spanning extension opens for
    # the regular profile: a windowless open of that profile, never a window
    # found or created by ScopedTabbedBrowserDisplayer.
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        '#include "chrome/browser/ui/navigator/browser_navigator_params.h"\n',
        '#include "chrome/browser/ui/navigator/browser_navigator.h"\n'
        '#include "chrome/browser/ui/navigator/browser_navigator_params.h"\n',
        '#include "chrome/browser/ui/navigator/browser_navigator.h"\n'
        '#include "chrome/browser/ui/navigator/browser_navigator_params.h"\n',
    ),
    (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        "  BrowserWindowInterface* browser_to_use = GetBrowser();\n"
        "  std::optional<chrome::ScopedTabbedBrowserDisplayer> displayer;\n"
        "  if (profile()->IsOffTheRecord() && !IncognitoInfo::IsSplitMode(extension)) {\n"
        "    displayer.emplace(profile()->GetOriginalProfile());\n"
        "    browser_to_use = displayer->browser_window_interface();\n"
        "  }\n",
        "  BrowserWindowInterface* browser_to_use = GetBrowser();\n"
        "  if (profile()->IsOffTheRecord() && !IncognitoInfo::IsSplitMode(extension)) {\n"
        "    // Tangent: a windowless open of the regular profile (docs/tab-model.md\n"
        '    // "Opens that name no window"); no window is found or created for it.\n'
        "    Profile* regular = profile()->GetOriginalProfile();\n"
        "    NavigateParams params(regular, url, ui::PAGE_TRANSITION_AUTO_BOOKMARK);\n"
        "    params.disposition = WindowOpenDisposition::SINGLETON_TAB;\n"
        "    params.path_behavior = open_in_tab ? NavigateParams::RESPECT\n"
        "                                       : NavigateParams::IGNORE_AND_NAVIGATE;\n"
        "    Navigate(&params);\n"
        "    return true;\n"
        "  }\n",
        "a windowless open of the regular profile (docs/tab-model.md",
    ),
    # Contract: logical active tab (search.query).
    # search.query from a background context searches in the current logical
    # window's active tab, as every extension read of "the active tab"
    # (docs/tab-model.md, Extensions); never a shell's empty strip or a hidden
    # host's physical active index.
    (
        "chrome/browser/extensions/api/search/search_api.cc",
        '#include "extensions/buildflags/buildflags.h"\n',
        '#include "extensions/buildflags/buildflags.h"\n'
        '#include "tangent/browser/extensions/extension_api_adapter.h"\n',
        "tangent/browser/extensions/extension_api_adapter.h",
    ),
    (
        "chrome/browser/extensions/api/search/search_api.cc",
        "      browser =\n"
        "          ProfileBrowserCollection::GetForProfile(profile)->FindTabbedBrowser(\n"
        "              /*match_original_profiles=*/\n"
        "              include_incognito_information());\n"
        "      if (!browser) {\n"
        '        return RespondNow(Error("No active browser."));\n'
        "      }\n"
        "      web_contents = browser->GetTabStripModel()->GetActiveWebContents();\n",
        "      // Tangent: the current logical window's active tab.\n"
        "      web_contents = tangent::TangentExtensionApi::LogicalActiveContents(\n"
        "          tangent::TangentExtensionApi::CurrentLogicalWindowId(\n"
        "              profile, include_incognito_information()));\n"
        "      if (!web_contents) {\n"
        '        return RespondNow(Error("No active browser."));\n'
        "      }\n",
        "the current logical window's active tab.",
    ),
    # Contract: windowless open gateway (app launch).
    # An app launched into a tab opens through the gateway: the space a window
    # shows for the profile, else a window opened on its last-used space. No
    # window is found or activated for it, and the stock tabbed-Browser search (which could
    # return a hidden host) is gone.
    (
        "chrome/browser/ui/extensions/application_launch.cc",
        '#include "chrome/common/url_constants.h"\n',
        '#include "chrome/common/url_constants.h"\n'
        '#include "tangent/browser/workspace/windowless_open.h"\n',
        "tangent/browser/workspace/windowless_open.h",
    ),
    (
        "chrome/browser/ui/extensions/application_launch.cc",
        "// Returns the most recently activated tabbed (TYPE_NORMAL) browser for\n"
        "// `profile`, filtered by `display_id` when it is not kInvalidDisplayId.\n"
        "// Browsers scheduled for deletion are excluded.\n"
        "BrowserWindowInterface* FindTabbedBrowser(Profile* profile,\n"
        "                                          int64_t display_id) {\n"
        "  BrowserWindowInterface* match = nullptr;\n"
        "  ProfileBrowserCollection::GetForProfile(profile)->ForEach(\n"
        "      [&match, display_id](BrowserWindowInterface* browser) {\n"
        "        if (browser->GetType() != BrowserWindowInterface::TYPE_NORMAL ||\n"
        "            browser->IsDeleteScheduled()) {\n"
        "          return true;\n"
        "        }\n"
        "        if (display_id != display::kInvalidDisplayId &&\n"
        "            display::Screen::Get()\n"
        "                    ->GetDisplayNearestWindow(\n"
        "                        browser->GetWindow()->GetNativeWindow())\n"
        "                    .id() != display_id) {\n"
        "          return true;\n"
        "        }\n"
        "        match = browser;\n"
        "        return false;  // stop iterating\n"
        "      },\n"
        "      BrowserCollection::Order::kActivation);\n"
        "  return match;\n"
        "}\n"
        "\n",
        "// Tangent: the tabbed-Browser search is gone; app tabs open through the\n"
        "// windowless-open gateway.\n"
        "\n",
        "the tabbed-Browser search is gone; app tabs open through the",
    ),
    (
        "chrome/browser/ui/extensions/application_launch.cc",
        "  BrowserWindowInterface* browser =\n"
        "      FindTabbedBrowser(profile, launch_params.display_id);\n"
        "  WebContents* contents = nullptr;\n"
        "  if (browser) {\n"
        "    // For existing browser, ensure its window is shown and activated.\n"
        "    browser->GetWindow()->Show();\n"
        "    browser->GetWindow()->Activate();\n"
        "  } else {\n"
        "    // No browser for this profile, need to open a new one.\n"
        "    if (GetBrowserWindowCreationStatusForProfile(*profile) !=\n"
        "        BrowserWindowInterface::CreationStatus::kOk) {\n"
        "      return contents;\n"
        "    }\n"
        "\n"
        "    // TODO(erg): AppLaunchParams should pass user_gesture from the extension\n"
        "    // system to here.\n"
        "    browser = CreateBrowserWindow(BrowserWindowCreateParams(\n"
        "        BrowserWindowInterface::TYPE_NORMAL, profile, true));\n"
        "    browser->GetWindow()->Show();\n"
        "    // There's no current tab in this browser window, so add a new one.\n"
        "    disposition = WindowOpenDisposition::NEW_FOREGROUND_TAB;\n"
        "  }\n"
        "\n"
        "  extensions::LaunchType launch_type =\n"
        "      extensions::GetLaunchType(ExtensionPrefs::Get(profile), extension);\n"
        "\n"
        "  int add_type = AddTabTypes::ADD_ACTIVE;\n"
        "  if (launch_type == extensions::LaunchType::kPinned) {\n"
        "    add_type |= AddTabTypes::ADD_PINNED;\n"
        "  }\n"
        "\n"
        "  ui::PageTransition transition = ui::PAGE_TRANSITION_AUTO_BOOKMARK;\n"
        "  NavigateParams params(browser, url, transition);\n"
        "  params.tabstrip_add_types = add_type;\n"
        "  params.disposition = disposition;\n"
        "  if (auto nav_launch_params =\n"
        "          MaybeGetLaunchParams(launch_params, extension, url)) {\n"
        "    params.web_app_navigation_data.emplace();\n"
        "    params.web_app_navigation_data->SetLaunchParams(\n"
        "        std::move(*nav_launch_params));\n"
        "  }\n"
        "\n"
        "  if (disposition == WindowOpenDisposition::CURRENT_TAB) {\n"
        "    WebContents* existing_tab =\n"
        "        browser->GetTabStripModel()->GetActiveWebContents();\n"
        "    TabStripModel* model = browser->GetTabStripModel();\n"
        "    int tab_index = model->GetIndexOfWebContents(existing_tab);\n"
        "\n"
        "    existing_tab->OpenURL(\n"
        "        content::OpenURLParams::CreateBrowserInitiated(\n"
        "            url, disposition, transition,\n"
        "            content::Referrer::SanitizeForRequest(\n"
        "                url,\n"
        "                content::Referrer(existing_tab->GetURL(),\n"
        "                                  network::mojom::ReferrerPolicy::kDefault))),\n"
        "        /*navigation_handle_callback=*/{});\n"
        "    // Reset existing_tab as OpenURL() may have clobbered it.\n"
        "    existing_tab = browser->GetTabStripModel()->GetActiveWebContents();\n"
        "    if (params.tabstrip_add_types & AddTabTypes::ADD_PINNED) {\n"
        "      model->SetTabPinned(tab_index, true);\n"
        "      // Pinning may have moved the tab.\n"
        "      tab_index = model->GetIndexOfWebContents(existing_tab);\n"
        "    }\n"
        "    if (params.tabstrip_add_types & AddTabTypes::ADD_ACTIVE) {\n"
        "      model->ActivateTabAt(\n"
        "          tab_index, TabStripUserGestureDetails(\n"
        "                         TabStripUserGestureDetails::GestureType::kOther));\n"
        "    }\n"
        "\n"
        "    contents = existing_tab;\n"
        "  } else {\n"
        "    Navigate(&params);\n"
        "    contents = params.navigated_or_inserted_contents;\n"
        "  }\n"
        "\n"
        "#if BUILDFLAG(IS_CHROMEOS)\n"
        "  // In ChromeOS, extensions::LaunchType::kFullscreen launches in the\n"
        "  // OpenApplicationWindow function i.e. it should not reach here.\n"
        "  DCHECK(launch_type != extensions::LaunchType::kFullscreen);\n"
        "#else\n"
        "  // TODO(skerner):  If we are already in full screen mode, and the user set the\n"
        "  // app to open as a regular or pinned tab, what should happen? Today we open\n"
        "  // the tab, but stay in full screen mode.  Should we leave full screen mode in\n"
        "  // this case?\n"
        "  if (launch_type == extensions::LaunchType::kFullscreen &&\n"
        "      !browser->GetWindow()->IsFullscreen()) {\n"
        "    chrome::ToggleFullscreenMode(browser, /*user_initiated=*/false);\n"
        "  }\n"
        "#endif  // BUILDFLAG(IS_CHROMEOS)\n"
        "  return contents;\n"
        "}\n"
        "\n"
        "WebContents* OpenEnabledApplicationHelper(",
        "  // Tangent: the app's tab opens through the windowless-open gateway\n"
        '  // (docs/tab-model.md "Opens that name no window"): in the space a window\n'
        "  // shows for `profile` (else a window opened on its last-used space),\n"
        "  // presented there. No window is activated and no tab is navigated in\n"
        "  // place; an app's pinned or fullscreen launch type does not apply to a\n"
        "  // space's tab.\n"
        "  NavigateParams params(profile, url, ui::PAGE_TRANSITION_AUTO_BOOKMARK);\n"
        "  params.disposition = disposition;\n"
        "  if (auto nav_launch_params =\n"
        "          MaybeGetLaunchParams(launch_params, extension, url)) {\n"
        "    params.web_app_navigation_data.emplace();\n"
        "    params.web_app_navigation_data->SetLaunchParams(\n"
        "        std::move(*nav_launch_params));\n"
        "  }\n"
        "  Navigate(&params);\n"
        "  return params.navigated_or_inserted_contents;\n"
        "}\n"
        "\n"
        "WebContents* OpenEnabledApplicationHelper(",
        "the app's tab opens through the windowless-open gateway",
    ),
    # Contract: windowless open gateway (install UI).
    # Install UI never finds or creates a window, and never puts a tab in a
    # viewport shell (stock added a blank tab to an empty "visible" Browser).
    # Its dialogs anchor to the tab a window displays for the profile; the
    # apps page is a windowless open.
    (
        "chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
        '#include "chrome/browser/ui/navigator/browser_navigator_params.h"\n',
        '#include "chrome/browser/ui/navigator/browser_navigator_params.h"\n'
        '#include "tangent/browser/workspace/windowless_open.h"\n',
        "tangent/browser/workspace/windowless_open.h",
    ),
    (
        "chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
        "BrowserWindowInterface* FindOrCreateVisibleBrowser(Profile* profile) {\n"
        "  chrome::ScopedTabbedBrowserDisplayer displayer(profile);\n"
        "  BrowserWindowInterface* browser = displayer.browser_window_interface();\n"
        "  if (browser->GetTabStripModel()->count() == 0) {\n"
        "    chrome::AddTabAt(browser, GURL(), -1, true);\n"
        "  }\n"
        "  return browser;\n"
        "}\n"
        "\n",
        "// Tangent: no window is found or created for install UI.\n"
        "\n",
        "no window is found or created for install UI.",
    ),
    (
        "chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
        "  Profile* current_profile = profile->GetOriginalProfile();\n"
        "  BrowserWindowInterface* browser_window =\n"
        "      FindOrCreateVisibleBrowser(current_profile);\n"
        "  CHECK(browser_window);\n"
        "  NavigateParams params(GetSingletonTabNavigateParams(\n"
        "      browser_window, GURL(chrome::kChromeUIAppsURL)));\n"
        "  Navigate(&params);\n"
        "#endif\n"
        "}\n",
        '  // Tangent: a windowless open of the apps page (docs/tab-model.md "Opens\n'
        '  // that name no window").\n'
        "  NavigateParams params(profile->GetOriginalProfile(),\n"
        "                        GURL(chrome::kChromeUIAppsURL),\n"
        "                        ui::PAGE_TRANSITION_AUTO_BOOKMARK);\n"
        "  params.disposition = WindowOpenDisposition::SINGLETON_TAB;\n"
        "  params.user_gesture = true;\n"
        "  Navigate(&params);\n"
        "#endif\n"
        "}\n",
        "a windowless open of the apps page",
    ),
    (
        "chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
        "  Profile* current_profile = profile()->GetOriginalProfile();\n"
        "  BrowserWindowInterface* browser_window =\n"
        "      FindOrCreateVisibleBrowser(current_profile);\n"
        "  CHECK(browser_window);\n"
        "\n"
        "  if (!extension->is_app()) {\n"
        "    SkBitmap icon_to_use = icon ? *icon : SkBitmap();\n"
        "    extensions::TriggerPostInstallDialog(\n"
        "        profile(), extension, icon_to_use,\n"
        "        base::BindOnce(\n"
        "            [](BrowserWindowInterface* bwi) {\n"
        "              return bwi->GetActiveTabInterface()->GetContents();\n"
        "            },\n"
        "            browser_window),\n",
        "  Profile* current_profile = profile()->GetOriginalProfile();\n"
        "\n"
        "  if (!extension->is_app()) {\n"
        "    SkBitmap icon_to_use = icon ? *icon : SkBitmap();\n"
        "    // Tangent: the dialog anchors to the tab a window displays for the\n"
        "    // profile when it opens; with none it is not shown.\n"
        "    extensions::TriggerPostInstallDialog(\n"
        "        profile(), extension, icon_to_use,\n"
        "        base::BindOnce(&tangent::DisplayedContentsForProfile,\n"
        "                       current_profile),\n",
        "base::BindOnce(&tangent::DisplayedContentsForProfile,",
    ),
    (
        "chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
        "  BrowserWindowInterface* const browser =\n"
        "      ProfileBrowserCollection::GetForProfile(profile())\n"
        "          ->GetLastActiveBrowser();\n"
        "  if (!browser) {  // Can be nullptr in unittests.\n"
        "    return;\n"
        "  }\n"
        "  tabs::TabInterface* const tab = browser->GetTabStripModel()->GetActiveTab();\n",
        "  // Tangent: the tab a window displays for this profile.\n"
        "  content::WebContents* const displayed =\n"
        "      tangent::DisplayedContentsForProfile(profile());\n"
        "  tabs::TabInterface* const tab =\n"
        "      displayed ? tabs::TabInterface::MaybeGetFromContents(displayed)\n"
        "                : nullptr;\n",
        "tangent::DisplayedContentsForProfile(profile());",
    ),
    # Contract: windowless open gateway (link from another app).
    # A link opened from another app (Tangent as the default browser) is a
    # windowless open of the profile: each URL lands in the space a window shows
    # for it, else one window opened on its last-used space for them all. No
    # tab is put in a viewport shell.
    (
        "chrome/browser/app_controller_mac.mm",
        '#include "chrome/browser/ui/startup/startup_tab.h"\n',
        '#include "chrome/browser/ui/startup/startup_tab.h"\n'
        '#include "chrome/browser/custom_handlers/protocol_handler_registry_factory.h"\n'
        '#include "chrome/browser/profiles/profile_io_data.h"\n'
        '#include "chrome/browser/ui/navigator/browser_navigator.h"\n'
        '#include "chrome/browser/ui/navigator/browser_navigator_params.h"\n'
        '#include "components/custom_handlers/protocol_handler_registry.h"\n'
        '#include "url/origin.h"\n',
        '#include "chrome/browser/profiles/profile_io_data.h"\n'
'#include "chrome/browser/ui/navigator/browser_navigator.h"',
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "  // Use FindTabbedBrowser() to ensure URLs open in a normal tabbed browser\n"
        "  // window, not in PWA/app windows which cannot accept new tabs.\n"
        "  BrowserWindowInterface* browser =\n"
        "      ProfileBrowserCollection::GetForProfile(profile)->FindTabbedBrowser();\n"
        "  int startupIndex = TabStripModel::kNoTab;\n"
        "  content::WebContents* startupContent = nullptr;\n"
        "  if (browser && browser->GetTabStripModel()->count() == 1) {\n"
        "    // If there's only 1 tab and the tab is NTP, close this NTP tab and open all\n"
        "    // startup urls in new tabs, because the omnibox will stay focused if we\n"
        "    // load url in NTP tab.\n"
        "    startupIndex = browser->GetTabStripModel()->active_index();\n"
        "    startupContent = browser->GetTabStripModel()->GetActiveWebContents();\n"
        "  } else if (!browser) {\n"
        "    // if no browser window exists then create one with no tabs to be filled in.\n"
        "    browser = CreateBrowserWindow(BrowserWindowCreateParams(profile, true));\n"
        "    browser->GetWindow()->Show();\n"
        "  }\n"
        "\n"
        "  // Various methods to open URLs that we get in a native fashion. We use\n"
        "  // StartupBrowserCreator here because on the other platforms, URLs to open\n"
        "  // come through the ProcessSingleton, and it calls StartupBrowserCreator. It's\n"
        "  // best to bottleneck the openings through that for uniform handling.\n"
        "  base::CommandLine dummy(base::CommandLine::NO_PROGRAM);\n"
        "  chrome::startup::IsFirstRun first_run =\n"
        "      first_run::IsChromeFirstRun() ? chrome::startup::IsFirstRun::kYes\n"
        "                                    : chrome::startup::IsFirstRun::kNo;\n"
        "  StartupBrowserCreatorImpl launch(base::FilePath(), dummy, first_run);\n"
        "  launch.OpenTabsInBrowser(browser, chrome::startup::IsProcessStartup::kNo,\n"
        "                           tabs, StartupBrowserCreatorImpl::TabOverWrite::kNo);\n"
        "\n"
        "  // This NTP check should be replaced once https://crbug.com/41261582 is fixed.\n"
        "  if (startupIndex != TabStripModel::kNoTab &&\n"
        "      (startupContent->GetVisibleURL() == chrome::kChromeUINewTabURL ||\n"
        "       startupContent->GetVisibleURL() == chrome::kChromeUINewTabPageURL)) {\n"
        "    browser->GetTabStripModel()->CloseWebContentsAt(startupIndex,\n"
        "                                                    TabCloseTypes::CLOSE_NONE);\n"
        "  }\n"
        "}\n",
        "  // Tangent: each URL is a windowless open of `profile` (docs/tab-model.md\n"
        '  // "Opens that name no window"): the space a window shows for it, the\n'
        "  // first URL in front, else one window the gateway opens for them.\n"
        "  // As StartupBrowserCreatorImpl::OpenTabsInBrowser, a URL Chrome would\n"
        "  // hand to an external handler is skipped (the handler could be us), and\n"
        "  // an untrusted launch gets an opaque initiator.\n"
        "  custom_handlers::ProtocolHandlerRegistry* registry =\n"
        "      ProtocolHandlerRegistryFactory::GetForBrowserContext(profile);\n"
        "  bool first_tab = true;\n"
        "  for (const StartupTab& tab : tabs) {\n"
        "    if (!ProfileIOData::IsHandledURL(tab.url) &&\n"
        "        !(registry && registry->IsHandledProtocol(tab.url.GetScheme()))) {\n"
        "      continue;\n"
        "    }\n"
        "    NavigateParams params(profile, tab.url, ui::PAGE_TRANSITION_AUTO_TOPLEVEL);\n"
        "    if (tab.is_untrusted_launch) {\n"
        "      params.initiator_origin = url::Origin();\n"
        "    }\n"
        "    params.disposition = first_tab ? WindowOpenDisposition::NEW_FOREGROUND_TAB\n"
        "                                   : WindowOpenDisposition::NEW_BACKGROUND_TAB;\n"
        "    Navigate(&params);\n"
        "    first_tab = false;\n"
        "  }\n"
        "}\n",
        "each URL is a windowless open of `profile` (docs/tab-model.md",
    ),
    # Every mouse move and drag over a page asked the WindowServer for the
    # system cursor. +[NSCursor currentSystemCursor] is a synchronous round
    # trip (SLSCopyRegisteredCursorImages): on 2026-10-30 it held 37% of a
    # five-hour-old Tangent's main thread through a DevTools divider drag.
    # The cursor reset it repairs happens only under
    # a fullscreen window's auto-hidden toolbar, so only a fullscreen window
    # asks. scripts/check-mouse-path-cursor-query.py keeps it gated.
    (
        "content/app_shim_remote_cocoa/render_widget_host_view_cocoa.mm",
        "    if ([self shouldChangeCurrentCursor] &&\n"
        "        [NSCursor currentSystemCursor] != _currentCursor) {\n",
        "    // Tangent: a WindowServer round trip per event; fullscreen only.\n"
        "    if ((self.window.styleMask & NSWindowStyleMaskFullScreen) &&\n"
        "        [self shouldChangeCurrentCursor] &&\n"
        "        [NSCursor currentSystemCursor] != _currentCursor) {\n",
        "Tangent: a WindowServer round trip per event; fullscreen only.",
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


def transition_settled(text: str, old_text: str, new_text: str) -> bool:
    """A transition is settled once its replacement is present, or when the
    text it migrates never existed. Checking only for the old text is not
    enough: a replacement that contains its own old text (an include added
    after another) matched again on every run and grew the file each time
    (2026-10-30, browser_tabrestore.cc)."""
    return new_text in text or old_text not in text


def edit_applied(text: str, anchor: str, applied_marker: str) -> bool:
    return applied_marker in text or (
        anchor not in text and reflowed_marker_present(applied_marker, text))


def unsettled_steps(src: pathlib.Path) -> list[str]:
    """Steps whose own "already applied" test fails on the wired tree.

    Every step is skipped exactly when its test passes, so a tree where every
    test passes is one a second run leaves byte-identical. A step whose result
    its test cannot see (a marker outside its insertion, a later edit or a
    removal pass undoing an earlier one) would be applied again next run.
    """
    unsettled = []
    for rel_path, old_text, new_text in TRANSITIONS:
        if not transition_settled((src / rel_path).read_text(), old_text,
                                  new_text):
            unsettled.append(f"transition in {rel_path}: {old_text[:80]!r}")
    for rel_path, anchor, _, applied_marker in EDITS:
        if not edit_applied((src / rel_path).read_text(), anchor,
                            applied_marker):
            unsettled.append(f"edit in {rel_path}: {applied_marker[:80]!r}")
    return unsettled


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
        if transition_settled(text, old_text, new_text):
            print(f"transition not needed: {rel_path}")
            continue
        path.write_text(text.replace(old_text, new_text, 1))
        print(f"transitioned: {rel_path}")

    for rel_path, anchor, insertion, applied_marker in EDITS:
        path = src / rel_path
        text = path.read_text()
        if edit_applied(text, anchor, applied_marker):
            print(f"already applied: {rel_path} ({applied_marker})")
            continue
        if anchor not in text:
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
    unsettled = unsettled_steps(src)
    if unsettled:
        print("ERROR: these steps would apply again on the next run "
              "(their own already-applied test fails on the wired tree):")
        for step in unsettled:
            print(f"  {step}")
        return 1
    print("done — rebuild with: autoninja -C out/Tangent chrome")
    return 0


if __name__ == "__main__":
    sys.exit(main())
