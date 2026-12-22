// Copyright 2026 The Tangent Authors
//
// GENERATED from tangent-ui/src/host_event.rs by
// tangent-ui/tests/event_names.rs — do not edit by hand.
// Regenerate: UPDATE_EVENT_NAMES=1 cargo test --test event_names
//
// One constant per chrome->host HostEvent variant; the dispatch
// table in TangentBrowserView::OnGpuiEvent keys on these so a typo
// or rename on either side fails loudly instead of dropping events.

#ifndef TANGENT_BROWSER_UI_TANGENT_EVENT_NAMES_H_
#define TANGENT_BROWSER_UI_TANGENT_EVENT_NAMES_H_

#include <array>
#include <string_view>

namespace tangent::events {

inline constexpr std::string_view kArchiveClear = "archive_clear";
inline constexpr std::string_view kArchiveClosed = "archive_closed";
inline constexpr std::string_view kArchiveOpen = "archive_open";
inline constexpr std::string_view kArchiveQuery = "archive_query";
inline constexpr std::string_view kArchiveRemove = "archive_remove";
inline constexpr std::string_view kArchiveShowMore = "archive_show_more";
inline constexpr std::string_view kBrowserCommand = "browser_command";
inline constexpr std::string_view kBrowserSettingAction = "browser_setting_action";
inline constexpr std::string_view kChromeFocusReleased = "chrome_focus_released";
inline constexpr std::string_view kConfirmAnswered = "confirm_answered";
inline constexpr std::string_view kDevtoolsDockCommitted = "devtools_dock_committed";
inline constexpr std::string_view kDevtoolsDockMenu = "devtools_dock_menu";
inline constexpr std::string_view kDownloadsClosed = "downloads_closed";
inline constexpr std::string_view kDownloadsCommand = "downloads_command";
inline constexpr std::string_view kDownloadsContextRequested = "downloads_context_requested";
inline constexpr std::string_view kDownloadsOpen = "downloads_open";
inline constexpr std::string_view kDownloadsOpened = "downloads_opened";
inline constexpr std::string_view kDownloadsQuery = "downloads_query";
inline constexpr std::string_view kDownloadsRemove = "downloads_remove";
inline constexpr std::string_view kDownloadsShowMore = "downloads_show_more";
inline constexpr std::string_view kExtensionActionClicked = "extension_action_clicked";
inline constexpr std::string_view kExtensionContextRequested = "extension_context_requested";
inline constexpr std::string_view kExtensionPinToggled = "extension_pin_toggled";
inline constexpr std::string_view kExtensionPopupDismissed = "extension_popup_dismissed";
inline constexpr std::string_view kExtensionPopupPlaced = "extension_popup_placed";
inline constexpr std::string_view kExtensionReload = "extension_reload";
inline constexpr std::string_view kExtensionRemove = "extension_remove";
inline constexpr std::string_view kExtensionSetEnabled = "extension_set_enabled";
inline constexpr std::string_view kExtensionSidePanelClosed = "extension_side_panel_closed";
inline constexpr std::string_view kExtensionSidePanelResized = "extension_side_panel_resized";
inline constexpr std::string_view kExtensionsLoadUnpacked = "extensions_load_unpacked";
inline constexpr std::string_view kExtensionsManage = "extensions_manage";
inline constexpr std::string_view kExtensionsSetDeveloperMode = "extensions_set_developer_mode";
inline constexpr std::string_view kExtensionsUpdateAll = "extensions_update_all";
inline constexpr std::string_view kFavoriteDemoted = "favorite_demoted";
inline constexpr std::string_view kFavoriteReordered = "favorite_reordered";
inline constexpr std::string_view kHaptic = "haptic";
inline constexpr std::string_view kHistoryClosed = "history_closed";
inline constexpr std::string_view kHistoryDelete = "history_delete";
inline constexpr std::string_view kHistoryOpen = "history_open";
inline constexpr std::string_view kHistoryQuery = "history_query";
inline constexpr std::string_view kInputClaims = "input_claims";
inline constexpr std::string_view kKeyboardClaimChanged = "keyboard_claim_changed";
inline constexpr std::string_view kMediaControl = "media_control";
inline constexpr std::string_view kMediaSeek = "media_seek";
inline constexpr std::string_view kMediaTabSelected = "media_tab_selected";
inline constexpr std::string_view kMultiTabContextRequested = "multi_tab_context_requested";
inline constexpr std::string_view kNavBack = "nav_back";
inline constexpr std::string_view kNavForward = "nav_forward";
inline constexpr std::string_view kNavHistory = "nav_history";
inline constexpr std::string_view kNavReload = "nav_reload";
inline constexpr std::string_view kNavStop = "nav_stop";
inline constexpr std::string_view kNavigate = "navigate";
inline constexpr std::string_view kOnboardingFinished = "onboarding_finished";
inline constexpr std::string_view kOnboardingImport = "onboarding_import";
inline constexpr std::string_view kOnboardingPresented = "onboarding_presented";
inline constexpr std::string_view kPageEngineRequested = "page_engine_requested";
inline constexpr std::string_view kPaletteClosed = "palette_closed";
inline constexpr std::string_view kPaletteQuery = "palette_query";
inline constexpr std::string_view kPaletteSuggestionChosen = "palette_suggestion_chosen";
inline constexpr std::string_view kPeekDismissed = "peek_dismissed";
inline constexpr std::string_view kPeekNavBack = "peek_nav_back";
inline constexpr std::string_view kPeekNavForward = "peek_nav_forward";
inline constexpr std::string_view kPeekNavReload = "peek_nav_reload";
inline constexpr std::string_view kPeekNavStop = "peek_nav_stop";
inline constexpr std::string_view kPeekOpenedInSplit = "peek_opened_in_split";
inline constexpr std::string_view kPeekPromoted = "peek_promoted";
inline constexpr std::string_view kPipToggle = "pip_toggle";
inline constexpr std::string_view kProfileCreate = "profile_create";
inline constexpr std::string_view kProfileCreateRequested = "profile_create_requested";
inline constexpr std::string_view kProfileCreationSheetClosed = "profile_creation_sheet_closed";
inline constexpr std::string_view kProfileCreationSheetOpened = "profile_creation_sheet_opened";
inline constexpr std::string_view kProfileDelete = "profile_delete";
inline constexpr std::string_view kProfileRename = "profile_rename";
inline constexpr std::string_view kReadingListAdd = "reading_list_add";
inline constexpr std::string_view kReadingListMarkRead = "reading_list_mark_read";
inline constexpr std::string_view kReadingListOpen = "reading_list_open";
inline constexpr std::string_view kReadingListRemove = "reading_list_remove";
inline constexpr std::string_view kSavedFolderContextRequested = "saved_folder_context_requested";
inline constexpr std::string_view kSavedFolderDeleteConfirmed = "saved_folder_delete_confirmed";
inline constexpr std::string_view kSavedFolderIconChanged = "saved_folder_icon_changed";
inline constexpr std::string_view kSavedFolderRenamed = "saved_folder_renamed";
inline constexpr std::string_view kSavedFolderToggled = "saved_folder_toggled";
inline constexpr std::string_view kSavedSplitCreated = "saved_split_created";
inline constexpr std::string_view kSavedSplitPaneDropped = "saved_split_pane_dropped";
inline constexpr std::string_view kSavedSplitUnsaved = "saved_split_unsaved";
inline constexpr std::string_view kSavedTabActivated = "saved_tab_activated";
inline constexpr std::string_view kSavedTabContextRequested = "saved_tab_context_requested";
inline constexpr std::string_view kSavedTabFavoriteChanged = "saved_tab_favorite_changed";
inline constexpr std::string_view kSavedTabMovedToFolder = "saved_tab_moved_to_folder";
inline constexpr std::string_view kSavedTabRemoved = "saved_tab_removed";
inline constexpr std::string_view kSavedTabRenamed = "saved_tab_renamed";
inline constexpr std::string_view kSavedTabUnloaded = "saved_tab_unloaded";
inline constexpr std::string_view kSearchClipboardImage = "search_clipboard_image";
inline constexpr std::string_view kSidebarResizeEnded = "sidebar_resize_ended";
inline constexpr std::string_view kSidebarResizeStarted = "sidebar_resize_started";
inline constexpr std::string_view kSidebarSplitRequested = "sidebar_split_requested";
inline constexpr std::string_view kSiteControl = "site_control";
inline constexpr std::string_view kSiteControlsOpened = "site_controls_opened";
inline constexpr std::string_view kSiteMenuGlass = "site_menu_glass";
inline constexpr std::string_view kSiteSettingsRequested = "site_settings_requested";
inline constexpr std::string_view kSpaceCreateCancelled = "space_create_cancelled";
inline constexpr std::string_view kSpaceCreateSubmitted = "space_create_submitted";
inline constexpr std::string_view kSpaceDraftClosed = "space_draft_closed";
inline constexpr std::string_view kSpaceDraftOpened = "space_draft_opened";
inline constexpr std::string_view kSpaceIconChanged = "space_icon_changed";
inline constexpr std::string_view kSpaceMenuRequested = "space_menu_requested";
inline constexpr std::string_view kSpaceProfileSet = "space_profile_set";
inline constexpr std::string_view kSpaceRenamed = "space_renamed";
inline constexpr std::string_view kSpaceReordered = "space_reordered";
inline constexpr std::string_view kSpaceSelected = "space_selected";
inline constexpr std::string_view kSpaceThemeChanged = "space_theme_changed";
inline constexpr std::string_view kSpacesOverviewOpened = "spaces_overview_opened";
inline constexpr std::string_view kSplitClose = "split_close";
inline constexpr std::string_view kSplitCreate = "split_create";
inline constexpr std::string_view kSplitOpenUrl = "split_open_url";
inline constexpr std::string_view kSplitPaneDropped = "split_pane_dropped";
inline constexpr std::string_view kSplitPreview = "split_preview";
inline constexpr std::string_view kSplitRatioCommitted = "split_ratio_committed";
inline constexpr std::string_view kSplitReplacePane = "split_replace_pane";
inline constexpr std::string_view kSplitSave = "split_save";
inline constexpr std::string_view kSplitSetLayout = "split_set_layout";
inline constexpr std::string_view kSplitSwap = "split_swap";
inline constexpr std::string_view kSurfaceAction = "surface_action";
inline constexpr std::string_view kTabClosed = "tab_closed";
inline constexpr std::string_view kTabContextRequested = "tab_context_requested";
inline constexpr std::string_view kTabFavoriteSet = "tab_favorite_set";
inline constexpr std::string_view kTabMovedToSpace = "tab_moved_to_space";
inline constexpr std::string_view kTabMuteToggled = "tab_mute_toggled";
inline constexpr std::string_view kTabRenamed = "tab_renamed";
inline constexpr std::string_view kTabReordered = "tab_reordered";
inline constexpr std::string_view kTabSaveRequested = "tab_save_requested";
inline constexpr std::string_view kTabSelected = "tab_selected";
inline constexpr std::string_view kThemeBackdrop = "theme_backdrop";
inline constexpr std::string_view kToggleFrameRateMonitor = "toggle_frame_rate_monitor";
inline constexpr std::string_view kTransientUiClosed = "transient_ui_closed";
inline constexpr std::string_view kTransientUiOpened = "transient_ui_opened";
inline constexpr std::string_view kTranslatePage = "translate_page";
inline constexpr std::string_view kUpdateNotice = "update_notice";
inline constexpr std::string_view kWebkitOriginRemembered = "webkit_origin_remembered";
inline constexpr std::string_view kWindowDragZones = "window_drag_zones";
inline constexpr std::string_view kZoomReset = "zoom_reset";

inline constexpr std::array<std::string_view, 142> kAll = {
    kArchiveClear,
    kArchiveClosed,
    kArchiveOpen,
    kArchiveQuery,
    kArchiveRemove,
    kArchiveShowMore,
    kBrowserCommand,
    kBrowserSettingAction,
    kChromeFocusReleased,
    kConfirmAnswered,
    kDevtoolsDockCommitted,
    kDevtoolsDockMenu,
    kDownloadsClosed,
    kDownloadsCommand,
    kDownloadsContextRequested,
    kDownloadsOpen,
    kDownloadsOpened,
    kDownloadsQuery,
    kDownloadsRemove,
    kDownloadsShowMore,
    kExtensionActionClicked,
    kExtensionContextRequested,
    kExtensionPinToggled,
    kExtensionPopupDismissed,
    kExtensionPopupPlaced,
    kExtensionReload,
    kExtensionRemove,
    kExtensionSetEnabled,
    kExtensionSidePanelClosed,
    kExtensionSidePanelResized,
    kExtensionsLoadUnpacked,
    kExtensionsManage,
    kExtensionsSetDeveloperMode,
    kExtensionsUpdateAll,
    kFavoriteDemoted,
    kFavoriteReordered,
    kHaptic,
    kHistoryClosed,
    kHistoryDelete,
    kHistoryOpen,
    kHistoryQuery,
    kInputClaims,
    kKeyboardClaimChanged,
    kMediaControl,
    kMediaSeek,
    kMediaTabSelected,
    kMultiTabContextRequested,
    kNavBack,
    kNavForward,
    kNavHistory,
    kNavReload,
    kNavStop,
    kNavigate,
    kOnboardingFinished,
    kOnboardingImport,
    kOnboardingPresented,
    kPageEngineRequested,
    kPaletteClosed,
    kPaletteQuery,
    kPaletteSuggestionChosen,
    kPeekDismissed,
    kPeekNavBack,
    kPeekNavForward,
    kPeekNavReload,
    kPeekNavStop,
    kPeekOpenedInSplit,
    kPeekPromoted,
    kPipToggle,
    kProfileCreate,
    kProfileCreateRequested,
    kProfileCreationSheetClosed,
    kProfileCreationSheetOpened,
    kProfileDelete,
    kProfileRename,
    kReadingListAdd,
    kReadingListMarkRead,
    kReadingListOpen,
    kReadingListRemove,
    kSavedFolderContextRequested,
    kSavedFolderDeleteConfirmed,
    kSavedFolderIconChanged,
    kSavedFolderRenamed,
    kSavedFolderToggled,
    kSavedSplitCreated,
    kSavedSplitPaneDropped,
    kSavedSplitUnsaved,
    kSavedTabActivated,
    kSavedTabContextRequested,
    kSavedTabFavoriteChanged,
    kSavedTabMovedToFolder,
    kSavedTabRemoved,
    kSavedTabRenamed,
    kSavedTabUnloaded,
    kSearchClipboardImage,
    kSidebarResizeEnded,
    kSidebarResizeStarted,
    kSidebarSplitRequested,
    kSiteControl,
    kSiteControlsOpened,
    kSiteMenuGlass,
    kSiteSettingsRequested,
    kSpaceCreateCancelled,
    kSpaceCreateSubmitted,
    kSpaceDraftClosed,
    kSpaceDraftOpened,
    kSpaceIconChanged,
    kSpaceMenuRequested,
    kSpaceProfileSet,
    kSpaceRenamed,
    kSpaceReordered,
    kSpaceSelected,
    kSpaceThemeChanged,
    kSpacesOverviewOpened,
    kSplitClose,
    kSplitCreate,
    kSplitOpenUrl,
    kSplitPaneDropped,
    kSplitPreview,
    kSplitRatioCommitted,
    kSplitReplacePane,
    kSplitSave,
    kSplitSetLayout,
    kSplitSwap,
    kSurfaceAction,
    kTabClosed,
    kTabContextRequested,
    kTabFavoriteSet,
    kTabMovedToSpace,
    kTabMuteToggled,
    kTabRenamed,
    kTabReordered,
    kTabSaveRequested,
    kTabSelected,
    kThemeBackdrop,
    kToggleFrameRateMonitor,
    kTransientUiClosed,
    kTransientUiOpened,
    kTranslatePage,
    kUpdateNotice,
    kWebkitOriginRemembered,
    kWindowDragZones,
    kZoomReset,
};

}  // namespace tangent::events

#endif  // TANGENT_BROWSER_UI_TANGENT_EVENT_NAMES_H_
