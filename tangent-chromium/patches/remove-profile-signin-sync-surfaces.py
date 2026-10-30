#!/usr/bin/env python3
"""Remove Chromium profile, Google sign-in, and Google Sync UI gateways.

This runs after the main Tangent wiring edits. Every replacement is exact and
idempotent against the pinned Chromium tree: an upstream drift is a hard error,
not a silently skipped product boundary.
"""

import hashlib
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


def remove_exact_span(root, relative, start, end, expected_sha256, marker):
    path = root / relative
    text = path.read_text()
    if marker in text:
        print(f"already removed: {relative} ({marker})")
        return
    if text.count(start) != 1 or text.count(end) != 1:
        raise RuntimeError(
            f"span anchors not unique in {relative}: {start!r} -> {end!r}")
    begin = text.index(start)
    finish = text.index(end, begin)
    old = text[begin:finish]
    actual_sha256 = hashlib.sha256(old.encode()).hexdigest()
    if actual_sha256 != expected_sha256:
        raise RuntimeError(
            f"span drift in {relative}: expected {expected_sha256}, "
            f"got {actual_sha256}")
    text = text[:begin] + text[finish:]
    require_marker(relative, marker, text)
    path.write_text(text)
    print(f"removed: {relative} ({marker})")


def main():
    if len(sys.argv) != 2:
        print(f"usage: {pathlib.Path(__file__).name} chromium-src",
              file=sys.stderr)
        return 2
    root = pathlib.Path(sys.argv[1]).resolve()

    edits = [
        (
            "chrome/browser/ui/views/profiles/profile_picker_view.cc",
            """void ProfilePicker::Show(Params&& params) {
  // Re-open with new params if necessary.
  if (g_profile_picker_view && g_profile_picker_view->MaybeReopen(params)) {
    return;
  }

  if (g_profile_picker_view) {
    g_profile_picker_view->UpdateParams(std::move(params));
  } else {
    if (g_browser_process->IsShuttingDown()) {
      // The profile picker takes a KeepAlive, which is not possible during
      // shutdown.
      return;
    }
    g_profile_picker_view = new ProfilePickerView(std::move(params));
  }
  g_profile_picker_view->Display();
}""",
            """void ProfilePicker::Show(Params&& params) {
  // Tangent admits profiles only through the Space FTUX. Keep Chromium's
  // picker implementation linked for upstream integration, but make its sole
  // public show gateway inert.
}""",
            "Tangent admits profiles only through the Space FTUX",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            """NSMenuItem* BuildProfilesMenu(NSApplication* nsapp,
                              id app_delegate,
                              const std::u16string& product_name,
                              bool is_pwa,
                              bool is_rtl) {
  // clang-format off
  NSMenuItem* item =
      Item(IDS_PROFILES_MENU_NAME)
          .tag(IDC_PROFILE_MAIN_MENU)
          .submenu({})
          .Build();
  // clang-format on
  return item;
}

""",
            "// Chromium's profile main menu is not a Tangent surface.\n",
            "profile main menu is not a Tangent surface",
        ),
        (
            "chrome/browser/ui/cocoa/main_menu_builder.mm",
            # The bookmark gateway later removes the preceding builder entry, so
            # the marker is a sentinel line rather than the neighbouring entry.
            """           &BuildProfilesMenu,
           &BuildTabMenu,""",
            """           // Tangent omits Chromium's profile main menu.
           &BuildTabMenu,""",
            "// Tangent omits Chromium's profile main menu.",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            '#import "chrome/browser/ui/cocoa/profiles/profile_menu_controller.h"\n'
            '#import "chrome/browser/ui/cocoa/share_menu_controller.h"',
            '#import "chrome/browser/ui/cocoa/share_menu_controller.h"',
            '#import "chrome/browser/ui/cocoa/history_menu_bridge.h"\n'
            '#import "chrome/browser/ui/cocoa/share_menu_controller.h"',
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """- (void)initMenuState;
- (void)initProfileMenu;
- (void)updateConfirmToQuitPrefMenuItem:(NSMenuItem*)item;""".replace("+", ""),
            """- (void)initMenuState;
- (void)updateConfirmToQuitPrefMenuItem:(NSMenuItem*)item;""".replace("+", ""),
            "- (void)initMenuState;\n"
            "- (void)updateConfirmToQuitPrefMenuItem:",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """  // The profile menu, which appears right before the Help menu. It is only
  // available when multiple profiles is enabled.
  ProfileMenuController* __strong _profileMenuController;

  // Controller for the macOS system share menu.""",
            """  // The profile menu, which appears right before the Help menu. It is only
  // available when multiple profiles is enabled.

  // Controller for the macOS system share menu.""",
            "multiple profiles is enabled.\n\n"
            "  // Controller for the macOS system share menu",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """  // Set up the command updater for when there are no windows open
  [self initMenuState];

  // Initialize the Profile menu.
  [self initProfileMenu];
}""".replace("+", ""),
            """  // Set up the command updater for when there are no windows open
  [self initMenuState];

}""".replace("+", ""),
            "[self initMenuState];\n\n}",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """// Conditionally adds the Profile menu to the main menu bar.
- (void)initProfileMenu {
  NSMenu* mainMenu = [NSApp mainMenu];
  NSMenuItem* profileMenu = [mainMenu itemWithTag:IDC_PROFILE_MAIN_MENU];

  if (!profiles::IsMultipleProfilesEnabled()) {
    [mainMenu removeItem:profileMenu];
    return;
  }

  // The controller will unhide the menu if necessary.
  [profileMenu setHidden:YES];

  _profileMenuController =
      [[ProfileMenuController alloc] initWithMainMenuItem:profileMenu];
}

- (void)initShareMenu {""".replace("+", ""),
            """// Tangent: Chromium's profile main-menu controller is not initialized.
- (void)initShareMenu {""".replace("+", ""),
            "profile main-menu controller is not initialized",
        ),
        (
            "chrome/browser/app_controller_mac.mm",
            """  BOOL profilesAdded = [_profileMenuController insertItemsIntoMenu:dockMenu
                                                          atOffset:0
                                                          fromDock:YES];
  if (profilesAdded) {
    [dockMenu addItem:[NSMenuItem separatorItem]];
  }

  NSString* titleStr""".replace("+", ""),
            """  NSString* titleStr""",
            'NSMenu* dockMenu = [[NSMenu alloc] initWithTitle:@""];\n\n'
            "  NSString* titleStr",
        ),
        (
            "chrome/browser/renderer_context_menu/render_view_context_menu.cc",
            """#if !BUILDFLAG(IS_CHROMEOS)
void AddAvatarToLastMenuItem(const gfx::Image& icon,
                             ui::SimpleMenuModel* menu) {
  // Don't try to scale too small icons.
  if (icon.Width() < 16 || icon.Height() < 16) {
    return;
  }
  int target_dip_width = icon.Width();
  int target_dip_height = icon.Height();
  gfx::CalculateFaviconTargetSize(&target_dip_width, &target_dip_height);
  gfx::Image sized_icon = profiles::GetSizedAvatarIcon(
      icon, target_dip_width, target_dip_height, profiles::SHAPE_CIRCLE);
  menu->SetIcon(menu->GetItemCount() - 1,
                ui::ImageModel::FromImage(sized_icon));
}
#endif  // !BUILDFLAG(IS_CHROMEOS)

""",
            "",
            "bool g_custom_id_ranges_initialized = false;\n\n"
            "void OnBrowserCreated",
        ),
        (
            "chrome/browser/renderer_context_menu/render_view_context_menu.cc",
            """    // ChromeOS supports multiple profiles, but only one can be open at a time.
#if !BUILDFLAG(IS_CHROMEOS)
    // g_browser_process->profile_manager() is null during unit tests.
    if (g_browser_process->profile_manager() &&
        !GetProfile()->IsOffTheRecord()) {
      ProfileManager* profile_manager = g_browser_process->profile_manager();
      // Find all regular profiles other than the current one which have at
      // least one open window.
      std::vector<ProfileAttributesEntry*> entries =
          profile_manager->GetProfileAttributesStorage()
              .GetAllProfilesAttributesSortedByNameWithCheck();
      std::vector<ProfileAttributesEntry*> target_profiles_entries;
      bool has_active_profiles = false;
      for (ProfileAttributesEntry* entry : entries) {
        base::FilePath profile_path = entry->GetPath();
        Profile* profile_for_path =
            profile_manager->GetProfileByPath(profile_path);
        if (profile_for_path != GetProfile() && !entry->IsOmitted() &&
            !entry->IsSigninRequired()) {
          target_profiles_entries.push_back(entry);
          ProfileBrowserCollection* collection =
              ProfileBrowserCollection::GetForProfile(profile_for_path);
          if (collection && collection->GetLastActiveBrowser()) {
            multiple_profiles_open_ = true;
          }
          if (ProfileMetrics::IsProfileActive(entry)) {
            has_active_profiles = true;
          }
        }
      }

      if (multiple_profiles_open_ || has_active_profiles) {
        DCHECK(!target_profiles_entries.empty());
        profiles::PlaceholderAvatarIconParams icon_params =
            GetPlaceholderAvatarIconParamsVisibleAgainstColor(
                GetWebContents()->GetColorProvider().GetColor(
                    ui::kColorMenuBackground));
        if (target_profiles_entries.size() == 1) {
          int menu_index = static_cast<int>(profile_link_paths_.size());
          ProfileAttributesEntry* entry = target_profiles_entries.front();
          profile_link_paths_.push_back(entry->GetPath());
          menu_model_.AddItem(
              IDC_OPEN_LINK_IN_PROFILE_FIRST + menu_index,
              l10n_util::GetStringFUTF16(IDS_CONTENT_CONTEXT_OPENLINKINPROFILE,
                                         entry->GetName()));
          AddAvatarToLastMenuItem(
              entry->GetAvatarIcon(kDefaultSizeForPlaceholderAvatar,
                                   /*use_high_res_file=*/true, icon_params),
              &menu_model_);
        } else {
          for (ProfileAttributesEntry* entry : target_profiles_entries) {
            int menu_index = static_cast<int>(profile_link_paths_.size());
            // In extreme cases, we might have more profiles than available
            // command ids. In that case, just stop creating new entries - the
            // menu is probably useless at this point already.
            if (IDC_OPEN_LINK_IN_PROFILE_FIRST + menu_index >
                IDC_OPEN_LINK_IN_PROFILE_LAST) {
              break;
            }
            profile_link_paths_.push_back(entry->GetPath());
            profile_link_submenu_model_.AddItem(
                IDC_OPEN_LINK_IN_PROFILE_FIRST + menu_index, entry->GetName());
            AddAvatarToLastMenuItem(
                entry->GetAvatarIcon(kDefaultSizeForPlaceholderAvatar,
                                     /*use_high_res_file=*/true, icon_params),
                &profile_link_submenu_model_);
          }

          const int open_link_in_profiles_string =
              features::IsMenuSimplificationEnabled()
                  ? IDS_CONTENT_CONTEXT_OPENLINKINPROFILES_V2
                  : IDS_CONTENT_CONTEXT_OPENLINKINPROFILES;
          menu_model_.AddSubMenuWithStringId(
              IDC_CONTENT_CONTEXT_OPENLINKINPROFILE,
              open_link_in_profiles_string, &profile_link_submenu_model_);
        }
      }
    }
#endif  // !BUILDFLAG(IS_CHROMEOS)

""",
            "",
            "AppendOpenWithLinkItems();\n\n    menu_model_.AddSeparator",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            "UpdateCommandEnabled(IDC_PROFILE_MENU_IN_APP_MENU, true);",
            "UpdateCommandEnabled(IDC_PROFILE_MENU_IN_APP_MENU, false);",
            "UpdateCommandEnabled(IDC_PROFILE_MENU_IN_APP_MENU, false)",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            """  command_updater_->UpdateCommandEnabled(IDC_SHOW_SYNC_SETTINGS, true);
  command_updater_->UpdateCommandEnabled(IDC_SHOW_SYNC_PASSPHRASE_DIALOG, true);
  command_updater_->UpdateCommandEnabled(IDC_TURN_ON_SYNC, true);
  command_updater_->UpdateCommandEnabled(IDC_SHOW_SIGNIN_WHEN_PAUSED, true);
  command_updater_->UpdateCommandEnabled(IDC_SHOW_SIGNIN, true);""".replace("+", ""),
            """  command_updater_->UpdateCommandEnabled(IDC_SHOW_SYNC_SETTINGS, false);
  command_updater_->UpdateCommandEnabled(IDC_SHOW_SYNC_PASSPHRASE_DIALOG,
                                         false);
  command_updater_->UpdateCommandEnabled(IDC_TURN_ON_SYNC, false);
  command_updater_->UpdateCommandEnabled(IDC_SHOW_SIGNIN_WHEN_PAUSED, false);
  command_updater_->UpdateCommandEnabled(IDC_SHOW_SIGNIN, false);""".replace("+", ""),
            "UpdateCommandEnabled(IDC_SHOW_SYNC_SETTINGS, false)",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            """  command_updater_->UpdateCommandEnabled(
      IDC_RECENT_TABS_LOGIN_FOR_DEVICE_TABS,
      (!guest_session && !profile()->IsSystemProfile() &&
       !profile()->IsPrimaryOTRProfileWithRegularParent()));""".replace("+", ""),
            """  command_updater_->UpdateCommandEnabled(
      IDC_RECENT_TABS_LOGIN_FOR_DEVICE_TABS, false);""".replace("+", ""),
            "IDC_RECENT_TABS_LOGIN_FOR_DEVICE_TABS, false",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            """  command_updater_->UpdateCommandEnabled(IDC_CLOSE_PROFILE, true);
  command_updater_->UpdateCommandEnabled(IDC_MANAGE_GOOGLE_ACCOUNT, true);
  command_updater_->UpdateCommandEnabled(IDC_OPEN_GUEST_PROFILE, true);
  command_updater_->UpdateCommandEnabled(IDC_ADD_NEW_PROFILE, true);
  command_updater_->UpdateCommandEnabled(IDC_MANAGE_CHROME_PROFILES, true);""".replace("+", ""),
            """  command_updater_->UpdateCommandEnabled(IDC_CLOSE_PROFILE, false);
  command_updater_->UpdateCommandEnabled(IDC_MANAGE_GOOGLE_ACCOUNT, false);
  command_updater_->UpdateCommandEnabled(IDC_OPEN_GUEST_PROFILE, true);
  command_updater_->UpdateCommandEnabled(IDC_ADD_NEW_PROFILE, false);
  command_updater_->UpdateCommandEnabled(IDC_MANAGE_CHROME_PROFILES, false);""".replace("+", ""),
            "UpdateCommandEnabled(IDC_MANAGE_GOOGLE_ACCOUNT, false)",
        ),
        (
            "chrome/browser/ui/browser_command_controller.cc",
            """  command_updater_->UpdateCommandEnabled(IDC_SHOW_AVATAR_MENU,
                                         /*state=*/normal_window);
#endif""".replace("+", ""),
            """  command_updater_->UpdateCommandEnabled(IDC_SHOW_AVATAR_MENU, false);
#endif""".replace("+", ""),
            "UpdateCommandEnabled(IDC_SHOW_AVATAR_MENU, false)",
        ),
    ]

    edits.extend([
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """  map.AddWebUIConfig(std::make_unique<SignInInternalsUIConfig>());
  map.AddWebUIConfig(std::make_unique<
                     subresource_filter::SubresourceFilterInternalsUIConfig>());
  map.AddWebUIConfig(std::make_unique<SiteEngagementUIConfig>());
  map.AddWebUIConfig(std::make_unique<SuggestInternalsUIConfig>());
  map.AddWebUIConfig(std::make_unique<SyncInternalsUIConfig>());""".replace("+", ""),
            """  map.AddWebUIConfig(std::make_unique<
                     subresource_filter::SubresourceFilterInternalsUIConfig>());
  map.AddWebUIConfig(std::make_unique<SiteEngagementUIConfig>());
  map.AddWebUIConfig(std::make_unique<SuggestInternalsUIConfig>());""".replace("+", ""),
            "SegmentationInternalsUIConfig>());\n"
            "  map.AddWebUIConfig(std::make_unique<\n"
            "                     subresource_filter",
        ),
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """  map.AddWebUIConfig(std::make_unique<PasswordManagerUIConfig>());
  map.AddWebUIConfig(std::make_unique<ProfileInternalsUIConfig>());
  map.AddWebUIConfig(std::make_unique<ReadingListUIConfig>());""".replace("+", ""),
            """  map.AddWebUIConfig(std::make_unique<PasswordManagerUIConfig>());
  map.AddWebUIConfig(std::make_unique<ReadingListUIConfig>());""".replace("+", ""),
            "PasswordManagerUIConfig>());\n"
            "  map.AddWebUIConfig(std::make_unique<ReadingListUIConfig>()",
        ),
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """  map.AddWebUIConfig(std::make_unique<SupportToolUIConfig>());
  map.AddWebUIConfig(std::make_unique<SyncConfirmationUIConfig>());
  map.AddWebUIConfig(std::make_unique<SystemInfoUIConfig>());""".replace("+", ""),
            """  map.AddWebUIConfig(std::make_unique<SupportToolUIConfig>());
  map.AddWebUIConfig(std::make_unique<SystemInfoUIConfig>());""".replace("+", ""),
            "SupportToolUIConfig>());\n"
            "  map.AddWebUIConfig(std::make_unique<SystemInfoUIConfig>()",
        ),
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """  map.AddWebUIConfig(std::make_unique<BrowserSwitchUIConfig>());
  map.AddWebUIConfig(std::make_unique<HistorySyncOptinUIConfig>());
  map.AddWebUIConfig(std::make_unique<OnDeviceTranslationInternalsUIConfig>());""".replace("+", ""),
            """  map.AddWebUIConfig(std::make_unique<BrowserSwitchUIConfig>());
  map.AddWebUIConfig(std::make_unique<OnDeviceTranslationInternalsUIConfig>());""".replace("+", ""),
            "BrowserSwitchUIConfig>());\n"
            "  map.AddWebUIConfig(std::make_unique<OnDeviceTranslation",
        ),
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """#if BUILDFLAG(ENABLE_DICE_SUPPORT) || BUILDFLAG(IS_CHROMEOS)
  map.AddWebUIConfig(std::make_unique<BatchUploadUIConfig>());
#endif  // BUILDFLAG(ENABLE_DICE_SUPPORT) || BUILDFLAG(IS_CHROMEOS)

#if BUILDFLAG(ENABLE_DICE_SUPPORT)
  map.AddWebUIConfig(std::make_unique<CrossDeviceSigninQrBubbleUIConfig>());
  map.AddWebUIConfig(std::make_unique<DiceWebSigninInterceptUIConfig>());
  map.AddWebUIConfig(std::make_unique<FeatureShowcaseUIConfig>());
  map.AddWebUIConfig(std::make_unique<SignoutConfirmationUIConfig>());
#endif  // BUILDFLAG(ENABLE_DICE_SUPPORT)""".replace("+", ""),
            """#if BUILDFLAG(ENABLE_DICE_SUPPORT) || BUILDFLAG(IS_CHROMEOS)
#endif  // BUILDFLAG(ENABLE_DICE_SUPPORT) || BUILDFLAG(IS_CHROMEOS)

#if BUILDFLAG(ENABLE_DICE_SUPPORT)
#endif  // BUILDFLAG(ENABLE_DICE_SUPPORT)""".replace("+", ""),
            "#if BUILDFLAG(ENABLE_DICE_SUPPORT)\n"
            "#endif  // BUILDFLAG(ENABLE_DICE_SUPPORT)",
        ),
        (
            "chrome/browser/ui/webui/chrome_web_ui_configs.cc",
            """  map.AddWebUIConfig(std::make_unique<DefaultBrowserModalUIConfig>());
  map.AddWebUIConfig(std::make_unique<ManagedUserProfileNoticeUIConfig>());
  map.AddWebUIConfig(std::make_unique<IntroUIConfig>());
  map.AddWebUIConfig(std::make_unique<ProfileCustomizationUIConfig>());
  map.AddWebUIConfig(std::make_unique<ProfilePickerUIConfig>());
  map.AddWebUIConfig(std::make_unique<SigninErrorUIConfig>());
  map.AddWebUIConfig(std::make_unique<SigninEmailConfirmationUIConfig>());""".replace("+", ""),
            """  map.AddWebUIConfig(std::make_unique<DefaultBrowserModalUIConfig>());""",
            "DefaultBrowserModalUIConfig>());\n"
            "#endif  //  !BUILDFLAG(IS_CHROMEOS)",
        ),
        (
            "chrome/browser/ui/webui/settings/settings_ui.h",
            """  SettingsUIConfig()
      : DefaultWebUIConfig(content::kChromeUIScheme,
                           chrome::kChromeUISettingsHost) {}
};""".replace("+", ""),
            """  SettingsUIConfig()
      : DefaultWebUIConfig(content::kChromeUIScheme,
                           chrome::kChromeUISettingsHost) {}

  bool ShouldHandleURL(const GURL& url) override;
};""".replace("+", ""),
            "bool ShouldHandleURL(const GURL& url) override",
        ),
        (
            "chrome/browser/ui/webui/settings/settings_ui.cc",
            """using optimization_guide::UserVisibleFeatureKey;

// static""".replace("+", ""),
            """using optimization_guide::UserVisibleFeatureKey;

bool SettingsUIConfig::ShouldHandleURL(const GURL& url) {
  const std::string_view path = url.path();
  return path != "/people" && path != "/manageProfile" &&
         path != "/account" && path != "/googleServices" &&
         path != "/signOut" && path != "/syncSetup" &&
         path != "/syncSetup/advanced";
}

// static""".replace("+", ""),
            "path != \"/syncSetup/advanced\"",
        ),
        (
            "chrome/browser/resources/settings/page_visibility.ts",
            """  if (!loadTimeData.getBoolean('isGuest')) {
    return undefined;
  }""".replace("+", ""),
            """  if (!loadTimeData.getBoolean('isGuest')) {
    return {people: false};
  }""".replace("+", ""),
            "return {people: false}",
        ),
        (
            "chrome/browser/resources/settings/route.ts",
            """  if (!loadTimeData.getBoolean('isGuest')) {
    return routes.PEOPLE;
  }""".replace("+", ""),
            """  if (!loadTimeData.getBoolean('isGuest')) {
    return routes.SEARCH;
  }""".replace("+", ""),
            "return routes.SEARCH;\n  }\n\n  let guestTopLevelRoute",
        ),
        (
            "chrome/browser/resources/settings/autofill_page/autofill_page.html",
            """<div id="subtitle" class="secondary">$i18n{yourSavedInfoPageDescription}</div>
<settings-account-card prefs="{{prefs}}">
</settings-account-card>

<h2 id="autofillPageTitle" class="section-header">""".replace("+", ""),
            """<div id="subtitle" class="secondary">$i18n{yourSavedInfoPageDescription}</div>
<h2 id="autofillPageTitle" class="section-header">""".replace("+", ""),
            "yourSavedInfoPageDescription}</div>\n"
            "<h2 id=\"autofillPageTitle\"",
        ),
        (
            "chrome/browser/resources/settings/autofill_page/autofill_page.ts",
            """import './account_card.js';
import './category_reference_card.js';""".replace("+", ""),
            """import './category_reference_card.js';""",
            "cr_icon/cr_icon.js';\n"
            "import './category_reference_card.js'",
        ),
        (
            "chrome/browser/resources/settings/ai_page/ai_suggestions_page.html.ts",
            """          <div class="secondary">
            <span>$i18n{aiSuggestionsConsider2} </span>
            <a href="chrome://settings/syncSetup"
                aria-label="$i18n{aiSuggestionsConsider2Link}"
                aria-description="$i18n{opensInNewTab}" id="syncSettingsLink"
                @click="${this.onSyncSettingsLinkClick_}" target="_blank">
              $i18n{aiSuggestionsConsider2Link}
            </a>
          </div>""".replace("+", ""),
            """          <div class="secondary">$i18n{aiSuggestionsConsider2}</div>""",
            '<div class="secondary">$i18n{aiSuggestionsConsider2}</div>',
        ),
        (
            "chrome/browser/resources/settings/ai_page/ai_suggestions_page.ts",
            """  protected onSyncSettingsLinkClick_(event: Event) {
    event.stopPropagation();

    this.recordInteractionMetrics_(
        AiPageSuggestionsInteractions.SYNC_SETTINGS_LINK_CLICKED,
        AiPageActions.AI_SUGGESTIONS_SYNC_SETTINGS_CLICKED);
  }

  protected onShowSuggestionsToggleSettingsBooleanControlChange_""".replace("+", ""),
            """  // Tangent has no sync-settings link or Google account surface.
  protected onShowSuggestionsToggleSettingsBooleanControlChange_""".replace("+", ""),
            "Tangent has no sync-settings link",
        ),
    ])

    edits.extend([
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            "import './privacy_guide_history_sync_fragment.js';\n",
            "",
            "import './privacy_guide_cookies_fragment.js';\n"
            "import './privacy_guide_msbb_fragment.js';",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """import type {SyncBrowserProxy, SyncStatus} from '/shared/settings/people_page/sync_browser_proxy.js';
import {SignedInState, SyncBrowserProxyImpl} from '/shared/settings/people_page/sync_browser_proxy.js';
import {PrefService} from""".replace("+", ""),
            """import {PrefService} from""",
            "step_indicator.js';\n\nimport {PrefService} from",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """    case PrivacyGuideStep.HISTORY_SYNC:
      return PrivacyGuideStepsEligibleAndReached.HISTORY_SYNC_ELIGIBLE;
    case PrivacyGuideStep.COOKIES:""".replace("+", ""),
            """    case PrivacyGuideStep.COOKIES:""",
            "MSBB_ELIGIBLE;\n    case PrivacyGuideStep.COOKIES",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """      stepIndicatorModel_: {type: Object},
      syncStatus_: {type: Object},
      translateMultiplier_: {type: Number},""".replace("+", ""),
            """      stepIndicatorModel_: {type: Object},
      translateMultiplier_: {type: Number},""".replace("+", ""),
            "stepIndicatorModel_: {type: Object},\n"
            "      translateMultiplier_: {type: Number},",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """  protected accessor stepIndicatorModel_: StepIndicatorModel;
  private accessor syncStatus_: SyncStatus;
  protected accessor translateMultiplier_: number = 1;""".replace("+", ""),
            """  protected accessor stepIndicatorModel_: StepIndicatorModel;
  protected accessor translateMultiplier_: number = 1;""".replace("+", ""),
            "accessor stepIndicatorModel_: StepIndicatorModel;\n"
            "  protected accessor translateMultiplier_",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """      MetricsBrowserProxyImpl.getInstance();
  private syncBrowserProxy_: SyncBrowserProxy =
      SyncBrowserProxyImpl.getInstance();
  private privacyGuideStepToComponentsMap_:""".replace("+", ""),
            """      MetricsBrowserProxyImpl.getInstance();
  private privacyGuideStepToComponentsMap_:""".replace("+", ""),
            "MetricsBrowserProxyImpl.getInstance();\n"
            "  private privacyGuideStepToComponentsMap_:",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """      this.addPrefObserver(pref, () => this.onPrefsChanged_());
    }

    this.addWebUiListener(
        'sync-status-changed',
        (syncStatus: SyncStatus) => this.onSyncStatusChanged_(syncStatus));
    this.syncBrowserProxy_.getSyncStatus().then(
        (syncStatus: SyncStatus) => this.onSyncStatusChanged_(syncStatus));
  }""".replace("+", ""),
            """      this.addPrefObserver(pref, () => this.onPrefsChanged_());
    }
  }""".replace("+", ""),
            "this.addPrefObserver(pref, () => this.onPrefsChanged_());\n"
            "    }\n  }",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            "          nextStep: PrivacyGuideStep.HISTORY_SYNC,",
            """          // Tangent skips the removed history-sync step.
          nextStep: PrivacyGuideStep.SAFE_BROWSING,""".replace("+", ""),
            "Tangent skips the removed history-sync step",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """      [
        PrivacyGuideStep.HISTORY_SYNC,
        {
          nextStep: PrivacyGuideStep.SAFE_BROWSING,
          previousStep: PrivacyGuideStep.MSBB,
          recordForwardNavigationMetrics: () => {
            this.metricsBrowserProxy_.recordPrivacyGuideNextNavigationHistogram(
                PrivacyGuideInteractions.HISTORY_SYNC_NEXT_BUTTON);
            this.metricsBrowserProxy_.recordAction(
                'Settings.PrivacyGuide.NextClickHistorySync');
          },
          recordBackwardNavigationMetrics: () => {
            this.metricsBrowserProxy_.recordAction(
                'Settings.PrivacyGuide.BackClickHistorySync');
          },
          // Allow the history sync card to be shown while `syncStatus_` is
          // unavailable. Otherwise we would skip it in
          // `navigateForwardIfCurrentCardNoLongerAvailable` before
          // `onSyncStatusChanged_` is called asynchronously.
          isAvailable: () =>
              !this.syncStatus_ || this.shouldShowHistorySyncCard_(),
        },
      ],
""".replace("+", ""),
            "      // Tangent intentionally omits Chromium's history-sync selection step.\n",
            "intentionally omits Chromium's history-sync selection step",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            "          previousStep: PrivacyGuideStep.HISTORY_SYNC,",
            "          previousStep: PrivacyGuideStep.MSBB,",
            "PrivacyGuideStep.SAFE_BROWSING,\n"
            "        {\n"
            "          nextStep: PrivacyGuideStep.COOKIES,\n"
            "          previousStep: PrivacyGuideStep.MSBB",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """  /** Handler for when the sync state is pushed from the browser. */
  private onSyncStatusChanged_(syncStatus: SyncStatus) {
    this.syncStatus_ = syncStatus;
    this.stepIndicatorModel_ = this.computeStepIndicatorModel();
    this.navigateForwardIfCurrentCardNoLongerAvailable();
  }

""".replace("+", ""),
            "  // Tangent has no sync-status observer in the privacy guide.\n",
            "Tangent has no sync-status observer",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """    if (Object.values(PrivacyGuideStep).includes(step)) {
      this.navigateToCard_(step, false, true);""".replace("+", ""),
            """    if (step !== PrivacyGuideStep.HISTORY_SYNC &&
        Object.values(PrivacyGuideStep).includes(step)) {
      this.navigateToCard_(step, false, true);""".replace("+", ""),
            "step !== PrivacyGuideStep.HISTORY_SYNC",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.ts",
            """  private shouldShowHistorySyncCard_(): boolean {
    assert(this.syncStatus_);
    if (this.syncStatus_.hasError) {
      return false;
    }
    return this.syncStatus_.signedInState === SignedInState.SYNCING ||
        (loadTimeData.getBoolean('replaceSyncPromosWithSignInPromos') &&
         this.syncStatus_.signedInState === SignedInState.SIGNED_IN);
  }

""".replace("+", ""),
            "  // Tangent removed history-sync-card eligibility before remaining card checks.\n",
            "Tangent removed history-sync-card eligibility",
        ),
        (
            "chrome/browser/resources/settings/privacy_page/privacy_guide/privacy_guide_page.html.ts",
            """    <privacy-guide-history-sync-fragment
        id="${PrivacyGuideStep.HISTORY_SYNC}" class="managed-fragment"
        slot="view">
    </privacy-guide-history-sync-fragment>
""".replace("+", ""),
            "",
            "</privacy-guide-msbb-fragment>\n"
            "    <privacy-guide-cookies-fragment",
        ),
        (
            "chrome/browser/resources/history/app.ts",
            """// <if expr="not is_chromeos">
import './history_cross_device_signin_promo.js';
import './history_sync_promo.js';
// </if>
""".replace("+", ""),
            "",
            "import './history_embeddings_promo.js';\n"
            "import './history_list.js';",
        ),
        (
            "chrome/browser/resources/history/app.ts",
            """      // <if expr="not is_chromeos">
      unoPhase2FollowUpEnabled_: {type: Boolean},
      shouldShowHistorySyncPromo_: {type: Boolean},
      shouldShowHistoryCrossDeviceSigninPromo_: {type: Boolean},
      // </if>
""".replace("+", ""),
            "",
            "reflect: true,\n      },\n      contentPage_",
        ),
        (
            "chrome/browser/resources/history/app.ts",
            """  // <if expr="not is_chromeos">
  protected accessor unoPhase2FollowUpEnabled_: boolean =
      loadTimeData.getBoolean('unoPhase2FollowUp');
  protected accessor shouldShowHistorySyncPromo_: boolean = false;
  protected accessor shouldShowHistoryCrossDeviceSigninPromo_: boolean = false;
  // </if>
""".replace("+", ""),
            "",
            "loadTimeData.getBoolean('enableHistoryEmbeddings');\n"
            "  protected accessor hasDrawer_",
        ),
        (
            "chrome/browser/resources/history/app.ts",
            """    // <if expr="not is_chromeos">
    BrowserProxyImpl.getInstance()
        .handler.shouldShowHistoryPageHistorySyncPromo()
        .then(
            ({shouldShow}) =>
                this.handleShouldShowHistoryPageHistorySyncPromoChanged_(
                    shouldShow));
    // </if>
""".replace("+", ""),
            "",
            "this.onHasOtherFormsChanged_(hasOtherForms));\n  }",
        ),
        (
            "chrome/browser/resources/history/app.ts",
            """  // <if expr="not is_chromeos">
  // History sync promo is shown based on the following conditions:
  // 1. UNO phase 2 follow up feature flag is enabled.
  // 2. Should be shown based on user prefs (the promo was closed < 5 times)
  // 3. History sync is not disabled.
  // 4. User is not already signed in and syncing history.
  protected shouldShowHistoryPageHistorySyncPromo_(): boolean {
    return this.unoPhase2FollowUpEnabled_ && this.shouldShowHistorySyncPromo_ &&
        this.identityState_.historySync !== SyncState.DISABLED &&
        !(this.identityState_.signIn === HistorySignInState.SIGNED_IN &&
          this.identityState_.historySync === SyncState.TURNED_ON);
  }

  private handleShouldShowHistoryPageHistorySyncPromoChanged_(
      shouldShowHistorySyncPromo: boolean) {
    this.shouldShowHistorySyncPromo_ = shouldShowHistorySyncPromo;
  }

  protected onShouldShowHistoryCrossDeviceSigninPromo_(
      e: CustomEvent<{shouldShow: boolean}>) {
    this.shouldShowHistoryCrossDeviceSigninPromo_ = e.detail.shouldShow;
  }
  // </if>

""".replace("+", ""),
            "  // Tangent has no history sign-in or sync promo eligibility methods.\n",
            "Tangent has no history sign-in or sync promo eligibility methods",
        ),
        (
            "chrome/browser/resources/history/app.html.ts",
            """<if expr="not is_chromeos">
        ${this.shouldShowHistoryPageHistorySyncPromo_() ? html`
          <div class="history-cards">
            <history-sync-promo></history-sync-promo>
          </div>
        ` : ''}
        <div class="history-cards"
            ?hidden="${!this.shouldShowHistoryCrossDeviceSigninPromo_}">
          <history-cross-device-signin-promo id="historyCrossDeviceSigninPromo"
              @should-show-history-cross-device-signin-promo="${
                  this.onShouldShowHistoryCrossDeviceSigninPromo_}">
          </history-cross-device-signin-promo>
        </div>
</if>
""".replace("+", ""),
            "",
            '<div class="cr-scrollable-top-shadow" '
            '?hidden="${this.showTabs_}"></div>\n'
            "        ${this.enableHistoryEmbeddings_",
        ),
        (
            "chrome/browser/resources/history/BUILD.gn",
            # history.ts re-exports the cross-device sign-in promo for its
            # tests, so it stays compiled; app.ts no longer instantiates it.
            """      "history_cross_device_signin_promo_browser_proxy.ts",
      "history_sync_promo.html.ts",
      "history_sync_promo.ts",
    ]""",
            """      "history_cross_device_signin_promo_browser_proxy.ts",
    ]""",
            '"history_cross_device_signin_promo_browser_proxy.ts",\n    ]',
        ),
        (
            "chrome/browser/resources/history/BUILD.gn",
            """      "history_cross_device_signin_promo.css",
      "history_sync_promo.css",
    ]""",
            """      "history_cross_device_signin_promo.css",
    ]""",
            '"history_cross_device_signin_promo.css",\n    ]',
        ),
    ])

    edits.extend([
        (
            "chrome/browser/signin/account_consistency_mode_manager.cc",
            """signin::AccountConsistencyMethod ComputeAccountConsistencyMethod(
    Profile* profile) {
  DCHECK(AccountConsistencyModeManager::ShouldBuildServiceForProfile(profile));

#if BUILDFLAG(IS_CHROMEOS)
  if (!ash::IsAccountManagerAvailable(profile)) {
    return AccountConsistencyMethod::kDisabled;
  }
#endif

#if BUILDFLAG(ENABLE_MIRROR)
  return AccountConsistencyMethod::kMirror;
#elif BUILDFLAG(ENABLE_DICE_SUPPORT)
  if (!profile->GetPrefs()->GetBoolean(prefs::kSigninAllowed)) {
    VLOG(1) << "Desktop Identity Consistency disabled as sign-in to Chrome "
               "is not allowed";
    return AccountConsistencyMethod::kDisabled;
  }

  return AccountConsistencyMethod::kDice;
#else
  NOTREACHED();
#endif
}""".replace("+", ""),
            """signin::AccountConsistencyMethod ComputeAccountConsistencyMethod(
    Profile* profile) {
  DCHECK(AccountConsistencyModeManager::ShouldBuildServiceForProfile(profile));
  return AccountConsistencyMethod::kDisabled;
}""".replace("+", ""),
            "DCHECK(AccountConsistencyModeManager::ShouldBuildServiceForProfile(profile));\n"
            "  return AccountConsistencyMethod::kDisabled;",
        ),
        (
            "chrome/browser/signin/signin_promo_util.cc",
            """bool ShouldShowSignInPromoCommon(Profile& profile, SignInPromoType type) {
  if (profile.IsOffTheRecord()) {
    return false;
  }

  // Don't bother if we don't have any kind of network connection.
  if (net::NetworkChangeNotifier::IsOffline()) {
    return false;
  }

  // Consider original profile even if an off-the-record profile was
  // passed to this method as sign-in state is only defined for the
  // primary profile.
  Profile& original_profile = CHECK_DEREF(profile.GetOriginalProfile());

  // Don't show for supervised child profiles.
  if (original_profile.IsChild()) {
    return false;
  }

  // Don't show if sign in can't be offered (ex: signin disallowed).
  if (!CanOfferSignInForPromos(original_profile)) {
    return false;
  }

  if (PromoTypeHasSyncableData(type) &&
      !CanShowPromoForSyncableDataType(type, profile)) {
    return false;
  }

  SignedInState signed_in_state = signin_util::GetSignedInState(
      IdentityManagerFactory::GetForProfile(&profile));

  switch (signed_in_state) {
    case signin_util::SignedInState::kSignedIn:
    case signin_util::SignedInState::kSyncing:
    case signin_util::SignedInState::kSyncPaused:
      // Don't show the promo if the user is already signed in or syncing.
      return false;
    case signin_util::SignedInState::kSignInPending:
      // Always show the promo in sign in pending state.
      return true;
    case signin_util::SignedInState::kSignedOut:
    case signin_util::SignedInState::kWebOnlySignedIn:
      break;
  }

  return ShouldShowPromoBasedOnImpressionOrDismissalCount(profile, type);
}""".replace("+", ""),
            """bool ShouldShowSignInPromoCommon(Profile& profile, SignInPromoType type) {
  return false;
}""".replace("+", ""),
            "ShouldShowSignInPromoCommon(Profile& profile, SignInPromoType type) {\n"
            "  return false;",
        ),
        (
            "chrome/browser/signin/signin_promo_util.cc",
            """void ComputeProfileMenuAvatarButtonPromoInfo(
    Profile& profile,
    base::OnceCallback<void(ProfileMenuAvatarButtonPromoInfo)> result_callback,
    bool allow_batch_upload_promos) {
  BatchUploadService* batch_upload =
      BatchUploadServiceFactory::GetForProfile(&profile);
  if (!batch_upload) {
    std::move(result_callback).Run(ProfileMenuAvatarButtonPromoInfo{});
    return;
  }

  // Note: `GetLocalDataDescriptionsForAvailableTypes()` will return no data
  // if the SyncService is not initialized.
  batch_upload->GetLocalDataDescriptionsForAvailableTypes(
      base::BindOnce(
          &ComputeProfileMenuAvatarButtonPromoInfoWithBatchUploadResult,
          &profile, allow_batch_upload_promos)
          .Then(std::move(result_callback)));
}""".replace("+", ""),
            """void ComputeProfileMenuAvatarButtonPromoInfo(
    Profile& profile,
    base::OnceCallback<void(ProfileMenuAvatarButtonPromoInfo)> result_callback,
    bool allow_batch_upload_promos) {
  std::move(result_callback).Run(ProfileMenuAvatarButtonPromoInfo());
}""".replace("+", ""),
            "allow_batch_upload_promos) {\n"
            "  std::move(result_callback).Run(ProfileMenuAvatarButtonPromoInfo());",
        ),
        (
            "chrome/browser/ui/webui/history/browsing_history_handler.cc",
            """void BrowsingHistoryHandler::TurnOnHistorySync(
    history::mojom::AccessPoint access_point) {
#if !BUILDFLAG(IS_CHROMEOS) && !BUILDFLAG(IS_ANDROID)
  BrowserWindowInterface* browser =
      GlobalBrowserCollection::GetInstance()->FindBrowserWithTab(web_contents_);
  if (browser) {
    signin_metrics::AccessPoint signin_access_point;
    switch (access_point) {
      case history::mojom::AccessPoint::kRecentTabs:
        signin_access_point = signin_metrics::AccessPoint::kRecentTabs;
        break;
      case history::mojom::AccessPoint::kHistoryPage:
        signin_access_point = signin_metrics::AccessPoint::kHistoryPage;
        break;
    }
    signin_ui_util::SignInAndEnableHistorySync(browser, profile_,
                                               signin_access_point);
  }
#else
  // This is not expected to be called on Android or ChromeOS as history sync
  // promos are disabled on those platforms.
  NOTREACHED();
#endif
}""".replace("+", ""),
            """void BrowsingHistoryHandler::TurnOnHistorySync(
    history::mojom::AccessPoint access_point) {
  // Tangent has no Google sign-in or history-sync opt-in surface.
}""".replace("+", ""),
            "Tangent has no Google sign-in or history-sync opt-in surface",
        ),
        (
            "chrome/browser/ui/webui/history/browsing_history_handler.cc",
            """void BrowsingHistoryHandler::ShouldShowHistoryPageHistorySyncPromo(
    ShouldShowHistoryPageHistorySyncPromoCallback callback) {
  const int promo_shown_count = GetHistoryPageHistorySyncPromoShownCount();

  // If the promo has been shown more than the threshold, the promo should not
  // be shown.
  if (promo_shown_count >= kHistorySyncPromoShownThreshold) {
    std::move(callback).Run(false);
    return;
  }

  const bool shown_after_dismissal =
      IsHistoryPageHistorySyncPromoShownAfterDismissal();
  // If the promo was dismissed and shown once after dismissal, the promo should
  // not be shown anymore.
  if (shown_after_dismissal) {
    std::move(callback).Run(false);
    return;
  }
  const base::Time last_dismissed_timestamp =
      GetHistoryPageHistorySyncPromoLastDismissedTimestamp();
  const bool was_dismissed = !last_dismissed_timestamp.is_null();
  // If the promo was dismissed and the cooldown has not passed, the promo
  // should not be shown.
  if (was_dismissed &&
      clock_->Now() < last_dismissed_timestamp + kHistorySyncPromoCooldown) {
    std::move(callback).Run(false);
    return;
  }

  std::move(callback).Run(true);
}""",
            """void BrowsingHistoryHandler::ShouldShowHistoryPageHistorySyncPromo(
    ShouldShowHistoryPageHistorySyncPromoCallback callback) {
  std::move(callback).Run(false);
}""",
            # The Android stub already has this body; key the marker to the
            # desktop branch that follows `#elif !BUILDFLAG(IS_CHROMEOS)`.
            "#elif !BUILDFLAG(IS_CHROMEOS)\n"
            "void BrowsingHistoryHandler::ShouldShowHistoryPageHistorySyncPromo(\n"
            "    ShouldShowHistoryPageHistorySyncPromoCallback callback) {\n"
            "  std::move(callback).Run(false);",
        ),
        (
            "components/sync/base/command_line_switches.h",
            """#define COMPONENTS_SYNC_BASE_COMMAND_LINE_SWITCHES_H_

namespace syncer {""".replace("+", ""),
            """#define COMPONENTS_SYNC_BASE_COMMAND_LINE_SWITCHES_H_

namespace base {
class CommandLine;
}

namespace syncer {""".replace("+", ""),
            "namespace base {\nclass CommandLine;",
        ),
        (
            "components/sync/base/command_line_switches.h",
            """bool IsSyncAllowedByFlag();

}  // namespace syncer""".replace("+", ""),
            """bool IsSyncAllowedByFlag();
bool IsSyncAllowedByFlag(const base::CommandLine& command_line);

}  // namespace syncer""".replace("+", ""),
            "IsSyncAllowedByFlag(const base::CommandLine& command_line)",
        ),
        (
            "components/sync/base/command_line_switches.cc",
            """#include "base/command_line.h"

namespace syncer {

bool IsSyncAllowedByFlag() {
  return !base::CommandLine::ForCurrentProcess()->HasSwitch(kDisableSync);
}""".replace("+", ""),
            """#include "base/command_line.h"
#include "url/gurl.h"

namespace syncer {

bool IsSyncAllowedByFlag() {
  return IsSyncAllowedByFlag(*base::CommandLine::ForCurrentProcess());
}

bool IsSyncAllowedByFlag(const base::CommandLine& command_line) {
  if (command_line.HasSwitch(kDisableSync) ||
      !command_line.HasSwitch(kSyncServiceURL)) {
    return false;
  }
  const GURL url(
      command_line.GetSwitchValueASCII(kSyncServiceURL));
  return url.is_valid() && url.SchemeIsHTTPOrHTTPS() &&
         !url.DomainIs("google.com") && !url.DomainIs("googleapis.com") &&
         !url.DomainIs("googleusercontent.com");
}""".replace("+", ""),
            '!url.DomainIs("googleusercontent.com")',
        ),
        (
            "components/sync/base/sync_util.cc",
            '#include "google_apis/gaia/gaia_config.h"\n',
            "",
            '#include "components/version_info/version_info.h"\n'
            '#include "ui/base/device_form_factor.h"',
        ),
        (
            "components/sync/base/sync_util.cc",
            """GURL GetSyncServiceURL(const base::CommandLine& command_line,
                       version_info::Channel channel) {
  // Priorities for determining the sync URL:
  // 1. Explicitly specified --sync-url
  // 2. Specified as part of the --gaia-config
  // 3. Default URL (different for Stable/Beta vs. Dev/Canary/unbranded)

  // 1. Get the sync server URL from the --sync-url command-line param, if
  // specified.
  if (command_line.HasSwitch(kSyncServiceURL)) {
    std::string value(command_line.GetSwitchValueASCII(kSyncServiceURL));
    if (!value.empty()) {
      GURL custom_sync_url(value);
      if (custom_sync_url.is_valid()) {
        return custom_sync_url;
      } else {
        LOG(WARNING) << "The following sync URL specified at the command-line "
                     << "is invalid: " << value;
      }
    }
  }

  // 2. Get the sync server URL from the --gaia-config, if the config exists and
  // contains a sync URL.
  GaiaConfig* gaia_config = GaiaConfig::GetInstance();
  if (gaia_config) {
    GURL url;
    if (gaia_config->GetURLIfExists("sync_url", &url)) {
      return url;
    }
  }

  // 3. By default, dev, canary, and unbranded Chromium users will go to the
  // development servers. Development servers have more features than standard
  // sync servers. Users with officially-branded Chrome stable and beta builds
  // will go to the standard sync servers.
  if (channel == version_info::Channel::STABLE ||
      channel == version_info::Channel::BETA) {
    return GURL(internal::kSyncServerUrl);
  }

  return GURL(internal::kSyncDevServerUrl);
}""".replace("+", ""),
            """GURL GetSyncServiceURL(const base::CommandLine& command_line,
                       version_info::Channel /*channel*/) {
  if (!IsSyncAllowedByFlag(command_line)) {
    return GURL();
  }
  return GURL(command_line.GetSwitchValueASCII(kSyncServiceURL));
}""".replace("+", ""),
            "version_info::Channel /*channel*/",
        ),
    ])

    edits.extend([
        (
            "chrome/browser/resources/history/synced_device_manager.html.ts",
            """// <if expr="not is_chromeos">
import {HistorySignInState} from './constants.js';
// </if>

""",
            "",
            "import {html} from '//resources/lit/v3_0/lit.rollup.js';\n\n"
            "import type {HistorySyncedDeviceManagerElement}",
        ),
        (
            "chrome/test/data/webui/history/history_synced_tabs_test.ts",
            """    assertEquals(
        loadTimeData.getBoolean('replaceSyncPromosWithSignInPromos'),
        element.$.signInGuide.hidden);""",
            """    // Tangent deletes the signed-out sync promo on ChromeOS as well.
    assertEquals(null, element.shadowRoot.querySelector('#signInGuide'));""",
            "deletes the signed-out sync promo on ChromeOS",
        ),
        (
            "chrome/test/data/webui/history/history_synced_tabs_test.ts",
            """    webUIListenerCallback('history-identity-state-changed', {
      signIn: HistorySignInState.SIGNED_IN,
      tabsSync: SyncState.TURNED_ON,
      historySync: SyncState.TURNED_OFF,
    });
    await microtasksFinished();
    assertTrue(element.$.signInGuide.hidden);""",
            """    webUIListenerCallback('history-identity-state-changed', {
      signIn: HistorySignInState.SIGNED_IN,
      tabsSync: SyncState.TURNED_ON,
      historySync: SyncState.TURNED_OFF,
    });
    await microtasksFinished();
    // The promo remains absent after an identity-state change.
    assertEquals(null, element.shadowRoot.querySelector('#signInGuide'));""",
            "promo remains absent after an identity-state change",
        ),
        (
            "chrome/test/data/webui/history/history_synced_tabs_test.ts",
            """  test('hide sign in promo in guest mode', async () => {
    element.configureSignInForTest({
      signInAllowed: true,
      guestSession: true,
    });
    webUIListenerCallback('history-identity-state-changed', {
      signIn: HistorySignInState.SIGNED_OUT,
      tabsSync: SyncState.TURNED_OFF,
      historySync: SyncState.TURNED_OFF,
    });
    await microtasksFinished();
    assertTrue(element.$.signInGuide.hidden);
  });""",
            """  test('hide sign in promo in guest mode', async () => {
    element.configureSignInForTest({
      signInAllowed: true,
      guestSession: true,
    });
    webUIListenerCallback('history-identity-state-changed', {
      signIn: HistorySignInState.SIGNED_OUT,
      tabsSync: SyncState.TURNED_OFF,
      historySync: SyncState.TURNED_OFF,
    });
    await microtasksFinished();
    // Tangent deletes the signed-out sync promo for Guest as well.
    assertEquals(null, element.shadowRoot.querySelector('#signInGuide'));
  });""",
            "deletes the signed-out sync promo for Guest",
        ),
        (
            "chrome/test/data/webui/history/history_synced_tabs_test.ts",
            """  test('hide sign-in promo if sign-in is disabled', async function() {
    webUIListenerCallback('history-identity-state-changed', {
      signIn: HistorySignInState.SIGNED_OUT,
      tabsSync: SyncState.TURNED_OFF,
      historySync: SyncState.TURNED_OFF,
    });
    element.configureSignInForTest({
      signInAllowed: false,
      guestSession: false,
    });
    await microtasksFinished();
    assertTrue(element.$.signInGuide.hidden);
  });""",
            """  test('hide sign-in promo if sign-in is disabled', async function() {
    webUIListenerCallback('history-identity-state-changed', {
      signIn: HistorySignInState.SIGNED_OUT,
      tabsSync: SyncState.TURNED_OFF,
      historySync: SyncState.TURNED_OFF,
    });
    element.configureSignInForTest({
      signInAllowed: false,
      guestSession: false,
    });
    await microtasksFinished();
    // Tangent deletes the signed-out sync promo for every policy state.
    assertEquals(null, element.shadowRoot.querySelector('#signInGuide'));
  });""",
            "deletes the signed-out sync promo for every policy state",
        ),
        (
            "chrome/browser/ui/toolbar/app_menu_model.cc",
            """#if !BUILDFLAG(IS_CHROMEOS)
  sub_menus_.push_back(std::make_unique<ProfileSubMenuModel>(
      this, browser()->GetProfile(),
      BrowserWindow::FromBrowser(browser())->GetColorProvider()));
  auto* const profile_submenu_model =
      static_cast<ProfileSubMenuModel*>(sub_menus_.back().get());
  AddSubMenu(kProfileMenuPlaceholder, profile_submenu_model->profile_name(),
             profile_submenu_model);
  SetIconForCommandId(kProfileMenuPlaceholder,
                      profile_submenu_model->avatar_image_model());
  SetElementIdentifierAt(GetIndexOfCommandId(kProfileMenuPlaceholder).value(),
                         kProfileMenuItem);
  SetAccessibleNameAt(GetIndexOfCommandId(kProfileMenuPlaceholder).value(),
                      profile_submenu_model->accessible_name());
  AddSeparator(ui::SPACING_SEPARATOR);
#endif

""",
            "",
            "AddSeparator(ui::NORMAL_SEPARATOR);\n\n"
            "  if (!browser_->GetProfile()->IsGuestSession()) {\n"
            "    sub_menus_.push_back(\n"
            "        std::make_unique<PasswordsAndAutofillSubMenuModel>",
        ),
        (
            # The native and WebUI toolbars share this avatar visibility gate.
            "chrome/browser/ui/views/toolbar/avatar_toolbar_button_interface.cc",
            """#else
  // DevTools profiles are OffTheRecord, so hide it there.
  return profile->IsIncognitoProfile() || profile->IsGuestSession() ||
         profile->IsEnterpriseIsolatedModeProfile() ||
         profile->IsRegularProfile();
#endif""",
            """#else
  // Tangent has no Chromium profile avatar toolbar button.
  return false;
#endif""",
            "Tangent has no Chromium profile avatar toolbar button",
        ),
        (
            "chrome/browser/resources/history/synced_device_manager.ts",
            """    menu: CrLazyRenderLitElement<CrActionMenuElement>,
    noSyncedTabs: HTMLElement,
    signInGuide: HTMLElement,
""",
            """    menu: CrLazyRenderLitElement<CrActionMenuElement>,
    noSyncedTabs: HTMLElement,
""",
            "noSyncedTabs: HTMLElement,\n  };",
        ),
        (
            "chrome/browser/resources/history/synced_device_manager.ts",
            """  protected onTurnOnSyncClick_() {
    BrowserProxyImpl.getInstance().startTurnOnSyncFlow();
  }

  // <if expr="not is_chromeos">
  protected onTurnOnHistorySyncClick_() {
    BrowserProxyImpl.getInstance().handler.turnOnHistorySync(
        AccessPoint.kRecentTabs);
  }

""",
            "  // <if expr=\"not is_chromeos\">\n",
            "// <if expr=\"not is_chromeos\">\n"
            "  private handleAccountInfoChanged_",
        ),
        (
            "chrome/browser/resources/history/synced_device_manager.ts",
            "  private signinPausedImpressionRecorded_: boolean = false;\n",
            "",
            "loadTimeData.getBoolean('replaceSyncPromosWithSignInPromos');\n"
            "  // <if expr=\"not is_chromeos\">",
        ),
        (
            "chrome/browser/resources/history/synced_device_manager.ts",
            "    this.maybeRecordSigninPendingOffered_();\n\n",
            "",
            "private onIdentityStateChanged_(previous: "
            "HistoryIdentityState|null) {\n    if (previous === null)",
        ),
        (
            "chrome/browser/resources/history/synced_device_manager.ts",
            """  private maybeRecordSigninPendingOffered_() {
    if (!this.replaceSyncPromosWithSignInPromos_) {
      return;
    }

    // Reset the flag if the state changes away from SIGNED_IN_PAUSED.
    if (!this.isSignInState_(HistorySignInState.SIGN_IN_PENDING)) {
      this.signinPausedImpressionRecorded_ = false;
      return;
    }

    // Don't record twice.
    if (this.signinPausedImpressionRecorded_) {
      return;
    }

    BrowserProxyImpl.getInstance().recordSigninPendingOffered(
        AccessPoint.kRecentTabs);
    this.signinPausedImpressionRecorded_ = true;
  }

""",
            "",
            "this.updateSyncedDevices_();\n  }\n\n"
            "  private searchTermChanged_",
        ),
        (
            "chrome/browser/resources/history/synced_device_manager.ts",
            "import {AccessPoint} from "
            "'chrome://resources/cr_components/history/history.mojom-webui.js';\n",
            "",
            "foreign_sessions.mojom-webui.js';\n"
            "// <if expr=\"not is_chromeos\">\n"
            "import type {AccountInfo}",
        ),
        (
            "chrome/browser/resources/history/browser_proxy.ts",
            "import type {AccessPoint, PageHandlerRemote} from "
            "'chrome://resources/cr_components/history/history.mojom-webui.js';",
            "import type {PageHandlerRemote} from "
            "'chrome://resources/cr_components/history/history.mojom-webui.js';",
            "import type {PageHandlerRemote} from",
        ),
        (
            "chrome/browser/resources/history/browser_proxy.ts",
            "  recordSigninPendingOffered(accessPoint: AccessPoint): void;\n",
            "",
            "recordLongTime(histogram: string, time: number): void;\n"
            "  navigateToUrl",
        ),
        (
            "chrome/browser/resources/history/browser_proxy.ts",
            "  startTurnOnSyncFlow(): void;\n",
            "",
            "getInitialIdentityState(): Promise<HistoryIdentityState>;\n}",
        ),
        (
            "chrome/browser/resources/history/browser_proxy.ts",
            """  recordSigninPendingOffered(accessPoint: AccessPoint) {
    chrome.send('recordSigninPendingOffered', [accessPoint]);
  }

""",
            "",
            "chrome.metricsPrivate.recordLongTime(histogram, time);\n"
            "  }\n\n"
            "  navigateToUrl",
        ),
        (
            "chrome/browser/resources/history/browser_proxy.ts",
            """  startTurnOnSyncFlow() {
    chrome.send('startTurnOnSyncFlow');
  }

""",
            "",
            "return sendWithPromise<HistoryIdentityState>"
            "('getInitialIdentityState');\n"
            "  }\n\n"
            "  static getInstance()",
        ),
        (
            "chrome/browser/ui/webui/history/history_login_handler.h",
            """  // Handler for the "startTurnOnSyncFlow" message. No args.
  void HandleTurnOnSyncFlow(const base::ListValue& args);

  // Handler for the "recordSigninPendingOffered" message. Takes an
  // `history::mojom::AccessPoint` integer argument.
  void HandleRecordSigninPendingOffered(const base::ListValue& args);

""",
            "",
            "HandleOtherDevicesInitialized(const base::ListValue& args);\n\n"
            "  // Handler for the \"getInitialIdentityState\"",
        ),
        (
            "chrome/browser/ui/webui/history/history_login_handler.cc",
            """
#if !BUILDFLAG(IS_ANDROID)
#include "chrome/browser/signin/signin_ui_util.h"
#endif
""",
            "",
            'history.mojom.h"\n\n'
            "HistoryLoginHandler::HistoryLoginHandler(",
        ),
        (
            "chrome/browser/ui/webui/history/history_login_handler.cc",
            """#include "components/signin/public/base/signin_metrics.h"
#include "components/signin/public/base/signin_switches.h"
#include "components/signin/public/identity_manager/account_info.h"
""",
            "",
            '#include "chrome/browser/ui/webui/history/'
            'history_identity_state_watcher.h"\n'
            '#include "components/signin/public/identity_manager/'
            'identity_manager.h"',
        ),
        (
            "chrome/browser/ui/webui/history/history_login_handler.cc",
            """  web_ui()->RegisterMessageCallback(
      "startTurnOnSyncFlow",
      base::BindRepeating(&HistoryLoginHandler::HandleTurnOnSyncFlow,
                          base::Unretained(this)));

  web_ui()->RegisterMessageCallback(
      "recordSigninPendingOffered",
      base::BindRepeating(
          &HistoryLoginHandler::HandleRecordSigninPendingOffered,
          base::Unretained(this)));

""",
            "",
            "HandleOtherDevicesInitialized,\n"
            "                          base::Unretained(this)));\n\n"
            "  web_ui()->RegisterMessageCallback(\n"
            "      \"getInitialIdentityState\"",
        ),
        (
            "chrome/browser/ui/webui/history/history_login_handler.cc",
            """void HistoryLoginHandler::HandleTurnOnSyncFlow(
    const base::ListValue& /*args*/) {
#if !BUILDFLAG(IS_ANDROID)
  Profile* profile = Profile::FromWebUI(web_ui());
  signin::IdentityManager* identity_manager =
      IdentityManagerFactory::GetForProfile(profile);
  CoreAccountInfo account_info =
      identity_manager->GetPrimaryAccountInfo(signin::ConsentLevel::kSignin);
#if !BUILDFLAG(IS_CHROMEOS)
  if (account_info.IsEmpty()) {
    account_info = signin_ui_util::GetSingleAccountForPromos(
                       identity_manager,
                       AccountPreviewDataServiceFactory::GetForProfile(profile))
                       .GetCoreAccountInfo();
  }
#endif  // !BUILDFLAG(IS_CHROMEOS)
  signin_ui_util::EnableSyncFromSingleAccountPromo(
      profile, account_info, signin_metrics::AccessPoint::kRecentTabs);
#endif  // !BUILDFLAG(IS_ANDROID)
}

void HistoryLoginHandler::HandleRecordSigninPendingOffered(
    const base::ListValue& args) {
  CHECK_EQ(1U, args.size());
  if (args.empty() || !args[0].is_int()) {
    return;
  }

  switch (static_cast<history::mojom::AccessPoint>(args[0].GetInt())) {
    case history::mojom::AccessPoint::kRecentTabs:
      signin_metrics::LogSigninPendingOffered(
          signin_metrics::AccessPoint::kRecentTabs);
      break;
    case history::mojom::AccessPoint::kHistoryPage:
      signin_metrics::LogSigninPendingOffered(
          signin_metrics::AccessPoint::kHistoryPage);
      break;
    default:
      // Ensure no unexpected values are passed on from the UI.
      NOTREACHED();
  }
}

""",
            "",
            "FireWebUIListener(\"history-identity-state-changed\",\n"
            "                    GetHistoryIdentityStateDict());\n}\n\n"
            "void HistoryLoginHandler::HandleGetInitialIdentityState",
        ),
        (
            "chrome/test/data/webui/history/history_app_test.ts",
            """// <if expr="not is_chromeos">
import {AccessPoint} from 'chrome://resources/cr_components/history/history.mojom-webui.js';
import {webUIListenerCallback} from 'chrome://resources/js/cr.js';
import {HistorySignInState, SyncState} from 'chrome://history/history.js';

// </if>

""",
            "",
            "colors_css_updater.js';\nimport {TestHistoryBrowserProxy}",
        ),
    ])

    for edit in edits:
        replace_exact(root, *edit)

    remove_exact_span(
        root,
        "chrome/browser/resources/history/synced_device_manager.html.ts",
        '<div id="signInGuide"',
        '<cr-lazy-render-lit id="menu"',
        "2a2dec099df48131ba127b83a5cd0ed8b06106df994cf35e32683c53e00cdaaa",
        "${this.noSyncedTabsMessage_()}\n</div>\n\n"
        '<cr-lazy-render-lit id="menu"',
    )

    # The history sync promo's own suite. Its imports go with it above.
    remove_exact_span(
        root,
        "chrome/test/data/webui/history/history_app_test.ts",
        '// <if expr="not is_chromeos">\n'
        "// history sync promo is not shown for ChromeOS.\n",
        "suite('HistoryFilterChipsVisibility'",
        "dcf75d658c23342db3e2a5256f5fe2ba7bbbcb2ff3eb6ae88b326609bff342cc",
        "assertFalse(historyEmbeddingsElement.showRelativeTimes);\n"
        "  });\n});\n\nsuite('HistoryFilterChipsVisibility'",
    )

    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except RuntimeError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        sys.exit(1)
