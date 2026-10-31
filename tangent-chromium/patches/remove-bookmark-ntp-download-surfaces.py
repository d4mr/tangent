#!/usr/bin/env python3
"""Make Chromium bookmarks/NTP/downloads surfaces unreachable in Tangent.

This runs after the main Tangent wiring and the profile/sign-in removal pass.
Every edit is exact and idempotent against the pinned Chromium tree. Upstream
drift is a hard error because silently retaining one gateway violates the
product boundary this script enforces.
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
        print(f"already removed: {relative} ({marker})")
        return
    if old not in text:
        raise RuntimeError(
            f"anchor not found in {relative}: {old[:160]!r}")
    text = text.replace(old, new, 1)
    require_marker(relative, marker, text)
    path.write_text(text)
    print(f"removed: {relative} ({marker})")


def normalize_single_include(root, relative, include, after):
    path = root / relative
    text = path.read_text()
    count = text.count(include)
    if count != 1:
        raise RuntimeError(
            f"expected exactly one {include.strip()!r} in {relative}, "
            f"found {count}")
    canonical = after + include
    if canonical in text:
        print(f"include canonical: {relative} ({include.strip()})")
        return
    if after not in text:
        raise RuntimeError(f"include anchor not found in {relative}: {after!r}")
    text = text.replace(include, "", 1)
    text = text.replace(after, canonical, 1)
    path.write_text(text)
    print(f"include normalized: {relative} ({include.strip()})")


def remove_exact_range(root, relative, start, end, replacement):
    path = root / relative
    text = path.read_text()
    if replacement in text:
        print(f"already removed: {relative} ({replacement.strip()})")
        return
    if text.count(start) != 1 or text.count(end) != 1:
        raise RuntimeError(
            f"expected unique range in {relative}: {start!r} .. {end!r}")
    begin = text.index(start)
    finish = text.index(end, begin)
    path.write_text(text[:begin] + replacement + text[finish:])
    print(f"removed range: {relative} ({replacement.strip()})")


def main():
    if len(sys.argv) != 2:
        print(f"usage: {pathlib.Path(__file__).name} chromium-src",
              file=sys.stderr)
        return 2
    root = pathlib.Path(sys.argv[1]).resolve()

    edits = [
        # The controller registrations are the final authority over whether a
        # chrome:// origin exists. Removing every primary and auxiliary config
        # makes browser-, renderer-, menu-, and internal-page navigation fail
        # closed without deleting BookmarkModel or DownloadCoreService.
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """#if BUILDFLAG(ENABLE_WEBUI_NTP)
  map.AddWebUIConfig(std::make_unique<NewTabPageUIConfig>());
  map.AddWebUIConfig(std::make_unique<CustomizeChromeUIConfig>());
#endif  // BUILDFLAG(ENABLE_WEBUI_NTP)""",
            """#if BUILDFLAG(ENABLE_WEBUI_NTP)
  map.AddWebUIConfig(std::make_unique<CustomizeChromeUIConfig>());
#endif  // BUILDFLAG(ENABLE_WEBUI_NTP)""",
            "RegionalCapabilitiesInternalsUIConfig>());\n"
            "#if BUILDFLAG(ENABLE_WEBUI_NTP)\n"
            "  map.AddWebUIConfig(std::make_unique<CustomizeChromeUIConfig>()",
        ),
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """  map.AddWebUIConfig(std::make_unique<BookmarksSidePanelUIConfig>());
  map.AddWebUIConfig(std::make_unique<BookmarksUIConfig>());
  map.AddWebUIConfig(std::make_unique<ColorPipelineInternalsUIConfig>());""",
            """  map.AddWebUIConfig(std::make_unique<ColorPipelineInternalsUIConfig>());""",
            "AppServiceInternalsUIConfig>());\n"
            "  map.AddWebUIConfig(std::make_unique<AutofillMlInternalsUIConfig>());\n"
            "  map.AddWebUIConfig(std::make_unique<ColorPipelineInternalsUIConfig>()",
        ),
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """      std::make_unique<critical_actions::CriticalActionsInternalsUIConfig>());
  map.AddWebUIConfig(std::make_unique<DownloadsUIConfig>());
  map.AddWebUIConfig(std::make_unique<DrivePickerHostUIConfig>());""",
            """      std::make_unique<critical_actions::CriticalActionsInternalsUIConfig>());
  map.AddWebUIConfig(std::make_unique<DrivePickerHostUIConfig>());""",
            "CriticalActionsInternalsUIConfig>());\n"
            "  map.AddWebUIConfig(std::make_unique<DrivePickerHostUIConfig>()",
        ),
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """#if BUILDFLAG(ENABLE_WEBUI_NTP)
  map.AddWebUIConfig(std::make_unique<NewTabFooterUIConfig>());
  map.AddWebUIConfig(std::make_unique<NewTabPageThirdPartyUIConfig>());
#endif  // BUILDFLAG(ENABLE_WEBUI_NTP)
  map.AddWebUIConfig(std::make_unique<NewTabUIConfig>());
  map.AddWebUIConfig(std::make_unique<OmniboxEverywhereUIConfig>());""",
            """  map.AddWebUIConfig(std::make_unique<OmniboxEverywhereUIConfig>());""",
            "MultistepFilterInternalsUIConfig>());\n"
            "  map.AddWebUIConfig(std::make_unique<OmniboxEverywhereUIConfig>()",
        ),

        # Do not let policy, search-provider, or extension overrides turn the
        # removed chrome:// aliases into another reachable page.
        (
            "chrome/browser/chrome_content_browser_client.cc",
            """  // The group policy NTP URL handler must be registered before the other NTP
  // URL handlers below. Also register it before the "parts" handlers, so the
  // NTP policy takes precedence over extensions that override the NTP.
  handler->AddHandlerPair(&HandleNewTabPageLocationOverride,
                          BrowserURLHandler::null_handler());

  for (auto& part : extra_parts_) {""",
            """  // Tangent has no NTP policy override. chrome://newtab remains the
  // removed origin and cannot be redirected to another surface.
  for (auto& part : extra_parts_) {""",
            "Tangent has no NTP policy override",
        ),
        (
            "chrome/browser/chrome_content_browser_client.cc",
            """#else   // BUILDFLAG(IS_ANDROID)
  // Handler to rewrite chrome://newtab for InstantExtended.
  handler->AddHandlerPair(&search::HandleNewTabURLRewrite,
                          &search::HandleNewTabURLReverseRewrite);
#endif  // BUILDFLAG(IS_ANDROID)
""",
            """#else   // BUILDFLAG(IS_ANDROID)
  // Tangent leaves chrome://newtab unresolved; no Chromium NTP exists.
#endif  // BUILDFLAG(IS_ANDROID)
""",
            "Tangent leaves chrome://newtab unresolved",
        ),
        (
            "chrome/browser/extensions/extension_url_overrides.cc",
            """  if (!url->SchemeIs(content::kChromeUIScheme)) {
    return false;
  }

  std::vector<GURL> overrides =""",
            """  if (!url->SchemeIs(content::kChromeUIScheme)) {
    return false;
  }
  if (url->host() == chrome::kChromeUIBookmarksHost ||
      url->host() == chrome::kChromeUINewTabHost) {
    // Tangent does not let extensions resurrect removed Chromium entry URLs.
    return false;
  }

  std::vector<GURL> overrides =""",
            "extensions resurrect removed Chromium entry URLs",
        ),

        # Chrome's self-index must not advertise dead links as product pages.
        (
            "chrome/common/webui_url_constants.cc",
            """      kChromeUINetInternalsHost,
      kChromeUINewTabHost,
      kChromeUIOmniboxHost,""",
            """      kChromeUINetInternalsHost,
      kChromeUIOmniboxHost,""",
            "kChromeUINetInternalsHost,\n      kChromeUIOmniboxHost",
        ),
        (
            "chrome/common/webui_url_constants.cc",
            """      kChromeUIPrefsInternalsHost,
      kChromeUIProfileInternalsHost,
      content::kChromeUIQuotaInternalsHost,""",
            """      kChromeUIPrefsInternalsHost,
      content::kChromeUIQuotaInternalsHost,""",
            "kChromeUIPrefsInternalsHost,\n      content::kChromeUIQuotaInternalsHost",
        ),
        (
            "chrome/common/webui_url_constants.cc",
            """      kChromeUISignInInternalsHost,
      kChromeUISiteEngagementHost,""",
            """      kChromeUISiteEngagementHost,""",
            "kChromeUIWebUIToolbarHost,\n#endif\n"
            "      kChromeUISiteEngagementHost",
        ),
        (
            "chrome/common/webui_url_constants.cc",
            """      kChromeUISubresourceFilterInternalsHost,
      kChromeUISuggestInternalsHost,
      kChromeUINTPTilesInternalsHost,
      safe_browsing::kChromeUISafeBrowsingHost,
      kChromeUISyncInternalsHost,
#if !BUILDFLAG(IS_ANDROID)""".replace("+", ""),
            """      kChromeUISubresourceFilterInternalsHost,
      kChromeUISuggestInternalsHost,
      kChromeUINTPTilesInternalsHost,
      safe_browsing::kChromeUISafeBrowsingHost,
#if !BUILDFLAG(IS_ANDROID)""".replace("+", ""),
            "safe_browsing::kChromeUISafeBrowsingHost,\n"
            "#if !BUILDFLAG(IS_ANDROID)\n"
            "      kChromeUITabSearchHost",
        ),
        (
            "chrome/common/webui_url_constants.cc",
            """      kChromeUIAppLauncherPageHost,
#endif
      kChromeUIBookmarksHost,
      kChromeUIDownloadsHost,
      kChromeUIHelpHost,
      kChromeUIInspectHost,
      kChromeUINewTabPageHost,
      kChromeUINewTabPageThirdPartyHost,
#if BUILDFLAG(IS_ANDROID)""".replace("+", ""),
            """      kChromeUIAppLauncherPageHost,
#endif
      kChromeUIHelpHost,
      kChromeUIInspectHost,
#if BUILDFLAG(IS_ANDROID)""".replace("+", ""),
            "kChromeUIHelpHost,\n      kChromeUIInspectHost,\n"
            "#if BUILDFLAG(IS_ANDROID)",
        ),

        # Disable every command path, including accelerators and callers that
        # bypass a menu model.
        (
            "chrome/browser/ui/browser_command_controller.cc",
            "  command_updater_->UpdateCommandEnabled(IDC_SHOW_DOWNLOADS, true);",
            "  command_updater_->UpdateCommandEnabled(IDC_SHOW_DOWNLOADS, false);",
            "UpdateCommandEnabled(IDC_SHOW_DOWNLOADS, false)",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            "  command_updater_->UpdateCommandEnabled(IDC_SHOW_BOOKMARK_SIDE_PANEL, true);",
            "  command_updater_->UpdateCommandEnabled(IDC_SHOW_BOOKMARK_SIDE_PANEL, false);",
            "UpdateCommandEnabled(IDC_SHOW_BOOKMARK_SIDE_PANEL, false)",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            """  command_updater->UpdateCommandEnabled(
      IDC_SHOW_BOOKMARK_MANAGER,
      browser_defaults::bookmarks_enabled && !forced_incognito && !is_guest);""",
            """  command_updater->UpdateCommandEnabled(IDC_SHOW_BOOKMARK_MANAGER,
                                         false);""",
            "UpdateCommandEnabled(IDC_SHOW_BOOKMARK_MANAGER,\n"
            "                                         false)",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            """  command_updater_->UpdateCommandEnabled(IDC_BOOKMARK_ALL_TABS,
                                         CanBookmarkAllTabs(browser_));""".replace("+", ""),
            """  command_updater_->UpdateCommandEnabled(IDC_BOOKMARK_ALL_TABS, false);""",
            "UpdateCommandEnabled(IDC_BOOKMARK_ALL_TABS, false)",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            """  const bool common_enabled =
      browser_defaults::bookmarks_enabled && !profile()->IsGuestSession() &&
      !profile()->IsSystemProfile() && IsShowingMainUI();""",
            """  const bool common_enabled = false;""",
            "const bool common_enabled = false",
        ),

        # App and macOS menu models expose no bookmark-manager/bar/side-panel,
        # bookmark-all, or downloads item. Cmd+D remains an accelerator and is
        # intercepted by Tangent as "save tab", not Chromium bookmarking.
        (
            "chrome/browser/ui/toolbar/app_menu_model.cc",
            """  AddItemWithStringIdAndVectorIcon(
      this, IDC_SHOW_DOWNLOADS, IDS_SHOW_DOWNLOADS,
      features::IsRoundedIconsEnabled() ? kDownloadIcon : kDownloadMenuOldIcon);
  SetElementIdentifierAt(GetIndexOfCommandId(IDC_SHOW_DOWNLOADS).value(),
                         kDownloadsMenuItem);
  if (!browser_->GetProfile()->IsGuestSession()) {
    bookmark_sub_menu_model_ =
        std::make_unique<BookmarkSubMenuModel>(this, browser_);

    AddSubMenuWithStringIdAndVectorIcon(
        this, kBookmarksMenuPlaceholder, IDS_BOOKMARKS_AND_LISTS_MENU,
        bookmark_sub_menu_model_.get(),
        features::IsRoundedIconsEnabled() ? kStarIcon
                                          : kBookmarksListsMenuOldIcon);
    SetElementIdentifierAt(
        GetIndexOfCommandId(kBookmarksMenuPlaceholder).value(),
        kBookmarksMenuItem);
  }
""",
            "",
            "kHistoryMenuItem);\n"
            "  }\n\n"
            "  if (browser_->GetProfile()->IsRegularProfile()",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """              Item(IDS_BOOKMARK_BAR_ALWAYS_SHOW_MAC)
                  .command_id(IDC_SHOW_BOOKMARK_BAR)
                  .remove_if(is_pwa),
""",
            "",
            ".submenu({\n"
            "              Item(IDS_TOGGLE_FULLSCREEN_TOOLBAR_MAC)",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            # The profile gateway removes the following builder entry, so the
            # anchor stops at this entry and the marker is a sentinel line.
            """           &BuildHistoryMenu,
           &BuildBookmarksMenu,
""",
            """           &BuildHistoryMenu,
           // Tangent omits Chromium's bookmarks main menu.
""",
            "// Tangent omits Chromium's bookmarks main menu.",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """NSMenuItem* BuildBookmarksMenu(NSApplication* nsapp,
                               id app_delegate,
                               const std::u16string& product_name,
                               bool is_pwa,
                               bool is_rtl) {
  if (is_pwa) {
    return nil;
  }

  const int bookmarks_manager_string_id =
      features::IsMenuSimplificationEnabled() ? IDS_BOOKMARK_MANAGER_V2_MAC
                                              : IDS_BOOKMARK_MANAGER_MAC;
  // clang-format off
  NSMenuItem* item =
      Item(IDS_BOOKMARKS_MENU)
          .tag(AppMenuModel::kBookmarksMenuPlaceholder)
          .submenu({
              Item(bookmarks_manager_string_id)
                  .command_id(IDC_SHOW_BOOKMARK_MANAGER),
              Item().is_separator()
                  .tag(IDC_BOOKMARK_THIS_TAB),
              Item(IDS_BOOKMARK_THIS_TAB_MAC)
                  .command_id(IDC_BOOKMARK_THIS_TAB),
              Item(IDS_BOOKMARK_ALL_TABS_MAC)
                  .command_id(IDC_BOOKMARK_ALL_TABS),
              Item().is_separator()
                  .tag(IDC_BOOKMARK_THIS_TAB),
          })
          .Build();
  // clang-format on
  return item;
}

""",
            "// Tangent removed the unused bookmarks menu builder.\n",
            "  return item;\n"
            "}\n\n"
            "// Tangent removed the unused bookmarks menu builder.\n",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """              Item(IDS_SHOW_DOWNLOADS_MAC)
                  .command_id(IDC_SHOW_DOWNLOADS)
                  .remove_if(is_pwa),
""",
            "",
            "Item().is_separator()\n"
            "                  .remove_if(is_pwa),\n"
            "              Item(IDS_SHOW_EXTENSIONS_MAC)",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            "  _menuState->UpdateCommandEnabled(IDC_SHOW_BOOKMARK_MANAGER, true);",
            "  _menuState->UpdateCommandEnabled(IDC_SHOW_BOOKMARK_MANAGER, false);",
            "_menuState->UpdateCommandEnabled(IDC_SHOW_BOOKMARK_MANAGER, false)",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            "  _menuState->UpdateCommandEnabled(IDC_SHOW_DOWNLOADS, true);",
            "  _menuState->UpdateCommandEnabled(IDC_SHOW_DOWNLOADS, false);",
            "_menuState->UpdateCommandEnabled(IDC_SHOW_DOWNLOADS, false)",
        ),

        # The bookmarks bar is unsupported structurally, so an old pref, a
        # managed pref, or a direct BrowserView call cannot materialize it.
        (
            "chrome/browser/ui/window_feature_controller/window_feature_controller.cc",
            """    case WindowFeature::kFeatureBookmarkBar:
      return true;""",
            """    case WindowFeature::kFeatureBookmarkBar:
      return false;""",
            "case WindowFeature::kFeatureBookmarkBar:\n      return false",
        ),

        # Omnibox pedals are discoverable entry points independent of the
        # command updater, so do not register the removed destinations.
        (
            "chrome/browser/ui/omnibox/omnibox_pedal_implementations.cc",
            "  add(new OmniboxPedalManageChromeDownloads());\n",
            "",
            "add(new OmniboxPedalManageChromeSettings());\n"
            "  add(new OmniboxPedalViewChromeHistory());\n"
            "#if !BUILDFLAG(IS_CHROMEOS)",
        ),
        (
            "chrome/browser/ui/omnibox/omnibox_pedal_implementations.cc",
            "  add(new OmniboxPedalManageChromeThemes());\n",
            "",
            "add(new OmniboxPedalCustomizeChromeFonts());\n"
            "  add(new OmniboxPedalCustomizeSearchEngines());",
        ),

        # With the native menu gone, its process-global profile bridge is dead
        # too. Leaving it alive would dereference a nil menu on profile changes.
        (
            "chrome/browser/app_controller_mac.h",
            "class BookmarkMenuBridge;\n",
            "",
            '#include "components/prefs/pref_change_registrar.h"\n\n'
            "@class ConfirmQuitPanelController;",
        ),
        (
            "chrome/browser/app_controller_mac.h",
            "- (BookmarkMenuBridge*)bookmarkMenuBridge;\n",
            "// Tangent has no process-global bookmarks-menu bridge.\n",
            "// Tangent has no process-global bookmarks-menu bridge.",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            '#import "chrome/browser/ui/cocoa/bookmarks/bookmark_menu_bridge.h"\n',
            "",
            '#include "chrome/browser/ui/cocoa/apps/quit_with_apps_controller_mac.h"\n'
            '#import "chrome/browser/ui/cocoa/confirm_quit.h"\n'
            '#import "chrome/browser/ui/cocoa/confirm_quit_panel_controller.h"',
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """  // Management of the bookmark menu which spans across all windows
  // (and Browser*s). |profileBookmarkMenuBridgeMap_| is a cache that owns one
  // pointer to a BookmarkMenuBridge for each profile. |bookmarkMenuBridge_| is
  // a weak pointer that is updated to match the corresponding cache entry
  // during a profile switch.
  raw_ptr<BookmarkMenuBridge, DanglingUntriaged> _bookmarkMenuBridge;
  std::map<base::FilePath, std::unique_ptr<BookmarkMenuBridge>>
      _profileBookmarkMenuBridgeMap;

""",
            "  // Tangent has no process-global bookmarks-menu bridge.\n\n",
            "// Tangent has no process-global bookmarks-menu bridge.",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            "  _profileBookmarkMenuBridgeMap.clear();\n",
            "",
            "[self unregisterEventHandlers];\n}",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """  auto it = _profileBookmarkMenuBridgeMap.find(profilePath);
  if (it != _profileBookmarkMenuBridgeMap.end() &&
      (!base::FeatureList::IsEnabled(features::kDestroyProfileOnBrowserClose) ||
       (it->second->GetProfile() && !isOffTheRecord))) {
    // Clean up the dangling Profile* in |_profileBookmarkMenuBridgeMap|.
    //
    // No need to clean up when |isOffTheRecord|, because BookmarkMenuBridge
    // always points to a non-OTR profile.
    _profileBookmarkMenuBridgeMap.erase(it);
  }
""",
            "  // Tangent has no bookmarks-menu cache to clean up.\n",
            "// Tangent has no bookmarks-menu cache to clean up.",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """- (BookmarkMenuBridge*)bookmarkMenuBridge {
  return _bookmarkMenuBridge;
}

""",
            "// Tangent has no bookmarks-menu bridge accessor.\n\n",
            "// Tangent has no bookmarks-menu bridge accessor.",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """  NSMenuItem* bookmarkItem = [NSApp.mainMenu itemWithTag:IDC_BOOKMARKS_MENU];
  BOOL hidden = bookmarkItem.hidden;
  if (profile != nullptr) {
    // Rebuild the menus with the new profile. The bookmarks submenu is cached
    // to avoid slowdowns when switching between profiles with large numbers of
    // bookmarks. Before caching, store whether it is hidden, make the menu item
    // visible, and restore its original hidden state after resetting the
    // submenu. This works around an apparent AppKit bug where setting a
    // *different* NSMenu submenu on a *hidden* menu item forces the item to
    // become visible. See https://crbug.com/40421657 for more details.
    bookmarkItem.hidden = NO;
    _bookmarkMenuBridge = nullptr;
  } else if (_bookmarkMenuBridge && !_isShuttingDown) {
    DCHECK_EQ(_bookmarkMenuBridge->GetProfile(),
              _lastProfile->GetOriginalProfile());
    // |_bookmarkMenuBridge| always points to the original profile. So, no need
    // to call OnProfileWillBeDestroyed() when the OTR profile is destroyed.
    if (!_lastProfile->IsOffTheRecord()) {
      _bookmarkMenuBridge->OnProfileWillBeDestroyed();
    }
  }

""",
            "",
            "keyEquivalentModifierMask = 0;\n"
            "      }\n"
            "    }\n"
            "  }\n\n"
            "  _lastProfile = profile;",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """  auto& entry = _profileBookmarkMenuBridgeMap[profile->GetPath()];
  if (!entry || !entry->GetProfile()) {
    // This creates a deep copy, but only the first 3 items in the root menu
    // are really wanted. This can probably be optimized, but lazy-loading of
    // the menu should reduce the impact in most flows.
    NSMenu* submenu = [bookmarkItem.submenu copy];
    submenu.delegate = nil;  // The delegate is also copied. Remove it.

    // The original profile outlives the OTR profile. Always create the bridge
    // on the original profile, to prevent bugs WRT profile lifetime.
    entry = std::make_unique<BookmarkMenuBridge>(profile->GetOriginalProfile(),
                                                 submenu);

    // Clear bookmarks from the old profile.
    entry->ClearBookmarkMenu();
  }
  _bookmarkMenuBridge = entry.get();

  // No need to |BuildMenu| here.  It is done lazily upon menu access.
  bookmarkItem.submenu = _bookmarkMenuBridge->BookmarkMenu();
  bookmarkItem.hidden = hidden;

""",
            "",
            "if (_lastProfile == nullptr)\n"
            "    return;\n\n"
            "  _historyMenuBridge",
        ),

        (
            "chrome/browser/app_controller_mac.mm",
            """    if (ProfilePicker::IsOpen()) {
      ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(
          // The entry point should be irrelevant here because the picker is
          // already open.
          ProfilePicker::EntryPoint::kNewSessionOnExistingProcess));
      return NO;
    }""",
            """    if (ProfilePicker::IsOpen()) {
      // Tangent owns profile selection through spaces. A stale native picker
      // is never a valid foreground surface.
      ProfilePicker::Hide();
    }""",
            "stale native picker",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """  // If launched as a hidden login item (due to installation of a persistent app
  // or by the user, for example in System Settings->General->Login Items),
  // allow the session to be restored first time the user clicks on a Dock icon.
  // Normally, it'd just open a new empty page.
  static BOOL doneOnce = NO;
  BOOL attemptRestore =
      apps::AppShimTerminationManager::Get()->ShouldRestoreSession() ||
      (!doneOnce && base::mac::WasLaunchedAsHiddenLoginItem());
  doneOnce = YES;

  // If the profile is locked or was off-the-record, open the profile picker.
  if (lastProfilePath == ProfileManager::GetGuestProfilePath() ||
      IsProfileSignedOut(lastProfilePath)) {
    ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(
        ProfilePicker::EntryPoint::kProfileLocked));
    return NO;
  }

  if (attemptRestore) {
    // Load the profile and attempt session restore.
    app_controller_mac::RunInLastProfileSafely(
        base::BindOnce(&AttemptSessionRestore),
        app_controller_mac::kShowProfilePickerOnFailure);
    return NO;
  }

  // Open the profile picker (for multi-profile users) or a new window.
  if (ProfilePicker::GetStartupMode() == StartupProfileMode::kProfilePicker) {
    ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(
        ProfilePicker::EntryPoint::kNewSessionOnExistingProcess));
  } else {
    // Asynchronously load profile first if needed.
    // TODO(crbug.com/40261514): Replace CreateBrowser by LaunchBrowserStartup
    app_controller_mac::RunInLastProfileSafely(
        base::BindOnce([](Profile* profile) {
          if (!profile) {
            return;
          }
          CreateBrowser(profile);
        }),
        app_controller_mac::kShowProfilePickerOnFailure);
  }

  // We've handled the reopen event, so return NO to tell AppKit not
  // to do anything.
  return NO;""",
            """  // Spaces, not Chromium profiles, are Tangent's user-facing identity. A
  // Dock reopen creates the primary profile's Tangent window directly.
  app_controller_mac::RunInProfileSafely(
      lastProfilePath,
      base::BindOnce([](Profile* profile) {
        if (profile) {
          CreateBrowser(profile);
        }
      }),
      app_controller_mac::kIgnoreOnFailure);
  return NO;""",
            "Dock reopen creates the primary profile's Tangent window directly",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """// Launches a browser window associated with |profile|. Checks if we are in the
// first run of Chrome to decide if we need to launch a browser or not.
// The profile can be `nullptr` and in that case the last-used profile will be
// used.
void LaunchBrowserStartup(Profile* profile) {
  if (ProfilePicker::GetStartupMode() == StartupProfileMode::kProfilePicker) {
    ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(
        ProfilePicker::EntryPoint::kNewSessionOnExistingProcess));
    return;
  }
  CHECK(profile);

  base::AutoReset<bool> auto_reset_in_run(&g_is_opening_new_window, true);
  StartupBrowserCreator browser_creator;

  // For user-initiated launches (e.g. Dock icon click), we use a fresh command
  // line if SmartRestart is enabled. This prevents the new window from being
  // suppressed by any --no-startup-window flag that might have been used during
  // the initial background restart.
  base::CommandLine command_line =
      base::FeatureList::IsEnabled(features::kSmartRestart)
          ? base::CommandLine(
                base::CommandLine::ForCurrentProcess()->GetProgram())
          : *base::CommandLine::ForCurrentProcess();

  browser_creator.LaunchBrowser(command_line, profile, base::FilePath(),
                                chrome::startup::IsProcessStartup::kNo,
                                chrome::startup::IsFirstRun::kYes,
                                /*restore_tabbed_browser=*/true);
}

""",
            "",
            "return browser;\n"
            "}\n\n"
            "// Creates an empty browser window",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """// Attempts restoring a previous session if there is one. Otherwise, opens
// either the profile picker or a new browser, depending on user preferences.
void AttemptSessionRestore(Profile* profile) {
  if (!profile) {
    return;
  }
  DCHECK(!profile->IsGuestSession());
  DCHECK(!IsProfileSignedOut(profile->GetPath()));
  SessionService* sessionService =
      SessionServiceFactory::GetForProfileForSessionRestore(profile);
  if (sessionService &&
      sessionService->RestoreIfNecessary(StartupTabs(),
                                         /*restore_apps=*/false)) {
    // Session was restored.
    return;
  }
  // No session to restore, proceed with normal startup.
  LaunchBrowserStartup(profile);
}

""",
            "",
            "return CreateBrowser(profile);\n"
            "}\n\n"
            "// Record the location of the application bundle",
        ),
        (
            "chrome/browser/chrome_content_browser_client.cc",
            """// Handles the rewriting of the new tab page URL based on group policy.
bool HandleNewTabPageLocationOverride(
    GURL* url,
    content::BrowserContext* browser_context) {
  if (!url->SchemeIs(content::kChromeUIScheme) ||
      url->host() != chrome::kChromeUINewTabHost) {
    return false;
  }

  Profile* profile = Profile::FromBrowserContext(browser_context);

  // Don't change the URL when incognito mode.
  if (profile->IsOffTheRecord()) {
    return false;
  }

  std::string ntp_location =
      profile->GetPrefs()->GetString(prefs::kNewTabPageLocationOverride);
  if (ntp_location.empty()) {
    return false;
  }
  url::Component scheme;
  if (!url::ExtractScheme(ntp_location, &scheme)) {
    ntp_location = base::StrCat(
        {url::kHttpsScheme, url::kStandardSchemeSeparator, ntp_location});
  }

  *url = GURL(ntp_location);
  return true;
}

""",
            "// Tangent has no new tab page location override.\n\n",
            "// Tangent has no new tab page location override.",
        ),
    ]

    for edit in edits:
        replace_exact(root, *edit)
    # The process-global bridge is absent by product policy, so its upstream
    # integration test is unreachable. Remove the complete declaration range
    # with unique sentinels; a pinned-upstream drift fails legibly.
    remove_exact_range(
        root,
        "chrome/browser/app_controller_mac_browsertest.mm",
        "IN_PROC_BROWSER_TEST_F(AppControllerMainMenuBrowserTest,\n"
        "    BookmarksMenuIsRestoredAfterProfileSwitch) {",
        "// Tests opening a new window from a browser command while incognito is forced.",
        "// Tangent has no process-global bookmark-menu bridge to test.\n\n",
    )
    normalize_single_include(
        root,
        "chrome/browser/app_controller_mac.mm",
        '#include "tangent/browser/ui/tangent_commands.h"\n',
        '#include "net/base/filename_util.h"\n',
    )
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except RuntimeError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        sys.exit(1)
