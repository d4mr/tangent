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
import sys

PROJECT_ROOT = pathlib.Path(__file__).resolve().parents[2]

EDITS = [
    # (file, anchor, insertion, marker-that-means-already-applied)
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
        '#include "content/public/browser/navigation_handle.h"\n'
        '#include "content/public/browser/web_contents_user_data.h"\n',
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
        "    return true;\n"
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
        "  view = new BrowserViewAsh(browser);\n",
        "  view = new BrowserViewAsh(browser);\n"
        "#elif BUILDFLAG(IS_MAC)\n"
        "  // Tangent: GPUI browser chrome.\n"
        "  view = new tangent::TangentBrowserView(browser);\n",
        "TangentBrowserView(browser)",
    ),
    (
        "chrome/browser/ui/browser_command_controller.cc",
        '#include "chrome/browser/ui/browser_command_controller.h"\n',
        '#include "chrome/browser/ui/browser_command_controller.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent_commands.h",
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
        "  if (command_browser && command_browser != browser_) {\n"
        "    chrome::BrowserCommandController* command_controller =\n"
        "        command_browser->GetFeatures().browser_command_controller();\n"
        "    return command_controller &&\n"
        "           command_controller->ExecuteCommandWithDisposition(\n"
        "               id, disposition, time_stamp);\n"
        "  }\n"
        "\n"
        "  // Doesn't go through the command_updater_ to avoid dealing with having a\n",
        "BrowserForUnhandledCommand",
    ),
    (
        "chrome/browser/ui/browser.cc",
        '#include "chrome/browser/ui/browser.h"\n',
        '#include "chrome/browser/ui/browser.h"\n'
        "\n"
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        "tangent_commands.h",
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
    # Tangent: profiles are backing stores for spaces, never a user-facing
    # launch choice. If every visible browser window somehow disappears while
    # the process remains alive, a Dock click must reopen the primary Tangent
    # window instead of exposing Chromium's multi-profile picker.
    (
        "chrome/browser/app_controller_mac.mm",
        '#include "chrome/browser/ui/browser_window/public/profile_browser_collection.h"\n',
        '#include "chrome/browser/ui/browser_window/public/profile_browser_collection.h"\n'
        '#include "tangent/browser/tangent_features.h"\n',
        "tangent/browser/tangent_features.h",
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "    if (ProfilePicker::IsOpen()) {\n"
        "      ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(\n"
        "          // The entry point should be irrelevant here because the picker is\n"
        "          // already open.\n"
        "          ProfilePicker::EntryPoint::kNewSessionOnExistingProcess));\n"
        "      return NO;\n"
        "    }\n",
        "    if (ProfilePicker::IsOpen()) {\n"
        "      if (tangent::kTangentNewTabPageDisabled) {\n"
        "        // Tangent owns profile selection through spaces. The native picker is\n"
        "        // never a valid foreground surface; retire a stale picker and fall\n"
        "        // through to reopening the primary browser window below.\n"
        "        ProfilePicker::Hide();\n"
        "      } else {\n"
        "        ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(\n"
        "            // The entry point should be irrelevant here because the picker is\n"
        "            // already open.\n"
        "            ProfilePicker::EntryPoint::kNewSessionOnExistingProcess));\n"
        "        return NO;\n"
        "      }\n"
        "    }\n",
        "Tangent owns profile selection through spaces",
    ),
    (
        "chrome/browser/app_controller_mac.mm",
        "  doneOnce = YES;\n"
        "\n"
        "  // If the profile is locked or was off-the-record, open the profile picker.\n",
        "  doneOnce = YES;\n"
        "\n"
        "  if (tangent::kTangentNewTabPageDisabled) {\n"
        "    // Spaces, not Chromium profiles, are Tangent's user-facing identity. A\n"
        "    // Dock reopen must therefore create the primary profile's Tangent window\n"
        "    // directly and must never expose ProfilePicker merely because multiple\n"
        "    // space-backing profiles are loaded in the background. Ignore an unsafe\n"
        "    // profile instead of replacing the app with a native picker.\n"
        "    app_controller_mac::RunInProfileSafely(\n"
        "        lastProfilePath,\n"
        "        base::BindOnce([](Profile* profile) {\n"
        "          if (profile) {\n"
        "            CreateBrowser(profile);\n"
        "          }\n"
        "        }),\n"
        "        app_controller_mac::kIgnoreOnFailure);\n"
        "    return NO;\n"
        "  }\n"
        "\n"
        "  // If the profile is locked or was off-the-record, open the profile picker.\n",
        "Spaces, not Chromium profiles, are Tangent's user-facing identity",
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
    # Tangent: startup window policy (docs/cross-profile-spaces.md rule 5c).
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
        "  // profile's (docs/cross-profile-spaces.md rule 5c). Keep Chromium's\n"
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
        "is_first_run, profile,\n                            "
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
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.h",\n'
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n'
        '      "//tangent/browser/spaces/space_registry.cc",\n'
        '      "//tangent/browser/spaces/space_registry.h",\n'
        '      "//tangent/browser/spaces/space_tab_registry.cc",\n'
        '      "//tangent/browser/spaces/space_tab_registry.h",\n'
        '      "//tangent/browser/ui/tangent_commands.cc",\n'
        '      "//tangent/browser/ui/tangent_commands.h",\n'
        '      "//tangent/browser/ui/tangent_event_names.h",\n',
        "tangent_browser_view.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n',
        '      "//tangent/browser/ui/views/tangent_browser_view_mac.mm",\n'
        '      "//tangent/browser/ui/views/tangent_content_frame_capturer.cc",\n'
        '      "//tangent/browser/ui/views/tangent_content_frame_capturer.h",\n'
        '      "//tangent/browser/ui/views/tangent_content_transplant.h",\n'
        '      "//tangent/browser/ui/views/tangent_content_transplant.mm",\n'
        '      "//tangent/browser/boosts/boost_registry.cc",\n'
        '      "//tangent/browser/boosts/boost_registry.h",\n'
        '      "//tangent/browser/boosts/boost_tab_helper.cc",\n'
        '      "//tangent/browser/boosts/boost_tab_helper.h",\n'
        '      "//tangent/browser/notes/notes_registry.cc",\n'
        '      "//tangent/browser/notes/notes_registry.h",\n'
        '      "//tangent/browser/reading_list/reading_list_bridge.cc",\n'
        '      "//tangent/browser/reading_list/reading_list_bridge.h",\n'
        '      "//tangent/browser/tangent_features.h",\n',
        "tangent_content_frame_capturer.cc",
    ),
    (
        "chrome/browser/ui/BUILD.gn",
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.h",\n',
        '      "//tangent/browser/ui/views/tangent_browser_view_layout.h",\n'
        '      "//tangent/browser/ui/views/tangent_account_controller.cc",\n'
        '      "//tangent/browser/ui/views/tangent_account_controller.h",\n'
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
        "  return (window_type_ != api::tabs::WindowType::kDevtools) ||\n"
        "         allow_dev_tools_windows;\n",
        "  // Tangent: hidden per-profile home browsers are Tangent\n"
        "  // infrastructure, never part of the extension API's world\n"
        "  // (docs/extension-model.md §3 Stage 0 — phantom windows). This\n"
        "  // single gate covers every enumeration call site.\n"
        "  if (tangent::IsHeadlessHomeWindowId(session_id_.id())) {\n"
        "    return false;\n"
        "  }\n"
        "\n"
        "  return (window_type_ != api::tabs::WindowType::kDevtools) ||\n"
        "         allow_dev_tools_windows;\n",
        "tangent::IsHeadlessHomeWindowId(session_id_.id())",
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
        "      [&](BrowserWindowInterface* browser) {\n"
        "        if (browser->GetProfile() == profile ||\n",
        "      [&](BrowserWindowInterface* browser) {\n"
        "        // Tangent: never resolve the current-window fallback to a\n"
        "        // hidden home browser (extension-model.md §3 Stage 0; this\n"
        "        // fallback is otherwise ungated).\n"
        "        if (tangent::IsHeadlessHomeBrowser(browser)) {\n"
        "          return true;  // Continue iterating.\n"
        "        }\n"
        "        if (browser->GetProfile() == profile ||\n",
        "tangent::IsHeadlessHomeBrowser(browser)",
    ),
    # Gate 3/3 — chrome.tabs/windows calls targeting a windowId must never
    # resolve a hidden home browser: tabs.create into the pool is a space-
    # partition corruption vector (Reconcile would sweep the injected tab
    # into a space).
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        '#include "chrome/browser/extensions/extension_tab_util.h"\n',
        '#include "chrome/browser/extensions/extension_tab_util.h"\n'
        "\n"
        '#include "tangent/browser/tangent_headless_registry.h"\n',
        "tangent_headless_registry.h",
    ),
    (
        "chrome/browser/extensions/extension_tab_util.cc",
        "    const Profile* controller_profile = window_controller->profile();\n",
        "    // Tangent: reject hidden home browsers as by-id targets\n"
        "    // (extension-model.md §3 Stage 0 — pool injection corrupts the\n"
        "    // space partitions).\n"
        "    if (tangent::IsHeadlessHomeWindowId(\n"
        "            window_controller->GetWindowId())) {\n"
        "      continue;\n"
        "    }\n"
        "    const Profile* controller_profile = window_controller->profile();\n",
        "tangent::IsHeadlessHomeWindowId(\n            window_controller",
    ),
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
]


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

    for rel_path, anchor, insertion, applied_marker in EDITS:
        path = src / rel_path
        text = path.read_text()
        if applied_marker in text:
            print(f"already applied: {rel_path} ({applied_marker})")
            continue
        if anchor not in text:
            print(f"ERROR: anchor not found in {rel_path}:\n{anchor!r}")
            print("Upstream changed; update this script's anchors.")
            return 1
        path.write_text(text.replace(anchor, insertion, 1))
        print(f"patched: {rel_path}")
    print("done — rebuild with: autoninja -C out/Tangent chrome")
    return 0


if __name__ == "__main__":
    sys.exit(main())
