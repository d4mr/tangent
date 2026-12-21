// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TEST_WORKSPACE_PRESENTATION_TEST_H_
#define TANGENT_BROWSER_TEST_WORKSPACE_PRESENTATION_TEST_H_

// Production-path proof for the checked workspace presentation transaction.
// Unlike tangent_split_presenter_browsertest.mm (the retained primitive-level
// transplant proof), this drives the real viewport registration, workspace
// service/coordinator, permanent hosts, presentation backend, and
// DisplayContext attachment-agreement lookup end to end.

#import <AppKit/AppKit.h>
#include <Carbon/Carbon.h>

#include <algorithm>
#include <cstdint>
#include <limits>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <tuple>
#include <utility>
#include <vector>
#include <variant>

#include "base/check.h"
#include "base/command_line.h"
#include "base/files/file_util.h"
#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_writer.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/path_service.h"
#include "base/run_loop.h"
#include "base/scoped_observation.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/stringprintf.h"
#include "base/strings/sys_string_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/scoped_feature_list.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "content/public/common/content_features.h"
#include "tangent/browser/workspace/tangent_discard_protection.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/app/vector_icons/vector_icons.h"
#include "chrome/browser/app_controller_mac.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "chrome/browser/global_keyboard_shortcuts_mac.h"
#include "chrome/browser/extensions/api/tabs/tabs_api.h"
#include "chrome/browser/extensions/api/tabs/windows_api.h"
#include "chrome/browser/extensions/browser_extension_window_controller.h"
#include "chrome/browser/extensions/browser_window_util.h"
#include "chrome/browser/extensions/chrome_test_extension_loader.h"
#include "chrome/browser/extensions/extension_action_runner.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/extensions/window_controller_list.h"
#include "chrome/browser/profiles/delete_profile_helper.h"
#include "chrome/browser/profiles/nuke_profile_directory_utils.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_init_params.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_avatar_icon_util.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/profiles/profile_metrics.h"
#include "chrome/browser/profiles/profile_window.h"
#include "chrome/browser/profiles/profiles_state.h"
#include "chrome/browser/renderer_context_menu/render_view_context_menu_test_util.h"
#include "chrome/browser/sessions/session_service.h"
#include "chrome/browser/sessions/session_service_factory.h"
#include "chrome/browser/sessions/session_service_test_helper.h"
#include "chrome/browser/ssl/chrome_security_state_util.h"
#include "chrome/browser/signin/account_consistency_mode_manager.h"
#include "chrome/browser/sync/sync_service_factory.h"
#include "chrome/browser/tab_list/tab_list_interface.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_commands.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window/public/browser_collection_observer.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/browser_window/public/global_browser_collection.h"
#include "chrome/browser/ui/browser_window/public/profile_browser_collection.h"
#include "chrome/browser/ui/navigator/browser_navigator.h"
#include "chrome/browser/ui/navigator/browser_navigator_params.h"
#include "chrome/browser/ui/tab_sharing/mock_tab_sharing_ui.h"
#include "chrome/browser/ui/tab_sharing/tab_sharing_infobar_delegate.h"
#include "chrome/browser/ui/tabs/tab_group_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/tabs/tab_strip_model_observer.h"
#include "chrome/browser/ui/toolbar/app_menu_model.h"
#include "chrome/browser/ui/views/infobars/infobar_view.h"
#include "components/infobars/content/content_infobar_manager.h"
#include "chrome/browser/ui/unload_controller.h"
#include "chrome/browser/ui/exclusive_access/exclusive_access_manager.h"
#include "chrome/browser/ui/exclusive_access/fullscreen_controller.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/web_modal/browser_window_modal_dialog_delegate.h"
#include "chrome/browser/webauthn/authenticator_request_dialog_model.h"
#include "chrome/browser/ui/window_feature_controller/window_feature_controller.h"
#include "chrome/browser/ui/views/profiles/avatar_toolbar_button.h"
#include "chrome/browser/ui/views/profiles/profile_picker_view.h"
#include "chrome/browser/ui/views/toolbar/toolbar_view.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/pref_names.h"
#include "chrome/common/webui_url_constants.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "chrome/test/base/chrome_test_path_utils.h"
#include "chrome/test/base/ui_test_utils.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "components/find_in_page/find_tab_helper.h"
#include "components/javascript_dialogs/app_modal_dialog_controller.h"
#include "components/javascript_dialogs/app_modal_dialog_view.h"
#include "components/javascript_dialogs/tab_modal_dialog_manager.h"
#include "components/prefs/pref_service.h"
#include "components/security_state/core/security_state.h"
#include "components/sessions/content/session_tab_helper.h"
#include "components/sessions/core/command_storage_manager.h"
#include "components/sessions/core/session_command.h"
#include "components/sessions/core/session_service_commands.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/sync/base/command_line_switches.h"
#include "components/sync/base/sync_util.h"
#include "components/version_info/channel.h"
#include "components/web_modal/web_contents_modal_dialog_manager.h"
#include "content/public/browser/host_zoom_map.h"
#include "content/public/browser/media_session.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/render_widget_host_view.h"
#include "components/fullscreen_control/subtle_notification_view.h"
#include "content/public/browser/video_picture_in_picture_window_controller.h"
#include "content/public/browser/web_contents.h"
#include "ui/views/accessibility/view_accessibility.h"
#include "content/public/browser/web_contents_delegate.h"
#include "content/public/browser/webui_config_map.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/test/test_navigation_observer.h"
#include "content/public/test/test_utils.h"
#include "extensions/browser/api_test_utils.h"
#include "extensions/browser/background_script_executor.h"
#include "extensions/browser/extension_action.h"
#include "extensions/browser/extension_action_manager.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/common/extension_builder.h"
#include "extensions/test/test_extension_dir.h"
#include "net/base/apple/url_conversions.h"
#include "net/dns/mock_host_resolver.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "tangent/browser/extensions/extension_api_adapter.h"
#include "tangent/browser/extensions/extension_refusal.h"
#include "tangent/browser/extensions/tab_list_mutation.h"
#include "tangent/browser/extensions/extension_topology.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/surfaces/tangent_window_confirm.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/tangent_commands.h"
#include "tangent/browser/ui/tangent_event_names.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_pip_drag.h"
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_context_menus.h"
#include "tangent/browser/ui/views/tangent_stock_surfaces.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/windowless_open.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "tangent_gpui.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "testing/gtest_mac.h"
#include "ui/base/clipboard/clipboard.h"
#include "ui/base/clipboard/scoped_clipboard_writer.h"
#include "ui/base/clipboard/test/clipboard_test_util.h"
#include "ui/base/models/list_selection_model.h"
#include "ui/events/test/cocoa_test_event_utils.h"
#include "ui/gfx/native_ui_types.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"
#include "url/gurl.h"
#include "url/origin.h"
#include "url/url_constants.h"

namespace tangent::presentation_test {

// An extension function as ExtensionFunctionRegistry::NewFunction makes it
// for a real call: named, so Tangent's function seam
// (tangent_extension_functions.cc) recognizes it before Run().
template <typename Function>
scoped_refptr<Function> NewExtensionFunction() {
  scoped_refptr<Function> function = base::MakeRefCounted<Function>();
  function->SetName(Function::static_function_name());
  function->set_histogram_value(Function::static_histogram_value());
  return function;
}

using workspace::DisplayedSplit;
using workspace::DisplayedTab;
// Without this, unqualified `ProfileKey` in this file escapes `tangent` and
// binds to Chromium's own global `::ProfileKey` (forward-declared via
// profile.h), which fails as an incomplete type rather than as a name error —
// a confusing diagnostic for a plain missing using-declaration.
using workspace::ProfileKey;
using workspace::RebindOutcome;
using workspace::RebindSpaceProfileResult;
using workspace::RefreshOutcome;
using workspace::SelectionOutcome;
using workspace::SpaceId;
using workspace::Status;
using workspace::TabId;
using workspace::TabSelectionOutcome;
using workspace::ViewportId;
using workspace::ViewportRecord;

inline std::string EventJson(base::DictValue event) {
  std::string json;
  CHECK(base::JSONWriter::Write(event, &json));
  return json;
}

inline std::string TypedEvent(std::string type) {
  base::DictValue event;
  event.Set("type", std::move(type));
  return EventJson(std::move(event));
}

inline std::string SiteMenuGlassEvent(bool visible) {
  base::DictValue event;
  event.Set("type", "site_menu_glass");
  event.Set("visible", visible);
  event.Set("x", visible ? 600.0 : 0.0);
  event.Set("y", visible ? 42.0 : 0.0);
  event.Set("w", visible ? 296.0 : 0.0);
  event.Set("h", visible ? 320.0 : 0.0);
  event.Set("corner_radius", visible ? 12.0 : 0.0);
  return EventJson(std::move(event));
}

inline std::string DraftOpenedEvent(uint64_t generation) {
  base::DictValue event;
  event.Set("type", "space_draft_opened");
  event.Set("generation", static_cast<double>(generation));
  return EventJson(std::move(event));
}

inline std::optional<std::string> ReadOptionalFile(const base::FilePath &path) {
  if (!base::PathExists(path)) {
    return std::nullopt;
  }
  std::string contents;
  CHECK(base::ReadFileToString(path, &contents));
  return contents;
}

// The label or field, at any depth under `view`, that shows exactly `text`.
inline bool ViewSays(NSView *view, NSString *text) {
  if ([view isKindOfClass:[NSTextField class]] &&
      [[(NSTextField *)view stringValue] isEqualToString:text]) {
    return true;
  }
  for (NSView *child in view.subviews) {
    if (ViewSays(child, text)) {
      return true;
    }
  }
  return false;
}

// The button titled `title` at any depth under `view`, or nil.
inline NSButton *ButtonTitled(NSView *view, NSString *title) {
  if ([view isKindOfClass:[NSButton class]] &&
      [[(NSButton *)view title] isEqualToString:title]) {
    return (NSButton *)view;
  }
  for (NSView *child in view.subviews) {
    if (NSButton *button = ButtonTitled(child, title)) {
      return button;
    }
  }
  return nil;
}

// The editable text field at any depth under `view`, or nil.
inline NSTextField *EditableField(NSView *view) {
  if ([view isKindOfClass:[NSTextField class]] &&
      [(NSTextField *)view isEditable]) {
    return (NSTextField *)view;
  }
  for (NSView *child in view.subviews) {
    if (NSTextField *field = EditableField(child)) {
      return field;
    }
  }
  return nil;
}

class TangentWorkspacePresentationTest : public TangentBrowserTestBase {
protected:
  void SetUpOnMainThread() override;

  struct AttachedPeek {
    raw_ptr<content::WebContents> anchor = nullptr;
    raw_ptr<content::WebContents> peek = nullptr;
    workspace::PeekCommandTarget target;
  };

  // Displays a favourite at anchor.test and opens a Live Peek of peek.test
  // over it, attached in this window.
  void AttachPeek(AttachedPeek *out, std::string *prior_tab = nullptr);
  void DismissPeek(const AttachedPeek &peek);

  Browser *AddBoundSpace(const std::string &space_id) {
    return AddBoundSpaceForProfile(space_id, browser()->GetProfile());
  }

  Browser *AddBoundSpaceForProfile(const std::string &space_id,
                                   Profile *profile) {
    const std::string profile_key = profile->GetBaseName().AsUTF8Unsafe();
    base::test::TestFuture<Status> added;
    service_->AddSpaceForTesting(space_id, profile_key, "Test space", "",
                       /*theme_colors=*/{}, /*theme_grain=*/0.0,
                       /*theme_appearance=*/0,
                       /*theme_translucency=*/0.0, added.GetCallback());
    EXPECT_EQ(added.Get(), Status::kOk);

    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(space_id,
                                                                   profile);
    EXPECT_TRUE(registered);
    if (!registered) {
      return nullptr;
    }
    base::test::TestFuture<Status> bound;
    service_->BindHost(space_id, profile_key, registered->handle,
                       bound.GetCallback());
    EXPECT_EQ(bound.Get(), Status::kOk);
    return registered->browser.get();
  }

  Profile *CreateProfile(const std::u16string &name) {
    base::test::TestFuture<Profile *> created;
    ProfileManager::CreateMultiProfileAsync(
        name, profiles::GetPlaceholderAvatarIndex(),
        /*is_hidden=*/false, created.GetCallback());
    return created.Get();
  }

  static void AddTabWithId(Browser *host, const base::Uuid &tab_id) {
    std::unique_ptr<content::WebContents> contents =
        content::WebContents::Create(
            content::WebContents::CreateParams(host->GetProfile()));
    ASSERT_TRUE(TangentTabId::Restore(contents.get(), tab_id));
    host->tab_strip_model()->AppendWebContents(std::move(contents), true);
  }

  static const bookmarks::BookmarkNode *
  AddFolderWithId(TangentSavedTabBridge *bridge, Profile *profile,
                  const base::Uuid &space_id, const base::Uuid &folder_id,
                  const std::u16string &title) {
    const std::optional<base::Uuid> seed =
        bridge->CreateFolder(space_id, "Test space", u"Seed");
    EXPECT_TRUE(seed);
    if (!seed) {
      return nullptr;
    }
    bookmarks::BookmarkModel *model =
        BookmarkModelFactory::GetForBrowserContext(profile);
    const bookmarks::BookmarkNode *seed_node = model->GetNodeByUuid(
        *seed,
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
    EXPECT_NE(seed_node, nullptr);
    if (!seed_node) {
      return nullptr;
    }
    const bookmarks::BookmarkNode *folder = model->AddFolder(
        seed_node->parent(), seed_node->parent()->children().size(), title,
        /*meta_info=*/nullptr, /*creation_time=*/std::nullopt, folder_id);
    EXPECT_TRUE(bridge->DeleteFolderWithContents(space_id, *seed));
    return folder;
  }

  static const bookmarks::BookmarkNode *
  AddSavedRowWithId(TangentSavedTabBridge *bridge, Profile *profile,
                    const base::Uuid &space_id, const base::Uuid &saved_id,
                    const std::u16string &title, const GURL &url) {
    const std::optional<base::Uuid> seed =
        bridge->AddRow(space_id, "Test space", GURL("https://seed.example/"),
                       u"Seed", std::nullopt, base::Uuid::GenerateRandomV4());
    EXPECT_TRUE(seed);
    if (!seed) {
      return nullptr;
    }
    bookmarks::BookmarkModel *model =
        BookmarkModelFactory::GetForBrowserContext(profile);
    const bookmarks::BookmarkNode *seed_node = model->GetNodeByUuid(
        *seed,
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
    EXPECT_NE(seed_node, nullptr);
    if (!seed_node) {
      return nullptr;
    }
    bookmarks::BookmarkNode::MetaInfoMap meta_info;
    meta_info["tangent.tab_uuid"] =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    const bookmarks::BookmarkNode *row = model->AddURL(
        seed_node->parent(), seed_node->parent()->children().size(), title, url,
        &meta_info, std::nullopt, saved_id, /*added_by_user=*/false);
    EXPECT_TRUE(bridge->RemoveRow(space_id, *seed));
    return row;
  }

  static std::string AddTab(Browser *host, bool foreground,
                            const GURL &url = GURL(url::kAboutBlankURL)) {
    chrome::AddTabAt(host, url, -1, foreground);
    content::WebContents *contents = host->tab_strip_model()->GetWebContentsAt(
        host->tab_strip_model()->count() - 1);
    return TangentTabId::GetOrCreate(contents).AsLowercaseString();
  }

  workspace::TabTarget TabTarget(const std::string &tab_id) const {
    return workspace::TabTarget{workspace::ProfileKey(profile_key_),
                                workspace::TabId(tab_id)};
  }

  workspace::SavedTarget SavedTarget(const std::string &space_id,
                                     const std::string &saved_id) const {
    return workspace::SavedTarget{workspace::ProfileKey(profile_key_),
                                  workspace::SpaceId(space_id),
                                  workspace::SavedId(saved_id)};
  }

  base::DictValue TabTargetJson(const std::string &tab_id) const {
    base::DictValue target;
    target.Set("profile_key", profile_key_);
    target.Set("tab_id", tab_id);
    return target;
  }

  base::DictValue SavedTargetJson(const std::string &space_id,
                                  const std::string &saved_id) const {
    base::DictValue target;
    target.Set("profile_key", profile_key_);
    target.Set("space_id", space_id);
    target.Set("saved_id", saved_id);
    return target;
  }

  TangentBrowserView *AddViewport() {
    Browser *second_browser =
        BrowserForInterface(CreateBrowser(browser()->GetProfile()));
    BrowserView *second_browser_view =
        BrowserView::GetBrowserViewForBrowser(second_browser);
    auto *second_view =
        views::AsViewClass<TangentBrowserView>(second_browser_view);
    if (second_view->viewport_id().empty()) {
      second_view->InitializeWorkspaceViewportForTesting();
    }
    return second_view;
  }

  void SelectSpace(const std::string &space_id) {
    base::test::TestFuture<SelectionOutcome> selected;
    service_->SelectSpace(view_->viewport_id(), space_id,
                          selected.GetCallback());
    ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);
  }

  void SelectTab(const std::string &tab_id) {
    base::test::TestFuture<TabSelectionOutcome> selected;
    service_->SelectTab(view_->viewport_id(), TabTarget(tab_id),
                        selected.GetCallback());
    ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
  }

  void Refresh() {
    base::test::TestFuture<RefreshOutcome> refreshed;
    service_->RefreshPresentation(view_->viewport_id(),
                                  refreshed.GetCallback());
    ASSERT_EQ(refreshed.Get(), RefreshOutcome::kRefreshed);
  }

  const ViewportRecord *Record() const {
    return service_->state().FindViewport(ViewportId(view_->viewport_id()));
  }

  void ExpectAttachmentAgreement(Browser *expected_owner) {
    // Resolve clears owner_browser precisely when AttachmentAgrees rejects
    // the complete logical/native presentation.
    DisplayContext context = DisplayContextRegistry::GetInstance()->ForViewport(
        BrowserForInterface(browser()));
    ASSERT_EQ(context.owner_browser, expected_owner);
    EXPECT_TRUE(DisplayContextRegistry::GetInstance()->IsCommitted(context));
  }

  void ExpectSingle(const std::string &space_id, const std::string &tab_id,
                    Browser *owner) {
    const ViewportRecord *record = Record();
    ASSERT_NE(record, nullptr);
    ASSERT_EQ(record->committed_space_id, SpaceId(space_id));
    ASSERT_TRUE(record->displayed);
    const DisplayedTab *single = std::get_if<DisplayedTab>(&*record->displayed);
    ASSERT_NE(single, nullptr);
    EXPECT_EQ(single->tab_id, TabId(tab_id));
    ASSERT_NE(service_->state().DisplayingViewport(ProfileKey(profile_key_),
                                                   TabId(tab_id)),
              nullptr);
    EXPECT_EQ(service_->state()
                  .DisplayingViewport(ProfileKey(profile_key_), TabId(tab_id))
                  ->id,
              ViewportId(view_->viewport_id()));
    EXPECT_EQ(view_->transplant_controller()->pane_count(), 1u);
    ExpectAttachmentAgreement(owner);
  }

  const DisplayedSplit *ExpectSplit(const std::string &space_id,
                                    const std::string &first_tab_id,
                                    const std::string &second_tab_id,
                                    const std::string &active_tab_id,
                                    Browser *owner) {
    const ViewportRecord *record = Record();
    EXPECT_NE(record, nullptr);
    if (!record || !record->displayed) {
      return nullptr;
    }
    EXPECT_EQ(record->committed_space_id, SpaceId(space_id));
    const DisplayedSplit *split =
        std::get_if<DisplayedSplit>(&*record->displayed);
    EXPECT_NE(split, nullptr);
    if (!split) {
      return nullptr;
    }
    const std::set<TabId> panes = {split->panes[0].tab_id,
                                   split->panes[1].tab_id};
    EXPECT_EQ(panes,
              (std::set<TabId>{TabId(first_tab_id), TabId(second_tab_id)}));
    EXPECT_TRUE(split->active_pane == 0 || split->active_pane == 1);
    if (split->active_pane != 0 && split->active_pane != 1) {
      return nullptr;
    }
    EXPECT_EQ(split->panes[split->active_pane].tab_id, TabId(active_tab_id));
    for (const TabId &pane : panes) {
      const ViewportRecord *claimant =
          service_->state().DisplayingViewport(ProfileKey(profile_key_), pane);
      EXPECT_NE(claimant, nullptr);
      if (claimant) {
        EXPECT_EQ(claimant->id, ViewportId(view_->viewport_id()));
      }
    }
    EXPECT_EQ(view_->transplant_controller()->pane_count(), 2u);
    ExpectAttachmentAgreement(owner);
    return split;
  }

  void ExpectLanding(const std::string &space_id, Browser *owner) {
    const ViewportRecord *record = Record();
    ASSERT_NE(record, nullptr);
    EXPECT_EQ(record->committed_space_id, SpaceId(space_id));
    EXPECT_FALSE(record->displayed);
    EXPECT_EQ(view_->transplant_controller()->pane_count(), 0u);
    ExpectAttachmentAgreement(owner);
  }

  void ExpectSystemInvariants() {
    const TangentInvariantResult checked = TangentInvariants::Check();
    EXPECT_TRUE(checked.ok())
        << (checked.errors.empty() ? std::string() : checked.errors.front());
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
  raw_ptr<TangentWorkspaceService> service_ = nullptr;
  std::string profile_key_;
};

class TangentPeekNavigationBrowserTest
    : public TangentWorkspacePresentationTest {
protected:
  void SetUpOnMainThread() override;
};

}  // namespace tangent::presentation_test

#endif  // TANGENT_BROWSER_TEST_WORKSPACE_PRESENTATION_TEST_H_
