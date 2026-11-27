#!/usr/bin/env python3
"""Brand macOS menu bar & core strings as Tangent and suppress Chromium tray bloat.

1. Core Chromium strings (`chrome/app/chromium_strings.grd`): replace user-visible
   `Chromium` product/helper/app-menu/permission names with `Tangent` so the
   macOS menu bar (`About Tangent`, `Hide Tangent`, `Quit Tangent`,
   `Tangent Help`), dialogs, and System Settings prompts never call Tangent
   "Chromium".
2. macOS main menu (`chrome/browser/ui/cocoa/main_menu_builder.mm`): remove dead
   Chromium / Google AI menu entries (Google Lens, AI Mode, Search Tools,
   Chromium Vertical Tabs, Always Show Toolbar/Full URLs, Touch Bar, Cast,
   Tab Groups, Tab Search, New Isolated Window, stock Import Bookmarks).
3. macOS status bar / system tray bloat (`global_features.cc`,
   `omnibox_everywhere_service_factory.cc`, `status_tray_mac.mm`): permanently
   disable Chromium 156's "Omnibox Everywhere" background service and refuse
   `OMNIBOX_EVERYWHERE_ICON` (the black magnifying glass in macOS's top-right
   menu bar) and `GLIC_ICON` so Chromium AI/search tray icons never appear.

Runs after the main Tangent wiring edits. Every replacement is exact and
idempotent against the pinned Chromium tree: an upstream drift is a hard error.
"""

import pathlib
import sys


def require_marker(relative, marker, text):
    """The marker is the step's own already-applied test, so it must be in
    what the step writes, or the next run would apply the step again."""
    if marker not in text:
        raise RuntimeError(
            f"{relative}: marker {marker[:80]!r} is absent after the edit, "
            "so the next run would repeat it")


def replace_exact(root, relative, old, new, marker):
    path = root / relative
    text = path.read_text()
    if marker in text:
        print(f"already branded: {relative} ({marker})")
        return
    if old not in text:
        raise RuntimeError(
            f"anchor not found in {relative}: {old[:160]!r}")
    text = text.replace(old, new, 1)
    require_marker(relative, marker, text)
    path.write_text(text)
    print(f"branded: {relative} ({marker})")


def main():
    if len(sys.argv) != 2:
        print(f"usage: {pathlib.Path(__file__).name} chromium-src",
              file=sys.stderr)
        return 2
    root = pathlib.Path(sys.argv[1]).resolve()

    edits = [
        # 1. Core product name strings in chromium_strings.grd: drives macOS
        #    About Tangent, Hide Tangent, Quit Tangent, Tangent Help, Settings,
        #    and dialogs across the browser.
        (
            "chrome/app/chromium_strings.grd",
            """        <else>
          <message name="IDS_PRODUCT_NAME" desc="The Chrome application name" translateable="false">
            Chromium
          </message>
          <message name="IDS_SHORT_PRODUCT_NAME" desc="The Chrome application short name." translateable="false">
            Chromium
          </message>
        </else>
      </if>
      <message name="IDS_APP_MENU_YOUR_CHROME_HEADER" desc="Header title for the Your Chromium section in the main App Menu">
        Your Chromium
      </message>""",
            """        <else>
          <!-- Tangent product branding -->
          <message name="IDS_PRODUCT_NAME" desc="The Chrome application name" translateable="false">
            Tangent
          </message>
          <message name="IDS_SHORT_PRODUCT_NAME" desc="The Chrome application short name." translateable="false">
            Tangent
          </message>
        </else>
      </if>
      <message name="IDS_APP_MENU_YOUR_CHROME_HEADER" desc="Header title for the Your Chromium section in the main App Menu">
        Your Tangent
      </message>""",
            "<!-- Tangent product branding -->",
        ),
        # 2. macOS app menu & helper strings + Customize/Profile strings.
        (
            "chrome/app/chromium_strings.grd",
            """      <if expr="is_macosx">
        <message name="IDS_APP_MENU_PRODUCT_NAME" desc="The application's short name, used for the Mac's application menu, activity monitor, etc. This should be less than 16 characters. Example: Chrome, not Google Chrome." translateable="false">
          Chromium
        </message>
        <message name="IDS_HELPER_NAME" desc="The helper application's name.  Should contain the Chrome application name (IDS_PRODUCT_NAME). Example: Google Chrome Helper.">
          Chromium Helper
        </message>
        <message name="IDS_SHORT_HELPER_NAME" desc="The helper application's short name, used for the Mac's application menu, activity monitor, etc. Example: Chrome Helper, not Google Chrome Helper.">
          Chromium Helper
        </message>
      </if>

      <!-- Page menu. Android has separate strings for its menu -->
      <if expr="not is_android">
        <message name="IDS_CUSTOMIZE_CHROME" desc="The text label of the Customize Chrome menu item">
          C&amp;ustomize your Chromium
        </message>
        <message name="IDS_OTHER_CHROME_PROFILES_TITLE" desc="The title of the Other Chrome profiles section">
          Other Chromium profiles
        </message>
        <message name="IDS_MANAGE_CHROME_PROFILES" desc="The text label of the manage chrome profile item">
          &amp;Manage Chromium profiles
        </message>
      </if>""",
            """      <if expr="is_macosx">
        <!-- Tangent macOS app & helper branding -->
        <message name="IDS_APP_MENU_PRODUCT_NAME" desc="The application's short name, used for the Mac's application menu, activity monitor, etc. This should be less than 16 characters. Example: Chrome, not Google Chrome." translateable="false">
          Tangent
        </message>
        <message name="IDS_HELPER_NAME" desc="The helper application's name.  Should contain the Chrome application name (IDS_PRODUCT_NAME). Example: Google Chrome Helper.">
          Tangent Helper
        </message>
        <message name="IDS_SHORT_HELPER_NAME" desc="The helper application's short name, used for the Mac's application menu, activity monitor, etc. Example: Chrome Helper, not Google Chrome Helper.">
          Tangent Helper
        </message>
      </if>

      <!-- Page menu. Android has separate strings for its menu -->
      <if expr="not is_android">
        <message name="IDS_CUSTOMIZE_CHROME" desc="The text label of the Customize Chrome menu item">
          C&amp;ustomize your Tangent
        </message>
        <message name="IDS_OTHER_CHROME_PROFILES_TITLE" desc="The title of the Other Chrome profiles section">
          Other Tangent profiles
        </message>
        <message name="IDS_MANAGE_CHROME_PROFILES" desc="The text label of the manage chrome profile item">
          &amp;Manage Tangent profiles
        </message>
      </if>""",
            "<!-- Tangent macOS app & helper branding -->",
        ),
        # 3. macOS screen/window/audio capture permission strings.
        (
            "chrome/app/chromium_strings.grd",
            """      <message name="IDS_DESKTOP_MEDIA_PICKER_SOURCE_TYPE_TAB" desc="Text for the button on the window picker dialog, clicking which takes one to tab sharing">
        Chromium Tab
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_SCREEN_PERMISSION_TEXT_MAC" desc="Instructive text for how to enable screen recording on Mac when trying to share a screen." >
        To share your screen, allow screen recording for Chromium in System Settings
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_SCREEN_PERMISSION_TEXT_PERIOD_MAC" desc="Instructive text for how to enable screen recording on Mac when trying to share a screen, ending with period to allow a supplementary text to follow." >
        To share your screen, allow screen recording for Chromium in System Settings.
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_WINDOW_PERMISSION_TEXT_MAC" desc="Instructive text for how to enable screen recording on Mac when trying to share a window." >
        To share your window, allow screen recording for Chromium in System Settings
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_WINDOW_PERMISSION_TEXT_PERIOD_MAC" desc="Instructive text for how to enable screen recording on Mac when trying to share a window, ending with period to allow a supplementary text to follow." >
        To share your window, allow screen recording for Chromium in System Settings.
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_PERMISSION_RESTART_TEXT_MAC" desc="Supplementary text about the need to restart Chrome, displayed below the message about enabling screen-recording permissions on Mac when those permissions are missing." >
        You'll then need to restart Chromium.
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_SYSTEM_AUDIO_PERMISSION_TEXT_MAC" desc="Instructive text for how to enable system audio capture on Mac." >
        To share system audio, open System Settings and allow 'System Audio Recording Only' for Chromium. You'll then need to restart Chromium.
      </message>""",
            """      <!-- Tangent macOS capture permission branding -->
      <message name="IDS_DESKTOP_MEDIA_PICKER_SOURCE_TYPE_TAB" desc="Text for the button on the window picker dialog, clicking which takes one to tab sharing">
        Tangent Tab
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_SCREEN_PERMISSION_TEXT_MAC" desc="Instructive text for how to enable screen recording on Mac when trying to share a screen." >
        To share your screen, allow screen recording for Tangent in System Settings
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_SCREEN_PERMISSION_TEXT_PERIOD_MAC" desc="Instructive text for how to enable screen recording on Mac when trying to share a screen, ending with period to allow a supplementary text to follow." >
        To share your screen, allow screen recording for Tangent in System Settings.
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_WINDOW_PERMISSION_TEXT_MAC" desc="Instructive text for how to enable screen recording on Mac when trying to share a window." >
        To share your window, allow screen recording for Tangent in System Settings
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_WINDOW_PERMISSION_TEXT_PERIOD_MAC" desc="Instructive text for how to enable screen recording on Mac when trying to share a window, ending with period to allow a supplementary text to follow." >
        To share your window, allow screen recording for Tangent in System Settings.
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_PERMISSION_RESTART_TEXT_MAC" desc="Supplementary text about the need to restart Chrome, displayed below the message about enabling screen-recording permissions on Mac when those permissions are missing." >
        You'll then need to restart Tangent.
      </message>
      <message name="IDS_DESKTOP_MEDIA_PICKER_SYSTEM_AUDIO_PERMISSION_TEXT_MAC" desc="Instructive text for how to enable system audio capture on Mac." >
        To share system audio, open System Settings and allow 'System Audio Recording Only' for Tangent. You'll then need to restart Tangent.
      </message>""",
            "<!-- Tangent macOS capture permission branding -->",
        ),
        # 4. Clean dead Chromium/Google AI menu items from macOS App, File,
        #    View, and Tab menus in main_menu_builder.mm.
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """              Item(IDS_CLEAR_BROWSING_DATA_MAC)
                  .command_id(IDC_CLEAR_BROWSING_DATA)
                  .remove_if(is_pwa),
              Item(IDS_IMPORT_SETTINGS_MENU_MAC)
                  .command_id(IDC_IMPORT_SETTINGS)
                  .remove_if(is_pwa),""",
            """              Item(IDS_CLEAR_BROWSING_DATA_MAC)
                  .command_id(IDC_CLEAR_BROWSING_DATA)
                  .remove_if(is_pwa),
              // Tangent omits Chromium's stock Import Bookmarks and Settings item.""",
            "Tangent omits Chromium's stock Import Bookmarks and Settings item.",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """              Item(IDS_NEW_INCOGNITO_WINDOW_MAC)
                  .command_id(IDC_NEW_INCOGNITO_WINDOW)
                  .remove_if(is_pwa),
              Item(IDS_NEW_ISOLATED_WINDOW_MAC)
                  .command_id(IDC_NEW_ISOLATED_WINDOW)
                  .remove_if(is_pwa),""",
            """              Item(IDS_NEW_INCOGNITO_WINDOW_MAC)
                  .command_id(IDC_NEW_INCOGNITO_WINDOW)
                  .remove_if(is_pwa),
              // Tangent omits Chromium's experimental New Isolated Window item.""",
            "Tangent omits Chromium's experimental New Isolated Window item.",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """              Item(IDS_TOGGLE_FULLSCREEN_TOOLBAR_MAC)
                  .command_id(IDC_TOGGLE_FULLSCREEN_TOOLBAR),
              Item(IDS_CONTEXT_MENU_SHOW_FULL_URLS)
                  .command_id(IDC_SHOW_FULL_URLS),
              Item(IDS_CONTEXT_MENU_SHOW_GOOGLE_LENS_SHORTCUT)
                  .command_id(IDC_SHOW_GOOGLE_LENS_SHORTCUT),
               Item(IDS_AI_MODE_ENTRYPOINT_CONTEXT_MENU_SHOW)
                   .string_format_1(
                       l10n_util::GetStringUTF16(IDS_AI_MODE_ENTRYPOINT_LABEL))
                   .command_id(IDC_SHOW_AI_MODE_OMNIBOX_BUTTON),
              Item(IDS_CONTEXT_MENU_SHOW_SEARCH_TOOLS)
                  .command_id(IDC_SHOW_SEARCH_TOOLS),
               Item(IDS_SWITCH_TO_VERTICAL_TAB_MAC)
                   .command_id(IDC_TOGGLE_VERTICAL_TABS),
              Item(IDS_VERTICAL_TABS_VIEW_MENU_TOGGLE_COLLAPSE)
                  .command_id(IDC_TOGGLE_VERTICAL_TABS_COLLAPSE)
                  .key_equivalent(@"L", NSEventModifierFlagCommand),
              Item(IDS_CUSTOMIZE_TOUCH_BAR)
                  .tag(IDC_CUSTOMIZE_TOUCH_BAR)
                  .action(@selector(toggleTouchBarCustomizationPalette:))
                  .remove_if(is_pwa),
              Item().is_separator(),
              Item(IDS_STOP_MENU_MAC)""",
            """              // Tangent omits Chromium's toolbar, Lens, AI Mode, and stock vertical-tabs toggles.
              Item(IDS_STOP_MENU_MAC)""",
            "Tangent omits Chromium's toolbar, Lens, AI Mode, and stock vertical-tabs toggles.",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """              Item(IDS_TEXT_SMALLER_MAC)
                  .command_id(IDC_ZOOM_MINUS),
              Item().is_separator(),
              Item(IDS_MEDIA_ROUTER_MENU_ITEM_TITLE)
                  .command_id(IDC_ROUTE_MEDIA),
              Item().is_separator(),
              Item(IDS_DEVELOPER_MENU_MAC)""",
            """              Item(IDS_TEXT_SMALLER_MAC)
                  .command_id(IDC_ZOOM_MINUS),
              // Tangent omits Chromium's Cast / Media Router menu item.
              Item().is_separator(),
              Item(IDS_DEVELOPER_MENU_MAC)""",
            "Tangent omits Chromium's Cast / Media Router menu item.",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """              Item(IDS_GROUP_TAB_MAC)
                  .command_id(IDC_WINDOW_GROUP_TAB),
              Item(IDS_GROUP_TARGET_TAB_MAC)
                  .command_id(IDC_GROUP_TARGET_TAB)
                  .is_alternate()
                  .key_equivalent(@"", NSEventModifierFlagOption),""",
            """              // Tangent omits Chromium's stock Tab Group items.""",
            "Tangent omits Chromium's stock Tab Group items.",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """              Item(IDS_TAB_CXMENU_ADD_TAB_TO_NEW_SPLIT)
                  .command_id(IDC_NEW_SPLIT_TAB),
              Item(IDS_SEARCH_TABS)
                  .command_id(IDC_TAB_SEARCH),""",
            """              Item(IDS_TAB_CXMENU_ADD_TAB_TO_NEW_SPLIT)
                  .command_id(IDC_NEW_SPLIT_TAB),
              // Tangent omits Chromium's stock Tab Search menu item.""",
            "Tangent omits Chromium's stock Tab Search menu item.",
        ),
        # 5. Disable Chromium 156's "Omnibox Everywhere" controller & service
        #    (which creates the black magnifying glass menu bar icon + "Search
        #    with Chromium from anywhere" AI Mode floating popup).
        (
            "chrome/browser/global_features.cc",
            """#if BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)
  if (base::FeatureList::IsEnabled(omnibox::kOmniboxEverywhere)) {
    omnibox_everywhere_controller_ =
        std::make_unique<omnibox_everywhere::OmniboxEverywhereController>();
  }
#endif""",
            """#if BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)
  // Tangent disables Chromium's Omnibox Everywhere tray icon and popup.
#endif""",
            "Tangent disables Chromium's Omnibox Everywhere tray icon and popup.",
        ),
        (
            "chrome/browser/ui/omnibox/omnibox_everywhere_service_factory.cc",
            """  if (!base::FeatureList::IsEnabled(omnibox::kOmniboxEverywhere)) {
    return nullptr;
  }
  return std::make_unique<OmniboxEverywhereService>(
      Profile::FromBrowserContext(context));""",
            """  // Tangent disables Chromium's Omnibox Everywhere service.
  return nullptr;""",
            "Tangent disables Chromium's Omnibox Everywhere service.",
        ),
        (
            "chrome/browser/ui/omnibox/omnibox_everywhere_service_factory.cc",
            """bool OmniboxEverywhereServiceFactory::ServiceIsCreatedWithBrowserContext()
    const {
#if BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)
  return base::FeatureList::IsEnabled(omnibox::kOmniboxEverywhere);""",
            """bool OmniboxEverywhereServiceFactory::ServiceIsCreatedWithBrowserContext()
    const {
#if BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)
  // Tangent never auto-creates OmniboxEverywhereService.
  return false;""",
            "Tangent never auto-creates OmniboxEverywhereService.",
        ),
        # 6. Defense-in-depth on macOS StatusTray: refuse Omnibox Everywhere
        #    (magnifying glass) and Glic (AI bird/sparkle) status bar icons so
        #    no Finch/pref/background path can ever plant one in the macOS
        #    top-right menu bar.
        (
            "chrome/browser/ui/cocoa/status_icons/status_tray_mac.mm",
            """std::unique_ptr<StatusIcon> StatusTrayMac::CreatePlatformStatusIcon(
    StatusIconType type,
    const gfx::ImageSkia& image,
    const std::u16string& tool_tip) {
  auto icon = std::make_unique<StatusIconMac>();""",
            """std::unique_ptr<StatusIcon> StatusTrayMac::CreatePlatformStatusIcon(
    StatusIconType type,
    const gfx::ImageSkia& image,
    const std::u16string& tool_tip) {
  // Tangent refuses Chromium's Omnibox Everywhere and Glic AI menu bar icons.
  if (type == OMNIBOX_EVERYWHERE_ICON || type == GLIC_ICON) {
    return nullptr;
  }
  auto icon = std::make_unique<StatusIconMac>();""",
            "Tangent refuses Chromium's Omnibox Everywhere and Glic AI menu bar icons.",
        ),
    ]

    for relative, old, new, marker in edits:
        replace_exact(root, relative, old, new, marker)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
