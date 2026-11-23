// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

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
#include "chrome/browser/app_controller_mac.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "chrome/browser/global_keyboard_shortcuts_mac.h"
#include "chrome/browser/extensions/api/tabs/tabs_api.h"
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
#include "chrome/browser/ui/views/frame/browser_view.h"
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
#include "content/public/browser/host_zoom_map.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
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
#include "tangent/browser/ui/views/tangent_peek_presentation.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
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

namespace tangent {
namespace {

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

std::string EventJson(base::DictValue event) {
  std::string json;
  CHECK(base::JSONWriter::Write(event, &json));
  return json;
}

std::string TypedEvent(std::string type) {
  base::DictValue event;
  event.Set("type", std::move(type));
  return EventJson(std::move(event));
}

std::string SiteMenuGlassEvent(bool visible) {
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

std::string DraftOpenedEvent(uint64_t generation) {
  base::DictValue event;
  event.Set("type", "space_draft_opened");
  event.Set("generation", static_cast<double>(generation));
  return EventJson(std::move(event));
}

std::optional<std::string> ReadOptionalFile(const base::FilePath &path) {
  if (!base::PathExists(path)) {
    return std::nullopt;
  }
  std::string contents;
  CHECK(base::ReadFileToString(path, &contents));
  return contents;
}

// The label or field, at any depth under `view`, that shows exactly `text`.
bool ViewSays(NSView *view, NSString *text) {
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
NSButton *ButtonTitled(NSView *view, NSString *title) {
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
NSTextField *EditableField(NSView *view) {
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

class SplitChangeRecorder : public TabStripModelObserver {
public:
  explicit SplitChangeRecorder(
      TabStripModel *model,
      base::RepeatingClosure on_split_change = base::RepeatingClosure())
      : model_(model), on_split_change_(std::move(on_split_change)) {
    model_->AddObserver(this);
  }

  ~SplitChangeRecorder() override { model_->RemoveObserver(this); }

  void OnSplitTabChanged(const SplitTabChange &change) override {
    changes_.push_back(change.type);
    if (on_split_change_) {
      on_split_change_.Run();
    }
  }

  void OnTabStripModelChanged(
      TabStripModel * /*tab_strip_model*/,
      const TabStripModelChange & /*change*/,
      const TabStripSelectionChange & /*selection*/) override {
    ++model_change_count_;
  }

  const std::vector<SplitTabChange::Type> &changes() const { return changes_; }
  size_t model_change_count() const { return model_change_count_; }

private:
  raw_ptr<TabStripModel> model_;
  base::RepeatingClosure on_split_change_;
  std::vector<SplitTabChange::Type> changes_;
  size_t model_change_count_ = 0;
};

class TangentWorkspacePresentationTest : public TangentBrowserTestBase {
protected:
  void SetUpOnMainThread() override {
    InProcessBrowserTest::SetUpOnMainThread();
    BrowserView *browser_view =
        BrowserView::GetBrowserViewForBrowser(browser());
    view_ = browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                         : nullptr;
    ASSERT_NE(view_, nullptr);
    view_->InitializeWorkspaceViewportForTesting();
    // The bridge is created BY the production init above — browser-test
    // windows take the AddedToWidget early-out, so asserting before init
    // always fails. A dylib-load failure still fails loudly right here.
    ASSERT_TRUE(view_->has_gpui_bridge())
        << "The GPUI dylib/bridge must load before workspace assertions";
    ASSERT_FALSE(view_->viewport_id().empty());
    ASSERT_NE(view_->transplant_controller(), nullptr);

    service_ = TangentWorkspaceService::GetInstance();
    profile_key_ = browser()->GetProfile()->GetBaseName().AsUTF8Unsafe();
    service_->EnsureCatalogInitialized(profile_key_);
    // No startup-settle wait: the deferred init's default-space selection is
    // unordered against this body AND may legitimately never commit (it
    // no-ops when it outruns catalog hydration). Every ordering is safe
    // under the coordinator's YIELDING startup entry — the default fills an
    // untouched viewport only and never stomps the body's explicit
    // selections.
  }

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
    ProfileManager::CreateMultiProfileAsync(name, /*icon_index=*/0,
                                            /*is_hidden=*/false,
                                            created.GetCallback());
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
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        [](const net::test_server::HttpRequest &request)
            -> std::unique_ptr<net::test_server::HttpResponse> {
          auto response =
              std::make_unique<net::test_server::BasicHttpResponse>();
          response->set_code(net::HTTP_OK);
          response->set_content_type("text/html");
          response->set_content(
              request.relative_url == "/anchor"
                  ? "<html><title>Anchor</title><a id='peek-link'>Peek</a>"
                    "</html>"
                  : "<html><title>Peek destination</title>"
                    "<p>only in the peek</p></html>");
          return response;
        }));
    ASSERT_TRUE(embedded_test_server()->Start());
  }
};

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ProductionCoordinatorKeepsStateClaimsAndAttachmentInAgreement) {
  const std::string first_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string empty_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *first_host = AddBoundSpace(first_space);
  Browser *empty_host = AddBoundSpace(empty_space);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(empty_host, nullptr);

  const std::string first_tab = AddTab(first_host, /*foreground=*/true);
  const std::string second_tab = AddTab(first_host, /*foreground=*/false);

  // Space commit plus an explicit coordinator tab selection: Single.
  SelectSpace(first_space);
  SelectTab(first_tab);
  ExpectSingle(first_space, first_tab, first_host);

  // Create the host-model split through the production UI command. The
  // hidden-host observer schedules the real coordinator refresh, which must
  // claim and attach both panes.
  view_->HandleSplitCreateForTesting(TabTarget(second_tab));
  base::RunLoop().RunUntilIdle();
  ASSERT_NE(
      ExpectSplit(first_space, first_tab, second_tab, first_tab, first_host),
      nullptr);
  content::WebContents *first_contents = TangentTabId::FindInModel(
      first_host->tab_strip_model(), base::Uuid::ParseLowercase(first_tab));
  content::WebContents *second_contents = TangentTabId::FindInModel(
      first_host->tab_strip_model(), base::Uuid::ParseLowercase(second_tab));
  ASSERT_NE(first_contents, nullptr);
  ASSERT_NE(second_contents, nullptr);
  EXPECT_EQ(DisplayContextRegistry::GetInstance()
                ->ForContents(first_contents)
                .viewport_browser,
            browser());
  EXPECT_EQ(DisplayContextRegistry::GetInstance()
                ->ForContents(second_contents)
                .viewport_browser,
            browser());

  // Leave logical Split untouched but collapse the native effect to its active
  // Single. The missing second pane must make complete AttachmentAgrees fail
  // closed; refreshing restores the full Split.
  content::WebContents *active =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(active, nullptr);
  ASSERT_TRUE(
      view_->transplant_controller()->ReplaceAttached(active, first_host));
  ASSERT_EQ(view_->transplant_controller()->pane_count(), 1u);
  DisplayContext disagreed = DisplayContextRegistry::GetInstance()->ForViewport(
      BrowserForInterface(browser()));
  EXPECT_EQ(disagreed.owner_browser, nullptr);
  EXPECT_FALSE(DisplayContextRegistry::GetInstance()->IsCommitted(disagreed));
  Refresh();
  ASSERT_NE(
      ExpectSplit(first_space, first_tab, second_tab, first_tab, first_host),
      nullptr);

  // Selecting the other pane keeps the whole split and changes only its
  // active pane in logical and native presentation.
  SelectTab(second_tab);
  ASSERT_NE(
      ExpectSplit(first_space, first_tab, second_tab, second_tab, first_host),
      nullptr);

  // Dissolve through the production command/observer path: Single and only
  // the selected pane remains claimed.
  view_->HandleSplitCloseForTesting(TabTarget(second_tab));
  base::RunLoop().RunUntilIdle();
  ExpectSingle(first_space, second_tab, first_host);
  EXPECT_EQ(service_->state().DisplayingViewport(ProfileKey(profile_key_),
                                                 TabId(first_tab)),
            nullptr);

  // Cross-space selection to an empty permanent host proves Landing agrees
  // only with zero native panes and releases every old-space claim.
  SelectSpace(empty_space);
  ExpectLanding(empty_space, empty_host);
  EXPECT_EQ(service_->state().DisplayingViewport(ProfileKey(profile_key_),
                                                 TabId(first_tab)),
            nullptr);
  EXPECT_EQ(service_->state().DisplayingViewport(ProfileKey(profile_key_),
                                                 TabId(second_tab)),
            nullptr);

  // Returning uses per-(viewport, space) memory and restores the prior
  // Single through the same production transaction.
  SelectSpace(first_space);
  ExpectSingle(first_space, second_tab, first_host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FavoriteContextCommandsResolveOwningHostFromNonDisplayingViewport) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  const GURL favorite_url("https://favorite-context.example/");
  const std::string favorite_tab =
      AddTab(space_host, /*foreground=*/true, favorite_url);
  const std::string other_tab = AddTab(space_host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(favorite_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid favorite_uuid = base::Uuid::ParseLowercase(favorite_tab);
  const base::Uuid saved_id =
      bridge
          ->AddRow(space_uuid, "Test space", favorite_url,
                   u"Favorite context target", std::nullopt, favorite_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        favorite_tab,
                        /*favorite=*/true, favorited.GetCallback());
  (void)favorited.Get();

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());

  // Transfer the favorite's display claim to a second viewport, then leave
  // this first viewport showing the ordinary space-host tab. The context
  // commands below are deliberately raised from the NON-displaying viewport.
  TangentBrowserView *displaying_view = AddViewport();
  base::test::TestFuture<SelectionOutcome> second_space_selected;
  service_->SelectSpace(displaying_view->viewport_id(), space_id,
                        second_space_selected.GetCallback());
  (void)second_space_selected.Get();
  base::test::TestFuture<TabSelectionOutcome> favorite_selected;
  service_->SelectTab(displaying_view->viewport_id(), TabTarget(favorite_tab),
                      favorite_selected.GetCallback());
  (void)favorite_selected.Get();
  SelectTab(other_tab);
  EXPECT_EQ(service_->DisplayingViewportId(profile_key_, favorite_tab),
            displaying_view->viewport_id());

  base::DictValue renamed;
  renamed.Set("type", "tab_renamed");
  renamed.Set("target", TabTargetJson(favorite_tab));
  renamed.Set("name", "Renamed favorite");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));
  EXPECT_EQ(view_->CustomTabTitleForTesting(TabTarget(favorite_tab)),
            u"Renamed favorite");

  {
    ui::ScopedClipboardWriter writer(ui::ClipboardBuffer::kCopyPaste);
    writer.WriteText(u"context-copy-sentinel");
  }
  view_->CopyTabContextLinkForTesting(TabTarget(favorite_tab));
  const std::u16string copied = ui::clipboard_test_util::ReadText(
      ui::Clipboard::GetForCurrentThread(), ui::ClipboardBuffer::kCopyPaste,
      /*data_dst=*/nullptr);

  view_->CloseTabContextTargetForTesting(TabTarget(favorite_tab));
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(copied, u"https://favorite-context.example/");
  EXPECT_EQ(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      favorite_uuid),
            nullptr);
  const std::optional<TangentSavedTabBridge::Row> row_after_close =
      bridge->RowForSavedId(space_uuid, saved_id);
  EXPECT_TRUE(row_after_close && row_after_close->is_favorite);
}

// The macOS app menus (History › Recently Closed) act for the profile whose
// space the main window shows. They never follow the viewport shell's own
// profile.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       AppMenusFollowTheDisplayedSpacesProfile) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(primary_space_id), nullptr);
  Profile *secondary_profile = CreateProfile(u"App Menu Profile");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpaceForProfile(secondary_space_id, secondary_profile),
            nullptr);

  SelectSpace(primary_space_id);
  EXPECT_EQ(AppMenuProfileForWindow(browser()), browser()->GetProfile());
  SelectSpace(secondary_space_id);
  EXPECT_EQ(AppMenuProfileForWindow(browser()), secondary_profile);
}

// Cmd+W on a Tangent viewport is Close Tab although the viewport's own strip
// holds no tabs. AppController -windowHasBrowserTabs: asks this first, by
// native window; no window resolves to no viewport.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       CloseTabAcceleratorFollowsTheViewportWindow) {
  EXPECT_TRUE(
      ShouldUseCloseTabAccelerator(browser()->GetWindow()->GetNativeWindow()));
  EXPECT_FALSE(ShouldUseCloseTabAccelerator(gfx::NativeWindow()));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeferredTabRenameNeverFollowsTheViewportAcrossProfiles) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *primary_host = AddBoundSpace(primary_space_id);
  ASSERT_NE(primary_host, nullptr);
  Profile *secondary_profile = CreateProfile(u"Deferred Tab Collision");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_profile_key =
      secondary_profile->GetBaseName().AsUTF8Unsafe();
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *secondary_host =
      AddBoundSpaceForProfile(secondary_space_id, secondary_profile);
  ASSERT_NE(secondary_host, nullptr);

  // Equal UUIDs are valid across profiles. Put one in each live authority so
  // an ambient-profile lookup would mutate the wrong object after the switch.
  const base::Uuid shared_tab_id = base::Uuid::GenerateRandomV4();
  AddTabWithId(primary_host, shared_tab_id);
  AddTabWithId(secondary_host, shared_tab_id);
  const std::string tab_id = shared_tab_id.AsLowercaseString();
  const workspace::TabTarget primary_tab{workspace::ProfileKey(profile_key_),
                                         workspace::TabId(tab_id)};
  const workspace::TabTarget secondary_tab{
      workspace::ProfileKey(secondary_profile_key), workspace::TabId(tab_id)};

  // The commit names A's tab exactly. Moving the viewport to B must not
  // reconstruct it from B's equal UUID.
  SelectSpace(primary_space_id);
  SelectSpace(secondary_space_id);
  base::DictValue tab_renamed;
  tab_renamed.Set("type", "tab_renamed");
  tab_renamed.Set("target", TabTargetJson(tab_id));
  tab_renamed.Set("name", "Primary retained title");
  view_->OnGpuiEvent(EventJson(std::move(tab_renamed)));
  EXPECT_EQ(view_->CustomTabTitleForTesting(primary_tab),
            u"Primary retained title");
  EXPECT_TRUE(view_->CustomTabTitleForTesting(secondary_tab).empty());
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SavedTabRenameCommitsExactBookmarkRow) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const std::optional<base::Uuid> untouched_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://rename-untouched.example/"),
      u"Untouched row", std::nullopt, base::Uuid::GenerateRandomV4());
  const std::optional<base::Uuid> renamed_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://rename-exact.example/"),
      u"Original row", std::nullopt, base::Uuid::GenerateRandomV4());
  ASSERT_TRUE(untouched_id);
  ASSERT_TRUE(renamed_id);

  SelectSpace(space_id);
  const workspace::SavedTarget target =
      SavedTarget(space_id, renamed_id->AsLowercaseString());
  view_->BeginSavedRenameForTesting(target);
  bool saw_renamed_projection = false;
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](const std::string &expected_profile, bool *saw,
         const std::vector<GpuiSavedTabInfo> &rows) {
        *saw |= std::ranges::any_of(rows, [&](const auto &row) {
          return row.profile_key == expected_profile &&
                 row.url == "https://rename-exact.example/" &&
                 row.title == "Exact renamed row";
        });
      },
      profile_key_, &saw_renamed_projection));
  base::DictValue renamed;
  renamed.Set("type", "saved_tab_renamed");
  renamed.Set("target",
              SavedTargetJson(space_id, renamed_id->AsLowercaseString()));
  renamed.Set("name", "Exact renamed row");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));
  base::RunLoop().RunUntilIdle();
  SetSavedTabsPushCallbackForTesting({});

  const auto exact = bridge->RowForSavedId(space_uuid, *renamed_id);
  const auto untouched = bridge->RowForSavedId(space_uuid, *untouched_id);
  ASSERT_TRUE(exact);
  ASSERT_TRUE(untouched);
  EXPECT_EQ(exact->title, u"Exact renamed row");
  EXPECT_EQ(untouched->title, u"Untouched row");
  EXPECT_TRUE(saw_renamed_projection)
      << "the BookmarkModel rename must refresh the coalesced saved payload";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SavedTabRenameAfterCrossProfileSwitchMutatesNeitherEqualUuid) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(primary_space_id), nullptr);
  Profile *secondary_profile = CreateProfile(u"Saved Rename Collision");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpaceForProfile(secondary_space_id, secondary_profile),
            nullptr);

  TangentSavedTabBridge *primary_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  TangentSavedTabBridge *secondary_bridge =
      TangentSavedTabBridge::GetForProfile(secondary_profile);
  ASSERT_NE(primary_bridge, nullptr);
  ASSERT_NE(secondary_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return primary_bridge->ready() && secondary_bridge->ready(); }));
  const base::Uuid primary_space = base::Uuid::ParseLowercase(primary_space_id);
  const base::Uuid secondary_space =
      base::Uuid::ParseLowercase(secondary_space_id);
  const base::Uuid shared_saved_id = base::Uuid::GenerateRandomV4();
  ASSERT_NE(AddSavedRowWithId(primary_bridge, browser()->GetProfile(),
                              primary_space, shared_saved_id,
                              u"Primary original row",
                              GURL("https://primary-rename.example/")),
            nullptr);
  ASSERT_NE(AddSavedRowWithId(secondary_bridge, secondary_profile,
                              secondary_space, shared_saved_id,
                              u"Secondary original row",
                              GURL("https://secondary-rename.example/")),
            nullptr);

  SelectSpace(primary_space_id);
  const workspace::SavedTarget captured =
      SavedTarget(primary_space_id, shared_saved_id.AsLowercaseString());
  view_->BeginSavedRenameForTesting(captured);
  SelectSpace(secondary_space_id);

  base::DictValue renamed;
  renamed.Set("type", "saved_tab_renamed");
  renamed.Set("target", SavedTargetJson(primary_space_id,
                                        shared_saved_id.AsLowercaseString()));
  renamed.Set("name", "Must mutate neither row");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));

  const auto primary =
      primary_bridge->RowForSavedId(primary_space, shared_saved_id);
  const auto secondary =
      secondary_bridge->RowForSavedId(secondary_space, shared_saved_id);
  ASSERT_TRUE(primary);
  ASSERT_TRUE(secondary);
  EXPECT_EQ(primary->title, u"Primary original row");
  EXPECT_EQ(secondary->title, u"Secondary original row")
      << "a rejected saved rename must not write the equal-UUID row in the "
         "displayed profile";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SavedTabRenameDeletedTargetFailsHarmlessly) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const std::optional<base::Uuid> deleted_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://deleted-rename.example/"),
      u"Deleted row", std::nullopt, base::Uuid::GenerateRandomV4());
  const std::optional<base::Uuid> survivor_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://survivor-rename.example/"),
      u"Survivor row", std::nullopt, base::Uuid::GenerateRandomV4());
  ASSERT_TRUE(deleted_id);
  ASSERT_TRUE(survivor_id);

  SelectSpace(space_id);
  view_->BeginSavedRenameForTesting(
      SavedTarget(space_id, deleted_id->AsLowercaseString()));
  ASSERT_TRUE(bridge->RemoveRow(space_uuid, *deleted_id));
  base::DictValue renamed;
  renamed.Set("type", "saved_tab_renamed");
  renamed.Set("target",
              SavedTargetJson(space_id, deleted_id->AsLowercaseString()));
  renamed.Set("name", "Deleted target");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));

  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, *deleted_id));
  const auto survivor = bridge->RowForSavedId(space_uuid, *survivor_id);
  ASSERT_TRUE(survivor);
  EXPECT_EQ(survivor->title, u"Survivor row");
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    DeferredFolderRenameRejectsReboundSpaceWithoutMutatingEitherProfile) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  Profile *secondary_profile = CreateProfile(u"Deferred Folder Rebind");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_profile_key =
      secondary_profile->GetBaseName().AsUTF8Unsafe();

  TangentSavedTabBridge *primary_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  TangentSavedTabBridge *secondary_bridge =
      TangentSavedTabBridge::GetForProfile(secondary_profile);
  ASSERT_NE(primary_bridge, nullptr);
  ASSERT_NE(secondary_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return primary_bridge->ready() && secondary_bridge->ready(); }));
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  // The rebind moves the space's folder into the secondary profile under the
  // same node ids, so the captured folder id resolves there after the rebind.
  // The captured target still names the primary profile.
  const std::optional<base::Uuid> folder_id = primary_bridge->CreateFolder(
      space_uuid, "Primary", u"Primary original folder");
  ASSERT_TRUE(folder_id);
  const workspace::SavedTarget captured{
      workspace::ProfileKey(profile_key_), workspace::SpaceId(space_id),
      workspace::SavedId(folder_id->AsLowercaseString())};

  SelectSpace(space_id);
  view_->BeginSavedRenameForTesting(captured);
  base::test::TestFuture<RebindSpaceProfileResult> rebound;
  service_->RebindSpaceProfile(space_id, secondary_profile_key,
                               rebound.GetCallback());
  ASSERT_EQ(rebound.Get().outcome, RebindOutcome::kCommitted);

  base::DictValue renamed;
  renamed.Set("type", "saved_folder_renamed");
  renamed.Set("target",
              SavedTargetJson(space_id, folder_id->AsLowercaseString()));
  renamed.Set("name", "Must mutate neither folder");
  view_->OnGpuiEvent(EventJson(std::move(renamed)));

  EXPECT_FALSE(primary_bridge->GetFolderInfo(space_uuid, *folder_id))
      << "the folder moved with its space";
  const auto moved = secondary_bridge->GetFolderInfo(space_uuid, *folder_id);
  ASSERT_TRUE(moved);
  EXPECT_EQ(moved->title, u"Primary original folder")
      << "a rename captured against the old profile must not follow the "
         "folder into the new one";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    DeferredFolderIconRejectsDeletedOrMovedTargetWithoutMutatingEither) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(primary_space_id), nullptr);
  Profile *secondary_profile = CreateProfile(u"Deferred Icon Collision");
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpaceForProfile(secondary_space_id, secondary_profile),
            nullptr);

  TangentSavedTabBridge *primary_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  TangentSavedTabBridge *secondary_bridge =
      TangentSavedTabBridge::GetForProfile(secondary_profile);
  ASSERT_NE(primary_bridge, nullptr);
  ASSERT_NE(secondary_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return primary_bridge->ready() && secondary_bridge->ready(); }));
  const base::Uuid primary_space = base::Uuid::ParseLowercase(primary_space_id);
  const base::Uuid secondary_space =
      base::Uuid::ParseLowercase(secondary_space_id);
  const std::optional<base::Uuid> folder_id =
      primary_bridge->CreateFolder(primary_space, "Primary", u"Picker target");
  ASSERT_TRUE(folder_id);
  ASSERT_NE(AddFolderWithId(secondary_bridge, secondary_profile,
                            secondary_space, *folder_id,
                            u"Accidental equal UUID"),
            nullptr);
  const workspace::SavedTarget captured{
      workspace::ProfileKey(profile_key_), workspace::SpaceId(primary_space_id),
      workspace::SavedId(folder_id->AsLowercaseString())};

  SelectSpace(primary_space_id);
  view_->BeginSavedFolderIconPickerForTesting(captured);
  ASSERT_TRUE(
      primary_bridge->DeleteFolderPromotingChildren(primary_space, *folder_id));
  SelectSpace(secondary_space_id);
  base::DictValue icon_changed;
  icon_changed.Set("type", "saved_folder_icon_changed");
  icon_changed.Set("target", SavedTargetJson(primary_space_id,
                                             folder_id->AsLowercaseString()));
  icon_changed.Set("value", "phosphor:folder-open");
  view_->OnGpuiEvent(EventJson(std::move(icon_changed)));

  EXPECT_FALSE(primary_bridge->GetFolderInfo(primary_space, *folder_id));
  const auto accidental =
      secondary_bridge->GetFolderInfo(secondary_space, *folder_id);
  ASSERT_TRUE(accidental);
  EXPECT_TRUE(accidental->icon.empty())
      << "a rejected stale picker target must not mutate the equal UUID";

  // Strongest partial resolver left after the deleted/equal-UUID case:
  // profile + UUID is correct, but the captured space parent is ignored.
  // Move a second picker target to another space in the SAME BookmarkModel;
  // the old command must not follow it there.
  const std::optional<base::Uuid> moved_folder_id =
      primary_bridge->CreateFolder(primary_space, "Primary", u"Moved target");
  ASSERT_TRUE(moved_folder_id);
  bookmarks::BookmarkModel *primary_model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(primary_model, nullptr);
  const bookmarks::BookmarkNode *moved_folder = primary_model->GetNodeByUuid(
      *moved_folder_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(moved_folder, nullptr);
  const workspace::SavedTarget moved_capture{
      workspace::ProfileKey(profile_key_), workspace::SpaceId(primary_space_id),
      workspace::SavedId(moved_folder_id->AsLowercaseString())};
  view_->BeginSavedFolderIconPickerForTesting(moved_capture);
  primary_model->Move(moved_folder, primary_model->bookmark_bar_node(),
                      primary_model->bookmark_bar_node()->children().size());
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(moved_folder->parent(), primary_model->bookmark_bar_node());

  base::DictValue moved_icon_changed;
  moved_icon_changed.Set("type", "saved_folder_icon_changed");
  moved_icon_changed.Set(
      "target",
      SavedTargetJson(primary_space_id, moved_folder_id->AsLowercaseString()));
  moved_icon_changed.Set("value", "phosphor:folder-notch");
  view_->OnGpuiEvent(EventJson(std::move(moved_icon_changed)));

  EXPECT_FALSE(primary_bridge->GetFolderInfo(primary_space, *moved_folder_id));
  std::string moved_icon;
  EXPECT_FALSE(moved_folder->GetMetaInfo("tangent.icon", &moved_icon))
      << "a rejected stale picker target must not follow a same-profile UUID "
         "outside its captured space";
  ExpectSystemInvariants();
}

// "Delete folder and N items…" asks first, in Tangent's own alert: a native
// sheet in GPUI's words, never a Views dialog. Only its Delete deletes.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeletingAFolderWithContentsAsksInTangentsAlert) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  const base::Uuid space = base::Uuid::ParseLowercase(space_id);
  const std::optional<base::Uuid> folder_id =
      bridge->CreateFolder(space, "Test space", u"Recipes");
  ASSERT_TRUE(folder_id);
  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *folder = model->GetNodeByUuid(
      *folder_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(folder, nullptr);
  model->AddURL(folder, 0, u"Soup", GURL("https://soup.example/"));
  model->AddURL(folder, 1, u"Bread", GURL("https://bread.example/"));
  SelectSpace(space_id);
  const workspace::SavedTarget target{
      workspace::ProfileKey(profile_key_), workspace::SpaceId(space_id),
      workspace::SavedId(folder_id->AsLowercaseString())};

  NSWindow *window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const auto alert_sheet = [&]() -> NSWindow * {
    NSWindow *sheet = window.attachedSheet;
    return sheet && ViewSays(sheet.contentView,
                             @"Delete “Recipes” and the 2 items inside it?")
               ? sheet
               : nil;
  };
  const auto press = [&](NSString *title) {
    NSButton *button = ButtonTitled(alert_sheet().contentView, title);
    ASSERT_NE(button, nil) << base::SysNSStringToUTF8(title);
    [button performClick:nil];
  };

  view_->DeleteSavedFolderWithContentsForTesting(target);
  ASSERT_TRUE(base::test::RunUntil([&] { return alert_sheet() != nil; }))
      << "the menu choice never reached the window as Tangent's alert";
  EXPECT_EQ(
      views::Widget::GetWidgetForNativeWindow(gfx::NativeWindow(alert_sheet())),
      nullptr)
      << "the confirmation is a Views dialog, not a native one";
  press(@"Cancel");
  ASSERT_TRUE(base::test::RunUntil([&] { return !window.attachedSheet; }));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(bridge->GetFolderInfo(space, *folder_id))
      << "Cancel deleted the folder";

  view_->DeleteSavedFolderWithContentsForTesting(target);
  ASSERT_TRUE(base::test::RunUntil([&] { return alert_sheet() != nil; }));
  press(@"Delete");
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !bridge->GetFolderInfo(space, *folder_id); }))
      << "Delete did not delete the folder";
  EXPECT_FALSE(window.attachedSheet);
  ExpectSystemInvariants();
}

// A page's alert(), confirm() and prompt() are native sheets on the window that
// shows its tab, in Chromium's words, and each button tells the page what the
// user chose. The sheet taking key from the window does not switch the user
// away from the tab.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       JavaScriptDialogsAreNativeSheetsThatAnswerThePage) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  AddTab(host, /*foreground=*/true, GURL("data:text/html,<p>page</p>"));
  content::WebContents *contents =
      host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  SelectSpace(space_id);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return GetLastActiveBrowserWindowInterfaceWithAnyProfile() == browser();
  })) << "the viewport showing the tab must be the last active browser";

  NSWindow *window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const auto sheet_saying = [&](NSString *text) -> NSWindow * {
    NSWindow *sheet = window.attachedSheet;
    return sheet && ViewSays(sheet.contentView, text) ? sheet : nil;
  };
  const auto ask = [&](const std::string &script, NSString *text) {
    content::ExecuteScriptAsync(contents, script);
    ASSERT_TRUE(base::test::RunUntil([&] { return sheet_saying(text); }))
        << "the page's dialog never reached the window as a sheet";
    EXPECT_EQ(views::Widget::GetWidgetForNativeWindow(
                  gfx::NativeWindow(sheet_saying(text))),
              nullptr)
        << "the dialog is a Views dialog, not a native one";
  };
  const auto answer = [&](NSString *text, NSString *button_title,
                          const std::u16string &title) {
    content::TitleWatcher watcher(contents, title);
    NSButton *button = ButtonTitled(sheet_saying(text).contentView,
                                    button_title);
    ASSERT_NE(button, nil) << base::SysNSStringToUTF8(button_title);
    [button performClick:nil];
    EXPECT_EQ(watcher.WaitAndGetTitle(), title);
    ASSERT_TRUE(base::test::RunUntil([&] { return !window.attachedSheet; }));
  };

  ask("document.title = String(confirm('Sure?'))", @"Sure?");
  // The sheet holds key; Chromium hears the window go inactive and asks
  // whether the tab is still foremost. It is: the dialog stays.
  [sheet_saying(@"Sure?") makeKeyWindow];
  javascript_dialogs::TabModalDialogManager::FromWebContents(contents)
      ->BrowserActiveStateChanged();
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(sheet_saying(@"Sure?"))
      << "the sheet taking key cancelled the confirm";
  answer(@"Sure?", @"Cancel", u"false");

  ask("document.title = String(confirm('Really?'))", @"Really?");
  answer(@"Really?", @"OK", u"true");

  ask("document.title = 'got ' + prompt('Name?', 'Ada')", @"Name?");
  NSTextField *field = EditableField(sheet_saying(@"Name?").contentView);
  ASSERT_NE(field, nil) << "a prompt has a field";
  EXPECT_NSEQ(field.stringValue, @"Ada");
  field.stringValue = @"Love\"lace";
  answer(@"Name?", @"OK", u"got Love\"lace");

  ask("document.title = 'got ' + prompt('Again?')", @"Again?");
  answer(@"Again?", @"Cancel", u"got null");

  ask("alert('Hello'); document.title = 'read'", @"Hello");
  EXPECT_EQ(ButtonTitled(sheet_saying(@"Hello").contentView, @"Cancel"), nil)
      << "an alert has nothing to cancel";
  EXPECT_EQ(EditableField(sheet_saying(@"Hello").contentView), nil);
  answer(@"Hello", @"OK", u"read");
  ExpectSystemInvariants();
}

// Closing a tab whose page shows an alert() takes the dialog and its sheet with
// it. The dialog closes as the tab is deleted, before its contents go, as the
// stock dialog's window does: TabModalDialogManager logs the dismissal against
// contents that must still be there. A hidden tab's confirm is closed earlier
// (HandleTabSwitchAway), but an alert is only answered there and stays, so
// closing its tab must not reach that log through destroyed contents (DevTools'
// Target.closeTarget takes this path).
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ClosingATabEndsItsJavaScriptDialogSheet) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  AddTab(host, /*foreground=*/true, GURL("data:text/html,<p>page</p>"));
  content::WebContents *contents =
      host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  SelectSpace(space_id);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return GetLastActiveBrowserWindowInterfaceWithAnyProfile() == browser();
  }));
  NSWindow *window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  content::ExecuteScriptAsync(contents, "alert('Leaving?')");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return window.attachedSheet &&
           ViewSays(window.attachedSheet.contentView, @"Leaving?");
  })) << "the page's dialog never reached the window as a sheet";

  content::WebContentsDestroyedWatcher destroyed(contents);
  contents->ClosePage();
  destroyed.Wait();
  ASSERT_TRUE(base::test::RunUntil([&] { return !window.attachedSheet; }))
      << "the closed tab's dialog left its sheet behind";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SplitCreateRejectsPaneClaimedBySecondViewport) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(first_tab);
  ExpectSingle(space_id, first_tab, host);

  Browser *second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(second_browser, nullptr);
  BrowserView *second_browser_view =
      BrowserView::GetBrowserViewForBrowser(second_browser);
  auto *second_view =
      second_browser_view
          ? views::AsViewClass<TangentBrowserView>(second_browser_view)
          : nullptr;
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  ASSERT_FALSE(second_view->viewport_id().empty());

  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), space_id,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  const ViewportRecord *second_record =
      service_->state().FindViewport(ViewportId(second_view->viewport_id()));
  ASSERT_NE(second_record, nullptr);
  ASSERT_TRUE(second_record->displayed);
  const DisplayedTab *second_single =
      std::get_if<DisplayedTab>(&*second_record->displayed);
  ASSERT_NE(second_single, nullptr);
  ASSERT_EQ(second_single->tab_id, TabId(second_tab));

  base::test::TestFuture<TabSelectionOutcome> split_result;
  service_->CreateSplit(view_->viewport_id(), TabTarget(second_tab),
                        split_result.GetCallback());
  EXPECT_EQ(split_result.Get(), TabSelectionOutcome::kClaimedByOtherViewport);
  const int first_index = host->tab_strip_model()->GetIndexOfWebContents(
      service_->DisplayedContents(view_->viewport_id()));
  ASSERT_NE(first_index, TabStripModel::kNoTab);
  EXPECT_FALSE(
      host->tab_strip_model()->GetSplitForTab(first_index).has_value());
  ExpectSingle(space_id, first_tab, host);
  EXPECT_EQ(service_->state()
                .DisplayingViewport(ProfileKey(profile_key_), TabId(second_tab))
                ->id,
            ViewportId(second_view->viewport_id()));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FailedSplitCreateLeavesProductionSelectionAndOrderUntouched) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  AddTab(host, /*foreground=*/false);
  const std::string proposed_split_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(displayed_tab);
  ExpectSingle(space_id, displayed_tab, host);

  TabStripModel *model = host->tab_strip_model();
  ASSERT_EQ(model->count(), 3);
  const std::vector<raw_ptr<content::WebContents>> order_receipt = {
      model->GetWebContentsAt(0), model->GetWebContentsAt(1),
      model->GetWebContentsAt(2)};
  ui::ListSelectionModel multi_selection;
  multi_selection.AddIndexToSelection(0);
  multi_selection.AddIndexToSelection(2);
  multi_selection.set_active(0u);
  multi_selection.set_anchor(2u);
  model->SetSelectionFromModel(multi_selection);
  const ui::ListSelectionModel selection_receipt =
      model->selection_model().GetListSelectionModel();
  ASSERT_EQ(selection_receipt, multi_selection);
  ASSERT_TRUE(selection_receipt.IsSelected(2));
  ASSERT_EQ(selection_receipt.active(), 0u);
  ASSERT_EQ(selection_receipt.anchor(), 2u);

  // The fallible native attach now precedes AddToNewSplit. Its injected
  // failure must leave every authoritative model fact untouched; there is no
  // split mutation or inverse command to reconstruct this receipt.
  service_->FailNextReplaceForTesting();
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(proposed_split_tab),
                        created.GetCallback());
  EXPECT_EQ(created.Get(), TabSelectionOutcome::kPresentationFailed);
  base::RunLoop().RunUntilIdle();

  const ui::ListSelectionModel &restored =
      model->selection_model().GetListSelectionModel();
  EXPECT_EQ(restored, selection_receipt)
      << "before: " << selection_receipt.ToString()
      << " after: " << restored.ToString();
  ASSERT_EQ(static_cast<size_t>(model->count()), order_receipt.size());
  for (int index = 0; index < model->count(); ++index) {
    EXPECT_FALSE(model->GetSplitForTab(index).has_value());
    EXPECT_EQ(model->GetWebContentsAt(index), order_receipt[index].get());
  }
  ExpectSingle(space_id, displayed_tab, host);
  ExpectSystemInvariants();
}

// A replace commits on what AppKit shows, not on the attach call's `true`. When
// the read-back does not show the requested tab, the previous presentation is
// restored and nothing commits.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SelectionTheIslandDoesNotShowCommitsNothing) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string shown_tab = AddTab(host, /*foreground=*/true);
  const std::string requested_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(shown_tab);
  ExpectSingle(space_id, shown_tab, host);

  view_->transplant_controller()->FailNextAttachmentReadBackForTesting();
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(view_->viewport_id(), TabTarget(requested_tab),
                      selected.GetCallback());
  EXPECT_EQ(selected.Get(), TabSelectionOutcome::kPresentationFailed);

  ExpectSingle(space_id, shown_tab, host);
  EXPECT_EQ(view_->transplant_controller()->pane_contents(0),
            service_->DisplayedContents(view_->viewport_id()));
  EXPECT_TRUE(view_->transplant_controller()->pane_is_attached(0));
  ExpectSystemInvariants();
}

// The tab GPUI opens (Manage Extensions, Cmd+T with a URL) is the tab the
// viewport shows: the model's displayed tab and the attached native content
// both move to it.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       AManageExtensionsTabIsTheTabTheViewportShows) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string shown_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(shown_tab);
  ExpectSingle(space_id, shown_tab, host);
  const int tabs_before = host->tab_strip_model()->count();

  view_->OnGpuiEvent(TypedEvent("extensions_manage"));

  ASSERT_EQ(host->tab_strip_model()->count(), tabs_before + 1);
  content::WebContents *opened = host->tab_strip_model()->GetWebContentsAt(
      host->tab_strip_model()->count() - 1);
  const base::Uuid *opened_id = TangentTabId::Get(opened);
  ASSERT_NE(opened_id, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == opened &&
           view_->transplant_controller()->pane_count() == 1u &&
           view_->transplant_controller()->pane_contents(0) == opened;
  })) << "the opened tab never became the shown tab";
  ExpectSingle(space_id, opened_id->AsLowercaseString(), host);
  EXPECT_TRUE(view_->transplant_controller()->pane_is_attached(0));
  ExpectSystemInvariants();
}

// A glass overlay open across a tab switch samples the page the viewport now
// shows. The capture follows the workspace's displayed contents, not the
// shell's tab strip (which holds no tabs in the host model), and the overlay's
// close ends it.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GlassOverlayCaptureFollowsTheDisplayedTab) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string shown_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(shown_tab);
  ExpectSingle(space_id, shown_tab, host);
  content::WebContents *shown =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(shown, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] {
    content::RenderWidgetHostView *page = shown->GetRenderWidgetHostView();
    return page && !page->GetViewBounds().IsEmpty();
  })) << "the shown page was never laid out";

  view_->OnGpuiEvent(SiteMenuGlassEvent(/*visible=*/true));
  ASSERT_TRUE(shown->IsBeingVisiblyCaptured())
      << "the open glass never captured the shown page";

  view_->OnGpuiEvent(TypedEvent("extensions_manage"));
  content::WebContents *opened = host->tab_strip_model()->GetWebContentsAt(
      host->tab_strip_model()->count() - 1);
  ASSERT_NE(opened, shown);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == opened &&
           view_->transplant_controller()->pane_count() == 1u &&
           view_->transplant_controller()->pane_contents(0) == opened;
  })) << "the opened tab never became the shown tab";
  EXPECT_FALSE(shown->IsBeingVisiblyCaptured())
      << "the overlay still streams the page the viewport stopped showing";
  // The opened page may attach before its first layout; post-layout starts
  // its capture.
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return opened->IsBeingVisiblyCaptured(); }))
      << "the overlay never sampled the page the viewport shows";

  view_->OnGpuiEvent(SiteMenuGlassEvent(/*visible=*/false));
  EXPECT_FALSE(opened->IsBeingVisiblyCaptured());
  EXPECT_FALSE(shown->IsBeingVisiblyCaptured());
  ExpectSystemInvariants();
}

// The extension tile's "Manage extension" runs chrome::ShowExtensions on the
// hidden space host while the site menu stays open, and its singleton tab
// activates in the host model. The host-model reconcile moves what the focused
// viewport shows, and the capture must move with it. Any Chromium command that
// activates a host tab takes this path; the test activates one directly.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GlassOverlayCaptureFollowsAHostCommandSwitch) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string shown_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(shown_tab);
  ExpectSingle(space_id, shown_tab, host);
  content::WebContents *shown =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(shown, nullptr);
  AddTab(host, /*foreground=*/false);
  TabStripModel *model = host->tab_strip_model();
  content::WebContents *other = model->GetWebContentsAt(model->count() - 1);
  ASSERT_NE(other, shown);
  ASSERT_TRUE(base::test::RunUntil([&] {
    content::RenderWidgetHostView *page = shown->GetRenderWidgetHostView();
    return page && !page->GetViewBounds().IsEmpty();
  })) << "the shown page was never laid out";

  view_->OnGpuiEvent(SiteMenuGlassEvent(/*visible=*/true));
  ASSERT_TRUE(shown->IsBeingVisiblyCaptured())
      << "the open glass never captured the shown page";

  // The user's window is focused: a focused viewport follows the host's
  // activation (RefreshPresentation), an unfocused one keeps its own tab.
  base::test::TestFuture<Status> focused;
  service_->SetFocusedViewport(view_->viewport_id(), focused.GetCallback());
  ASSERT_EQ(focused.Get(), Status::kOk);
  model->ActivateTabAt(model->GetIndexOfWebContents(other));
  content::WebContents *opened = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    opened = service_->DisplayedContents(view_->viewport_id());
    return opened == other &&
           view_->transplant_controller()->pane_count() == 1u &&
           view_->transplant_controller()->pane_contents(0) == opened;
  })) << "the host activation never moved what the viewport shows; host "
         "active="
      << model->active_index() << " displayed_is_shown=" << (opened == shown);
  EXPECT_FALSE(shown->IsBeingVisiblyCaptured())
      << "the overlay still streams the page the viewport stopped showing";
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return opened->IsBeingVisiblyCaptured(); }))
      << "the overlay never sampled the page the viewport shows";

  view_->OnGpuiEvent(SiteMenuGlassEvent(/*visible=*/false));
  EXPECT_FALSE(opened->IsBeingVisiblyCaptured());
  EXPECT_FALSE(shown->IsBeingVisiblyCaptured());
  ExpectSystemInvariants();
}

// Creating a split commits the model split only on a read-back that shows both
// panes; a failed read-back restores the Single from its own receipt rather
// than re-running a forward command.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SplitTheIslandDoesNotShowIsNeverCreated) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  const std::string other_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(displayed_tab);
  ExpectSingle(space_id, displayed_tab, host);

  view_->transplant_controller()->FailNextAttachmentReadBackForTesting();
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(other_tab),
                        created.GetCallback());
  EXPECT_EQ(created.Get(), TabSelectionOutcome::kPresentationFailed);

  TabStripModel *model = host->tab_strip_model();
  for (int index = 0; index < model->count(); ++index) {
    EXPECT_FALSE(model->GetSplitForTab(index).has_value());
  }
  ExpectSingle(space_id, displayed_tab, host);
  EXPECT_TRUE(view_->transplant_controller()->pane_is_attached(0));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FailedSplitCreatePublishesNoNativeObserverOrSessionEvents) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  AddTab(host, /*foreground=*/false);
  const std::string proposed_split_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(displayed_tab);
  ExpectSingle(space_id, displayed_tab, host);

  TabStripModel *model = host->tab_strip_model();
  SplitChangeRecorder native_observer(model);
  SessionService *session_service =
      SessionServiceFactory::GetForProfileIfExisting(browser()->GetProfile());
  ASSERT_NE(session_service, nullptr);
  sessions::CommandStorageManager *command_storage =
      SessionServiceTestHelper(session_service).command_storage_manager();
  command_storage->ClearPendingCommands();

  service_->FailNextReplaceForTesting();
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(proposed_split_tab),
                        created.GetCallback());
  EXPECT_EQ(created.Get(), TabSelectionOutcome::kPresentationFailed);

  EXPECT_TRUE(native_observer.changes().empty())
      << "a failed transaction escaped " << native_observer.changes().size()
      << " native split observer events";
  EXPECT_EQ(native_observer.model_change_count(), 0u)
      << "a failed transaction escaped native move/selection events";

  EXPECT_TRUE(command_storage->pending_commands().empty())
      << "failed split transaction commands reached SessionService";
  ExpectSingle(space_id, displayed_tab, host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SuccessfulSplitCreatePublishesEventsAfterVerifiedNativeEffect) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  const std::string proposed_split_tab = AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(displayed_tab);
  TabStripModel *model = host->tab_strip_model();
  content::WebContents *displayed_contents = TangentTabId::FindInModel(
      model, base::Uuid::ParseLowercase(displayed_tab));
  content::WebContents *proposed_contents = TangentTabId::FindInModel(
      model, base::Uuid::ParseLowercase(proposed_split_tab));
  ASSERT_NE(displayed_contents, nullptr);
  ASSERT_NE(proposed_contents, nullptr);
  bool observer_saw_verified_native_effect = false;
  SplitChangeRecorder native_observer(
      model,
      base::BindRepeating(
          [](TangentBrowserView *view, TabStripModel *model,
             content::WebContents *displayed, content::WebContents *proposed,
             bool *saw_effect) {
            TransplantController *transplant = view->transplant_controller();
            const int displayed_index = model->GetIndexOfWebContents(displayed);
            const int proposed_index = model->GetIndexOfWebContents(proposed);
            if (displayed_index == TabStripModel::kNoTab ||
                proposed_index == TabStripModel::kNoTab) {
              return;
            }
            const auto displayed_split = model->GetSplitForTab(displayed_index);
            const auto proposed_split = model->GetSplitForTab(proposed_index);
            *saw_effect = transplant && transplant->is_split() &&
                          transplant->pane_is_attached(0) &&
                          transplant->pane_is_attached(1) && displayed_split &&
                          proposed_split && displayed_split == proposed_split;
          },
          view_.get(), model, displayed_contents, proposed_contents,
          &observer_saw_verified_native_effect));
  SessionService *session_service =
      SessionServiceFactory::GetForProfileIfExisting(browser()->GetProfile());
  ASSERT_NE(session_service, nullptr);
  sessions::CommandStorageManager *command_storage =
      SessionServiceTestHelper(session_service).command_storage_manager();
  command_storage->ClearPendingCommands();

  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(proposed_split_tab),
                        created.GetCallback());
  EXPECT_EQ(created.Get(), TabSelectionOutcome::kSelected);

  ASSERT_EQ(native_observer.changes().size(), 1u);
  EXPECT_EQ(native_observer.changes()[0], SplitTabChange::Type::kAdded);
  EXPECT_TRUE(observer_saw_verified_native_effect);

  const auto split_membership_command =
      sessions::CreateSplitTabCommand(SessionID::NewUnique(), std::nullopt);
  const split_tabs::SplitTabId dummy_split_id =
      split_tabs::SplitTabId::GenerateNew();
  const split_tabs::SplitTabVisualData dummy_visual_data;
  const auto split_visuals_command = sessions::CreateSplitTabDataUpdateCommand(
      dummy_split_id, &dummy_visual_data);
  size_t persisted_split_commands = 0;
  for (const auto &command : command_storage->pending_commands()) {
    if (command->id() == split_membership_command->id() ||
        command->id() == split_visuals_command->id()) {
      ++persisted_split_commands;
    }
  }
  EXPECT_EQ(persisted_split_commands, 3u);
  EXPECT_NE(ExpectSplit(space_id, displayed_tab, proposed_split_tab,
                        displayed_tab, host),
            nullptr);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FailedSplitCloseLeavesExtensionReachableSelectionUntouched) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string displayed_tab = AddTab(host, /*foreground=*/true);
  const std::string proposed_split_tab = AddTab(host, /*foreground=*/false);
  AddTab(host, /*foreground=*/false);

  SelectSpace(space_id);
  SelectTab(displayed_tab);
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), TabTarget(proposed_split_tab),
                        created.GetCallback());
  ASSERT_EQ(created.Get(), TabSelectionOutcome::kSelected);
  ASSERT_NE(ExpectSplit(space_id, displayed_tab, proposed_split_tab,
                        displayed_tab, host),
            nullptr);

  // Extensions cannot build a multi-selection on a host: the tab-list
  // gateway (tabs.highlight's mutation path) refuses it and changes nothing.
  TabStripModel *model = host->tab_strip_model();
  TabListInterface *tab_list = TabListInterface::From(host);
  ASSERT_NE(tab_list, nullptr);
  const int active_index = model->active_index();
  ASSERT_NE(active_index, TabStripModel::kNoTab);
  std::set<tabs::TabHandle> highlighted;
  for (tabs::TabInterface *tab : tab_list->GetAllTabs()) {
    highlighted.insert(tab->GetHandle());
  }
  const ui::ListSelectionModel before_refusal =
      model->selection_model().GetListSelectionModel();
  tab_list->HighlightTabs(model->GetTabAtIndex(active_index)->GetHandle(),
                          highlighted);
  ASSERT_EQ(model->selection_model().GetListSelectionModel(), before_refusal);

  // The rollback must still restore any host selection exactly, so build a
  // nontrivial one directly on the model.
  ui::ListSelectionModel multi_selection;
  for (int index = 0; index < model->count(); ++index) {
    multi_selection.AddIndexToSelection(static_cast<size_t>(index));
  }
  multi_selection.set_active(static_cast<size_t>(active_index));
  multi_selection.set_anchor(static_cast<size_t>(active_index));
  model->SetSelectionFromModel(multi_selection);
  const ui::ListSelectionModel selection_receipt =
      model->selection_model().GetListSelectionModel();
  ASSERT_EQ(selection_receipt.size(), 3u);
  ASSERT_EQ(selection_receipt.active(), static_cast<size_t>(active_index));
  ASSERT_EQ(selection_receipt.anchor(), static_cast<size_t>(active_index));

  service_->FailNextReplaceForTesting();
  base::test::TestFuture<TabSelectionOutcome> closed;
  service_->CloseSplit(view_->viewport_id(), TabTarget(displayed_tab),
                       closed.GetCallback());
  EXPECT_EQ(closed.Get(), TabSelectionOutcome::kPresentationFailed);

  const ui::ListSelectionModel &after =
      model->selection_model().GetListSelectionModel();
  EXPECT_EQ(after, selection_receipt)
      << "before: " << selection_receipt.ToString()
      << " after: " << after.ToString();
  EXPECT_NE(ExpectSplit(space_id, displayed_tab, proposed_split_tab,
                        displayed_tab, host),
            nullptr);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ClaimedOnlyHostTabLeavesSecondViewportOnLanding) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string only_tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(only_tab);

  Browser *second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(second_browser, nullptr);
  BrowserView *second_browser_view =
      BrowserView::GetBrowserViewForBrowser(second_browser);
  auto *second_view =
      second_browser_view
          ? views::AsViewClass<TangentBrowserView>(second_browser_view)
          : nullptr;
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second_view->viewport_id(), space_id,
                        selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);

  const ViewportRecord *second_record =
      service_->state().FindViewport(ViewportId(second_view->viewport_id()));
  ASSERT_NE(second_record, nullptr);
  EXPECT_FALSE(second_record->displayed);
  EXPECT_EQ(host->tab_strip_model()->count(), 1);
  EXPECT_EQ(second_view->transplant_controller()->pane_count(), 0u);
  EXPECT_EQ(second_view->ProjectCommittedSurfaceForTesting(),
            TangentBrowserView::CommittedSurface::kLanding);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExtensionMoveCurrentWithoutCommittedSpaceNeverFallsThroughToStock) {
  const std::string foreground_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string background_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *foreground_host = AddBoundSpace(foreground_space);
  Browser *background_host = AddBoundSpace(background_space);
  ASSERT_NE(foreground_host, nullptr);
  ASSERT_NE(background_host, nullptr);
  const std::string background_tab =
      AddTab(background_host, /*foreground=*/true);
  SelectSpace(foreground_space);
  base::RunLoop().RunUntilIdle();

  // Removing only the committed foreground space leaves a visible Landing
  // viewport with no logical current window while the background space and
  // its authoritative host remain live.
  base::test::TestFuture<Status> removed;
  service_->RemoveSpace(foreground_space, removed.GetCallback());
  ASSERT_EQ(removed.Get(), Status::kOk);
  ASSERT_FALSE(Record()->committed_space_id);
  ASSERT_TRUE(TangentExtensionApi::Present(view_->viewport_id()));

  content::WebContents *background_contents =
      TangentTabId::FindInModel(background_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(background_tab));
  ASSERT_NE(background_contents, nullptr);
  const int extension_tab_id =
      TangentExtensionApi::LogicalTabId(background_contents);
  ASSERT_GT(extension_tab_id, 0);

  scoped_refptr<extensions::TabsMoveFunction> move =
      NewExtensionFunction<extensions::TabsMoveFunction>();
  const std::string error =
      extensions::api_test_utils::RunFunctionAndReturnError(
          move.get(),
          base::StringPrintf("[%d,{\"windowId\":%d,\"index\":0}]",
                             extension_tab_id,
                             extension_misc::kCurrentWindowId),
          browser()->GetProfile());
  EXPECT_FALSE(error.empty());

  // A recognized logical id must produce an explicit Tangent failure. Falling
  // through lets stock code eject it into the Landing viewport's physical
  // TabStripModel, violating one-space/one-host ownership.
  EXPECT_EQ(
      TangentTabId::FindInModel(background_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(background_tab)),
      background_contents);
  EXPECT_EQ(
      browser()->tab_strip_model()->GetIndexOfWebContents(background_contents),
      TabStripModel::kNoTab);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExtensionCrossSpaceMoveUsesCoordinatorAndRejectsDisplayedTabAtomically) {
  const std::string source_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string target_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source_host = AddBoundSpace(source_space);
  Browser *target_host = AddBoundSpace(target_space);
  ASSERT_NE(source_host, nullptr);
  ASSERT_NE(target_host, nullptr);
  const std::string active_tab = AddTab(source_host, /*foreground=*/true);
  const std::string displayed_tab = AddTab(source_host, /*foreground=*/false);
  const std::string target_tab = AddTab(target_host, /*foreground=*/true);
  SelectSpace(source_space);
  SelectTab(active_tab);

  Browser *second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  BrowserView *second_browser_view =
      BrowserView::GetBrowserViewForBrowser(second_browser);
  auto *second_view =
      second_browser_view
          ? views::AsViewClass<TangentBrowserView>(second_browser_view)
          : nullptr;
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), source_space,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  ASSERT_EQ(service_->state()
                .FindViewport(ViewportId(second_view->viewport_id()))
                ->active_displayed_tab()
                ->tab_id,
            TabId(displayed_tab));

  base::RunLoop().RunUntilIdle();
  content::WebContents *displayed_contents =
      TangentTabId::FindInModel(source_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(displayed_tab));
  content::WebContents *target_contents = TangentTabId::FindInModel(
      target_host->tab_strip_model(), base::Uuid::ParseLowercase(target_tab));
  ASSERT_NE(displayed_contents, nullptr);
  ASSERT_NE(target_contents, nullptr);
  const int extension_tab_id =
      TangentExtensionApi::LogicalTabId(displayed_contents);
  const int target_window_id =
      TangentExtensionApi::LogicalWindowId(target_contents);
  ASSERT_GT(extension_tab_id, 0);
  ASSERT_GT(target_window_id, 0);

  const std::optional<bool> moved =
      TangentExtensionApi::MoveWithinLogicalWindow(
          extension_tab_id, browser()->GetProfile(),
          /*include_incognito=*/false, target_window_id,
          /*requested_index=*/-1);
  ASSERT_TRUE(moved.has_value());
  EXPECT_FALSE(*moved);

  // Rejection is a complete old-state outcome: no host move, no stale claim,
  // and no native reattachment occurs behind either viewport's authority.
  EXPECT_NE(
      TangentTabId::FindInModel(source_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(displayed_tab)),
      nullptr);
  EXPECT_EQ(
      TangentTabId::FindInModel(target_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(displayed_tab)),
      nullptr);
  ASSERT_EQ(service_->state()
                .FindViewport(ViewportId(second_view->viewport_id()))
                ->active_displayed_tab()
                ->tab_id,
            TabId(displayed_tab));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExtensionActionReadsPerTabStateThroughLogicalIdentityGateway) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);
  base::RunLoop().RunUntilIdle();

  content::WebContents *contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(tab_id));
  ASSERT_NE(contents, nullptr);
  const int logical_id = TangentExtensionApi::LogicalTabId(contents);
  const int session_id = sessions::SessionTabHelper::IdForTab(contents).id();
  ASSERT_GT(logical_id, 0);
  ASSERT_NE(logical_id, session_id);

  scoped_refptr<const extensions::Extension> extension =
      extensions::ExtensionBuilder()
          .SetManifest(base::DictValue()
                           .Set("name", "Logical action identity")
                           .Set("version", "1.0")
                           .Set("manifest_version", 3)
                           .Set("action", base::DictValue()))
          .Build();
  extensions::ExtensionRegistry::Get(browser()->GetProfile())
      ->AddEnabled(extension);
  extensions::ExtensionAction *action =
      extensions::ExtensionActionManager::Get(browser()->GetProfile())
          ->GetExtensionAction(*extension);
  ASSERT_NE(action, nullptr);
  const GURL popup = extension->GetResourceURL("logical-popup.html");
  action->SetPopupUrl(logical_id, popup);
  action->SetIsVisible(logical_id, true);
  ASSERT_TRUE(action->HasPopup(logical_id));
  ASSERT_FALSE(action->HasPopup(session_id));

  extensions::ExtensionActionRunner *runner =
      extensions::ExtensionActionRunner::GetForWebContents(contents);
  ASSERT_NE(runner, nullptr);
  EXPECT_EQ(runner->RunAction(extension.get(),
                              /*grant_tab_permissions=*/false),
            extensions::ExtensionAction::ShowAction::kShowPopup);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       HostlessSpaceDisplayedFavoriteRemainsExtensionVisible) {
  const std::string seeded_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *seeded_host = AddBoundSpace(seeded_space);
  ASSERT_NE(seeded_host, nullptr);
  const std::string favorite_tab = AddTab(seeded_host, /*foreground=*/true);
  SelectSpace(seeded_space);
  SelectTab(favorite_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid seeded_uuid = base::Uuid::ParseLowercase(seeded_space);
  const base::Uuid favorite_uuid = base::Uuid::ParseLowercase(favorite_tab);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      seeded_uuid, "Seeded", GURL("https://hostless-favorite.example/"),
      u"Hostless favorite", std::nullopt, favorite_uuid);
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(
      SavedTarget(seeded_space, saved_id->AsLowercaseString()), favorite_tab,
      /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  const std::string hostless_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::CreateSpaceOutcome> created;
  service_->CreateSpaceForViewport(
      view_->viewport_id(), /*generation=*/73, hostless_space, profile_key_,
      "Hostless", "phosphor:circle", /*theme_colors=*/{"#334455"},
      /*theme_grain=*/0.0, /*theme_appearance=*/0,
      /*theme_translucency=*/0.0, created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::CreateSpaceOutcome::kCommitted);
  ASSERT_EQ(Record()->committed_space_id, SpaceId(hostless_space));
  ASSERT_FALSE(service_->FindSpace(hostless_space)->host);

  SelectTab(favorite_tab);
  ASSERT_TRUE(Record()->active_displayed_tab());
  ASSERT_TRUE(Record()->active_displayed_tab()->is_favorite);
  content::WebContents *favorite_contents =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(favorite_contents, nullptr);
  const int logical_tab_id =
      TangentExtensionApi::LogicalTabId(favorite_contents);
  const int logical_window_id =
      TangentExtensionApi::LogicalWindowId(favorite_contents);
  EXPECT_GT(logical_tab_id, 0);
  EXPECT_GT(logical_window_id, 0);
  EXPECT_EQ(TangentExtensionApi::CurrentLogicalWindowId(
                browser()->GetProfile(), /*include_incognito=*/false),
            logical_window_id);
  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  const DisplayContext context =
      DisplayContextRegistry::GetInstance()->ForViewport(
          BrowserForInterface(browser()));
  EXPECT_TRUE(DisplayContextRegistry::GetInstance()->IsCommitted(context));
  EXPECT_EQ(context.contents, favorite_contents);
  EXPECT_EQ(context.contents_host, favorites_host);
  EXPECT_EQ(
      BrowserForUnhandledCommand(BrowserForInterface(browser()), IDC_RELOAD),
      favorites_host);
  EXPECT_TRUE(chrome::SupportsCommand(browser(), IDC_RELOAD));
  EXPECT_TRUE(chrome::IsCommandEnabled(browser(), IDC_RELOAD));
  EXPECT_TRUE(chrome::ExecuteCommand(browser(), IDC_RELOAD));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    CurrentExtensionWindowRemainsMostRecentlyFocusedAfterDeactivation) {
  const std::string first_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string second_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *first_host = AddBoundSpace(first_space);
  Browser *second_host = AddBoundSpace(second_space);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(second_host, nullptr);
  const std::string first_tab = AddTab(first_host, /*foreground=*/true);
  const std::string second_tab = AddTab(second_host, /*foreground=*/true);
  SelectSpace(first_space);
  SelectTab(first_tab);

  TangentBrowserView *second_view = AddViewport();
  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), second_space,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> second_tab_selected;
  service_->SelectTab(second_view->viewport_id(), TabTarget(second_tab),
                      second_tab_selected.GetCallback());
  ASSERT_EQ(second_tab_selected.Get(), TabSelectionOutcome::kSelected);

  base::test::TestFuture<Status> focused;
  service_->SetFocusedViewport(second_view->viewport_id(),
                               focused.GetCallback());
  ASSERT_EQ(focused.Get(), Status::kOk);
  base::test::TestFuture<Status> deactivated;
  service_->ClearFocusedViewport(second_view->viewport_id(),
                                 deactivated.GetCallback());
  ASSERT_EQ(deactivated.Get(), Status::kOk);

  extensions::WindowController *current =
      TangentExtensionApi::ResolveCurrentWindow(browser()->GetProfile(),
                                                /*include_incognito=*/false);
  ASSERT_NE(current, nullptr);
  EXPECT_EQ(TangentExtensionApi::LogicalWindowId(current),
            TangentExtensionApi::LogicalWindowId(
                second_host->tab_strip_model()->GetActiveWebContents()));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExtensionMultiMoveRejectsClaimedMemberBeforeFirstMutation) {
  const std::string source_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string target_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source_host = AddBoundSpace(source_space);
  Browser *target_host = AddBoundSpace(target_space);
  ASSERT_NE(source_host, nullptr);
  ASSERT_NE(target_host, nullptr);
  const std::string displayed_tab = AddTab(source_host, /*foreground=*/true);
  const std::string unclaimed_tab = AddTab(source_host, /*foreground=*/false);
  const std::string target_tab = AddTab(target_host, /*foreground=*/true);
  SelectSpace(source_space);
  SelectTab(displayed_tab);
  base::RunLoop().RunUntilIdle();

  content::WebContents *displayed_contents =
      TangentTabId::FindInModel(source_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(displayed_tab));
  content::WebContents *unclaimed_contents =
      TangentTabId::FindInModel(source_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(unclaimed_tab));
  content::WebContents *target_contents = TangentTabId::FindInModel(
      target_host->tab_strip_model(), base::Uuid::ParseLowercase(target_tab));
  ASSERT_NE(displayed_contents, nullptr);
  ASSERT_NE(unclaimed_contents, nullptr);
  ASSERT_NE(target_contents, nullptr);

  const std::vector<int> extension_tab_ids = {
      TangentExtensionApi::LogicalTabId(unclaimed_contents),
      TangentExtensionApi::LogicalTabId(displayed_contents)};
  const int target_window_id =
      TangentExtensionApi::LogicalWindowId(target_contents);
  ASSERT_GT(extension_tab_ids[0], 0);
  ASSERT_GT(extension_tab_ids[1], 0);
  ASSERT_GT(target_window_id, 0);

  std::string error;
  const std::optional<bool> preflight =
      TangentExtensionApi::PreflightLogicalTabMoves(
          extension_tab_ids, browser()->GetProfile(),
          /*include_incognito=*/false, target_window_id, &error);
  ASSERT_TRUE(preflight.has_value());
  EXPECT_FALSE(*preflight);
  EXPECT_FALSE(error.empty());

  // Array rejection is an all-old-state outcome. Stock tabs.move performs
  // entries sequentially, so this gate must reject before the unclaimed first
  // entry can commit ahead of the displayed second entry.
  EXPECT_NE(
      TangentTabId::FindInModel(source_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(unclaimed_tab)),
      nullptr);
  EXPECT_EQ(
      TangentTabId::FindInModel(target_host->tab_strip_model(),
                                base::Uuid::ParseLowercase(unclaimed_tab)),
      nullptr);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExtensionCrossSpaceMoveCommitsSavedUnclaimedTabAtomically) {
  const std::string source_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string target_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source_host = AddBoundSpace(source_space);
  Browser *target_host = AddBoundSpace(target_space);
  ASSERT_NE(source_host, nullptr);
  ASSERT_NE(target_host, nullptr);
  const std::string active_tab = AddTab(source_host, /*foreground=*/true);
  const std::string moved_tab = AddTab(source_host, /*foreground=*/false);
  const std::string target_tab = AddTab(target_host, /*foreground=*/true);
  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid source_space_uuid = base::Uuid::ParseLowercase(source_space);
  const base::Uuid target_space_uuid = base::Uuid::ParseLowercase(target_space);
  const base::Uuid moved_tab_uuid = base::Uuid::ParseLowercase(moved_tab);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      source_space_uuid, "Test space", GURL("https://extension-move.test/"),
      u"Extension move", std::nullopt, moved_tab_uuid);
  ASSERT_TRUE(saved_id);
  SelectSpace(source_space);
  SelectTab(active_tab);
  base::RunLoop().RunUntilIdle();

  content::WebContents *moved_contents = TangentTabId::FindInModel(
      source_host->tab_strip_model(), base::Uuid::ParseLowercase(moved_tab));
  content::WebContents *target_contents = TangentTabId::FindInModel(
      target_host->tab_strip_model(), base::Uuid::ParseLowercase(target_tab));
  ASSERT_NE(moved_contents, nullptr);
  ASSERT_NE(target_contents, nullptr);
  const int extension_tab_id =
      TangentExtensionApi::LogicalTabId(moved_contents);
  const int target_window_id =
      TangentExtensionApi::LogicalWindowId(target_contents);
  ASSERT_GT(extension_tab_id, 0);
  ASSERT_GT(target_window_id, 0);

  const std::optional<bool> moved =
      TangentExtensionApi::MoveWithinLogicalWindow(
          extension_tab_id, browser()->GetProfile(),
          /*include_incognito=*/false, target_window_id,
          /*requested_index=*/-1);
  ASSERT_TRUE(moved.has_value());
  EXPECT_TRUE(*moved);
  EXPECT_EQ(TangentTabId::FindInModel(source_host->tab_strip_model(),
                                      base::Uuid::ParseLowercase(moved_tab)),
            nullptr);
  EXPECT_NE(
      TangentTabId::FindInModel(target_host->tab_strip_model(), moved_tab_uuid),
      nullptr);
  // A successful extension move commits both authorities: restart placement
  // (BookmarkModel parentage) must agree with current live host membership.
  EXPECT_FALSE(bridge->RowForSavedId(source_space_uuid, *saved_id).has_value());
  const std::optional<TangentSavedTabBridge::Row> committed =
      bridge->RowForSavedId(target_space_uuid, *saved_id);
  ASSERT_TRUE(committed);
  EXPECT_EQ(committed->tab_id, moved_tab_uuid);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExternalBookmarkFavoriteMoveRehomesSingleLiveInstance) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id =
      bridge->AddRow(space_uuid, "Test space", GURL("https://example.test/"),
                     u"Example", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode *root = nullptr;
  for (const auto &child : model->other_node()->children()) {
    std::string tagged;
    if (child->GetMetaInfo("tangent.root", &tagged) && tagged == "1") {
      root = child.get();
      break;
    }
  }
  ASSERT_NE(root, nullptr);
  bookmarks::BookmarkNode::MetaInfoMap favorite_meta;
  favorite_meta["tangent.favorites"] = "1";
  const bookmarks::BookmarkNode *favorites =
      model->AddFolder(root, 0, u"Favorites", &favorite_meta);
  ASSERT_NE(favorites, nullptr);
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  // External writer: bypass Tangent's UI and move the synced BookmarkNode.
  model->Move(row, favorites, favorites->children().size());
  base::RunLoop().RunUntilIdle();

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_NE(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_EQ(favorites_host->tab_strip_model()->count(), 1);
  const std::optional<TangentSavedTabBridge::Row> committed =
      bridge->RowForSavedId(space_uuid, *saved_id);
  ASSERT_TRUE(committed);
  EXPECT_TRUE(committed->is_favorite);
  ASSERT_TRUE(Record()->displayed);
  const DisplayedTab *displayed =
      std::get_if<DisplayedTab>(&*Record()->displayed);
  ASSERT_NE(displayed, nullptr);
  EXPECT_TRUE(displayed->is_favorite);
  content::WebContents *favorite_contents =
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(favorite_contents, nullptr);
  const int extension_tab_id =
      TangentExtensionApi::LogicalTabId(favorite_contents);
  ASSERT_GT(extension_tab_id, 0);
  for (const TabListMutation mutation :
       {TabListMutation::kPinTab, TabListMutation::kDuplicateTab,
        TabListMutation::kMoveTab, TabListMutation::kAddTabsToGroup}) {
    std::string error;
    EXPECT_TRUE(TangentExtensionApi::ShouldRejectTopologyMutation(
        extension_tab_id, browser()->GetProfile(),
        /*include_incognito=*/false, mutation, &error));
    EXPECT_FALSE(error.empty());
  }
  // Highlighting only the favorite is its activation, which favorites allow.
  std::string highlight_error;
  EXPECT_FALSE(TangentExtensionApi::ShouldRejectTopologyMutation(
      extension_tab_id, browser()->GetProfile(),
      /*include_incognito=*/false, TabListMutation::kHighlightActiveOnly,
      &highlight_error));
  EXPECT_FALSE(favorites_host->tab_strip_model()->IsTabPinned(0));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    FavoriteHostMoveFailureRestoresExactModelsThroughGenericRollback) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source = AddBoundSpace(space_id);
  ASSERT_NE(source, nullptr);
  SelectSpace(space_id);
  AddTab(source, /*foreground=*/false);
  const std::string moved_tab = AddTab(source, /*foreground=*/true);
  AddTab(source, /*foreground=*/false);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid moved_uuid = base::Uuid::ParseLowercase(moved_tab);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Rollback", GURL("https://favorite-rollback.example/"),
      u"Favorite rollback", std::nullopt, moved_uuid);
  ASSERT_TRUE(saved_id);

  // The favourites host is created lazily on the profile's FIRST favourite
  // materialization. Prime it with an unrelated favourite so the rollback
  // under test has a real target model with a real selection to restore --
  // asking for the host before any favourite exists returns null.
  const std::string primer_tab = AddTab(source, /*foreground=*/false);
  const std::optional<base::Uuid> primer_saved_id = bridge->AddRow(
      space_uuid, "Primer", GURL("https://favorite-primer.example/"),
      u"Favorite primer", std::nullopt,
      base::Uuid::ParseLowercase(primer_tab));
  ASSERT_TRUE(primer_saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> primed;
  service_->SetFavorite(
      SavedTarget(space_id, primer_saved_id->AsLowercaseString()), primer_tab,
      /*favorite=*/true, primed.GetCallback());
  ASSERT_EQ(primed.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  Browser *target = TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
      browser()->GetProfile());
  ASSERT_NE(target, nullptr);
  ASSERT_EQ(target->tab_strip_model()->count(), 1);
  TabStripModel *source_model = source->tab_strip_model();
  TabStripModel *target_model = target->tab_strip_model();
  const int moved_index = source_model->GetIndexOfWebContents(
      TangentTabId::FindInModel(source_model, moved_uuid));
  ASSERT_NE(moved_index, TabStripModel::kNoTab);
  ASSERT_EQ(source_model->count(), 3);
  const std::vector<raw_ptr<content::WebContents>> source_order = {
      source_model->GetWebContentsAt(0), source_model->GetWebContentsAt(1),
      source_model->GetWebContentsAt(2)};
  ui::ListSelectionModel source_selection;
  source_selection.AddIndexToSelection(static_cast<size_t>(moved_index));
  source_selection.AddIndexToSelection(2u);
  source_selection.set_active(static_cast<size_t>(moved_index));
  source_selection.set_anchor(2u);
  source_model->SetSelectionFromModel(source_selection);
  const ui::ListSelectionModel target_selection =
      target_model->selection_model().GetListSelectionModel();

  service_->FailNextHostTabMoveAfterInsertForTesting();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> result;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        moved_tab,
                        /*favorite=*/true, result.GetCallback());
  EXPECT_EQ(result.Get(), workspace::FavoriteMutationOutcome::kLiveMoveFailed);

  EXPECT_EQ(source_model->selection_model().GetListSelectionModel(),
            source_selection);
  EXPECT_EQ(target_model->selection_model().GetListSelectionModel(),
            target_selection);
  ASSERT_EQ(source_model->count(), 3);
  for (int index = 0; index < source_model->count(); ++index) {
    EXPECT_EQ(source_model->GetWebContentsAt(index), source_order[index].get());
  }
  EXPECT_NE(TangentTabId::FindInModel(source_model, moved_uuid), nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(target_model, moved_uuid), nullptr);
  const std::optional<TangentSavedTabBridge::Row> row =
      bridge->RowForSavedId(space_uuid, *saved_id);
  ASSERT_TRUE(row);
  EXPECT_FALSE(row->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalFavoriteMoveToOrdinaryBookmarksDemotesLiveInstance) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://favorite-to-bar.example/"),
      u"Favorite to bar", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        tab_id,
                        /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  model->Move(row, model->bookmark_bar_node(),
              model->bookmark_bar_node()->children().size());
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(row->parent(), model->bookmark_bar_node());
  EXPECT_EQ(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_NE(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, *saved_id).has_value());
  ASSERT_TRUE(Record()->active_displayed_tab());
  EXPECT_FALSE(Record()->active_displayed_tab()->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalFavoriteIdentityChangeAndRemovalDemoteOldLiveInstances) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string changed_tab = AddTab(host, /*foreground=*/true);
  const std::string removed_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(changed_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid changed_uuid = base::Uuid::ParseLowercase(changed_tab);
  const base::Uuid removed_uuid = base::Uuid::ParseLowercase(removed_tab);
  const std::optional<base::Uuid> changed_saved = bridge->AddRow(
      space_uuid, "Test space", GURL("https://identity-change.example/"),
      u"Identity change", std::nullopt, changed_uuid);
  const std::optional<base::Uuid> removed_saved = bridge->AddRow(
      space_uuid, "Test space", GURL("https://identity-removal.example/"),
      u"Identity removal", std::nullopt, removed_uuid);
  ASSERT_TRUE(changed_saved && removed_saved);
  for (const auto &[saved, tab] : {std::pair{*changed_saved, changed_tab},
                                   std::pair{*removed_saved, removed_tab}}) {
    base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
    service_->SetFavorite(SavedTarget(space_id, saved.AsLowercaseString()), tab,
                          /*favorite=*/true, favorited.GetCallback());
    ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  }

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *changed_row = model->GetNodeByUuid(
      *changed_saved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  const bookmarks::BookmarkNode *removed_row = model->GetNodeByUuid(
      *removed_saved,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(changed_row, nullptr);
  ASSERT_NE(removed_row, nullptr);
  const base::Uuid replacement = base::Uuid::GenerateRandomV4();

  model->SetNodeMetaInfo(changed_row, "tangent.tab_uuid",
                         replacement.AsLowercaseString());
  model->DeleteNodeMetaInfo(removed_row, "tangent.tab_uuid");
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      changed_uuid),
            nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      removed_uuid),
            nullptr);
  EXPECT_NE(TangentTabId::FindInModel(host->tab_strip_model(), changed_uuid),
            nullptr);
  size_t removed_live_space_matches = 0;
  for (const auto &[candidate_space, candidate_host] :
       service_->LiveSpaceHosts()) {
    removed_live_space_matches +=
        TangentTabId::FindInModel(candidate_host->tab_strip_model(),
                                  removed_uuid)
            ? 1
            : 0;
  }
  EXPECT_EQ(removed_live_space_matches, 1u);
  const std::optional<TangentSavedTabBridge::Row> changed_projection =
      bridge->RowForSavedId(space_uuid, *changed_saved);
  const std::optional<TangentSavedTabBridge::Row> removed_projection =
      bridge->RowForSavedId(space_uuid, *removed_saved);
  ASSERT_TRUE(changed_projection);
  ASSERT_TRUE(removed_projection);
  EXPECT_EQ(changed_projection->tab_id, replacement);
  EXPECT_TRUE(removed_projection->tab_id.is_valid());
  EXPECT_NE(removed_projection->tab_id, removed_uuid);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExternalFavoriteDeletionDemotesLiveInstance) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://external-delete.example/"),
      u"External delete", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);

  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        tab_id,
                        /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  ASSERT_NE(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);
  model->Remove(row, bookmarks::metrics::BookmarkEditSource::kOther, FROM_HERE);

  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_NE(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, *saved_id).has_value());
  ASSERT_TRUE(Record()->displayed);
  const DisplayedTab *displayed =
      std::get_if<DisplayedTab>(&*Record()->displayed);
  ASSERT_NE(displayed, nullptr);
  EXPECT_FALSE(displayed->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalFavoritesFolderDeletionDemotesWholeLiveSubtreeAtomically) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid first_uuid = base::Uuid::ParseLowercase(first_tab);
  const base::Uuid second_uuid = base::Uuid::ParseLowercase(second_tab);
  const std::optional<base::Uuid> first_saved = bridge->AddRow(
      space_uuid, "Test space", GURL("https://subtree-first.example/"),
      u"Subtree first", std::nullopt, first_uuid);
  const std::optional<base::Uuid> second_saved = bridge->AddRow(
      space_uuid, "Test space", GURL("https://subtree-second.example/"),
      u"Subtree second", std::nullopt, second_uuid);
  ASSERT_TRUE(first_saved && second_saved);
  for (const auto &[saved, tab] : {std::pair{*first_saved, first_tab},
                                   std::pair{*second_saved, second_tab}}) {
    base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
    service_->SetFavorite(SavedTarget(space_id, saved.AsLowercaseString()), tab,
                          /*favorite=*/true, favorited.GetCallback());
    ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  }

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  ASSERT_EQ(favorites_host->tab_strip_model()->count(), 2);
  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode *favorites_folder =
      model
          ->GetNodeByUuid(bridge->FavoriteRows().front().saved_id,
                          bookmarks::BookmarkModel::NodeTypeForUuidLookup::
                              kLocalOrSyncableNodes)
          ->parent();
  ASSERT_NE(favorites_folder, nullptr);
  ASSERT_TRUE(favorites_folder->is_folder());
  const bookmarks::BookmarkNode *deep = model->AddFolder(
      favorites_folder, favorites_folder->children().size(), u"deep");
  ASSERT_NE(deep, nullptr);
  for (int depth = 0; depth < 70; ++depth) {
    deep = model->AddFolder(deep, deep->children().size(), u"deeper");
    ASSERT_NE(deep, nullptr);
  }

  model->Remove(favorites_folder,
                bookmarks::metrics::BookmarkEditSource::kOther, FROM_HERE);
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(favorites_host->tab_strip_model()->count(), 0);
  size_t first_live_matches = 0;
  size_t second_live_matches = 0;
  for (const auto &[candidate_space, candidate_host] :
       service_->LiveSpaceHosts()) {
    first_live_matches +=
        TangentTabId::FindInModel(candidate_host->tab_strip_model(), first_uuid)
            ? 1
            : 0;
    second_live_matches += TangentTabId::FindInModel(
                               candidate_host->tab_strip_model(), second_uuid)
                               ? 1
                               : 0;
  }
  EXPECT_EQ(first_live_matches, 1u);
  EXPECT_EQ(second_live_matches, 1u);
  EXPECT_TRUE(bridge->FavoriteRows().empty());
  ASSERT_TRUE(Record()->active_displayed_tab());
  EXPECT_FALSE(Record()->active_displayed_tab()->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    ExternalTangentRootDeletionDemotesLiveFavoritesBeforeProjection) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://root-delete.example/"),
      u"Root delete", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        tab_id,
                        /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);
  const bookmarks::BookmarkNode *root = row->parent()->parent();
  ASSERT_NE(root, nullptr);
  std::string tagged;
  ASSERT_TRUE(root->GetMetaInfo("tangent.root", &tagged));
  ASSERT_EQ(tagged, "1");

  model->Remove(root, bookmarks::metrics::BookmarkEditSource::kOther,
                FROM_HERE);
  base::RunLoop().RunUntilIdle();

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  EXPECT_EQ(
      TangentTabId::FindInModel(favorites_host->tab_strip_model(), tab_uuid),
      nullptr);
  EXPECT_NE(TangentTabId::FindInModel(host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_TRUE(bridge->FavoriteRows().empty());
  ASSERT_TRUE(Record()->active_displayed_tab());
  EXPECT_FALSE(Record()->active_displayed_tab()->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       InvariantRejectsRowlessFavoritesHostTab) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      space_uuid, "Test space", GURL("https://rowless-invariant.example/"),
      u"Rowless invariant", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        tab_id,
                        /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);
  const bookmarks::BookmarkNode *parent = row->parent();
  const size_t index = *parent->GetIndexOf(row);
  const std::u16string title = row->GetTitle();
  const GURL url = row->url();
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  if (const auto *stored = row->GetMetaInfoMap()) {
    meta_info = *stored;
  }

  // Bypass the external-writer reconciler deliberately to exercise the
  // system checker against the otherwise forbidden state.
  ASSERT_TRUE(bridge->BeginFavoriteTransactionProjectionSuppression());
  model->Remove(row, bookmarks::metrics::BookmarkEditSource::kOther, FROM_HERE);
  const TangentInvariantResult rowless = TangentInvariants::Check();
  EXPECT_FALSE(rowless.ok());

  ASSERT_NE(model->AddURL(parent, index, title, url, &meta_info, std::nullopt,
                          *saved_id, /*added_by_user=*/false),
            nullptr);
  bridge->EndFavoriteTransactionProjectionSuppression();
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExternalBookmarkSpaceMoveRehomesUnclaimedLiveInstance) {
  const std::string source_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string target_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source_host = AddBoundSpace(source_space_id);
  Browser *target_host = AddBoundSpace(target_space_id);
  ASSERT_NE(source_host, nullptr);
  ASSERT_NE(target_host, nullptr);
  const std::string tab_id = AddTab(source_host, /*foreground=*/true);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid source_space_uuid =
      base::Uuid::ParseLowercase(source_space_id);
  const base::Uuid target_space_uuid =
      base::Uuid::ParseLowercase(target_space_id);
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      source_space_uuid, "Source", GURL("https://space-move.example/"),
      u"Moved row", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved_id);
  // Mint the target's durable space folder without materializing its seed.
  ASSERT_TRUE(bridge->AddRow(
      target_space_uuid, "Target", GURL("https://target-seed.example/"),
      u"Target seed", std::nullopt, base::Uuid::GenerateRandomV4()));

  bookmarks::BookmarkModel *model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(model, nullptr);
  const bookmarks::BookmarkNode *root = nullptr;
  for (const auto &child : model->other_node()->children()) {
    std::string tagged;
    if (child->GetMetaInfo("tangent.root", &tagged) && tagged == "1") {
      root = child.get();
      break;
    }
  }
  ASSERT_NE(root, nullptr);
  const bookmarks::BookmarkNode *target_folder = nullptr;
  for (const auto &child : root->children()) {
    std::string tagged_space;
    if (child->GetMetaInfo("tangent.space_uuid", &tagged_space) &&
        tagged_space == target_space_id) {
      target_folder = child.get();
      break;
    }
  }
  ASSERT_NE(target_folder, nullptr);
  const bookmarks::BookmarkNode *row = model->GetNodeByUuid(
      *saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(row, nullptr);

  model->Move(row, target_folder, target_folder->children().size());
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(TangentTabId::FindInModel(source_host->tab_strip_model(), tab_uuid),
            nullptr);
  EXPECT_NE(TangentTabId::FindInModel(target_host->tab_strip_model(), tab_uuid),
            nullptr);
  const std::optional<TangentSavedTabBridge::Row> committed =
      bridge->RowForSavedId(target_space_uuid, *saved_id);
  ASSERT_TRUE(committed);
  EXPECT_FALSE(committed->is_favorite);

  SelectSpace(target_space_id);
  view_->HandleSavedTabActivatedForTesting(
      SavedTarget(target_space_id, saved_id->AsLowercaseString()));
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(Record()->displayed);
  const DisplayedTab *displayed =
      std::get_if<DisplayedTab>(&*Record()->displayed);
  ASSERT_NE(displayed, nullptr);
  EXPECT_EQ(displayed->tab_id, TabId(tab_id));
  EXPECT_FALSE(displayed->is_favorite);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SpaceHostMoveFailureRestoresExactModelsThroughGenericRollback) {
  const std::string source_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string target_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source = AddBoundSpace(source_space_id);
  Browser *target = AddBoundSpace(target_space_id);
  ASSERT_NE(source, nullptr);
  ASSERT_NE(target, nullptr);
  SelectSpace(source_space_id);
  AddTab(source, /*foreground=*/false);
  const std::string moved_tab = AddTab(source, /*foreground=*/true);
  AddTab(source, /*foreground=*/false);
  AddTab(target, /*foreground=*/true);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid source_space_uuid =
      base::Uuid::ParseLowercase(source_space_id);
  const base::Uuid target_space_uuid =
      base::Uuid::ParseLowercase(target_space_id);
  const base::Uuid moved_uuid = base::Uuid::ParseLowercase(moved_tab);
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      source_space_uuid, "Source", GURL("https://space-rollback.example/"),
      u"Space rollback", std::nullopt, moved_uuid);
  ASSERT_TRUE(saved_id);

  TabStripModel *source_model = source->tab_strip_model();
  TabStripModel *target_model = target->tab_strip_model();
  const int moved_index = source_model->GetIndexOfWebContents(
      TangentTabId::FindInModel(source_model, moved_uuid));
  ASSERT_NE(moved_index, TabStripModel::kNoTab);
  ASSERT_EQ(source_model->count(), 3);
  const std::vector<raw_ptr<content::WebContents>> source_order = {
      source_model->GetWebContentsAt(0), source_model->GetWebContentsAt(1),
      source_model->GetWebContentsAt(2)};
  const std::vector<raw_ptr<content::WebContents>> target_order = {
      target_model->GetWebContentsAt(0)};
  ui::ListSelectionModel source_selection;
  source_selection.AddIndexToSelection(static_cast<size_t>(moved_index));
  source_selection.AddIndexToSelection(2u);
  source_selection.set_active(static_cast<size_t>(moved_index));
  source_selection.set_anchor(2u);
  source_model->SetSelectionFromModel(source_selection);
  const ui::ListSelectionModel target_selection =
      target_model->selection_model().GetListSelectionModel();

  service_->FailNextHostTabMoveAfterInsertForTesting();
  const std::optional<workspace::ExternalSavedRowMoveOutcome> result =
      service_->TryMoveTabBetweenSpacesSynchronously(source_space_id,
                                                     target_space_id, moved_tab,
                                                     /*target_index=*/0u);
  ASSERT_TRUE(result);
  EXPECT_EQ(*result, workspace::ExternalSavedRowMoveOutcome::kLiveMoveFailed);

  EXPECT_EQ(source_model->selection_model().GetListSelectionModel(),
            source_selection);
  EXPECT_EQ(target_model->selection_model().GetListSelectionModel(),
            target_selection);
  ASSERT_EQ(source_model->count(), 3);
  for (int index = 0; index < source_model->count(); ++index) {
    EXPECT_EQ(source_model->GetWebContentsAt(index), source_order[index].get());
  }
  ASSERT_EQ(target_model->count(), 1);
  EXPECT_EQ(target_model->GetWebContentsAt(0), target_order[0].get());
  EXPECT_NE(TangentTabId::FindInModel(source_model, moved_uuid), nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(target_model, moved_uuid), nullptr);
  EXPECT_TRUE(bridge->RowForSavedId(source_space_uuid, *saved_id));
  EXPECT_FALSE(bridge->RowForSavedId(target_space_uuid, *saved_id));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    DraftSubmissionCommitsExactSeedAndSelectsInOneProductionRevision) {
  const size_t before_count = service_->CatalogSnapshot().spaces.size();
  view_->OnGpuiEvent(DraftOpenedEvent(41));
  base::ListValue colors;
  colors.Append("#123456");
  colors.Append("#abcdef");
  base::DictValue submit;
  submit.Set("type", "space_create_submitted");
  submit.Set("generation", 41);
  submit.Set("name", "  Production Exact  ");
  submit.Set("icon", "phosphor:briefcase");
  submit.Set("profile_key", profile_key_);
  submit.Set("colors", std::move(colors));
  submit.Set("grain", 0.25);
  submit.Set("appearance", 1);
  submit.Set("translucency", 0.4);
  view_->OnGpuiEvent(EventJson(std::move(submit)));

  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->CatalogSnapshot().spaces.size() == before_count + 1;
  }));
  const workspace::WorkspaceSnapshot snapshot = service_->CatalogSnapshot();
  auto created = std::ranges::find_if(snapshot.spaces,
                                      [](const workspace::SpaceRecord &space) {
                                        return space.name == "Production Exact";
                                      });
  ASSERT_NE(created, snapshot.spaces.end());
  EXPECT_EQ(created->profile_key.value(), profile_key_);
  EXPECT_EQ(created->icon, "phosphor:briefcase");
  EXPECT_EQ(created->theme_colors,
            (std::vector<std::string>{"#123456", "#abcdef"}));
  EXPECT_EQ(created->theme_grain, 0.25);
  EXPECT_EQ(created->theme_appearance, 1);
  EXPECT_EQ(created->theme_translucency, 0.4);
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()),
            created->id.value());
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DraftDiscardThenSwitchPublishesNoCatalogMutation) {
  const workspace::WorkspaceSnapshot before = service_->CatalogSnapshot();
  ASSERT_FALSE(before.spaces.empty());
  view_->OnGpuiEvent(DraftOpenedEvent(51));
  view_->OnGpuiEvent(TypedEvent("space_draft_closed"));
  base::DictValue selection;
  selection.Set("type", "space_selected");
  selection.Set("space_id", before.spaces.front().id.value());
  view_->OnGpuiEvent(EventJson(std::move(selection)));
  base::RunLoop().RunUntilIdle();

  const workspace::WorkspaceSnapshot after = service_->CatalogSnapshot();
  // Compare CATALOG CONTENT, not whole records: selecting a space
  // legitimately binds its host (SpaceRecord::host nullopt -> handle), which
  // is a runtime presentation fact, not a catalog mutation. A discarded
  // draft must add/rename/retheme nothing.
  const auto catalog_content = [](const workspace::WorkspaceSnapshot &snap) {
    std::vector<std::tuple<std::string, std::string, std::string, std::string,
                           std::vector<std::string>, int>>
        rows;
    for (const workspace::SpaceRecord &space : snap.spaces) {
      rows.emplace_back(space.id.value(), space.profile_key.value(), space.name,
                        space.icon, space.theme_colors, space.theme_appearance);
    }
    return rows;
  };
  EXPECT_EQ(catalog_content(after), catalog_content(before));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    RebindRepresentsEveryShowingViewportBeforeReturningSuccess) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  SelectSpace(space_id);
  ExpectLanding(space_id, old_host);

  Browser *second_browser =
      BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  ASSERT_NE(second_browser, nullptr);
  auto *second_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(second_browser));
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), space_id,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  ASSERT_EQ(second_view->transplant_controller()->pane_count(), 0u);

  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(u"Rebind Receipts", /*icon_index=*/0,
                                          /*is_hidden=*/false,
                                          profile_created.GetCallback());
  Profile *new_profile = profile_created.Get();
  ASSERT_NE(new_profile, nullptr);
  const std::string new_profile_key = new_profile->GetBaseName().AsUTF8Unsafe();
  const std::string old_profile_key =
      browser()->GetProfile()->GetBaseName().AsUTF8Unsafe();
  for (TangentBrowserView *viewport : {view_.get(), second_view}) {
    ASSERT_EQ(viewport->BoundProfileKeyForTesting(), old_profile_key);
  }

  base::test::TestFuture<RebindSpaceProfileResult> rebound;
  service_->RebindSpaceProfile(space_id, new_profile_key,
                               rebound.GetCallback());
  const RebindSpaceProfileResult result = rebound.Get();
  ASSERT_EQ(result.status, Status::kOk);
  ASSERT_EQ(result.outcome, RebindOutcome::kCommitted);
  ASSERT_TRUE(result.profile_binding_committed);
  // the committed space kept its id and changed its profile, so every
  // window showing it re-binds its per-profile services to the new profile.
  for (TangentBrowserView *viewport : {view_.get(), second_view}) {
    EXPECT_EQ(viewport->BoundProfileKeyForTesting(), new_profile_key);
  }
  ASSERT_EQ(result.affected_viewports.size(), 2u);
  const std::set<ViewportId> affected = {
      result.affected_viewports[0].viewport_id,
      result.affected_viewports[1].viewport_id};
  EXPECT_EQ(affected,
            (std::set<ViewportId>{ViewportId(view_->viewport_id()),
                                  ViewportId(second_view->viewport_id())}));
  EXPECT_TRUE(
      std::ranges::all_of(result.affected_viewports, [](const auto &receipt) {
        return receipt.landing_presented && receipt.native_verified;
      }));

  Browser *new_host = service_->SpaceHostBrowser(space_id);
  ASSERT_NE(new_host, nullptr);
  EXPECT_NE(new_host, old_host);
  EXPECT_EQ(new_host->GetProfile(), new_profile);
  for (TangentBrowserView *viewport : {view_.get(), second_view}) {
    const ViewportRecord *record =
        service_->state().FindViewport(ViewportId(viewport->viewport_id()));
    ASSERT_NE(record, nullptr);
    EXPECT_EQ(record->committed_space_id, SpaceId(space_id));
    EXPECT_FALSE(record->displayed);
    EXPECT_EQ(viewport->transplant_controller()->pane_count(), 0u);
  }
  ExpectSystemInvariants();
}

// a rebind moves the space. The tab is re-created in the new profile's
// host with its id and history, and the saved folder moves with the same
// node ids. The new profile is rebound to the moment it exists, as the
// profile sheet does, before its BookmarkModel has loaded.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       RebindMovesTheSpacesTabsAndSavedFolder) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  const std::string tab_id =
      AddTab(old_host, /*foreground=*/true, GURL("data:text/html,first"));
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  content::WebContents *old_contents =
      TangentTabId::FindInModel(old_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(old_contents, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(old_contents));
  ASSERT_TRUE(
      content::NavigateToURL(old_contents, GURL("data:text/html,second")));
  ASSERT_EQ(old_contents->GetController().GetEntryCount(), 2);

  TangentSavedTabBridge *old_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(old_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return old_bridge->ready(); }));
  const std::optional<base::Uuid> saved =
      old_bridge->AddRow(space_uuid, "Test space", GURL("data:text/html,second"),
                         u"Saved", std::nullopt, tab_uuid);
  ASSERT_TRUE(saved);
  SelectSpace(space_id);

  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(u"Rebind Move", /*icon_index=*/0,
                                          /*is_hidden=*/false,
                                          profile_created.GetCallback());
  Profile *new_profile = profile_created.Get();
  ASSERT_NE(new_profile, nullptr);

  base::test::TestFuture<RebindSpaceProfileResult> rebound;
  service_->RebindSpaceProfile(space_id,
                               new_profile->GetBaseName().AsUTF8Unsafe(),
                               rebound.GetCallback());
  const RebindSpaceProfileResult result = rebound.Get();
  ASSERT_EQ(result.status, Status::kOk);
  ASSERT_EQ(result.outcome, RebindOutcome::kCommitted);

  Browser *new_host = service_->SpaceHostBrowser(space_id);
  ASSERT_NE(new_host, nullptr);
  ASSERT_EQ(new_host->GetProfile(), new_profile);
  content::WebContents *carried =
      TangentTabId::FindInModel(new_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(carried, nullptr);
  EXPECT_EQ(carried->GetBrowserContext(), new_profile);
  ASSERT_EQ(carried->GetController().GetEntryCount(), 2);
  EXPECT_EQ(carried->GetController().GetEntryAtIndex(0)->GetURL(),
            GURL("data:text/html,first"));
  EXPECT_EQ(carried->GetController().GetEntryAtIndex(1)->GetURL(),
            GURL("data:text/html,second"));

  TangentSavedTabBridge *new_bridge =
      TangentSavedTabBridge::GetForProfile(new_profile);
  ASSERT_NE(new_bridge, nullptr);
  const std::optional<TangentSavedTabBridge::Row> row =
      new_bridge->RowForSavedId(space_uuid, *saved);
  ASSERT_TRUE(row);
  EXPECT_EQ(row->tab_id, tab_uuid);
  EXPECT_FALSE(old_bridge->RowForSavedId(space_uuid, *saved));
  EXPECT_FALSE(old_bridge->SpaceFolderUuid(space_uuid));
  ExpectSystemInvariants();
}

// TM-5. Deleting a profile moves its spaces like a profile change does:
// Chromium closes every window of the profile, space hosts included, before
// any observer hears of the deletion, so the move has to happen first. Before
// the gateway, the space re-bound afterwards with its open tab gone.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeletingAProfileMovesItsSpacesOpenTabs) {
  Profile *doomed = CreateProfile(u"Doomed");
  ASSERT_NE(doomed, nullptr);
  const std::string doomed_key = doomed->GetBaseName().AsUTF8Unsafe();
  const base::FilePath doomed_path = doomed->GetPath();
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpaceForProfile(space_id, doomed);
  ASSERT_NE(old_host, nullptr);
  const std::string tab_id =
      AddTab(old_host, /*foreground=*/true, GURL("data:text/html,first"));
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  content::WebContents *old_contents =
      TangentTabId::FindInModel(old_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(old_contents, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(old_contents));
  ASSERT_TRUE(
      content::NavigateToURL(old_contents, GURL("data:text/html,second")));
  SelectSpace(space_id);

  // Wait on the deletion itself, not its callback: deleting a profile that
  // is not the last used one never runs the ProfileLoadedCallback (Chromium
  // 156 DeleteProfileHelper::EnsureActiveProfileExistsBeforeDeletion).
  g_browser_process->profile_manager()
      ->GetDeleteProfileHelper()
      .MaybeScheduleProfileForDeletion(
          doomed_path, base::DoNothing(),
          ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return IsProfileDirectoryMarkedForDeletion(doomed_path); }));

  const std::optional<workspace::SpaceRecord> space =
      service_->FindSpace(space_id);
  ASSERT_TRUE(space);
  EXPECT_NE(space->profile_key.value(), doomed_key);
  Browser *new_host = service_->SpaceHostBrowser(space_id);
  ASSERT_NE(new_host, nullptr);
  EXPECT_NE(new_host->GetProfile(), doomed);
  content::WebContents *carried =
      TangentTabId::FindInModel(new_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(carried, nullptr);
  ASSERT_EQ(carried->GetController().GetEntryCount(), 2);
  EXPECT_EQ(carried->GetController().GetEntryAtIndex(1)->GetURL(),
            GURL("data:text/html,second"));
  EXPECT_TRUE(IsProfileDirectoryMarkedForDeletion(doomed_path));
  ExpectSystemInvariants();
}

// TM-5. A space that cannot move cancels the deletion: the profile, the space's
// binding, host and open tab all survive, and the user is told. Before the
// notice, the cancellation reached only the log, and the picker's dialog just
// stayed open.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DeletionCancelledByAFailedMoveKeepsTheProfileAndSaysSo) {
  Profile *doomed = CreateProfile(u"Kept");
  ASSERT_NE(doomed, nullptr);
  const std::string doomed_key = doomed->GetBaseName().AsUTF8Unsafe();
  const base::FilePath doomed_path = doomed->GetPath();
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpaceForProfile(space_id, doomed);
  ASSERT_NE(old_host, nullptr);
  const std::string tab_id =
      AddTab(old_host, /*foreground=*/true, GURL("data:text/html,kept"));
  const base::Uuid tab_uuid = base::Uuid::ParseLowercase(tab_id);
  SelectSpace(space_id);

  std::vector<std::pair<std::string, ProfileDeletionRefusal>> refusals;
  SetProfileDeletionRefusedPushCallbackForTesting(base::BindRepeating(
      [](std::vector<std::pair<std::string, ProfileDeletionRefusal>> *seen,
         const std::string &profile_key, ProfileDeletionRefusal reason) {
        seen->emplace_back(profile_key, reason);
      },
      &refusals));
  service_->FailNextRebindTabCarryForTesting();
  g_browser_process->profile_manager()
      ->GetDeleteProfileHelper()
      .MaybeScheduleProfileForDeletion(
          doomed_path, base::DoNothing(),
          ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  ASSERT_TRUE(base::test::RunUntil([&] { return !refusals.empty(); }));
  SetProfileDeletionRefusedPushCallbackForTesting({});

  ASSERT_EQ(refusals.size(), 1u);
  EXPECT_EQ(refusals[0].first, doomed_key);
  EXPECT_EQ(refusals[0].second, ProfileDeletionRefusal::kSpaceCouldNotMove);
  EXPECT_FALSE(IsProfileDirectoryMarkedForDeletion(doomed_path));
  EXPECT_EQ(g_browser_process->profile_manager()->GetProfileByPath(doomed_path),
            doomed);
  const std::optional<workspace::SpaceRecord> space =
      service_->FindSpace(space_id);
  ASSERT_TRUE(space);
  EXPECT_EQ(space->profile_key.value(), doomed_key);
  EXPECT_EQ(service_->SpaceHostBrowser(space_id), old_host);
  content::WebContents *kept =
      TangentTabId::FindInModel(old_host->tab_strip_model(), tab_uuid);
  ASSERT_NE(kept, nullptr);
  EXPECT_EQ(kept->GetBrowserContext(), doomed);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    RemoveSpaceUnverifiedDetachQuarantinesHostUntilCheckedRecovery) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  const std::string tab_id = AddTab(old_host, /*foreground=*/true);
  SelectSpace(space_id);
  ExpectSingle(space_id, tab_id, old_host);
  base::WeakPtr<BrowserWindowInterface> old_host_lifetime =
      old_host->GetWeakPtr();

  service_->FailNextReplaceAndDetachForTesting();
  base::test::TestFuture<Status> removed;
  service_->RemoveSpace(space_id, removed.GetCallback());
  EXPECT_EQ(removed.Get(), Status::kOk);

  const ViewportRecord *degraded = Record();
  ASSERT_NE(degraded, nullptr);
  EXPECT_FALSE(degraded->committed_space_id);
  EXPECT_FALSE(degraded->displayed);
  EXPECT_EQ(degraded->native_presentation_verification,
            workspace::NativePresentationVerification::kUnverified);
  EXPECT_EQ(view_->transplant_controller()->pane_count(), 1u);
  EXPECT_TRUE(old_host_lifetime)
      << "the host must outlive its unverified native attachment";
  const TangentInvariantResult unverified = TangentInvariants::Check();
  EXPECT_FALSE(unverified.ok());
  EXPECT_TRUE(
      std::ranges::any_of(unverified.errors, [](const std::string &error) {
        return error.find("native presentation is unverified") !=
               std::string::npos;
      }));

  base::test::TestFuture<RefreshOutcome> refreshed;
  service_->RefreshPresentation(view_->viewport_id(), refreshed.GetCallback());
  EXPECT_EQ(refreshed.Get(), RefreshOutcome::kRefreshed);
  EXPECT_EQ(Record()->native_presentation_verification,
            workspace::NativePresentationVerification::kVerified);
  EXPECT_EQ(view_->transplant_controller()->pane_count(), 0u);
  ASSERT_TRUE(base::test::RunUntil(
      [&old_host_lifetime] { return !old_host_lifetime; }));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       CommittedRebindCannotSubmitASecondProfileCreation) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  SelectSpace(space_id);
  ExpectLanding(space_id, old_host);

  ProfileAttributesStorage &storage =
      g_browser_process->profile_manager()->GetProfileAttributesStorage();
  const auto count_named = [&storage] {
    return std::ranges::count_if(
        storage.GetAllProfilesAttributesSortedForDisplay(),
        [](ProfileAttributesEntry *entry) {
          return entry->GetName() == u"Committed Rebind Once";
        });
  };
  ASSERT_EQ(count_named(), 0);

  view_->OpenRebindProfileCreationForTesting(space_id);
  base::DictValue request;
  request.Set("type", "profile_create_requested");
  request.Set("generation", 91);
  request.Set("name", "Committed Rebind Once");
  request.Set("rebind_space_id", space_id);
  view_->OnGpuiEvent(EventJson(request.Clone()));

  ASSERT_TRUE(base::test::RunUntil([&] {
    const std::optional<workspace::SpaceRecord> space =
        service_->FindSpace(space_id);
    return space && space->profile_key.value() != profile_key_;
  }));
  ASSERT_EQ(count_named(), 1);
  const std::string committed_profile =
      service_->FindSpace(space_id)->profile_key.value();

  // The committed callback remains terminal until the sheet-close event; an
  // immediate duplicate submit cannot create a second Chromium profile.
  request.Set("generation", 92);
  view_->OnGpuiEvent(EventJson(request.Clone()));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(count_named(), 1);
  EXPECT_EQ(service_->FindSpace(space_id)->profile_key.value(),
            committed_profile);

  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_closed"));
  request.Set("generation", 93);
  view_->OnGpuiEvent(EventJson(std::move(request)));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(count_named(), 1);
  EXPECT_EQ(service_->FindSpace(space_id)->profile_key.value(),
            committed_profile);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    RebindUnverifiedDetachIsReportedQuarantinedAndRecoverable) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *old_host = AddBoundSpace(space_id);
  ASSERT_NE(old_host, nullptr);
  SelectSpace(space_id);
  ExpectLanding(space_id, old_host);

  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(u"Rebind Unverified",
                                          /*icon_index=*/0, /*is_hidden=*/false,
                                          profile_created.GetCallback());
  Profile *new_profile = profile_created.Get();
  ASSERT_NE(new_profile, nullptr);

  service_->FailNextReplaceAndDetachForTesting();
  base::test::TestFuture<RebindSpaceProfileResult> rebound;
  service_->RebindSpaceProfile(space_id,
                               new_profile->GetBaseName().AsUTF8Unsafe(),
                               rebound.GetCallback());
  const RebindSpaceProfileResult result = rebound.Get();
  ASSERT_EQ(result.status, Status::kOk);
  ASSERT_EQ(result.outcome, RebindOutcome::kCommittedWithDegradation);
  ASSERT_TRUE(result.profile_binding_committed);
  ASSERT_EQ(result.affected_viewports.size(), 1u);
  EXPECT_TRUE(result.affected_viewports[0].landing_presented);
  EXPECT_FALSE(result.affected_viewports[0].native_verified);
  EXPECT_NE(BrowserView::GetBrowserViewForBrowser(old_host), nullptr);

  const ViewportRecord *degraded =
      service_->state().FindViewport(ViewportId(view_->viewport_id()));
  ASSERT_NE(degraded, nullptr);
  EXPECT_EQ(degraded->native_presentation_verification,
            workspace::NativePresentationVerification::kUnverified);
  const TangentInvariantResult unverified = TangentInvariants::Check();
  EXPECT_FALSE(unverified.ok());
  EXPECT_TRUE(
      std::ranges::any_of(unverified.errors, [](const std::string &error) {
        return error.find("native presentation is unverified") !=
               std::string::npos;
      }));

  base::test::TestFuture<RefreshOutcome> refreshed;
  service_->RefreshPresentation(view_->viewport_id(), refreshed.GetCallback());
  EXPECT_EQ(refreshed.Get(), RefreshOutcome::kRefreshed);
  EXPECT_EQ(service_->state()
                .FindViewport(ViewportId(view_->viewport_id()))
                ->native_presentation_verification,
            workspace::NativePresentationVerification::kVerified);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    RealProfileCreationStoresTrimmedNameOpensNoBrowserAndFiltersOmitted) {
  auto browser_count = [] {
    size_t count = 0;
    for (BrowserWindowInterface *ignored : GetAllBrowserWindowInterfaces()) {
      static_cast<void>(ignored);
      ++count;
    }
    return count;
  };
  ProfileManager *manager = g_browser_process->profile_manager();
  ASSERT_NE(manager, nullptr);
  ProfileAttributesStorage &storage = manager->GetProfileAttributesStorage();
  // Drain fixture startup so an unrelated deferred Tangent host cannot race
  // the Browser-count receipt below.
  base::RunLoop().RunUntilIdle();
  const size_t before_browsers = browser_count();
  const uint64_t projection_before =
      view_->profile_projection_revision_for_testing();

  view_->OnGpuiEvent(DraftOpenedEvent(17));
  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_opened"));
  const size_t catalog_before_nested_submit =
      service_->CatalogSnapshot().spaces.size();
  base::ListValue blocked_colors;
  blocked_colors.Append("#123456");
  base::DictValue blocked_submit;
  blocked_submit.Set("type", "space_create_submitted");
  blocked_submit.Set("generation", 17);
  blocked_submit.Set("name", "Must not commit underneath");
  blocked_submit.Set("icon", "phosphor:house");
  blocked_submit.Set("profile_key", profile_key_);
  blocked_submit.Set("colors", std::move(blocked_colors));
  blocked_submit.Set("grain", 0.0);
  blocked_submit.Set("appearance", 0);
  blocked_submit.Set("translucency", 0.0);
  view_->OnGpuiEvent(EventJson(std::move(blocked_submit)));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(service_->CatalogSnapshot().spaces.size(),
            catalog_before_nested_submit);
  EXPECT_FALSE(view_->ProfileCreationCallbackActiveForTesting());

  base::DictValue profile_request;
  profile_request.Set("type", "profile_create_requested");
  profile_request.Set("generation", 73);
  profile_request.Set("name", "  Tangent Profile Exact  ");
  profile_request.Set("draft_generation", 17);
  view_->OnGpuiEvent(EventJson(std::move(profile_request)));

  ProfileAttributesEntry *created = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    for (ProfileAttributesEntry *entry :
         storage.GetAllProfilesAttributesSortedForDisplay()) {
      if (entry->GetName() == u"Tangent Profile Exact") {
        created = entry;
        return true;
      }
    }
    return false;
  }));
  ASSERT_NE(created, nullptr);
  EXPECT_GT(view_->profile_projection_revision_for_testing(),
            projection_before);
  EXPECT_EQ(browser_count(), before_browsers);
  const std::string created_key = created->GetPath().BaseName().AsUTF8Unsafe();
  EXPECT_TRUE(std::ranges::contains(view_->VisibleProfileKeysForTesting(),
                                    created_key));

  created->SetIsOmitted(true);
  EXPECT_FALSE(std::ranges::contains(view_->VisibleProfileKeysForTesting(),
                                     created_key));
  created->SetIsOmitted(false);

  // Chromium reports creation failure only as a null callback result.
  view_->InvokeDraftProfileCreationCallbackForTesting(
      /*sheet_generation=*/81, /*draft_generation=*/17, nullptr,
      /*close_before_callback=*/false);
  EXPECT_FALSE(view_->ProfileCreationCallbackActiveForTesting());
  // Closing after submit invalidates the callback generation. A late success
  // may leave its real profile intact but cannot target the abandoned draft.
  view_->InvokeDraftProfileCreationCallbackForTesting(
      /*sheet_generation=*/82, /*draft_generation=*/17,
      manager->GetProfileByPath(created->GetPath()),
      /*close_before_callback=*/true);
  EXPECT_FALSE(view_->ProfileCreationCallbackActiveForTesting());

  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_closed"));
  view_->OnGpuiEvent(TypedEvent("space_draft_closed"));

  // Projection freshness belongs to ProfileAttributesStorage observation, not
  // to the command callback that happened to create the first profile. Add a
  // late storage entry after every FTUX generation is closed and require an
  // independent projection receipt. Extra visible windows and internal hosts
  // must not multiply this process-global push.
  ASSERT_NE(AddViewport(), nullptr);
  ASSERT_NE(AddViewport(), nullptr);
  base::RunLoop().RunUntilIdle();
  const uint64_t late_projection_before =
      view_->profile_projection_revision_for_testing();
  size_t profile_pushes = 0;
  size_t space_pushes = 0;
  SetProfilesPushCallbackForTesting(base::BindRepeating(
      [](size_t *count, size_t) { ++*count; }, &profile_pushes));
  SetSpacesPushCallbackForTesting(base::BindRepeating(
      [](size_t *count, size_t) { ++*count; }, &space_pushes));
  const base::FilePath late_path =
      created->GetPath().DirName().AppendASCII("Profile Projection Late");
  ProfileAttributesInitParams late;
  late.profile_path = late_path;
  late.profile_name = u"Late Projection";
  storage.AddProfile(std::move(late));
  SetProfilesPushCallbackForTesting({});
  SetSpacesPushCallbackForTesting({});
  EXPECT_EQ(profile_pushes, 1u)
      << "one ProfileAttributesStorage mutation has one process projection";
  EXPECT_EQ(space_pushes, 0u)
      << "spaces carry profile keys, never copied profile-name conclusions";
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view_->profile_projection_revision_for_testing() >
           late_projection_before;
  }));
  EXPECT_TRUE(std::ranges::contains(view_->VisibleProfileKeysForTesting(),
                                    late_path.BaseName().AsUTF8Unsafe()));
  storage.RemoveProfile(late_path);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ProfileCreationPolicyDenialCreatesNothing) {
  ProfileAttributesStorage &storage =
      g_browser_process->profile_manager()->GetProfileAttributesStorage();
  const size_t before =
      storage.GetAllProfilesAttributesSortedForDisplay().size();
  PrefService *local_state = g_browser_process->local_state();
  const bool previous =
      local_state->GetBoolean(prefs::kBrowserAddPersonEnabled);
  local_state->SetBoolean(prefs::kBrowserAddPersonEnabled, false);

  view_->OnGpuiEvent(DraftOpenedEvent(19));
  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_opened"));
  base::DictValue denied_request;
  denied_request.Set("type", "profile_create_requested");
  denied_request.Set("generation", 91);
  denied_request.Set("name", "Denied Profile");
  denied_request.Set("draft_generation", 19);
  view_->OnGpuiEvent(EventJson(std::move(denied_request)));
  base::RunLoop().RunUntilIdle();

  EXPECT_EQ(storage.GetAllProfilesAttributesSortedForDisplay().size(), before);
  local_state->SetBoolean(prefs::kBrowserAddPersonEnabled, previous);
  view_->OnGpuiEvent(TypedEvent("profile_creation_sheet_closed"));
  view_->OnGpuiEvent(TypedEvent("space_draft_closed"));
}

// one startup-space fact. It used to be two: the focused viewport's
// space at runtime, and a default frozen at catalog init that a window opened
// with nothing focused (the Dock) fell back to. Any focused viewport counted,
// so a focused Incognito window offered its ephemeral SpaceId.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       StartupSpaceIsTheLastFocusedDurableSpace) {
  const std::string first = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string second = base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(first), nullptr);
  ASSERT_NE(AddBoundSpace(second), nullptr);
  base::test::TestFuture<Status> focused;
  service_->SetFocusedViewport(view_->viewport_id(), focused.GetCallback());
  ASSERT_EQ(focused.Get(), Status::kOk);
  SelectSpace(first);
  EXPECT_EQ(service_->InitialSpaceId(), first);
  SelectSpace(second);
  EXPECT_EQ(service_->InitialSpaceId(), second);

  // Every window loses focus, as when the last window closes and the Dock
  // opens a new one: the last focused space stands.
  base::test::TestFuture<Status> cleared;
  service_->ClearFocusedViewport(view_->viewport_id(), cleared.GetCallback());
  ASSERT_EQ(cleared.Get(), Status::kOk);
  EXPECT_EQ(service_->InitialSpaceId(), second);

  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  auto *incognito_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(incognito));
  ASSERT_NE(incognito_view, nullptr);
  incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const std::string ephemeral =
      service_->CommittedSpaceId(incognito_view->viewport_id());
  ASSERT_FALSE(ephemeral.empty());
  base::test::TestFuture<Status> incognito_focused;
  service_->SetFocusedViewport(incognito_view->viewport_id(),
                               incognito_focused.GetCallback());
  ASSERT_EQ(incognito_focused.Get(), Status::kOk);
  EXPECT_EQ(service_->InitialSpaceId(), second);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OnlyAnIncognitoWindowIsSealed) {
  std::vector<uintptr_t> sealed_handles;
  SetSealPushCallbackForTesting(base::BindRepeating(
      [](std::vector<uintptr_t> *handles, uintptr_t handle) {
        handles->push_back(handle);
      },
      &sealed_handles));

  // A durable window never seals, whatever it displays.
  view_->SyncSpaceWindowStateToGpui();
  EXPECT_TRUE(sealed_handles.empty());

  // GPUI creates an Incognito window sealed. Its viewport init used to sync
  // space state before the ephemeral space committed, and that sync sent an
  // unseal that reopened every durable surface. The seal is now
  // one-way: the only seal pushes name this window, after its space commits.
  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  auto *incognito_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(incognito));
  ASSERT_NE(incognito_view, nullptr);
  incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const std::string space_id =
      service_->CommittedSpaceId(incognito_view->viewport_id());
  ASSERT_FALSE(space_id.empty());
  sealed_handles.clear();
  incognito_view->SyncSpaceWindowStateToGpui();
  ASSERT_EQ(sealed_handles.size(), 1u);
  const uintptr_t incognito_handle = sealed_handles.front();
  EXPECT_NE(incognito_handle, 0u);

  sealed_handles.clear();
  view_->SyncSpaceWindowStateToGpui();
  EXPECT_TRUE(sealed_handles.empty());
  SetSealPushCallbackForTesting({});
  ExpectSystemInvariants();
}

// a window whose tab another window took shows RemoteActive. Its URL
// bar used to keep the lost tab's URL, because only an empty-state space
// cleared it and RemoteActive is not one.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       AWindowThatLostItsTabClearsItsUrlBar) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab_id =
      AddTab(host, /*foreground=*/true, GURL("data:text/html,lost-tab"));
  content::WebContents *contents =
      host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  SelectSpace(space_id);
  SelectTab(tab_id);
  ExpectSingle(space_id, tab_id, host);

  std::vector<std::pair<uintptr_t, std::string>> pushes;
  SetPagePushCallbackForTesting(base::BindRepeating(
      [](std::vector<std::pair<uintptr_t, std::string>> *out, uintptr_t handle,
         const std::string &url,
         uint8_t /*security_level*/) { out->emplace_back(handle, url); },
      &pushes));
  view_->tabs_projection().SyncTabs();
  ASSERT_EQ(pushes.size(), 1u);
  const uintptr_t handle = pushes.front().first;
  ASSERT_FALSE(pushes.front().second.empty());

  TangentBrowserView *taker = AddViewport();
  base::test::TestFuture<SelectionOutcome> taker_space;
  service_->SelectSpace(taker->viewport_id(), space_id,
                        taker_space.GetCallback());
  ASSERT_EQ(taker_space.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> taken;
  service_->SelectTab(taker->viewport_id(), TabTarget(tab_id),
                      taken.GetCallback());
  ASSERT_EQ(taken.Get(), TabSelectionOutcome::kSelected);
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(view_->ProjectCommittedSurfaceForTesting(),
            TangentBrowserView::CommittedSurface::kRemoteActive);

  pushes.clear();
  view_->tabs_projection().SyncTabs();
  const auto own = std::ranges::find_if(
      pushes, [&](const auto &push) { return push.first == handle; });
  ASSERT_NE(own, pushes.end());
  EXPECT_EQ(own->second, std::string());

  SetPagePushCallbackForTesting({});
  ExpectSystemInvariants();
}

// quit asks a hidden tab's beforeunload in a window. The quit scan
// admits the hidden host's tab, the gateway moves the window to the tab's
// space and shows it, and only then does the handler run. Staying cancels
// the quit. Before PX-4 the hidden host reported no beforeunload work and the
// tab closed without asking.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       QuitAsksAHiddenTabsBeforeUnloadInAWindow) {
  const std::string shown_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string hidden_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(shown_space), nullptr);
  Browser *hidden_host = AddBoundSpace(hidden_space);
  ASSERT_NE(hidden_host, nullptr);
  const std::string tab_id = AddTab(
      hidden_host, /*foreground=*/true,
      GURL("data:text/html,<script>addEventListener('beforeunload', e => {"
           "e.preventDefault(); e.returnValue = '';});</script>hidden"));
  content::WebContents *contents =
      hidden_host->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(content::WaitForLoadStop(contents));
  content::PrepContentsForBeforeUnloadTest(contents);
  SelectSpace(shown_space);
  ASSERT_EQ(service_->CommittedSpaceId(view_->viewport_id()), shown_space);

  // Outside quit, the hidden-host gate still holds.
  UnloadController *unload = UnloadController::From(hidden_host);
  EXPECT_FALSE(unload->TabsNeedBeforeUnloadFired());

  base::test::TestFuture<bool> confirmed;
  ASSERT_TRUE(unload->RunBeforeUnloadForShutdown(
      /*skip_beforeunload=*/false, confirmed.GetRepeatingCallback()));
  // beforeunload is always app-modal, the native alert on macOS
  // (TabModalDialogManager::RunBeforeUnloadDialog); the tab-modal manager
  // never shows it.
  javascript_dialogs::AppModalDialogController *dialog =
      ui_test_utils::WaitForAppModalDialog();
  ASSERT_NE(dialog, nullptr);
  EXPECT_TRUE(dialog->is_before_unload_dialog());

  // The handler ran with its tab shown in the window.
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), hidden_space);
  ExpectSingle(hidden_space, tab_id, hidden_host);

  dialog->view()->CancelAppModalDialog();
  EXPECT_FALSE(confirmed.Get());
  ExpectSystemInvariants();

  // Quitting again asks again, and leaving confirms the close. The handler
  // stays armed after a stay, so without this the harness's own quit would
  // ask it with nobody to answer.
  base::test::TestFuture<bool> left;
  ASSERT_TRUE(unload->RunBeforeUnloadForShutdown(
      /*skip_beforeunload=*/false, left.GetRepeatingCallback()));
  dialog = ui_test_utils::WaitForAppModalDialog();
  ASSERT_NE(dialog, nullptr);
  EXPECT_TRUE(dialog->is_before_unload_dialog());
  dialog->view()->AcceptAppModalDialog();
  EXPECT_TRUE(left.Get());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       IncognitoViewportCreatesAndClosesASplit) {
  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  ASSERT_TRUE(incognito->GetProfile()->IsOffTheRecord());
  auto *incognito_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(incognito));
  ASSERT_NE(incognito_view, nullptr);
  incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const std::string viewport_id = incognito_view->viewport_id();
  const std::string space_id = service_->CommittedSpaceId(viewport_id);
  ASSERT_FALSE(space_id.empty());
  ASSERT_EQ(service_->SpaceHostBrowser(space_id), incognito);

  // An Incognito space's key is its runtime key, never the base name the
  // split backend used to compare against; that compare refused every
  // Incognito split before reaching the tab strip.
  const workspace::ProfileKey runtime_key(
      ProfileRuntimeKey(incognito->GetProfile()));
  ASSERT_NE(runtime_key.value(), profile_key_);
  const std::string first_tab = AddTab(incognito, /*foreground=*/true);
  const std::string second_tab = AddTab(incognito, /*foreground=*/false);
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(viewport_id,
                      workspace::TabTarget{runtime_key, TabId(first_tab)},
                      selected.GetCallback());
  ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);

  base::test::TestFuture<TabSelectionOutcome> split;
  service_->CreateSplit(viewport_id,
                        workspace::TabTarget{runtime_key, TabId(second_tab)},
                        split.GetCallback());
  ASSERT_EQ(split.Get(), TabSelectionOutcome::kSelected);
  TabStripModel *model = incognito->tab_strip_model();
  const int first_index = model->GetIndexOfWebContents(
      service_->DisplayedContents(viewport_id));
  ASSERT_NE(first_index, TabStripModel::kNoTab);
  const std::optional<split_tabs::SplitTabId> split_id =
      model->GetSplitForTab(first_index);
  ASSERT_TRUE(split_id.has_value());
  const ViewportRecord *record =
      service_->state().FindViewport(ViewportId(viewport_id));
  ASSERT_NE(record, nullptr);
  ASSERT_TRUE(record->displayed);
  ASSERT_NE(std::get_if<DisplayedSplit>(&*record->displayed), nullptr);

  base::test::TestFuture<TabSelectionOutcome> closed;
  service_->CloseSplit(viewport_id,
                       workspace::TabTarget{runtime_key, TabId(first_tab)},
                       closed.GetCallback());
  ASSERT_EQ(closed.Get(), TabSelectionOutcome::kSelected);
  for (int index = 0; index < model->count(); ++index) {
    EXPECT_FALSE(model->GetSplitForTab(index).has_value());
  }
  record = service_->state().FindViewport(ViewportId(viewport_id));
  ASSERT_NE(record, nullptr);
  ASSERT_TRUE(record->displayed);
  EXPECT_NE(std::get_if<DisplayedTab>(&*record->displayed), nullptr);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       IncognitoWindowUsesTangentChrome) {
  base::RunLoop().RunUntilIdle();
  size_t regular_tabs_before = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(
      base::BindRepeating([](size_t *count, size_t pushed) { *count = pushed; },
                          &regular_tabs_before));
  view_->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  ASSERT_NE(regular_tabs_before, std::numeric_limits<size_t>::max());

  base::FilePath user_data_dir;
  ASSERT_TRUE(base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir));
  const base::FilePath spaces_path = user_data_dir.Append("TangentSpaces.json");
  const std::optional<std::string> spaces_before =
      ReadOptionalFile(spaces_path);
  bookmarks::BookmarkModel *durable_bookmarks =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  ASSERT_NE(durable_bookmarks, nullptr);
  ASSERT_TRUE(durable_bookmarks->loaded());
  const size_t bookmark_nodes_before =
      durable_bookmarks->GetTotalNumberOfUrlsAndFoldersIncludingManagedNodes();
  const size_t durable_space_count = service_->CatalogSnapshot().spaces.size();

  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  ASSERT_TRUE(incognito->GetProfile()->IsOffTheRecord());
  BrowserView *incognito_view =
      BrowserView::GetBrowserViewForBrowser(incognito);
  ASSERT_NE(incognito_view, nullptr);
  TangentBrowserView *tangent_incognito_view =
      views::AsViewClass<TangentBrowserView>(incognito_view);
  ASSERT_NE(tangent_incognito_view, nullptr);
  EXPECT_EQ(GetInternalBrowserRole(incognito->GetSessionID().id()),
            InternalBrowserRole::kEphemeralViewport);
  extensions::BrowserExtensionWindowController *physical_controller =
      extensions::BrowserExtensionWindowController::From(incognito);
  ASSERT_NE(physical_controller, nullptr);
  bool physical_controller_listed = false;
  for (extensions::WindowController *controller :
       *extensions::WindowControllerList::GetInstance()) {
    physical_controller_listed |= controller == physical_controller;
  }
  EXPECT_FALSE(physical_controller_listed);
  ASSERT_NE(incognito->tab_strip_model()->GetActiveWebContents(), nullptr);
  EXPECT_EQ(
      incognito->tab_strip_model()->GetActiveWebContents()->GetBrowserContext(),
      incognito->GetProfile());
  tangent_incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  size_t incognito_tabs = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t *count, size_t pushed) { *count = pushed; }, &incognito_tabs));
  tangent_incognito_view->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  EXPECT_EQ(incognito_tabs,
            static_cast<size_t>(incognito->tab_strip_model()->count()));
  size_t regular_tabs_while_incognito = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(
      base::BindRepeating([](size_t *count, size_t pushed) { *count = pushed; },
                          &regular_tabs_while_incognito));
  view_->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  EXPECT_EQ(regular_tabs_while_incognito, regular_tabs_before);

  const std::string viewport_id = tangent_incognito_view->viewport_id();
  const std::string space_id = service_->CommittedSpaceId(viewport_id);
  ASSERT_FALSE(space_id.empty());
  const std::optional<workspace::SpaceRecord> ephemeral =
      service_->FindSpace(space_id);
  ASSERT_TRUE(ephemeral);
  EXPECT_EQ(ephemeral->lifetime, workspace::SpaceLifetime::kEphemeral);
  EXPECT_EQ(ephemeral->ephemeral_owner, workspace::ViewportId(viewport_id));
  EXPECT_EQ(ephemeral->profile_key.value(),
            ProfileRuntimeKey(incognito->GetProfile()));
  EXPECT_NE(ephemeral->profile_key.value(), profile_key_);
  ASSERT_TRUE(ephemeral->host);
  EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                *ephemeral->host),
            incognito);
  EXPECT_EQ(service_->CatalogSnapshot().spaces.size(), durable_space_count + 1);
  const base::Uuid uuid = base::Uuid::ParseLowercase(space_id);
  ASSERT_TRUE(uuid.is_valid());
  TangentSavedTabBridge *otr_saved_bridge =
      TangentSavedTabBridge::GetForProfile(incognito->GetProfile());
  EXPECT_EQ(otr_saved_bridge, nullptr);
  // Adversarial probe: if the OTR gateway is accidentally opened, exercise
  // the first durable mutation so the authority-count assertion below proves
  // the no-write claim rather than passing vacuously.
  if (otr_saved_bridge) {
    EXPECT_TRUE(otr_saved_bridge->AddRow(
        uuid, "Incognito", GURL("https://sealed-write.invalid/"), u"forbidden",
        std::nullopt, base::Uuid::GenerateRandomV4()));
  }
  EXPECT_EQ(SessionServiceFactory::GetForProfile(incognito->GetProfile()),
            nullptr);
  EXPECT_EQ(TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                incognito->GetProfile()),
            nullptr);

  const std::optional<LogicalWindowSnapshot> incognito_logical =
      ExtensionTopology::GetInstance()->WindowForSpaceAndProfile(
          SpaceUuid(uuid), incognito->GetProfile());
  ASSERT_TRUE(incognito_logical);
  EXPECT_FALSE(ExtensionTopology::GetInstance()->WindowForSpaceAndProfile(
      SpaceUuid(uuid), browser()->GetProfile()));
  const std::string regular_space_id =
      service_->CommittedSpaceId(view_->viewport_id());
  const base::Uuid regular_uuid = base::Uuid::ParseLowercase(regular_space_id);
  ASSERT_TRUE(regular_uuid.is_valid());
  const std::optional<LogicalWindowSnapshot> regular_logical =
      ExtensionTopology::GetInstance()->WindowForSpaceAndProfile(
          SpaceUuid(regular_uuid), browser()->GetProfile());
  ASSERT_TRUE(regular_logical);

  const auto contains_window = [](const base::ListValue &windows, int id) {
    return std::ranges::any_of(windows, [id](const base::Value &value) {
      return value.is_dict() &&
             value.GetDict().FindInt(extension_misc::kId).value_or(-1) == id;
    });
  };
  const auto window_values = [](Profile *profile, bool include_incognito) {
    return TangentExtensionApi::CreateAllWindowValues(
        profile, include_incognito, /*extension=*/nullptr,
        extensions::WindowController::kDontPopulateTabs,
        extensions::mojom::ContextType::kUnspecified);
  };
  const base::ListValue regular_split =
      window_values(browser()->GetProfile(), /*include_incognito=*/false);
  const base::ListValue regular_spanning =
      window_values(browser()->GetProfile(), /*include_incognito=*/true);
  const base::ListValue otr_split =
      window_values(incognito->GetProfile(), /*include_incognito=*/false);
  EXPECT_FALSE(contains_window(regular_split, incognito_logical->id.value()));
  EXPECT_TRUE(contains_window(regular_spanning, incognito_logical->id.value()));
  EXPECT_TRUE(contains_window(otr_split, incognito_logical->id.value()));
  EXPECT_FALSE(contains_window(otr_split, regular_logical->id.value()));
  EXPECT_EQ(ReadOptionalFile(spaces_path), spaces_before);
  EXPECT_EQ(
      durable_bookmarks->GetTotalNumberOfUrlsAndFoldersIncludingManagedNodes(),
      bookmark_nodes_before);

  incognito->GetWindow()->Close();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return service_->FindSpace(space_id) == std::nullopt; }));
  EXPECT_FALSE(
      ExtensionTopology::GetInstance()->WindowById(incognito_logical->id));
  EXPECT_EQ(service_->CatalogSnapshot().spaces.size(), durable_space_count);
  EXPECT_EQ(ReadOptionalFile(spaces_path), spaces_before);
  EXPECT_EQ(
      durable_bookmarks->GetTotalNumberOfUrlsAndFoldersIncludingManagedNodes(),
      bookmark_nodes_before);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GuestModeIsNotAProductEntryPoint) {
  EXPECT_FALSE(profiles::IsGuestModeEnabled());
  EXPECT_FALSE(profiles::IsGuestModeEnabled(*browser()->GetProfile()));
  const size_t browser_count = GetAllBrowserWindowInterfaces().size();
  base::test::TestFuture<BrowserWindowInterface *> switched;
  profiles::SwitchToGuestProfile(switched.GetCallback());
  EXPECT_EQ(switched.Get(), nullptr);
  EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), browser_count);
  base::RunLoop().RunUntilIdle();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumProfilePickerAndMacMenuAreUnreachable) {
  base::RunLoop().RunUntilIdle();
  ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(
      ProfilePicker::EntryPoint::kProfileMenuManageProfiles));
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(ProfilePicker::IsOpen());
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_PROFILE_MAIN_MENU], nil);
  ProfilePicker::Hide();
  base::RunLoop().RunUntilIdle();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumProfileAndGoogleAccountCommandsAreDisabled) {
  base::RunLoop().RunUntilIdle();
  for (int command : {
           IDC_PROFILE_MENU_IN_APP_MENU,
           IDC_SHOW_AVATAR_MENU,
           IDC_CLOSE_PROFILE,
           IDC_ADD_NEW_PROFILE,
           IDC_MANAGE_CHROME_PROFILES,
           IDC_MANAGE_GOOGLE_ACCOUNT,
           IDC_SHOW_SIGNIN,
           IDC_SHOW_SIGNIN_WHEN_PAUSED,
           IDC_TURN_ON_SYNC,
           IDC_SHOW_SYNC_SETTINGS,
           IDC_SHOW_SYNC_PASSPHRASE_DIALOG,
           IDC_RECENT_TABS_LOGIN_FOR_DEVICE_TABS,
       }) {
    EXPECT_FALSE(chrome::IsCommandEnabled(browser(), command)) << command;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumProfileMenusAndAvatarButtonAreAbsent) {
  base::RunLoop().RunUntilIdle();
  AppMenuModel app_menu(/*accelerator_provider=*/nullptr, browser());
  app_menu.Init();
  EXPECT_FALSE(
      app_menu.GetIndexOfCommandId(IDC_PROFILE_MENU_IN_APP_MENU).has_value());

  BrowserView *browser_view = BrowserView::GetBrowserViewForBrowser(browser());
  ASSERT_NE(browser_view, nullptr);
  ASSERT_NE(browser_view->toolbar(), nullptr);
  AvatarToolbarButton *avatar =
      browser_view->toolbar()->avatar_toolbar_button();
  ASSERT_NE(avatar, nullptr);
  EXPECT_FALSE(avatar->GetVisible());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumBookmarkAndDownloadCommandsAndMenusAreAbsent) {
  base::RunLoop().RunUntilIdle();
  for (int command : {
           IDC_SHOW_BOOKMARK_BAR,
           IDC_SHOW_BOOKMARK_MANAGER,
           IDC_SHOW_BOOKMARK_SIDE_PANEL,
           IDC_BOOKMARK_ALL_TABS,
           IDC_SHOW_DOWNLOADS,
       }) {
    EXPECT_FALSE(chrome::IsCommandEnabled(browser(), command)) << command;
  }

  AppMenuModel app_menu(/*accelerator_provider=*/nullptr, browser());
  app_menu.Init();
  for (int command : {
           IDC_BOOKMARKS_MENU,
           IDC_SHOW_BOOKMARK_BAR,
           IDC_SHOW_BOOKMARK_MANAGER,
           IDC_SHOW_BOOKMARK_SIDE_PANEL,
           IDC_BOOKMARK_ALL_TABS,
           IDC_SHOW_DOWNLOADS,
       }) {
    EXPECT_FALSE(app_menu.GetIndexOfCommandId(command).has_value()) << command;
  }

  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_BOOKMARKS_MENU], nil);
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_SHOW_BOOKMARK_BAR], nil);
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_SHOW_BOOKMARK_MANAGER], nil);
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_BOOKMARK_ALL_TABS], nil);
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_SHOW_DOWNLOADS], nil);

  BrowserView *browser_view = BrowserView::GetBrowserViewForBrowser(browser());
  ASSERT_NE(browser_view, nullptr);
  EXPECT_FALSE(WindowFeatureController::From(browser())->SupportsWindowFeature(
      WindowFeatureController::WindowFeature::kFeatureBookmarkBar));
  EXPECT_FALSE(browser_view->IsBookmarkBarVisible());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumBookmarkNtpAndDownloadWebUIsAreUnregistered) {
  base::RunLoop().RunUntilIdle();
  content::WebUIConfigMap &configs = content::WebUIConfigMap::GetInstance();
  const std::vector<content::WebUIConfigInfo> registered_configs =
      configs.GetWebUIConfigList(browser()->GetProfile());
  auto is_registered = [&registered_configs](const char *url) {
    const url::Origin origin = url::Origin::Create(GURL(url));
    return std::any_of(registered_configs.begin(), registered_configs.end(),
                       [&origin](const content::WebUIConfigInfo &config) {
                         return config.origin == origin;
                       });
  };
  for (const char *url : {
           "chrome://bookmarks/",
           "chrome://bookmarks-side-panel.top-chrome/",
           "chrome://downloads/",
           "chrome://newtab/",
           "chrome://new-tab-page/",
           "chrome://new-tab-page-third-party/",
           "chrome://newtab-footer/",
       }) {
    EXPECT_FALSE(is_registered(url)) << url;
    EXPECT_EQ(configs.GetConfig(browser()->GetProfile(), GURL(url)), nullptr)
        << url;
  }

  for (std::string_view host : {"bookmarks", "downloads", "newtab",
                                "new-tab-page", "new-tab-page-third-party"}) {
    EXPECT_FALSE(std::ranges::any_of(chrome::ChromeURLHosts(),
                                     [host](base::cstring_view listed) {
                                       return std::string_view(listed) == host;
                                     }))
        << host;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       RetainedWebPageCannotOpenRemovedChromiumSurfaces) {
  // The page lives where every page does, in the shown space's host.
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  AddTab(host, /*foreground=*/true, GURL(chrome::kChromeUIHistoryURL));
  content::WebContents *source = host->tab_strip_model()->GetWebContentsAt(
      host->tab_strip_model()->count() - 1);
  ASSERT_NE(source, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(source));

  for (const char *url : {
           "chrome://bookmarks/",
           "chrome://downloads/",
           "chrome://newtab/",
           "chrome://new-tab-page/",
       }) {
    content::WebContentsAddedObserver added;
    ASSERT_TRUE(
        content::ExecJs(source, base::StringPrintf("window.open('%s')", url)));
    content::WebContents *opened = added.GetWebContents();
    ASSERT_NE(opened, nullptr) << url;
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(opened->GetWebUI(), nullptr) << url;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       IncognitoStartsWithoutChromiumNewTabPage) {
  chrome::NewIncognitoWindow(browser()->GetProfile());
  Browser *incognito = nullptr;
  for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
    Browser *candidate = tangent::BrowserForInterface(window);
    if (candidate && candidate->GetProfile()->IsIncognitoProfile()) {
      incognito = candidate;
      break;
    }
  }
  ASSERT_NE(incognito, nullptr);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(incognito->tab_strip_model()->count(), 0);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OpenLinkInProfileContextMenuIsUnreachable) {
  base::RunLoop().RunUntilIdle();
  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(u"Context Menu Target",
                                          /*icon_index=*/0,
                                          /*is_hidden=*/false,
                                          profile_created.GetCallback());
  Profile *secondary = profile_created.Get();
  ASSERT_NE(secondary, nullptr);
  ProfileAttributesEntry *entry =
      g_browser_process->profile_manager()
          ->GetProfileAttributesStorage()
          .GetProfileAttributesWithPath(secondary->GetPath());
  ASSERT_NE(entry, nullptr);
  entry->SetActiveTimeToNow();
  Browser *secondary_browser = BrowserForInterface(CreateBrowser(secondary));
  ASSERT_NE(secondary_browser, nullptr);
  secondary_browser->GetWindow()->Show();
  secondary_browser->GetWindow()->Activate();
  base::RunLoop().RunUntilIdle();

  content::ContextMenuParams params;
  params.page_url = GURL("https://example.test/");
  params.frame_url = params.page_url;
  params.link_url = GURL("https://linked.example/");
  params.unfiltered_link_url = params.link_url;
  std::unique_ptr<TestRenderViewContextMenu> menu =
      std::make_unique<TestRenderViewContextMenu>(*browser()
                                                       ->tab_strip_model()
                                                       ->GetActiveWebContents()
                                                       ->GetPrimaryMainFrame(),
                                                  params);
  menu->Init();
  EXPECT_FALSE(menu->IsItemPresent(IDC_CONTENT_CONTEXT_OPENLINKINPROFILE));
  // Chromium 156 dropped IDC_OPEN_LINK_IN_PROFILE_LAST; the block still ends
  // where the next one (smart selection actions) begins.
  EXPECT_FALSE(menu->IsItemInRangePresent(
      IDC_OPEN_LINK_IN_PROFILE_FIRST,
      IDC_CONTENT_CONTEXT_START_SMART_SELECTION_ACTION1 - 1));

  NSMenu *dock_menu = [NSApp.delegate applicationDockMenu:NSApp];
  for (NSMenuItem *item in dock_menu.itemArray) {
    EXPECT_NE(item.action, @selector(switchToProfileFromDock:));
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumProfileSigninAndSyncWebUIsAreUnregistered) {
  base::RunLoop().RunUntilIdle();
  content::WebUIConfigMap &configs = content::WebUIConfigMap::GetInstance();
  const std::vector<content::WebUIConfigInfo> registered_configs =
      configs.GetWebUIConfigList(browser()->GetProfile());
  auto is_registered = [&registered_configs](const char *url) {
    const url::Origin origin = url::Origin::Create(GURL(url));
    return std::any_of(registered_configs.begin(), registered_configs.end(),
                       [&origin](const content::WebUIConfigInfo &config) {
                         return config.origin == origin;
                       });
  };
  for (const char *url : {
           "chrome://profile-picker/",
           "chrome://profile-internals/",
           "chrome://profile-customization/",
           "chrome://intro/",
           "chrome://managed-user-profile-notice/",
           "chrome://signin-error/",
           "chrome://signin-email-confirmation/",
           "chrome://signin-internals/",
           "chrome://dice-web-signin-intercept/",
           "chrome://feature-showcase/",
           "chrome://signout-confirmation/",
           "chrome://sync-confirmation/",
           "chrome://history-sync-optin/",
           "chrome://batch-upload/",
           "chrome://sync-internals/",
       }) {
    EXPECT_FALSE(is_registered(url)) << url;
  }

  for (std::string_view host :
       {"profile-internals", "signin-internals", "sync-internals"}) {
    EXPECT_FALSE(std::ranges::any_of(chrome::ChromeURLHosts(),
                                     [host](base::cstring_view listed) {
                                       return std::string_view(listed) == host;
                                     }))
        << host;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumSettingsProfileAndSyncRoutesAreRejected) {
  base::RunLoop().RunUntilIdle();
  content::WebUIConfigMap &configs = content::WebUIConfigMap::GetInstance();
  EXPECT_NE(configs.GetConfig(browser()->GetProfile(),
                              GURL(chrome::kChromeUISettingsURL)),
            nullptr);
  for (const char *url : {
           "chrome://settings/people",
           "chrome://settings/manageProfile",
           "chrome://settings/account",
           "chrome://settings/googleServices",
           "chrome://settings/signOut",
           "chrome://settings/syncSetup",
           "chrome://settings/syncSetup/advanced",
       }) {
    EXPECT_EQ(configs.GetConfig(browser()->GetProfile(), GURL(url)), nullptr)
        << url;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GoogleAccountConsistencyIsDisabled) {
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(AccountConsistencyModeManager::GetMethodForProfile(
                browser()->GetProfile()),
            signin::AccountConsistencyMethod::kDisabled);
  EXPECT_FALSE(AccountConsistencyModeManager::IsDiceEnabledForProfile(
      browser()->GetProfile()));
  EXPECT_FALSE(AccountConsistencyModeManager::IsMirrorEnabledForProfile(
      browser()->GetProfile()));
}

// HistorySyncPromoIsNotRegistered lived here until 2026-08-03. It booted a
// browser, navigated to chrome://history, and asked the page whether
// `history-sync-promo` had registered.
//
// The promo is removed by a build-time source patch
// (patches/remove-profile-signin-sync-surfaces.py), so nothing imports the
// module and rollup drops it. That makes its absence a property of a BUILT
// ARTIFACT, and scripts/check-signin-surfaces-absent.py now reads the shipped
// bundle directly -- which is both stronger (it proves the code does not ship,
// where a runtime query only proved it did not register on one page load) and
// deterministic.
//
// The navigation was also the single most load-sensitive operation in this
// suite: ~0 ms uncontended, ~15 s under the launcher's six-way parallelism,
// which parked a build-time fact on the timeout. Measured, not assumed --
// standalone this test and its two non-navigating neighbours all ran 5.76-5.80 s.

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncRequiresAnExplicitNonGoogleTransport) {
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(base::CommandLine::ForCurrentProcess()->HasSwitch(
      syncer::kSyncServiceURL));
  EXPECT_FALSE(syncer::IsSyncAllowedByFlag());
  EXPECT_TRUE(syncer::GetSyncServiceURL(*base::CommandLine::ForCurrentProcess(),
                                        version_info::Channel::UNKNOWN)
                  .is_empty());
  EXPECT_EQ(SyncServiceFactory::GetForProfile(browser()->GetProfile()),
            nullptr);

  base::CommandLine google_transport(base::CommandLine::NO_PROGRAM);
  google_transport.AppendSwitchASCII(
      syncer::kSyncServiceURL,
      "https://clients4.google.com/chrome-sync/command/");
  EXPECT_TRUE(syncer::GetSyncServiceURL(google_transport,
                                        version_info::Channel::UNKNOWN)
                  .is_empty());

  base::CommandLine future_transport(base::CommandLine::NO_PROGRAM);
  future_transport.AppendSwitchASCII(
      syncer::kSyncServiceURL,
      "https://sync.example.test/chrome-sync/command/");
  EXPECT_EQ(syncer::GetSyncServiceURL(future_transport,
                                      version_info::Channel::UNKNOWN),
            GURL("https://sync.example.test/chrome-sync/command/"));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       BackingPropertiesChangePushesScaleWithoutResize) {
  // Let deferred startup selection/restore commit before the test closes the
  // only browser; otherwise its posted restore can begin during teardown.
  base::RunLoop().RunUntilIdle();
  std::vector<double> pushed_scales;
  SetBackingScaleCallbackForTesting(
      base::BindRepeating([](std::vector<double> *values,
                             double scale) { values->push_back(scale); },
                          &pushed_scales));
  NSWindow *window =
      browser()->GetWindow()->GetNativeWindow().GetNativeNSWindow();
  EXPECT_NE(window, nil);
  if (window) {
    [NSNotificationCenter.defaultCenter
        postNotificationName:NSWindowDidChangeBackingPropertiesNotification
                      object:window];
  }
  SetBackingScaleCallbackForTesting({});

  ASSERT_EQ(pushed_scales.size(), 1u);
  EXPECT_DOUBLE_EQ(pushed_scales.front(), window.backingScaleFactor);
}

} // namespace

// The section rule itself (Today = live AND unbound) lives in Rust now and is
// unit-tested there (`today_section_tests`). What this covers is the half Rust
// cannot see: that the emitted events actually reach that state.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DroppingADurableRowInTodayLeavesALiveTabAndNoRow) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);

  // Two rows in the same space: one plain saved row, one promoted to a
  // favourite. Both are dropped into Today by the same pair of events.
  const std::string saved_tab = AddTab(space_host, /*foreground=*/false,
                                       GURL("https://saved-to-today.example/"));
  const std::string favorite_tab = AddTab(
      space_host, /*foreground=*/false, GURL("https://fav-to-today.example/"));
  const base::Uuid saved_tab_uuid = base::Uuid::ParseLowercase(saved_tab);
  const base::Uuid favorite_tab_uuid = base::Uuid::ParseLowercase(favorite_tab);

  const base::Uuid saved_row =
      bridge
          ->AddRow(space_uuid, "Test space",
                   GURL("https://saved-to-today.example/"), u"Saved row",
                   std::nullopt, saved_tab_uuid)
          .value();
  const base::Uuid favorite_row =
      bridge
          ->AddRow(space_uuid, "Test space",
                   GURL("https://fav-to-today.example/"), u"Favourite row",
                   std::nullopt, favorite_tab_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, favorite_row.AsLowercaseString()),
                        favorite_tab, /*favorite=*/true,
                        favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  // Precondition, so a later assertion cannot pass because the favourite was
  // never in the favourites host to begin with.
  ASSERT_NE(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      favorite_tab_uuid),
            nullptr);

  // The exact pair `frame/drag.rs` emits for DurableDropAction::
  // MaterializeThenUnsave, in order, for each source in turn.
  const auto drop_in_today = [&](const base::Uuid &row) {
    base::DictValue activated;
    activated.Set("type", "saved_tab_activated");
    activated.Set("target", SavedTargetJson(space_id, row.AsLowercaseString()));
    view_->OnGpuiEvent(EventJson(std::move(activated)));
    base::DictValue removed;
    removed.Set("type", "saved_tab_removed");
    removed.Set("target", SavedTargetJson(space_id, row.AsLowercaseString()));
    view_->OnGpuiEvent(EventJson(std::move(removed)));
    base::RunLoop().RunUntilIdle();
  };
  drop_in_today(saved_row);
  drop_in_today(favorite_row);

  // The durable rows are gone. A surviving row is what put the tab back under
  // Saved: Today membership is "live AND unbound", so un-favouriting alone --
  // the sequence this used to emit for the tile -- moves the row between
  // folders and leaves the tab exactly where the user did not want it.
  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, saved_row).has_value());
  EXPECT_FALSE(bridge->RowForSavedId(space_uuid, favorite_row).has_value());

  // Both instances are live in the SPACE host. The favourite's demotion out of
  // the favourites host is part of the removal transaction; nothing else
  // performs it, which is why removal alone is the whole gesture.
  EXPECT_NE(
      TangentTabId::FindInModel(space_host->tab_strip_model(), saved_tab_uuid),
      nullptr);
  EXPECT_NE(TangentTabId::FindInModel(space_host->tab_strip_model(),
                                      favorite_tab_uuid),
            nullptr);
  EXPECT_EQ(TangentTabId::FindInModel(favorites_host->tab_strip_model(),
                                      favorite_tab_uuid),
            nullptr);
  ExpectSystemInvariants();
}

// The reload glyph's turn is driven by reload-CLASSIFIED load starts and
// nothing else. Every other loading signal keeps working when the
// classification stops arriving -- loading still goes true, the pill still
// breathes -- so the only symptom is a stop-X that sits there for the whole
// load and never twirls. That is exactly how it was reported twice.
//
// It stopped arriving because the observer latched the classification in
// DidStartNavigation for DidStartLoading to read, and content dispatches those
// the other way round: FrameTreeNode::TakeNavigationRequest calls
// DidStartLoading when the NavigationRequest is stored, before
// NavigationRequest::StartNavigation dispatches DidStartNavigation. The latch
// was read before it was written, forever.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ReloadingTheDisplayedTabReportsAReloadClassifiedStart) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  const std::string tab_id = AddTab(space_host, /*foreground=*/true);
  SelectTab(tab_id);
  base::RunLoop().RunUntilIdle();

  content::WebContents *displayed =
      TangentWorkspaceService::GetInstance()->DisplayedContents(
          view_->viewport_id());
  ASSERT_NE(displayed, nullptr);

  // An ordinary navigation is NOT a reload: without this the assertion below
  // could pass off any load start as a twirl.
  const uint64_t before_navigation =
      view_->displayed_reload_starts_for_testing();
  ASSERT_TRUE(content::NavigateToURL(displayed, GURL("about:blank")));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(view_->displayed_reload_starts_for_testing(), before_navigation)
      << "a plain navigation must not be classified as a reload";

  // The production path: the GPUI reload button.
  const uint64_t before_reload = view_->displayed_reload_starts_for_testing();
  view_->OnGpuiEvent(TypedEvent("nav_reload"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view_->displayed_reload_starts_for_testing() > before_reload;
  })) << "reloading the displayed tab must report a reload-classified load "
         "start; without one the glyph never takes its turn";
  ExpectSystemInvariants();
}

// The bar's reload button sends the verb it shows. While it still shows the
// arrow (the first half-second of a load, while the twirl runs) a click must
// reload; only its stop X stops. The host used to re-decide from IsLoading(),
// so a reload click that landed just after a load began silently stopped it.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       TheReloadButtonReloadsWhileLoadingAndOnlyStopStops) {
  embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
      [](const net::test_server::HttpRequest &)
          -> std::unique_ptr<net::test_server::HttpResponse> {
        return std::make_unique<net::test_server::HungResponse>();
      }));
  ASSERT_TRUE(embedded_test_server()->Start());

  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  const std::string tab_id = AddTab(space_host, /*foreground=*/true);
  SelectTab(tab_id);
  base::RunLoop().RunUntilIdle();

  content::WebContents *displayed =
      TangentWorkspaceService::GetInstance()->DisplayedContents(
          view_->viewport_id());
  ASSERT_NE(displayed, nullptr);
  displayed->GetController().LoadURL(embedded_test_server()->GetURL("/hung"),
                                     content::Referrer(),
                                     ui::PAGE_TRANSITION_TYPED, std::string());
  ASSERT_TRUE(base::test::RunUntil([&] { return displayed->IsLoading(); }));

  const uint64_t before_reload = view_->displayed_reload_starts_for_testing();
  view_->OnGpuiEvent(TypedEvent("nav_reload"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view_->displayed_reload_starts_for_testing() > before_reload;
  })) << "a reload click on a loading page must reload, not stop";
  EXPECT_TRUE(displayed->IsLoading());

  view_->OnGpuiEvent(TypedEvent("nav_stop"));
  ASSERT_TRUE(base::test::RunUntil([&] { return !displayed->IsLoading(); }))
      << "the stop X must stop the load";
  ExpectSystemInvariants();
}

// Projection cost must scale LINEARLY in windows, not quadratically. Every
// internal host already owns one headless TangentBrowserView whose BrowserView
// base observes that host's strip. Before 96f98a8, each visible viewport also
// installed a cross-host observer, adding W event sources before the W-window
// fan-out. Collapsing those observers hid the duplication; deleting them is
// the structural fix. The process coalescer remains the bound on event bursts,
// and one owning-host notification now fans out across windows exactly once.
//
// This measures the RATIO between one window and three rather than an absolute
// count, because a single tab add legitimately spans a variable number of tasks
// (strip mutation, navigation start, favicon landing) and the absolute figure
// moves run to run. The ratio does not: linear is ~3x, quadratic is ~9x.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ProjectionCostScalesLinearlyInWindows) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  view_->tabs_projection().SyncTabs();
  base::RunLoop().RunUntilIdle();

  const auto pushes_for_one_added_tab = [&]() {
    size_t pushes = 0;
    SetTabsPushCallbackForTesting(
        base::BindRepeating([](size_t *count, size_t) { ++*count; }, &pushes));
    AddTab(space_host, /*foreground=*/false);
    base::RunLoop().RunUntilIdle();
    SetTabsPushCallbackForTesting({});
    return pushes;
  };

  const size_t one_window = pushes_for_one_added_tab();
  ASSERT_GT(one_window, 0u) << "the baseline must actually project";

  // Three viewports on the same space. None subscribes to the host model; the
  // host's own headless view supplies the one notification and the coalesced
  // fan-out performs one projection per viewport.
  std::vector<TangentBrowserView *> views{view_};
  for (int i = 0; i < 2; ++i) {
    TangentBrowserView *extra = AddViewport();
    ASSERT_NE(extra, nullptr);
    base::test::TestFuture<SelectionOutcome> selected;
    service_->SelectSpace(extra->viewport_id(), space_id,
                          selected.GetCallback());
    (void)selected.Get();
    views.push_back(extra);
  }
  for (TangentBrowserView *view : views) {
    view->tabs_projection().SyncTabs();
  }
  base::RunLoop().RunUntilIdle();

  const size_t three_windows = pushes_for_one_added_tab();
  // Only a CEILING is asserted. Coalescing makes the count sub-linear as often
  // as linear -- more windows means more triggers landing inside the same
  // task, so three windows can legitimately cost FEWER passes than one did
  // (measured: 5 then 3). A lower bound would be asserting an artifact of task
  // timing, not an invariant.
  //
  // Quadratic is what this has to catch: pre-fix, one window cost ~one pass per
  // observer event and three cost nine times that. The ceiling separates 9x
  // from anything the coalesced path produces.
  LOG(INFO) << "projection scaling measurement: one_window=" << one_window
            << " three_windows=" << three_windows;
  EXPECT_LE(three_windows, one_window * 5)
      << three_windows << " projections at three windows vs " << one_window
      << " at one: the fan-out is scaling worse than linearly";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GlobalSpaceCatalogPushHasOneProcessGateway) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  ASSERT_NE(AddViewport(), nullptr);
  ASSERT_NE(AddViewport(), nullptr);
  base::RunLoop().RunUntilIdle();

  size_t pushes = 0;
  SetSpacesPushCallbackForTesting(
      base::BindRepeating([](size_t *count, size_t) { ++*count; }, &pushes));
  base::test::TestFuture<Status> renamed;
  service_->RenameSpace(space_id, "One global projection",
                        renamed.GetCallback());
  ASSERT_EQ(renamed.Get(), Status::kOk);
  base::RunLoop().RunUntilIdle();
  SetSpacesPushCallbackForTesting({});
  EXPECT_EQ(pushes, 1u)
      << "one catalog revision must enter BROWSER.spaces exactly once";
  ExpectSystemInvariants();
}

// BrowserView registers itself with its Browser's TabStripModel in its
// constructor. The Tangent macOS factory gives every non-Guest normal Browser
// a TangentBrowserView, including kSpace and kFavoritesHost Browsers; the
// internal host only returns after BrowserView::AddedToWidget has run. Thus
// each host's own view is the single projection-freshness observer. Visible
// viewports never subscribe across host/profile boundaries.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       HostViewObservationCoversEveryHostProfileScope) {
  const std::string visible_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *visible_host = AddBoundSpace(visible_space_id);
  ASSERT_NE(visible_host, nullptr);
  const std::string visible_tab_id = AddTab(visible_host, /*foreground=*/true);
  SelectSpace(visible_space_id);
  SelectTab(visible_tab_id);

  const std::string hidden_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *hidden_regular_host = AddBoundSpace(hidden_space_id);
  ASSERT_NE(hidden_regular_host, nullptr);
  ASSERT_NE(service_->CommittedSpaceId(view_->viewport_id()), hidden_space_id);
  for (int i = 0; i < 3; ++i) {
    AddTab(hidden_regular_host, /*foreground=*/false);
  }
  base::RunLoop().RunUntilIdle();

  Browser *incognito =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  ASSERT_NE(incognito, nullptr);
  ASSERT_TRUE(incognito->GetProfile()->IsOffTheRecord());
  BrowserView *incognito_browser_view =
      BrowserView::GetBrowserViewForBrowser(incognito);
  ASSERT_NE(incognito_browser_view, nullptr);
  auto *incognito_view =
      views::AsViewClass<TangentBrowserView>(incognito_browser_view);
  ASSERT_NE(incognito_view, nullptr);
  incognito_view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();

  const std::string ephemeral_space_id =
      service_->CommittedSpaceId(incognito_view->viewport_id());
  ASSERT_FALSE(ephemeral_space_id.empty());
  Browser *ephemeral_host = service_->SpaceHostBrowser(ephemeral_space_id);
  ASSERT_EQ(ephemeral_host, incognito);

  Browser *favorites_host =
      TangentPresenterManager::GetInstance()->GetOrCreateFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  AddTab(favorites_host, /*foreground=*/false);

  // A default-profile-only implementation is the strongest partial fix that
  // the original two-window test would miss. Bind both host kinds for a
  // second loaded durable profile and require the same owning-view route.
  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(u"Host Observation Scope",
                                          /*icon_index=*/0,
                                          /*is_hidden=*/false,
                                          profile_created.GetCallback());
  Profile *secondary_profile = profile_created.Get();
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_profile_key =
      secondary_profile->GetBaseName().AsUTF8Unsafe();
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<Status> secondary_added;
  service_->AddSpaceForTesting(secondary_space_id, secondary_profile_key,
                     "Second profile space", "", /*theme_colors=*/{},
                     /*theme_grain=*/0.0, /*theme_appearance=*/0,
                     /*theme_translucency=*/0.0, secondary_added.GetCallback());
  ASSERT_EQ(secondary_added.Get(), Status::kOk);
  std::optional<TangentPresenterManager::RegisteredSpaceHost>
      secondary_registered =
          TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
              secondary_space_id, secondary_profile);
  ASSERT_TRUE(secondary_registered);
  Browser *secondary_space_host = secondary_registered->browser.get();
  ASSERT_NE(secondary_space_host, nullptr);
  base::test::TestFuture<Status> secondary_bound;
  service_->BindHost(secondary_space_id, secondary_profile_key,
                     secondary_registered->handle,
                     secondary_bound.GetCallback());
  ASSERT_EQ(secondary_bound.Get(), Status::kOk);
  AddTab(secondary_space_host, /*foreground=*/false);
  AddTab(secondary_space_host, /*foreground=*/false);
  Browser *secondary_favorites_host =
      TangentPresenterManager::GetInstance()->GetOrCreateFavoritesBrowser(
          secondary_profile);
  ASSERT_NE(secondary_favorites_host, nullptr);
  AddTab(secondary_favorites_host, /*foreground=*/false);
  base::RunLoop().RunUntilIdle();

  // Every authority-visible space host has a TangentBrowserView. Permanent
  // hosts are headless; the ephemeral host is its visible Incognito viewport.
  for (const auto &[space_id, host] : service_->LiveSpaceHosts()) {
    ASSERT_NE(host, nullptr) << space_id;
    BrowserView *host_browser_view =
        BrowserView::GetBrowserViewForBrowser(host);
    ASSERT_NE(host_browser_view, nullptr) << space_id;
    auto *host_view = views::AsViewClass<TangentBrowserView>(host_browser_view);
    ASSERT_NE(host_view, nullptr) << space_id;
    EXPECT_EQ(host_view->is_headless_home_browser(), IsInternalBrowser(host))
        << space_id;
  }
  for (Browser *host : {favorites_host, secondary_favorites_host}) {
    BrowserView *favorites_browser_view =
        BrowserView::GetBrowserViewForBrowser(host);
    ASSERT_NE(favorites_browser_view, nullptr);
    auto *favorites_view =
        views::AsViewClass<TangentBrowserView>(favorites_browser_view);
    ASSERT_NE(favorites_view, nullptr);
    EXPECT_TRUE(favorites_view->is_headless_home_browser());
  }

  const auto projected_tab_count = [](TangentBrowserView *target) {
    size_t count = std::numeric_limits<size_t>::max();
    SetTabsPushCallbackForTesting(base::BindRepeating(
        [](size_t *out, size_t pushed) { *out = pushed; }, &count));
    target->tabs_projection().SyncTabs();
    SetTabsPushCallbackForTesting({});
    return count;
  };
  const size_t regular_tabs_before = projected_tab_count(view_);
  const size_t ephemeral_tabs_before = projected_tab_count(incognito_view);
  ASSERT_NE(regular_tabs_before, std::numeric_limits<size_t>::max());
  ASSERT_NE(ephemeral_tabs_before, std::numeric_limits<size_t>::max());
  ASSERT_GT(regular_tabs_before, ephemeral_tabs_before + 1);
  base::RunLoop().RunUntilIdle();

  const auto notify_and_expect_projection =
      [](TabStripModel *model, size_t expected_tabs, const char *failure) {
        ASSERT_NE(model, nullptr);
        ASSERT_GT(model->count(), 0);
        bool saw_projection = false;
        SetTabsPushCallbackForTesting(base::BindRepeating(
            [](size_t expected, bool *saw, size_t pushed) {
              *saw = *saw || pushed == expected;
            },
            expected_tabs, &saw_projection));
        model->NotifyTabChanged(model->GetTabAtIndex(model->count() - 1),
                                TabChangeType::kAll);
        base::RunLoop().RunUntilIdle();
        SetTabsPushCallbackForTesting({});
        EXPECT_TRUE(saw_projection) << failure;
      };

  // Incognito syncs last, then durable and favorites-host OnTabChangedAt
  // notifications must still enter the fan-out through their own headless
  // views. No process-global watched set exists for a viewport to replace.
  view_->tabs_projection().SyncTabs();
  incognito_view->tabs_projection().SyncTabs();
  base::RunLoop().RunUntilIdle();
  notify_and_expect_projection(
      hidden_regular_host->tab_strip_model(), regular_tabs_before,
      "a hidden durable host's own view must project tab changes after an "
      "Incognito viewport synced last");
  notify_and_expect_projection(
      favorites_host->tab_strip_model(), regular_tabs_before,
      "a favorites host's own headless view must project tab changes");
  notify_and_expect_projection(
      secondary_space_host->tab_strip_model(), regular_tabs_before,
      "a second durable profile's space-host view must project tab changes");
  notify_and_expect_projection(
      secondary_favorites_host->tab_strip_model(), regular_tabs_before,
      "a second durable profile's favorites-host view must project tab "
      "changes");

  // Structural strip changes use the same owning view's deferred projection
  // gate. Keep the original end-to-end hidden-host mutation receipt.
  bool saw_regular_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      regular_tabs_before + 1, &saw_regular_push));
  AddTab(hidden_regular_host, /*foreground=*/false);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_regular_push)
      << "mutating a hidden regular host after Incognito synced last must "
         "push the regular GPUI tab projection";

  bool saw_second_profile_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      regular_tabs_before + 2, &saw_second_profile_push));
  AddTab(secondary_space_host, /*foreground=*/false);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_second_profile_push)
      << "structural adds in a second durable profile must project";

  bool saw_favorites_removal_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      regular_tabs_before + 1, &saw_favorites_removal_push));
  secondary_favorites_host->tab_strip_model()->CloseWebContentsAt(0,
                                                                  CLOSE_NONE);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_favorites_removal_push)
      << "structural removals in a second-profile favorites host must project";

  bool saw_replacement_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      regular_tabs_before + 1, &saw_replacement_push));
  std::unique_ptr<content::WebContents> replacement =
      content::WebContents::Create(
          content::WebContents::CreateParams(secondary_profile));
  TabStripModel *secondary_model = secondary_space_host->GetTabStripModel();
  std::unique_ptr<content::WebContents> discarded =
      secondary_model->DiscardWebContents(secondary_model->GetWebContentsAt(0),
                                          std::move(replacement));
  ASSERT_NE(discarded, nullptr);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_replacement_push)
      << "kReplaced in a second durable profile must project";

  // Reverse the order. The ephemeral Browser's visible Incognito view owns
  // its strip observation just as each internal host's headless view owns its
  // own; a regular viewport's last projection cannot affect either route.
  incognito_view->tabs_projection().SyncTabs();
  view_->tabs_projection().SyncTabs();
  base::RunLoop().RunUntilIdle();
  notify_and_expect_projection(
      ephemeral_host->tab_strip_model(), ephemeral_tabs_before,
      "the Incognito host view must project tab changes after a regular "
      "viewport synced last");
  bool saw_ephemeral_push = false;
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t expected, bool *saw, size_t pushed) {
        *saw = *saw || pushed == expected;
      },
      ephemeral_tabs_before + 1, &saw_ephemeral_push));
  AddTab(ephemeral_host, /*foreground=*/false);
  base::RunLoop().RunUntilIdle();
  SetTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_ephemeral_push)
      << "mutating the ephemeral host after a regular viewport synced last "
         "must push the Incognito GPUI tab projection";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    SavedProjectionObservesEveryLoadedProfileInBothDirections) {
  const std::string primary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(primary_space_id), nullptr);
  SelectSpace(primary_space_id);

  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(u"Saved Projection Scope",
                                          /*icon_index=*/0,
                                          /*is_hidden=*/false,
                                          profile_created.GetCallback());
  Profile *secondary_profile = profile_created.Get();
  ASSERT_NE(secondary_profile, nullptr);
  const std::string secondary_profile_key =
      secondary_profile->GetBaseName().AsUTF8Unsafe();
  const std::string secondary_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();

  base::test::TestFuture<Status> secondary_added;
  service_->AddSpaceForTesting(secondary_space_id, secondary_profile_key,
                     "Saved projection neighbour", "",
                     /*theme_colors=*/{}, /*theme_grain=*/0.0,
                     /*theme_appearance=*/0, /*theme_translucency=*/0.0,
                     secondary_added.GetCallback());
  ASSERT_EQ(secondary_added.Get(), Status::kOk);
  std::optional<TangentPresenterManager::RegisteredSpaceHost>
      secondary_registered =
          TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
              secondary_space_id, secondary_profile);
  ASSERT_TRUE(secondary_registered);
  base::test::TestFuture<Status> secondary_bound;
  service_->BindHost(secondary_space_id, secondary_profile_key,
                     secondary_registered->handle,
                     secondary_bound.GetCallback());
  ASSERT_EQ(secondary_bound.Get(), Status::kOk);

  TangentSavedTabBridge *primary_bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  TangentSavedTabBridge *secondary_bridge =
      TangentSavedTabBridge::GetForProfile(secondary_profile);
  ASSERT_NE(primary_bridge, nullptr);
  ASSERT_NE(secondary_bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return primary_bridge->ready() && secondary_bridge->ready(); }));

  // Catalog/profile publication must establish the process source set; the
  // test does not manually invoke the serializer to make observation happen.
  base::RunLoop().RunUntilIdle();

  const auto mutate_externally_and_expect_payload =
      [&](TangentSavedTabBridge *bridge, const std::string &space_id,
          const std::string &profile_key, const std::string &url,
          const std::u16string &title) {
        bool saw_exact_row = false;
        SetSavedTabsPushCallbackForTesting(base::BindRepeating(
            [](const std::string &expected_profile,
               const std::string &expected_url,
               const std::string &expected_title, bool *saw,
               const std::vector<GpuiSavedTabInfo> &rows) {
              *saw |= std::ranges::any_of(rows, [&](const auto &row) {
                return row.profile_key == expected_profile &&
                       row.url == expected_url && row.title == expected_title;
              });
            },
            profile_key, url, base::UTF16ToUTF8(title), &saw_exact_row));
        std::optional<base::Uuid> added = bridge->AddRow(
            base::Uuid::ParseLowercase(space_id), "External saved mutation",
            GURL(url), title, std::nullopt, base::Uuid::GenerateRandomV4());
        base::RunLoop().RunUntilIdle();
        SetSavedTabsPushCallbackForTesting({});
        EXPECT_TRUE(added.has_value());
        EXPECT_TRUE(saw_exact_row)
            << "the GPUI saved payload must carry the externally added row";
      };

  // The window displays profile A. Mutating B is the original missing edge.
  mutate_externally_and_expect_payload(
      secondary_bridge, secondary_space_id, secondary_profile_key,
      "https://saved-projection-secondary.example/", u"Secondary external");

  // Reverse the direction so a partial implementation that subscribes only
  // to the initially foreign profile cannot satisfy the test.
  SelectSpace(secondary_space_id);
  base::RunLoop().RunUntilIdle();
  mutate_externally_and_expect_payload(
      primary_bridge, primary_space_id, profile_key_,
      "https://saved-projection-primary.example/", u"Primary external");
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    LoadingExistingProfileInvalidatesSavedProjectionSources) {
  ProfileManager *manager = g_browser_process->profile_manager();
  ASSERT_NE(manager, nullptr);
  const base::FilePath profile_path =
      manager->user_data_dir().AppendASCII("Existing Projection Profile");
  ASSERT_TRUE(base::CreateDirectory(profile_path));
  ProfileAttributesInitParams params;
  params.profile_path = profile_path;
  params.profile_name = u"Existing projection profile";
  params.user_name = u"existing-projection@example.test";
  manager->GetProfileAttributesStorage().AddProfile(std::move(params));

  const std::string profile_key = profile_path.BaseName().AsUTF8Unsafe();
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<Status> added;
  service_->AddSpaceForTesting(space_id, profile_key, "Existing profile space", "",
                     /*theme_colors=*/{}, /*theme_grain=*/0.0,
                     /*theme_appearance=*/0, /*theme_translucency=*/0.0,
                     added.GetCallback());
  ASSERT_EQ(added.Get(), Status::kOk);

  // Drain every catalog/attributes invalidation while the profile is still
  // unloaded. Only ProfileManagerObserver::OnProfileAdded(Profile*) can make
  // the subsequent regular-profile load enter the saved source set.
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(manager->GetProfileByPath(profile_path), nullptr);
  base::test::TestFuture<Profile *> loaded;
  ASSERT_TRUE(manager->LoadProfileByPath(profile_path, /*incognito=*/false,
                                         loaded.GetCallback()));
  Profile *profile = loaded.Get();
  ASSERT_NE(profile, nullptr);
  TangentSavedTabBridge *bridge = TangentSavedTabBridge::GetForProfile(profile);
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  base::RunLoop().RunUntilIdle();

  bool saw_row = false;
  const std::string expected_url =
      "https://existing-profile-load-projection.example/";
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](const std::string &expected_profile, const std::string &expected_url,
         bool *saw, const std::vector<GpuiSavedTabInfo> &rows) {
        *saw |= std::ranges::any_of(rows, [&](const auto &row) {
          return row.profile_key == expected_profile && row.url == expected_url;
        });
      },
      profile_key, expected_url, &saw_row));
  EXPECT_TRUE(bridge->AddRow(base::Uuid::ParseLowercase(space_id),
                             "Existing profile space", GURL(expected_url),
                             u"Loaded existing profile", std::nullopt,
                             base::Uuid::GenerateRandomV4()));
  base::RunLoop().RunUntilIdle();
  SetSavedTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_row)
      << "loading an existing profile must subscribe to its BookmarkModel";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    CatalogPersistenceIgnoresPresentationButProjectsOneDurableRevision) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const std::string first_tab = AddTab(space_host, /*foreground=*/true);
  const std::string second_tab = AddTab(space_host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first_tab);
  base::RunLoop().RunUntilIdle();

  SpaceRegistry *registry = SpaceRegistry::GetInstance();
  const size_t before_presentation =
      registry->project_snapshot_call_count_for_testing();

  // This commits a new DisplayedPresentation and WorkspaceState revision but
  // leaves the committed space and every byte in TangentSpaces.json alone.
  SelectTab(second_tab);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(registry->project_snapshot_call_count_for_testing(),
            before_presentation)
      << "a displayed-tab-only revision must not reach ProjectSnapshot";

  base::test::TestFuture<Status> renamed;
  service_->RenameSpace(space_id, "Durable rename", renamed.GetCallback());
  ASSERT_EQ(renamed.Get(), Status::kOk);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(registry->project_snapshot_call_count_for_testing(),
            before_presentation + 1)
      << "one durable catalog revision must reach ProjectSnapshot exactly "
         "once";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       InvariantRejectsOrphanedParkedPeekHost) {
  Profile *profile = browser()->GetProfile();
  ASSERT_NE(profile, nullptr);
  const workspace::ProfileScopedAnchor anchor{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(base::Uuid::GenerateRandomV4().AsLowercaseString())};
  const std::optional<TangentPresenterManager::RegisteredPeekHost> orphan =
      TangentPresenterManager::GetInstance()->CreatePeekBrowser(profile, anchor,
                                                  /*generation=*/73);
  ASSERT_TRUE(orphan);

  // Peek and space hosts share ONE registry, one handle allocator, and one
  // live-Browser resolver. The strong types are the compile-time half of that
  // guarantee; these are the runtime half: neither accessor may answer for
  // the other's role, and the two handle spaces never overlap.
  EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolvePeekHost(
                orphan->handle),
            orphan->browser);
  EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolveHostBrowser(
                workspace::HostHandle(orphan->handle.value())),
            nullptr)
      << "a Peek incarnation must never resolve through the space accessor";
  const std::optional<TangentPresenterManager::PeekHostBinding> binding =
      TangentPresenterManager::GetInstance()->PeekHostFor(orphan->browser);
  ASSERT_TRUE(binding);
  EXPECT_EQ(binding->handle, orphan->handle);
  EXPECT_EQ(binding->anchor, anchor);
  EXPECT_EQ(binding->generation, 73u);
  for (const workspace::SpaceRecord &space :
       service_->CatalogSnapshot().spaces) {
    if (space.host) {
      EXPECT_NE(space.host->value(), orphan->handle.value())
          << "space and Peek handles share one process-global allocator";
    }
  }
  EXPECT_EQ(TangentPresenterManager::GetInstance()->PeekHostFor(
                AddBoundSpace(base::Uuid::GenerateRandomV4()
                                  .AsLowercaseString())),
            std::nullopt)
      << "a space host must never resolve as a Peek binding";

  const TangentInvariantResult malformed = TangentInvariants::Check();
  EXPECT_FALSE(malformed.ok());
  EXPECT_TRUE(
      std::ranges::any_of(malformed.errors, [](const std::string &error) {
        return error.starts_with("orphaned parked Peek host handle ");
      }));

  TangentPresenterManager::GetInstance()->RetirePeekHost(orphan->handle);
  base::RunLoop().RunUntilIdle();
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SparePeekHostIsAdoptedExactlyOnceThenBuiltFresh) {
  Profile *profile = browser()->GetProfile();
  ASSERT_NE(profile, nullptr);
  TangentPresenterManager *manager = TangentPresenterManager::GetInstance();

  // Arming is idempotent and produces a complete, UNBOUND kPeek host: one
  // blank tab, no registry entry, no binding. The
  // invariant checker accepts exactly that shape.
  Browser *spare = manager->ArmSparePeekHost(profile);
  ASSERT_NE(spare, nullptr);
  EXPECT_EQ(manager->SparePeekHostFor(profile), spare);
  EXPECT_EQ(manager->ArmSparePeekHost(profile), spare)
      << "a second arm must not build a second spare";
  const InternalBrowserInfo *unbound =
      GetInternalBrowserInfo(spare->GetSessionID().id());
  ASSERT_NE(unbound, nullptr);
  EXPECT_EQ(unbound->role, InternalBrowserRole::kPeek);
  EXPECT_FALSE(unbound->peek_bound());
  EXPECT_EQ(spare->tab_strip_model()->count(), 1);
  EXPECT_EQ(manager->PeekHostFor(spare), std::nullopt)
      << "a spare is nobody's Peek host";
  ExpectSystemInvariants();

  // The first creation adopts the spare: same Browser, bound through the
  // registry's one-way gateway, slot emptied, tab resolvable.
  const workspace::ProfileScopedAnchor anchor{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(base::Uuid::GenerateRandomV4().AsLowercaseString())};
  const std::optional<TangentPresenterManager::RegisteredPeekHost> first =
      manager->CreatePeekBrowser(profile, anchor, /*generation=*/41);
  ASSERT_TRUE(first);
  EXPECT_EQ(first->browser, spare) << "the click must adopt the spare";
  const InternalBrowserInfo *bound =
      GetInternalBrowserInfo(spare->GetSessionID().id());
  ASSERT_NE(bound, nullptr);
  EXPECT_EQ(bound->peek_anchor_tab_id, anchor.anchor_tab_id.value());
  EXPECT_EQ(bound->peek_generation, 41u);
  EXPECT_EQ(manager->SparePeekHostFor(profile), nullptr)
      << "an adopted spare leaves the slot empty";
  EXPECT_NE(TangentTabId::FindInModel(spare->tab_strip_model(),
                                      first->peek_tab_id),
            nullptr);
  EXPECT_EQ(spare->tab_strip_model()->count(), 1);
  const std::optional<TangentPresenterManager::PeekHostBinding> binding =
      manager->PeekHostFor(spare);
  ASSERT_TRUE(binding);
  EXPECT_EQ(binding->handle, first->handle);
  EXPECT_EQ(binding->anchor, anchor);
  EXPECT_EQ(binding->generation, 41u);

  // No spare in the slot: the next host is built on the spot and is never
  // the adopted one.
  const workspace::ProfileScopedAnchor other{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(base::Uuid::GenerateRandomV4().AsLowercaseString())};
  const std::optional<TangentPresenterManager::RegisteredPeekHost> second =
      manager->CreatePeekBrowser(profile, other, /*generation=*/42);
  ASSERT_TRUE(second);
  EXPECT_NE(second->browser, first->browser);
  const InternalBrowserInfo *fresh =
      GetInternalBrowserInfo(second->browser->GetSessionID().id());
  ASSERT_NE(fresh, nullptr);
  EXPECT_EQ(fresh->peek_generation, 42u);
  EXPECT_EQ(second->browser->tab_strip_model()->count(), 1);

  // A spare that dies externally leaves the slot empty, so nothing can adopt
  // a dead host; DropSparePeekHost closes a live one on purpose.
  //
  // Building `second` scheduled the next spare kSpareArmDelay out. Let that
  // arm land first: otherwise it fires while the close below is in flight
  // (a close takes ~0.5 s, longer under parallel test load) and refills the
  // slot, which is correct product behaviour but not what this checks.
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return manager->SparePeekHostFor(profile) != nullptr; }));
  Browser *doomed = manager->ArmSparePeekHost(profile);
  ASSERT_NE(doomed, nullptr);
  ASSERT_EQ(manager->SparePeekHostFor(profile), doomed);
  doomed->GetWindow()->Close();
  ui_test_utils::WaitForBrowserToClose(doomed);
  EXPECT_EQ(manager->SparePeekHostFor(profile), nullptr);
  Browser *dropped = manager->ArmSparePeekHost(profile);
  ASSERT_NE(dropped, nullptr);
  manager->DropSparePeekHost(ProfileRuntimeKey(profile));
  EXPECT_EQ(manager->SparePeekHostFor(profile), nullptr);
  ui_test_utils::WaitForBrowserToClose(dropped);

  manager->RetirePeekHost(first->handle);
  manager->RetirePeekHost(second->handle);
  base::RunLoop().RunUntilIdle();
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentPeekNavigationBrowserTest,
    RendererCrossSiteClickOpensLivePeekWithoutNavigatingFavoriteAndDismisses) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const GURL anchor_url =
      embedded_test_server()->GetURL("anchor.test", "/anchor");
  const GURL destination_url =
      embedded_test_server()->GetURL("destination.test", "/peek");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor_contents = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor_contents, nullptr);
  ASSERT_TRUE(content::NavigateToURL(anchor_contents, anchor_url));
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid anchor_uuid = base::Uuid::ParseLowercase(anchor_tab);
  const base::Uuid saved_id =
      bridge
          ->AddRow(space_uuid, "Trigger space", anchor_url, u"Trigger anchor",
                   std::nullopt, anchor_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true,
                        favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(anchor_tab);
  ASSERT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url);
  ASSERT_TRUE(content::ExecJs(
      anchor_contents,
      base::StringPrintf("document.getElementById('peek-link').href='%s'",
                         destination_url.spec())));

  // The click must land on a laid-out, hittable element. Without this wait the
  // test is order-dependent: after a heavy preceding test the synthesized click
  // can fire before first layout, hit nothing, and produce no navigation at all
  // -- the trigger is then never classified and the RunUntil below times out
  // looking like a product failure.
  ASSERT_TRUE(base::test::RunUntil([&] {
    return content::EvalJs(anchor_contents,
                           "(() => { const r = document.getElementById("
                           "'peek-link').getBoundingClientRect();"
                           " return r.width > 0 && r.height > 0; })()")
        .ExtractBool();
  }));
  content::SimulateMouseClickOrTapElementWithId(anchor_contents, "peek-link");
  ASSERT_TRUE(base::test::RunUntil([&] {
    const workspace::WorkspaceSnapshot snapshot = service_->CatalogSnapshot();
    return snapshot.peeks.size() == 1u &&
           snapshot.peeks.front().phase == workspace::PeekPhase::kLive;
  }));

  const workspace::PeekRecord live = service_->CatalogSnapshot().peeks.front();
  EXPECT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url)
      << "the intercepted renderer click must not mutate the favourite";
  Browser *peek_host =
      TangentPresenterManager::GetInstance()->ResolvePeekHost(live.peek_host_incarnation);
  ASSERT_NE(peek_host, nullptr);
  ASSERT_EQ(GetInternalBrowserRole(peek_host->GetSessionID().id()),
            InternalBrowserRole::kPeek);
  content::WebContents *peek_contents = TangentTabId::FindInModel(
      peek_host->tab_strip_model(),
      base::Uuid::ParseLowercase(live.peek_tab_id.value()));
  ASSERT_NE(peek_contents, nullptr);
  EXPECT_EQ(peek_contents->GetLastCommittedURL(), destination_url);

  const std::optional<workspace::PeekPlacement> placement =
      service_->state().PlacementForPeek(live.anchor);
  ASSERT_TRUE(placement);
  base::test::TestFuture<workspace::PeekCommandOutcome> dismissed;
  service_->DismissPeek(
      workspace::PeekCommandTarget{
          placement->viewport_id, live.anchor.profile_key,
          live.anchor.anchor_tab_id, live.generation, live.peek_tab_id},
      dismissed.GetCallback());
  ASSERT_EQ(dismissed.Get(), workspace::PeekCommandOutcome::kCommitted);
  EXPECT_TRUE(service_->CatalogSnapshot().peeks.empty());
  EXPECT_EQ(TangentPresenterManager::GetInstance()->ResolvePeekHost(
                live.peek_host_incarnation),
            nullptr);
  ExpectSystemInvariants();
}

// Both panes of a split are displayed, including the one that is not the
// host's active tab; a tab in the same host that no pane shows is not.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DiscardProtectionCoversEverySplitPane) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);
  const std::string idle_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first_tab);

  base::test::TestFuture<TabSelectionOutcome> split_result;
  service_->CreateSplit(view_->viewport_id(), TabTarget(second_tab),
                        split_result.GetCallback());
  ASSERT_EQ(split_result.Get(), TabSelectionOutcome::kSelected);

  const auto contents_of = [&](const std::string &tab) {
    return TangentTabId::FindInModel(host->tab_strip_model(),
                                     base::Uuid::ParseLowercase(tab));
  };
  EXPECT_TRUE(service_->IsTabDisplayedInAnyViewport(contents_of(first_tab)));
  EXPECT_TRUE(service_->IsTabDisplayedInAnyViewport(contents_of(second_tab)));
  EXPECT_FALSE(service_->IsTabDisplayedInAnyViewport(contents_of(idle_tab)));
  EXPECT_EQ(DiscardProtectionFor(contents_of(second_tab)),
            DiscardProtection::kDisplayed);
  EXPECT_EQ(DiscardProtectionFor(contents_of(idle_tab)),
            DiscardProtection::kUndisplayedHostTab);
  ExpectSystemInvariants();
}

// "Open in Split View" offers exactly what the gateway would accept.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SplitMenuEligibilityMatchesTheGateway) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first_tab = AddTab(host, /*foreground=*/true);
  const std::string second_tab = AddTab(host, /*foreground=*/false);
  const std::string third_tab = AddTab(host, /*foreground=*/false);
  const std::string other_space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *other_host = AddBoundSpace(other_space_id);
  ASSERT_NE(other_host, nullptr);
  const std::string other_space_tab = AddTab(other_host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(first_tab);

  const std::string viewport = view_->viewport_id();
  EXPECT_TRUE(service_->CanCreateSplit(viewport, TabTarget(second_tab)));
  // The tab on screen cannot split with itself, and a tab of another space
  // cannot join this one.
  EXPECT_FALSE(service_->CanCreateSplit(viewport, TabTarget(first_tab)));
  EXPECT_FALSE(service_->CanCreateSplit(viewport, TabTarget(other_space_tab)));

  base::test::TestFuture<TabSelectionOutcome> split_result;
  service_->CreateSplit(viewport, TabTarget(second_tab),
                        split_result.GetCallback());
  ASSERT_EQ(split_result.Get(), TabSelectionOutcome::kSelected);
  // Already split: nothing more can join.
  EXPECT_FALSE(service_->CanCreateSplit(viewport, TabTarget(third_tab)));
  ExpectSystemInvariants();
}

class TangentWorkspaceReplacementDiscardTest
    : public TangentWorkspacePresentationTest {
 public:
  TangentWorkspaceReplacementDiscardTest() {
    scoped_feature_list_.InitAndDisableFeature(features::kWebContentsDiscard);
  }

 private:
  base::test::ScopedFeatureList scoped_feature_list_;
};

// A discard of the Peek's page replaces its contents and must not read as the
// resource being lost: the logical Peek survives with its identity.
IN_PROC_BROWSER_TEST_F(TangentWorkspaceReplacementDiscardTest,
                       PeekSurvivesDiscardOfItsContents) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const GURL anchor_url("http://anchor.example/");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor_contents = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor_contents, nullptr);
  content::NavigateToURLBlockUntilNavigationsComplete(anchor_contents,
                                                      anchor_url, 1);
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid saved_id =
      bridge
          ->AddRow(base::Uuid::ParseLowercase(space_id), "Test space",
                   anchor_url, u"Peek anchor", std::nullopt,
                   base::Uuid::ParseLowercase(anchor_tab))
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(anchor_tab);

  workspace::PeekOpenIntent intent;
  intent.source_viewport_id = workspace::ViewportId(view_->viewport_id());
  intent.profile_key = workspace::ProfileKey(profile_key_);
  intent.anchor_saved_id = workspace::SavedId(saved_id.AsLowercaseString());
  intent.anchor_tab_id = workspace::TabId(anchor_tab);
  intent.trigger.favorite_row_url = anchor_url;
  intent.trigger.source_last_committed_url =
      anchor_contents->GetLastCommittedURL();
  intent.trigger.destination_url = GURL("http://offsite.example/");
  intent.trigger.disposition = WindowOpenDisposition::CURRENT_TAB;
  intent.trigger.source_is_primary_main_frame = true;
  intent.trigger.source_is_exact_displayed_favorite = true;
  intent.trigger.renderer_initiated = true;
  intent.trigger.initiated_by_link_click = true;
  intent.trigger.has_transient_user_activation = true;
  base::test::TestFuture<workspace::PeekOpenOutcome> opened;
  service_->OpenPeek(std::move(intent), opened.GetCallback());
  ASSERT_EQ(opened.Get(), workspace::PeekOpenOutcome::kOpened);
  const workspace::PeekRecord opening =
      service_->CatalogSnapshot().peeks.front();
  service_->CompletePeekOpening(opening.target(),
                                PeekResponseDecision::kCommitLive);
  Browser *peek_host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
      opening.peek_host_incarnation);
  ASSERT_NE(peek_host, nullptr);
  const base::Uuid peek_uuid =
      base::Uuid::ParseLowercase(opening.peek_tab_id.value());
  content::WebContents *peek_contents =
      TangentTabId::FindInModel(peek_host->tab_strip_model(), peek_uuid);
  ASSERT_NE(peek_contents, nullptr);
  EXPECT_TRUE(service_->IsTabDisplayedInAnyViewport(peek_contents));
  EXPECT_EQ(DiscardProtectionFor(peek_contents), DiscardProtection::kDisplayed);

  // Chromium's FinishDiscard, in its order.
  std::unique_ptr<content::WebContents> replacement =
      content::WebContents::Create(
          content::WebContents::CreateParams(browser()->GetProfile()));
  content::WebContents *replacement_ptr = replacement.get();
  peek_contents->AboutToBeDiscarded(replacement_ptr);
  replacement_ptr->GetController().CopyStateFrom(&peek_contents->GetController(),
                                                 /*needs_reload=*/false);
  replacement_ptr->SetWasDiscarded(true);
  std::unique_ptr<content::WebContents> old_contents =
      peek_host->tab_strip_model()->DiscardWebContents(peek_contents,
                                                       std::move(replacement));
  old_contents.reset();
  base::RunLoop().RunUntilIdle();

  const workspace::PeekRecord *live =
      service_->state().FindPeek(opening.target());
  ASSERT_NE(live, nullptr);
  EXPECT_EQ(live->phase, workspace::PeekPhase::kLive);
  EXPECT_EQ(TangentTabId::FindInModel(peek_host->tab_strip_model(), peek_uuid),
            replacement_ptr);
  ExpectSystemInvariants();
}

// The badge's favicon and loading facts come from the Peek WebContents, which
// no ordinary projection trigger watches: the Peek host has no view, and the
// anchor row's own BookmarkModel/WorkspaceState authorities do not change when
// the preview loads or gets an icon. Without a Peek contents observer the
// badge silently keeps whatever it was pushed with. This asserts the refresh
// happens with NO manual SyncSavedTabsToGpui and no workspace commit.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PeekPageFactChangeRefreshesBadgesWithNoManualSync) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  const GURL anchor_url("http://anchor.example/");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor_contents = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor_contents, nullptr);
  // This fixture has no test server, so the load fails DNS and commits an
  // error page -- AT the requested URL. That is what the trigger's SiteKey
  // needs; NavigateToURL reports the error page as failure, so it must not
  // gate the commit.
  content::NavigateToURLBlockUntilNavigationsComplete(anchor_contents,
                                                      anchor_url, 1);
  ASSERT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url);
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid anchor_uuid = base::Uuid::ParseLowercase(anchor_tab);
  const base::Uuid saved_id =
      bridge
          ->AddRow(space_uuid, "Test space", anchor_url, u"Peek anchor",
                   std::nullopt, anchor_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(anchor_tab);

  workspace::PeekOpenIntent intent;
  intent.source_viewport_id = workspace::ViewportId(view_->viewport_id());
  intent.profile_key = workspace::ProfileKey(profile_key_);
  intent.anchor_saved_id = workspace::SavedId(saved_id.AsLowercaseString());
  intent.anchor_tab_id = workspace::TabId(anchor_tab);
  intent.trigger.favorite_row_url = anchor_url;
  intent.trigger.source_last_committed_url =
      anchor_contents->GetLastCommittedURL();
  intent.trigger.destination_url = GURL("http://offsite.example/");
  intent.trigger.disposition = WindowOpenDisposition::CURRENT_TAB;
  intent.trigger.source_is_primary_main_frame = true;
  intent.trigger.source_is_exact_displayed_favorite = true;
  intent.trigger.renderer_initiated = true;
  intent.trigger.initiated_by_link_click = true;
  intent.trigger.has_transient_user_activation = true;
  base::test::TestFuture<workspace::PeekOpenOutcome> opened;
  service_->OpenPeek(std::move(intent), opened.GetCallback());
  ASSERT_EQ(opened.Get(), workspace::PeekOpenOutcome::kOpened);

  const workspace::WorkspaceSnapshot snapshot = service_->CatalogSnapshot();
  ASSERT_EQ(snapshot.peeks.size(), 1u);
  const workspace::PeekRecord opening = snapshot.peeks.front();
  service_->CompletePeekOpening(opening.target(),
                                PeekResponseDecision::kCommitLive);
  const workspace::PeekRecord *live = service_->state().FindPeek(
      opening.target());
  ASSERT_NE(live, nullptr);
  ASSERT_EQ(live->phase, workspace::PeekPhase::kLive);
  Browser *peek_host = TangentPresenterManager::GetInstance()->ResolvePeekHost(
      opening.peek_host_incarnation);
  ASSERT_NE(peek_host, nullptr);
  content::WebContents *peek_contents = TangentTabId::FindInModel(
      peek_host->tab_strip_model(),
      base::Uuid::ParseLowercase(opening.peek_tab_id.value()));
  ASSERT_NE(peek_contents, nullptr);

  // Quiesce so the only thing that can dirty the row projection afterwards is
  // the Peek page change below.
  base::RunLoop().RunUntilIdle();
  int pushes = 0;
  int badged_rows = 0;
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](int *pushes, int *badged, const std::vector<GpuiSavedTabInfo> &rows) {
        ++*pushes;
        for (const GpuiSavedTabInfo &row : rows) {
          *badged += row.has_peek ? 1 : 0;
        }
      },
      &pushes, &badged_rows));
  const int baseline = pushes;

  ASSERT_TRUE(content::NavigateToURL(peek_contents, GURL("about:blank#peek")));
  const bool refreshed =
      base::test::RunUntil([&] { return pushes > baseline; });
  SetSavedTabsPushCallbackForTesting({});

  EXPECT_TRUE(refreshed)
      << "a Peek page-fact change must dirty the anchor's row projection; "
         "nothing else can, because the kPeek host has no view";
  EXPECT_GT(badged_rows, 0) << "the refreshed rows must still carry the badge";
  EXPECT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url)
      << "navigating inside the Peek must never move the favourite";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    PeekOpeningIsBadgedButTopologyHiddenAndPromotionCommitsOrdinaryTab) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  // The row URL is the trigger-classification fact; the anchor's committed
  // page only has to exist. This fixture has no test server, so it must not
  // be an unresolvable host -- ValidateAnchor compares the live committed URL
  // against the intent's immutable evidence.
  const GURL anchor_url("http://anchor.example/");
  const std::string anchor_tab =
      AddTab(space_host, /*foreground=*/true, anchor_url);
  content::WebContents *anchor_contents = TangentTabId::FindInModel(
      space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
  ASSERT_NE(anchor_contents, nullptr);
  // This fixture has no test server, so the load fails DNS and commits an
  // error page -- AT the requested URL. That is what the trigger's SiteKey
  // needs; NavigateToURL reports the error page as failure, so it must not
  // gate the commit.
  content::NavigateToURLBlockUntilNavigationsComplete(anchor_contents,
                                                      anchor_url, 1);
  ASSERT_EQ(anchor_contents->GetLastCommittedURL(), anchor_url);
  SelectSpace(space_id);
  SelectTab(anchor_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  const base::Uuid space_uuid = base::Uuid::ParseLowercase(space_id);
  const base::Uuid anchor_uuid = base::Uuid::ParseLowercase(anchor_tab);
  const base::Uuid saved_id =
      bridge
          ->AddRow(space_uuid, "Test space", anchor_url, u"Peek anchor",
                   std::nullopt, anchor_uuid)
          .value();
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                        anchor_tab, /*favorite=*/true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectTab(anchor_tab);

  size_t tabs_before = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(base::BindRepeating(
      [](size_t *count, size_t pushed) { *count = pushed; }, &tabs_before));
  view_->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  ASSERT_NE(tabs_before, std::numeric_limits<size_t>::max());

  workspace::PeekOpenIntent intent;
  intent.source_viewport_id = workspace::ViewportId(view_->viewport_id());
  intent.profile_key = workspace::ProfileKey(profile_key_);
  intent.anchor_saved_id = workspace::SavedId(saved_id.AsLowercaseString());
  intent.anchor_tab_id = workspace::TabId(anchor_tab);
  intent.trigger.favorite_row_url = anchor_url;
  intent.trigger.source_last_committed_url =
      anchor_contents->GetLastCommittedURL();
  intent.trigger.destination_url = GURL("http://offsite.example/");
  intent.trigger.disposition = WindowOpenDisposition::CURRENT_TAB;
  intent.trigger.source_is_primary_main_frame = true;
  intent.trigger.source_is_exact_displayed_favorite = true;
  intent.trigger.renderer_initiated = true;
  intent.trigger.initiated_by_link_click = true;
  intent.trigger.has_transient_user_activation = true;
  base::test::TestFuture<workspace::PeekOpenOutcome> opened;
  service_->OpenPeek(std::move(intent), opened.GetCallback());
  ASSERT_EQ(opened.Get(), workspace::PeekOpenOutcome::kOpened);

  const workspace::WorkspaceSnapshot opened_snapshot =
      service_->CatalogSnapshot();
  ASSERT_EQ(opened_snapshot.peeks.size(), 1u);
  const workspace::PeekRecord opening = opened_snapshot.peeks.front();
  Browser *peek_host =
      TangentPresenterManager::GetInstance()->ResolvePeekHost(opening.peek_host_incarnation);
  ASSERT_NE(peek_host, nullptr);
  ASSERT_EQ(GetInternalBrowserRole(peek_host->GetSessionID().id()),
            InternalBrowserRole::kPeek);
  ASSERT_EQ(peek_host->tab_strip_model()->count(), 1);
  content::WebContents *peek_contents = TangentTabId::FindInModel(
      peek_host->tab_strip_model(),
      base::Uuid::ParseLowercase(opening.peek_tab_id.value()));
  ASSERT_NE(peek_contents, nullptr);

  size_t tabs_during_opening = std::numeric_limits<size_t>::max();
  SetTabsPushCallbackForTesting(
      base::BindRepeating([](size_t *count, size_t pushed) { *count = pushed; },
                          &tabs_during_opening));
  view_->tabs_projection().SyncTabs();
  SetTabsPushCallbackForTesting({});
  EXPECT_EQ(tabs_during_opening, tabs_before)
      << "the kPeek tab must not enter generic TabInfo";
  EXPECT_EQ(TangentExtensionApi::LogicalTabId(peek_contents), -1);
  EXPECT_EQ(TangentExtensionApi::LogicalWindowId(peek_contents), -1);

  bool saw_badged_anchor = false;
  bool saw_null_badge_png = false;
  SetSavedTabsPushCallbackForTesting(base::BindRepeating(
      [](bool *saw_badge, bool *saw_null_png,
         const std::vector<GpuiSavedTabInfo> &rows) {
        for (const GpuiSavedTabInfo &row : rows) {
          if (row.has_peek) {
            *saw_badge = true;
            *saw_null_png |= row.peek_favicon_png.empty();
          }
        }
      },
      &saw_badged_anchor, &saw_null_badge_png));
  view_->tabs_projection().SyncSavedTabs();
  SetSavedTabsPushCallbackForTesting({});
  EXPECT_TRUE(saw_badged_anchor);
  EXPECT_TRUE(saw_null_badge_png)
      << "has_peek=true without favicon bytes is a pushed state";

  service_->CompletePeekOpening(opening.target(),
                                PeekResponseDecision::kCommitLive);
  const workspace::PeekRecord *live =
      service_->state().FindPeek(opening.target());
  ASSERT_NE(live, nullptr);
  ASSERT_EQ(live->phase, workspace::PeekPhase::kLive);
  const std::optional<workspace::PeekPlacement> placement =
      service_->state().PlacementForPeek(live->anchor);
  ASSERT_TRUE(placement);

  base::test::TestFuture<workspace::PeekCommandOutcome> promoted;
  service_->PromotePeek(
      workspace::PeekCommandTarget{
          placement->viewport_id, live->anchor.profile_key,
          live->anchor.anchor_tab_id, live->generation, live->peek_tab_id},
      promoted.GetCallback());
  ASSERT_EQ(promoted.Get(), workspace::PeekCommandOutcome::kCommitted);
  EXPECT_EQ(service_->state().FindPeek(opening.target()), nullptr);
  EXPECT_NE(TangentTabId::FindInModel(
                space_host->tab_strip_model(),
                base::Uuid::ParseLowercase(opening.peek_tab_id.value())),
            nullptr);
  ASSERT_TRUE(Record()->active_displayed_tab());
  EXPECT_EQ(Record()->active_displayed_tab()->tab_id, opening.peek_tab_id);
  EXPECT_FALSE(Record()->active_displayed_tab()->is_favorite);
  EXPECT_TRUE(bridge->RowForSavedId(space_uuid, saved_id)->is_favorite);
  base::RunLoop().RunUntilIdle();
  ExpectSystemInvariants();
}

// TM-12. A Today reorder names the tab it lands in front of and the host
// resolves it in its own model when the event runs. The old event carried a
// raw model index computed against the window's projection, so a tab an
// extension inserted in between moved the drop onto another tab, and a
// closed neighbour's slot still "succeeded".
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       TabReorderResolvesItsAnchorWhenItRuns) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string a = AddTab(host, /*foreground=*/true);
  const std::string b = AddTab(host, /*foreground=*/false);
  const std::string c = AddTab(host, /*foreground=*/false);
  const std::string d = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);

  TabStripModel *model = host->tab_strip_model();
  std::set<std::string> ours = {a, b, c, d};
  const auto order = [&]() {
    std::vector<std::string> ids;
    for (int i = 0; i < model->count(); ++i) {
      const std::string id =
          TangentTabId::GetOrCreate(model->GetWebContentsAt(i))
              .AsLowercaseString();
      if (ours.contains(id)) {
        ids.push_back(id);
      }
    }
    return ids;
  };
  const auto reorder = [&](const std::string &tab, base::Value before) {
    base::DictValue event;
    event.Set("type", "tab_reordered");
    event.Set("target", TabTargetJson(tab));
    event.Set("before_tab_id", std::move(before));
    view_->OnGpuiEvent(EventJson(std::move(event)));
  };

  // Forward: a in front of d.
  reorder(a, base::Value(d));
  EXPECT_EQ(order(), (std::vector<std::string>{b, c, a, d}));

  // Another writer inserts a tab at the front before the next drop runs. The
  // drop asked for "d in front of b", and that is where d lands.
  const std::string e = AddTab(host, /*foreground=*/false);
  model->MoveWebContentsAt(model->count() - 1, 0, /*select_after_move=*/false);
  ours.insert(e);
  reorder(d, base::Value(b));
  EXPECT_EQ(order(), (std::vector<std::string>{e, d, b, c, a}));

  // The anchor closes before the drop runs: refused, nothing moves.
  const int c_index = model->GetIndexOfWebContents(TangentTabId::FindInModel(
      model, base::Uuid::ParseLowercase(c)));
  ASSERT_NE(c_index, TabStripModel::kNoTab);
  model->CloseWebContentsAt(c_index, CLOSE_NONE);
  ours.erase(c);
  reorder(a, base::Value(c));
  EXPECT_EQ(order(), (std::vector<std::string>{e, d, b, a}));

  // A missing anchor field is malformed, not an append.
  base::DictValue missing;
  missing.Set("type", "tab_reordered");
  missing.Set("target", TabTargetJson(e));
  view_->OnGpuiEvent(EventJson(std::move(missing)));
  EXPECT_EQ(order(), (std::vector<std::string>{e, d, b, a}));

  // An explicit null appends.
  reorder(e, base::Value());
  EXPECT_EQ(order(), (std::vector<std::string>{d, b, a, e}));
  ExpectSystemInvariants();
}

// every mutation an extension makes through a hidden host's tab list
// reaches TangentTabListGateway, which delegates, translates to the
// workspace, or refuses with an extension error. Each test below fails on a
// tree that registers the stock TabListBridge on Tangent hosts.

namespace {

int LogicalIdOfHostTab(Browser *host, const std::string &tab_id) {
  content::WebContents *contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(tab_id));
  return contents ? TangentExtensionApi::LogicalTabId(contents) : 0;
}

std::string TangentIdOfLogicalTab(Browser *host, int logical_id) {
  TabStripModel *model = host->tab_strip_model();
  for (int index = 0; index < model->count(); ++index) {
    content::WebContents *contents = model->GetWebContentsAt(index);
    if (TangentExtensionApi::LogicalTabId(contents) == logical_id) {
      return TangentTabId::GetOrCreate(contents).AsLowercaseString();
    }
  }
  return std::string();
}

std::string GatewayRefusal(TabListMutation mutation) {
  return std::string(ClassifyTabListMutation(TabListOwner::kSpaceHost,
                                             mutation,
                                             /*tab_is_displayed=*/false)
                         .refusal);
}

}  // namespace

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionTabsGroupOnSpaceHostIsRefusedWithoutGroup) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  const std::string second = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first);

  scoped_refptr<extensions::TabsGroupFunction> group =
      NewExtensionFunction<extensions::TabsGroupFunction>();
  const std::string error =
      extensions::api_test_utils::RunFunctionAndReturnError(
          group.get(),
          base::StringPrintf("[{\"tabIds\":[%d,%d]}]",
                             LogicalIdOfHostTab(host, first),
                             LogicalIdOfHostTab(host, second)),
          browser()->GetProfile());
  EXPECT_EQ(error, GatewayRefusal(TabListMutation::kAddTabsToGroup));
  EXPECT_TRUE(host->tab_strip_model()->group_model()->ListTabGroups().empty());
  ExpectSingle(space_id, first, host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionTabsCreateSplitOnSpaceHostIsRefused) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  const std::string second = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first);

  // tabs.createSplit has no Tangent preflight; the gateway's CreateSplit is
  // the only thing between it and the hidden host's model.
  scoped_refptr<extensions::TabsCreateSplitFunction> split =
      NewExtensionFunction<extensions::TabsCreateSplitFunction>();
  const std::string error =
      extensions::api_test_utils::RunFunctionAndReturnError(
          split.get(),
          base::StringPrintf("[[%d,%d]]", LogicalIdOfHostTab(host, first),
                             LogicalIdOfHostTab(host, second)),
          browser()->GetProfile());
  EXPECT_EQ(error, GatewayRefusal(TabListMutation::kCreateSplit));
  EXPECT_TRUE(TabListInterface::From(host)->ListSplits().empty());
  ExpectSingle(space_id, first, host);
  ExpectSystemInvariants();
}

// a group that reached a host model outside the gateway (a Chromium
// feature, a restored session) still reports the logical window it belongs
// to, never the hidden host's SessionID.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       TabGroupObjectReportsTheLogicalWindowId) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  content::WebContents *first_contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(first));
  ASSERT_NE(first_contents, nullptr);
  const int logical_window_id =
      TangentExtensionApi::LogicalWindowId(first_contents);
  ASSERT_GT(logical_window_id, 0);
  ASSERT_NE(logical_window_id, host->GetSessionID().id());

  const int index =
      host->tab_strip_model()->GetIndexOfWebContents(first_contents);
  const tab_groups::TabGroupId group =
      host->tab_strip_model()->AddToNewGroup({index});
  const std::optional<extensions::api::tab_groups::TabGroup> object =
      extensions::ExtensionTabUtil::CreateTabGroupObject(group);
  ASSERT_TRUE(object.has_value());
  EXPECT_EQ(object->window_id, logical_window_id);
  host->tab_strip_model()->RemoveFromGroup({index});
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionMultiHighlightIsRefusedThroughTheFunction) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first);
  content::WebContents *first_contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(first));
  ASSERT_NE(first_contents, nullptr);
  const ui::ListSelectionModel before =
      host->tab_strip_model()->selection_model().GetListSelectionModel();

  // tabs.highlight has no Tangent preflight: stock code calls
  // TabListInterface::HighlightTabs and would respond with the window. The
  // gateway's refusal must replace that response.
  scoped_refptr<extensions::TabsHighlightFunction> highlight =
      NewExtensionFunction<extensions::TabsHighlightFunction>();
  const std::string error =
      extensions::api_test_utils::RunFunctionAndReturnError(
          highlight.get(),
          base::StringPrintf("[{\"windowId\":%d,\"tabs\":[0,1]}]",
                             TangentExtensionApi::LogicalWindowId(
                                 first_contents)),
          browser()->GetProfile());
  EXPECT_EQ(error, GatewayRefusal(TabListMutation::kHighlightMany));
  EXPECT_EQ(host->tab_strip_model()->selection_model().GetListSelectionModel(),
            before);
  ExpectSingle(space_id, first, host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionActiveTabsCreateIsPresentedByTheWorkspace) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(first);
  content::WebContents *first_contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(first));
  ASSERT_NE(first_contents, nullptr);

  scoped_refptr<extensions::TabsCreateFunction> create =
      NewExtensionFunction<extensions::TabsCreateFunction>();
  std::optional<base::Value> created =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          create.get(),
          base::StringPrintf(
              "[{\"windowId\":%d,\"url\":\"about:blank\",\"active\":true}]",
              TangentExtensionApi::LogicalWindowId(first_contents)),
          browser()->GetProfile());
  ASSERT_TRUE(created && created->is_dict());
  const std::optional<int> created_id = created->GetDict().FindInt("id");
  ASSERT_TRUE(created_id);
  const std::string created_tab = TangentIdOfLogicalTab(host, *created_id);
  ASSERT_FALSE(created_tab.empty());

  // The tab the extension was told is active is the tab the user sees.
  base::RunLoop().RunUntilIdle();
  ExpectSingle(space_id, created_tab, host);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionTabsDuplicateIsPresentedByTheWorkspace) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(first);

  scoped_refptr<extensions::TabsDuplicateFunction> duplicate =
      NewExtensionFunction<extensions::TabsDuplicateFunction>();
  std::optional<base::Value> duplicated =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          duplicate.get(),
          base::StringPrintf("[%d]", LogicalIdOfHostTab(host, first)),
          browser()->GetProfile());
  ASSERT_TRUE(duplicated && duplicated->is_dict());
  const std::optional<int> duplicate_id = duplicated->GetDict().FindInt("id");
  ASSERT_TRUE(duplicate_id);
  const std::string duplicate_tab = TangentIdOfLogicalTab(host, *duplicate_id);
  ASSERT_FALSE(duplicate_tab.empty());
  ASSERT_NE(duplicate_tab, first);

  base::RunLoop().RunUntilIdle();
  ExpectSingle(space_id, duplicate_tab, host);
  EXPECT_EQ(host->tab_strip_model()->count(), 2);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       StockCrossWindowMoveIntoSpaceHostIsRefused) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);

  // A non-Tangent Browser keeps the stock TabListBridge, whose cross-window
  // move downcast the destination's tab list to TabListBridge. Into a
  // Tangent host it must refuse before that cast and move nothing.
  Browser *popup = BrowserForInterface(
      CreateBrowserForPopup(browser()->GetProfile()));
  ASSERT_NE(popup, nullptr);
  ASSERT_FALSE(IsTangentLogicalBrowser(popup));
  chrome::AddTabAt(popup, GURL(url::kAboutBlankURL), -1, /*foreground=*/true);
  TabListInterface *popup_list = TabListInterface::From(popup);
  ASSERT_NE(popup_list, nullptr);
  const int popup_count = popup->tab_strip_model()->count();
  const int host_count = host->tab_strip_model()->count();
  popup_list->MoveTabToWindow(
      popup_list->GetTab(popup_count - 1)->GetHandle(), host->GetSessionID(),
      /*destination_index=*/0);
  EXPECT_EQ(popup->tab_strip_model()->count(), popup_count);
  EXPECT_EQ(host->tab_strip_model()->count(), host_count);
  ExpectSystemInvariants();
}

// with a favorite displayed, the host's physical active tab is a tab
// the user cannot see. No-tabId calls must act on the displayed favorite.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       NoTabIdCallsActOnTheDisplayedFavoriteNotTheHostTab) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string favorite_tab = AddTab(host, /*foreground=*/true);
  const std::string host_tab = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(favorite_tab);

  TangentSavedTabBridge *bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_NE(bridge, nullptr);
  ASSERT_TRUE(bridge->ready());
  const std::optional<base::Uuid> saved_id = bridge->AddRow(
      base::Uuid::ParseLowercase(space_id), "Test space",
      GURL("https://displayed-favorite.example/"), u"Displayed favorite",
      std::nullopt, base::Uuid::ParseLowercase(favorite_tab));
  ASSERT_TRUE(saved_id);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(space_id, saved_id->AsLowercaseString()),
                        favorite_tab, /*favorite=*/true,
                        favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  // The host's active tab is the ordinary tab; the viewport shows the
  // favorite.
  SelectTab(host_tab);
  SelectTab(favorite_tab);
  ASSERT_TRUE(Record()->active_displayed_tab());
  ASSERT_TRUE(Record()->active_displayed_tab()->is_favorite);
  content::WebContents *favorite_contents =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_NE(favorite_contents, nullptr);
  content::WebContents *host_contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(host_tab));
  ASSERT_NE(host_contents, nullptr);
  ASSERT_EQ(host->tab_strip_model()->GetActiveWebContents(), host_contents);
  const int favorite_id = TangentExtensionApi::LogicalTabId(favorite_contents);
  ASSERT_GT(favorite_id, 0);
  const GURL host_url = host_contents->GetVisibleURL();

  scoped_refptr<extensions::TabsGetSelectedFunction> get_selected =
      NewExtensionFunction<extensions::TabsGetSelectedFunction>();
  std::optional<base::Value> selected =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          get_selected.get(), "[]", browser()->GetProfile());
  ASSERT_TRUE(selected && selected->is_dict());
  EXPECT_EQ(selected->GetDict().FindInt("id"), favorite_id);

  // tabs.reload with no tabId reloads the favorite. Aimed at the host tab, the
  // host gets the pending reload and the favorite's wait times out.
  ASSERT_TRUE(content::WaitForLoadStop(host_contents));
  content::TestNavigationObserver favorite_reload(favorite_contents);
  ASSERT_TRUE(extensions::api_test_utils::RunFunction(
      NewExtensionFunction<extensions::TabsReloadFunction>(), "[]",
      browser()->GetProfile()));
  EXPECT_EQ(host_contents->GetController().GetPendingEntry(), nullptr);
  favorite_reload.Wait();

  // tabs.update navigates as its extension (initiator origin, URL checks).
  // tabs.update(tabId?, updateProperties): the harness does not fill the
  // optional leading tabId the way renderer bindings do.
  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL target = embedded_test_server()->GetURL("/title1.html");
  content::TestNavigationObserver favorite_update(favorite_contents);
  scoped_refptr<extensions::TabsUpdateFunction> update =
      NewExtensionFunction<extensions::TabsUpdateFunction>();
  update->set_extension(
      extensions::ExtensionBuilder("No-tabId updater").Build());
  std::optional<base::Value> updated =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          update.get(),
          base::StringPrintf("[null,{\"url\":\"%s\"}]",
                             target.spec().c_str()),
          browser()->GetProfile());
  ASSERT_TRUE(updated && updated->is_dict());
  EXPECT_EQ(updated->GetDict().FindInt("id"), favorite_id);
  favorite_update.Wait();
  EXPECT_EQ(favorite_contents->GetLastCommittedURL(), target);
  EXPECT_EQ(host_contents->GetVisibleURL(), host_url);
  ExpectSystemInvariants();
}

// password-manager pop-outs and wallet prompts open popup windows.
// A popup is a stock popup Browser (its own small window), never a space. A
// normal window (a new space), a tab moved out of its space and an Incognito
// window are refused with an error that says what to do, and nothing is
// created.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionWindowsCreateOpensPopupsAndRefusesSpaces) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab);
  scoped_refptr<const extensions::Extension> extension =
      extensions::ExtensionBuilder("Popup opener").Build();

  scoped_refptr<extensions::WindowsCreateFunction> popup =
      NewExtensionFunction<extensions::WindowsCreateFunction>();
  popup->set_extension(extension);
  std::optional<base::Value> created =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          popup.get(),
          "[{\"type\":\"popup\",\"url\":\"about:blank\",\"width\":360,"
          "\"height\":600}]",
          browser()->GetProfile());
  ASSERT_TRUE(created && created->is_dict());
  const std::string *type = created->GetDict().FindString("type");
  ASSERT_NE(type, nullptr);
  EXPECT_EQ(*type, "popup");

  const auto refusal = [&](const std::string &args) {
    scoped_refptr<extensions::WindowsCreateFunction> function =
        NewExtensionFunction<extensions::WindowsCreateFunction>();
    function->set_extension(extension);
    function->SetName("windows.create");
    return extensions::api_test_utils::RunFunctionAndReturnError(
        function.get(), args, browser()->GetProfile());
  };
  const int host_count = host->tab_strip_model()->count();
  const size_t window_count = GetAllBrowserWindowInterfaces().size();
  const std::string spaces =
      "Tangent windows are spaces, created from the Tangent window; nothing "
      "was changed.";
  EXPECT_EQ(refusal("[{\"url\":\"about:blank\"}]"), spaces);
  EXPECT_EQ(refusal("[]"), spaces);
  EXPECT_EQ(refusal(base::StringPrintf("[{\"tabId\":%d}]",
                                       LogicalIdOfHostTab(host, tab))),
            spaces);
  EXPECT_EQ(refusal(base::StringPrintf("[{\"type\":\"popup\",\"tabId\":%d}]",
                                       LogicalIdOfHostTab(host, tab))),
            "Tangent tabs stay in their space; a popup window cannot take one; "
            "nothing was changed.");
  const std::string incognito =
      "Tangent opens Incognito windows from the Tangent window; nothing was "
      "changed.";
  EXPECT_EQ(refusal("[{\"url\":\"about:blank\",\"incognito\":true}]"),
            incognito);
  EXPECT_EQ(refusal("[{\"type\":\"popup\",\"url\":\"about:blank\","
                    "\"incognito\":true}]"),
            incognito);
  EXPECT_EQ(refusal("[{\"url\":\"https://example.com/private/path?q=1\"}]"),
            spaces);
  EXPECT_FALSE(browser()->GetProfile()->HasPrimaryOTRProfile());
  EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), window_count);
  EXPECT_EQ(host->tab_strip_model()->count(), host_count);

  // Each refusal is reported once, in order, with its kind, for GPUI to
  // decide whether the user hears about it. The arguments travel as the
  // extension sent them; GPUI reduces them before anything is shown or saved.
  base::RunLoop().RunUntilIdle();
  std::vector<ExtensionRefusalKind> kinds;
  for (const ExtensionRefusalFact& fact : extension_refusals()) {
    kinds.push_back(fact.kind);
  }
  EXPECT_EQ(kinds, (std::vector<ExtensionRefusalKind>{
                       ExtensionRefusalKind::kNewWindow,
                       ExtensionRefusalKind::kNewWindow,
                       ExtensionRefusalKind::kNewWindow,
                       ExtensionRefusalKind::kPopupTakesTab,
                       ExtensionRefusalKind::kIncognitoWindow,
                       ExtensionRefusalKind::kIncognitoWindow,
                       ExtensionRefusalKind::kNewWindow,
                   }));
  ASSERT_FALSE(extension_refusals().empty());
  const ExtensionRefusalFact& last = extension_refusals().back();
  EXPECT_EQ(last.extension_id, extension->id());
  EXPECT_EQ(last.api, "windows.create");
  EXPECT_EQ(last.arguments_json,
            R"([{"url":"https://example.com/private/path?q=1"}])");
  ExpectSingle(space_id, tab, host);
  ExpectSystemInvariants();
}

// a real unpacked MV3 extension pops its vault out the way a password
// manager does: its service worker calls chrome.windows.create({type:
// "popup"}). As in Chrome, the popup is its own window holding the
// extension page, the extension lists it as a "popup" window and can close
// it, and no space changes. The same extension asking for a normal window
// gets Tangent's refusal, and nothing changes.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionFixtureOpensPopupAndNormalWindows) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab);
  const int host_count = host->tab_strip_model()->count();

  extensions::TestExtensionDir dir;
  dir.WriteManifest(R"({
    "name": "Vault pop-out",
    "version": "1",
    "manifest_version": 3,
    "background": {"service_worker": "worker.js"}
  })");
  dir.WriteFile(FILE_PATH_LITERAL("worker.js"), "");
  dir.WriteFile(FILE_PATH_LITERAL("vault.html"), "<title>vault</title>");
  scoped_refptr<const extensions::Extension> extension =
      extensions::ChromeTestExtensionLoader(browser()->GetProfile())
          .LoadExtension(dir.UnpackedPath());
  ASSERT_TRUE(extension);
  const GURL vault = extension->GetResourceURL("vault.html");

  base::Value created = extensions::BackgroundScriptExecutor::ExecuteScript(
      browser()->GetProfile(), extension->id(),
      R"(chrome.windows.create({type: "popup", url: "vault.html",
                                width: 360, height: 600})
           .then(w => chrome.test.sendScriptResult(
                     {id: w.id, type: w.type}))
           .catch(e => chrome.test.sendScriptResult({error: e.message}));)",
      extensions::BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
  ASSERT_TRUE(created.is_dict()) << created;
  ASSERT_EQ(created.GetDict().FindString("error"), nullptr) << created;
  const std::optional<int> popup_id = created.GetDict().FindInt("id");
  ASSERT_TRUE(popup_id);
  EXPECT_EQ(*created.GetDict().FindString("type"), "popup");

  // The popup is the stock extension popup Browser (an app popup named for
  // the extension) showing the extension page.
  BrowserWindowInterface *popup = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    for (BrowserWindowInterface *candidate : GetAllBrowserWindowInterfaces()) {
      tabs::TabInterface *active = candidate->GetActiveTabInterface();
      if (candidate->GetType() == BrowserWindowInterface::TYPE_APP_POPUP &&
          active && active->GetContents()->GetVisibleURL() == vault) {
        popup = candidate;
      }
    }
    return popup != nullptr;
  }));
  content::WebContents *popup_contents =
      popup->GetActiveTabInterface()->GetContents();
  ASSERT_TRUE(content::WaitForLoadStop(popup_contents));

  // The extension sees it among its windows, as a popup.
  base::Value listed = extensions::BackgroundScriptExecutor::ExecuteScript(
      browser()->GetProfile(), extension->id(),
      base::StringPrintf(
          R"(chrome.windows.getAll({windowTypes: ["popup"]})
               .then(ws => chrome.test.sendScriptResult(
                         ws.filter(w => w.id == %d).map(w => w.type))))",
          *popup_id),
      extensions::BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
  ASSERT_TRUE(listed.is_list()) << listed;
  ASSERT_EQ(listed.GetList().size(), 1u) << listed;
  EXPECT_EQ(listed.GetList()[0], base::Value("popup"));
  EXPECT_EQ(host->tab_strip_model()->count(), host_count);
  ExpectSingle(space_id, tab, host);

  // And closes it with windows.remove, as a pop-out's "dock" button does.
  content::WebContentsDestroyedWatcher popup_closed(popup_contents);
  base::Value removed = extensions::BackgroundScriptExecutor::ExecuteScript(
      browser()->GetProfile(), extension->id(),
      base::StringPrintf(
          R"(chrome.windows.remove(%d)
               .then(() => chrome.test.sendScriptResult("removed"))
               .catch(e => chrome.test.sendScriptResult(e.message));)",
          *popup_id),
      extensions::BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
  EXPECT_EQ(removed, base::Value("removed"));
  popup_closed.Wait();
  EXPECT_EQ(host->tab_strip_model()->count(), host_count);
  ExpectSingle(space_id, tab, host);

  // A normal window would be a new space: refused, nothing created.
  const size_t window_count = GetAllBrowserWindowInterfaces().size();
  base::Value normal = extensions::BackgroundScriptExecutor::ExecuteScript(
      browser()->GetProfile(), extension->id(),
      R"(chrome.windows.create({url: "vault.html"})
           .then(w => chrome.test.sendScriptResult("created"))
           .catch(e => chrome.test.sendScriptResult(e.message));)",
      extensions::BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
  EXPECT_EQ(normal, base::Value("Tangent windows are spaces, created from the "
                                "Tangent window; nothing was changed."));
  EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), window_count);
  EXPECT_EQ(host->tab_strip_model()->count(), host_count);

  // The popup, its listing and its removal were not refusals; the normal
  // window is reported once, as the extension's own call.
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(extension_refusals().size(), 1u);
  const ExtensionRefusalFact& fact = extension_refusals()[0];
  EXPECT_EQ(fact.kind, ExtensionRefusalKind::kNewWindow);
  EXPECT_EQ(fact.extension_id, extension->id());
  EXPECT_EQ(fact.extension_name, "Vault pop-out");
  EXPECT_EQ(fact.extension_version, "1");
  EXPECT_EQ(fact.api, "windows.create");
  EXPECT_EQ(fact.arguments_json, R"([{"url":"vault.html"}])");
  EXPECT_FALSE(fact.tangent_version.empty());
  EXPECT_FALSE(fact.user_data_dir.empty());
  ExpectSingle(space_id, tab, host);
  ExpectSystemInvariants();
}

// tabs.create with no windowId targets the current window. While the
// focused viewport's space has no host yet, that is still a real logical
// window, so the tab waits for the host (the same materialization a
// windowId gets) instead of failing with "no current window".
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionTabsCreateMaterializesTheCurrentHostlessSpace) {
  const std::string hostless_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::CreateSpaceOutcome> created;
  service_->CreateSpaceForViewport(
      view_->viewport_id(), /*generation=*/75, hostless_space, profile_key_,
      "Hostless", "phosphor:circle", /*theme_colors=*/{"#334455"},
      /*theme_grain=*/0.0, /*theme_appearance=*/0,
      /*theme_translucency=*/0.0, created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::CreateSpaceOutcome::kCommitted);
  ASSERT_FALSE(service_->FindSpace(hostless_space)->host);
  const int space_window = TangentExtensionApi::CurrentLogicalWindowId(
      browser()->GetProfile(), /*include_incognito=*/false);
  ASSERT_GT(space_window, 0);

  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL url = embedded_test_server()->GetURL("/title1.html");
  scoped_refptr<extensions::TabsCreateFunction> create =
      NewExtensionFunction<extensions::TabsCreateFunction>();
  create->set_extension(extensions::ExtensionBuilder("Tab opener").Build());
  std::optional<base::Value> tab =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          create.get(),
          base::StringPrintf("[{\"url\":\"%s\"}]", url.spec().c_str()),
          browser()->GetProfile());
  ASSERT_TRUE(tab && tab->is_dict());
  EXPECT_EQ(tab->GetDict().FindInt("windowId"), space_window);
  ExpectSystemInvariants();
}

// The first tab of a hostless space a viewport shows is created and then
// activated in that viewport, a coordinator transaction of its own. The
// host's materialization receipt arrives from inside the coordinator's
// reducer; if tabs.create continued there, the activation would find the
// coordinator dispatching and fail as "busy". The receipt is posted, so the
// call succeeds with the tab active. An explicit windowId, so this pins the
// receipt's ordering apart from resolving the current window.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionTabsCreateActivatesTheFirstTabOfAShownSpace) {
  const std::string hostless_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::CreateSpaceOutcome> created;
  service_->CreateSpaceForViewport(
      view_->viewport_id(), /*generation=*/76, hostless_space, profile_key_,
      "Hostless", "phosphor:circle", /*theme_colors=*/{"#334455"},
      /*theme_grain=*/0.0, /*theme_appearance=*/0,
      /*theme_translucency=*/0.0, created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::CreateSpaceOutcome::kCommitted);
  ASSERT_FALSE(service_->FindSpace(hostless_space)->host);
  const int space_window = TangentExtensionApi::CurrentLogicalWindowId(
      browser()->GetProfile(), /*include_incognito=*/false);
  ASSERT_GT(space_window, 0);

  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL url = embedded_test_server()->GetURL("/title1.html");
  scoped_refptr<extensions::TabsCreateFunction> create =
      NewExtensionFunction<extensions::TabsCreateFunction>();
  create->set_extension(extensions::ExtensionBuilder("Tab opener").Build());
  std::optional<base::Value> tab =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          create.get(),
          base::StringPrintf("[{\"windowId\":%d,\"url\":\"%s\"}]", space_window,
                             url.spec().c_str()),
          browser()->GetProfile());
  ASSERT_TRUE(tab && tab->is_dict());
  EXPECT_EQ(tab->GetDict().FindInt("windowId"), space_window);
  EXPECT_EQ(tab->GetDict().FindBool("active"), true);
  ASSERT_TRUE(service_->FindSpace(hostless_space)->host);
  ExpectSystemInvariants();
}

// the window bar's page fact is the displayed page's visible URL
// together with the security_state::SecurityLevel Chromium reports for that
// same entry, pushed in one call. GPUI owns the marker; these tests pin the
// fact it is projected from.
class TangentPageSecurityBrowserTest : public TangentWorkspacePresentationTest {
protected:
  struct PagePush {
    std::string url;
    uint8_t level = 0;
  };

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    host_resolver()->AddRule("*", "127.0.0.1");
    ASSERT_TRUE(embedded_test_server()->Start());
    embedded_https_test_server().SetSSLConfig(
        net::EmbeddedTestServer::CERT_TEST_NAMES);
    ASSERT_TRUE(embedded_https_test_server().Start());
    expired_server_.SetSSLConfig(net::EmbeddedTestServer::CERT_EXPIRED);
    expired_server_.AddDefaultHandlers(GetChromeTestDataDir());
    ASSERT_TRUE(expired_server_.Start());
    SetPagePushCallbackForTesting(base::BindRepeating(
        [](TangentPageSecurityBrowserTest *test, uintptr_t,
           const std::string &url, uint8_t level) {
          test->pushes_.push_back({url, level});
        },
        base::Unretained(this)));
  }

  void TearDownOnMainThread() override {
    SetPagePushCallbackForTesting({});
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  // Shows one fresh tab in a fresh space and returns its contents.
  content::WebContents *DisplayFreshTab() {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    Browser *space_host = AddBoundSpace(space_id);
    EXPECT_NE(space_host, nullptr);
    if (!space_host) {
      return nullptr;
    }
    SelectSpace(space_id);
    SelectTab(AddTab(space_host, /*foreground=*/true));
    base::RunLoop().RunUntilIdle();
    return service_->DisplayedContents(view_->viewport_id());
  }

  // Waits for the bar to be told `url` at `level`. A push that names the URL
  // at another level (a navigation's pending entry has none yet) is not the
  // answer; one that never arrives fails with the last push seen.
  void ExpectPagePush(const GURL &url, security_state::SecurityLevel level) {
    const std::string spec = url.spec();
    const bool arrived = base::test::RunUntil([&] {
      return !pushes_.empty() && pushes_.back().url == spec &&
             pushes_.back().level == static_cast<uint8_t>(level);
    });
    EXPECT_TRUE(arrived)
        << "expected " << spec << " at level " << level << ", last push: "
        << (pushes_.empty() ? std::string("none")
                            : pushes_.back().url + " at level " +
                                  base::NumberToString(pushes_.back().level));
  }

  net::EmbeddedTestServer expired_server_{net::EmbeddedTestServer::TYPE_HTTPS};
  std::vector<PagePush> pushes_;
};

IN_PROC_BROWSER_TEST_F(TangentPageSecurityBrowserTest,
                       HttpAndHttpsReachTheBarAsDifferentFacts) {
  content::WebContents *displayed = DisplayFreshTab();
  ASSERT_NE(displayed, nullptr);

  const GURL http = embedded_test_server()->GetURL("example.test", "/title1.html");
  ASSERT_TRUE(content::NavigateToURL(displayed, http));
  ExpectPagePush(http, security_state::WARNING);

  const GURL https =
      embedded_https_test_server().GetURL("a.test", "/title1.html");
  ASSERT_TRUE(content::NavigateToURL(displayed, https));
  ExpectPagePush(https, security_state::SECURE);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPageSecurityBrowserTest,
                       ACertificateErrorReachesTheBarAsDangerous) {
  content::WebContents *displayed = DisplayFreshTab();
  ASSERT_NE(displayed, nullptr);
  const GURL expired = expired_server_.GetURL("a.test", "/title1.html");
  // The interstitial commits as an error page, so the navigation "fails".
  std::ignore = content::NavigateToURL(displayed, expired);
  ExpectPagePush(expired, security_state::DANGEROUS);
}

IN_PROC_BROWSER_TEST_F(TangentPageSecurityBrowserTest,
                       FilesAndAboutBlankReachTheBarAsNeutral) {
  content::WebContents *displayed = DisplayFreshTab();
  ASSERT_NE(displayed, nullptr);
  const GURL file = chrome_test_utils::GetTestUrl(
      base::FilePath(), base::FilePath(FILE_PATH_LITERAL("title1.html")));
  ASSERT_TRUE(file.SchemeIsFile());
  ASSERT_TRUE(content::NavigateToURL(displayed, file));
  ExpectPagePush(file, security_state::NONE);

  ASSERT_TRUE(content::NavigateToURL(displayed, GURL(url::kAboutBlankURL)));
  ExpectPagePush(GURL(url::kAboutBlankURL), security_state::NONE);
}

// The level can change with no navigation at all; content reports that only
// to observers of the one WebContents. Without the window page's observer
// the bar keeps the lock it showed before the change.
IN_PROC_BROWSER_TEST_F(TangentPageSecurityBrowserTest,
                       ALevelChangeWithoutNavigationReachesTheBar) {
  content::WebContents *displayed = DisplayFreshTab();
  ASSERT_NE(displayed, nullptr);
  const GURL https =
      embedded_https_test_server().GetURL("a.test", "/title1.html");
  ASSERT_TRUE(content::NavigateToURL(displayed, https));
  ExpectPagePush(https, security_state::SECURE);

  chrome_security_state::ScopedMaliciousContentStatusForTesting malware(
      security_state::MALICIOUS_CONTENT_STATUS_MALWARE);
  displayed->DidChangeVisibleSecurityState();
  ExpectPagePush(https, security_state::DANGEROUS);
}

// one command table (Rust, tangent-ui/src/commands.rs) is what the menu
// bar shows, what keys resolve to and what runs. These tests read the real
// main menu and Chromium's own key lookup, and execute through Chromium's
// command funnel, so they hold the installed result, not the table.
class TangentCommandTableBrowserTest : public TangentWorkspacePresentationTest {
protected:
  struct Run {
    int command = 0;
    bool claimed = false;
  };
  // A Browser a command entered Chromium's command funnel with.
  struct Entry {
    raw_ptr<Browser> browser;
    int command = 0;
  };

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    SetRunCommandCallbackForTesting(base::BindRepeating(
        [](TangentCommandTableBrowserTest *test, uintptr_t, int command,
           bool claimed) { test->runs_.push_back({command, claimed}); },
        base::Unretained(this)));
    SetBrowserCommandEntryObserverForTesting(base::BindRepeating(
        [](TangentCommandTableBrowserTest *test, Browser *browser,
           int command) { test->entries_.push_back({browser, command}); },
        base::Unretained(this)));
    TangentBrowserView::SetGpuiEventObserverForTesting(base::BindRepeating(
        [](TangentCommandTableBrowserTest *test, std::string_view type) {
          test->events_.emplace_back(type);
        },
        base::Unretained(this)));
  }

  void TearDownOnMainThread() override {
    SetRunCommandCallbackForTesting({});
    SetBrowserCommandEntryObserverForTesting({});
    TangentBrowserView::SetGpuiEventObserverForTesting({});
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  // The Browser `command` first entered the funnel with since `entries_` was
  // last cleared.
  Browser *FirstEntry(int command) const {
    for (const Entry &entry : entries_) {
      if (entry.command == command) {
        return entry.browser;
      }
    }
    return nullptr;
  }

  bool SawEvent(std::string_view type) const {
    return std::ranges::find(events_, type) != events_.end();
  }

  static NSMenuItem *ItemWithTag(NSMenu *menu, NSInteger tag) {
    for (NSMenuItem *item in menu.itemArray) {
      if (item.hasSubmenu) {
        if (NSMenuItem *found = ItemWithTag(item.submenu, tag)) {
          return found;
        }
      } else if (item.tag == tag) {
        return item;
      }
    }
    return nil;
  }

  // Every main-menu item carrying this key equivalent.
  static void ItemsWithKey(NSMenu *menu, NSString *key,
                           NSEventModifierFlags mask,
                           std::vector<NSMenuItem *> *out) {
    for (NSMenuItem *item in menu.itemArray) {
      if (item.hasSubmenu) {
        ItemsWithKey(item.submenu, key, mask, out);
      } else if ([item.keyEquivalent isEqualToString:key] &&
                 item.keyEquivalentModifierMask == mask) {
        out->push_back(item);
      }
    }
  }

  static int CommandForKey(unsigned short key_code, unichar character,
                           NSEventModifierFlags modifiers) {
    return CommandForKeyEvent(cocoa_test_event_utils::KeyEventWithKeyCode(
                                  key_code, character, NSEventTypeKeyDown,
                                  modifiers))
        .chrome_command;
  }

  // Runs `command` through Chromium's funnel and returns what the command
  // table answered for it.
  std::optional<Run> Execute(int command) {
    runs_.clear();
    chrome::ExecuteCommand(browser(), command);
    for (const Run &run : runs_) {
      if (run.command == command) {
        return run;
      }
    }
    return std::nullopt;
  }

  static size_t TabsShowing(std::string_view url_prefix) {
    size_t count = 0;
    ForEachCurrentBrowserWindowInterfaceOrderedByActivation(
        [&](BrowserWindowInterface *window) {
          TabStripModel *strip = window->GetTabStripModel();
          for (int i = 0; strip && i < strip->count(); ++i) {
            if (strip->GetWebContentsAt(i)->GetVisibleURL().spec().starts_with(
                    url_prefix)) {
              ++count;
            }
          }
          return true;
        });
    return count;
  }

  std::vector<Run> runs_;
  std::vector<Entry> entries_;
  std::vector<std::string> events_;
};

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       CmdSIsTheSidebarInTheMenuBarAndSavePageGivesItUp) {
  NSMenu *main_menu = NSApp.mainMenu;
  ASSERT_NE(main_menu, nil);
  std::vector<NSMenuItem *> cmd_s;
  ItemsWithKey(main_menu, @"s", NSEventModifierFlagCommand, &cmd_s);
  ASSERT_EQ(cmd_s.size(), 1u) << "Cmd+S must belong to exactly one item";
  EXPECT_EQ(cmd_s[0].tag, TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR);
  EXPECT_NSEQ(cmd_s[0].title, @"Toggle Sidebar");
  EXPECT_FALSE(cmd_s[0].hidden);

  // Save Page As is Chromium's real save again, with no Cmd+S on it.
  NSMenuItem *save_page = ItemWithTag(main_menu, IDC_SAVE_PAGE);
  ASSERT_NE(save_page, nil);
  EXPECT_NSEQ(save_page.keyEquivalent, @"");

  // Downloads has an item of Tangent's own; History keeps Chromium's.
  NSMenuItem *downloads =
      ItemWithTag(main_menu, TANGENT_COMMAND_TANGENT_DOWNLOADS);
  ASSERT_NE(downloads, nil);
  EXPECT_NSEQ(downloads.title, @"Downloads");
  NSMenuItem *history = ItemWithTag(main_menu, IDC_SHOW_HISTORY);
  ASSERT_NE(history, nil);
  EXPECT_NSEQ(history.title, @"Show History");
  EXPECT_NSEQ(history.keyEquivalent, @"y");

  // Ctrl+1..9 are keyboard-only items.
  for (int n = 0; n <= 8; ++n) {
    NSMenuItem *space =
        ItemWithTag(main_menu, TANGENT_COMMAND_TANGENT_SELECT_SPACE_0 + n);
    ASSERT_NE(space, nil) << "Ctrl+" << n + 1;
    EXPECT_TRUE(space.hidden);
    EXPECT_EQ(space.keyEquivalentModifierMask, NSEventModifierFlagControl);
  }
}

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       KeysResolveToTheTablesCommands) {
  EXPECT_EQ(CommandForKey(kVK_ANSI_S, 's', NSEventModifierFlagCommand),
            TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR);
  EXPECT_EQ(CommandForKey(kVK_ANSI_Y, 'y', NSEventModifierFlagCommand),
            IDC_SHOW_HISTORY);
  EXPECT_EQ(CommandForKey(kVK_ANSI_J, 'J',
                          NSEventModifierFlagCommand | NSEventModifierFlagShift),
            TANGENT_COMMAND_TANGENT_DOWNLOADS);
  EXPECT_EQ(CommandForKey(kVK_ANSI_1, '1', NSEventModifierFlagControl),
            TANGENT_COMMAND_TANGENT_SELECT_SPACE_0);
  EXPECT_EQ(CommandForKey(kVK_ANSI_9, '9', NSEventModifierFlagControl),
            TANGENT_COMMAND_TANGENT_SELECT_LAST_SPACE);
  EXPECT_EQ(CommandForKey(kVK_Tab, '\t', NSEventModifierFlagControl),
            IDC_CYCLE_TO_NEXT_TAB);
  // Chromium's tab keys are untouched: Cmd+1 is still the first tab.
  EXPECT_EQ(CommandForKey(kVK_ANSI_1, '1', NSEventModifierFlagCommand),
            IDC_SELECT_TAB_0);
}

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       HistoryAndDownloadsOpenTangentsSurfacesNotStockPages) {
  const size_t history_before = TabsShowing("chrome://history");
  const size_t downloads_before = TabsShowing("chrome://downloads");
  // Each surface announces itself as it opens: the history panel asks for
  // its first page of results, the Library for its downloads.
  for (const auto &[command, opened] :
       {std::pair{IDC_SHOW_HISTORY, events::kHistoryQuery},
        std::pair{TANGENT_COMMAND_TANGENT_DOWNLOADS, events::kDownloadsOpened},
        std::pair{IDC_SHOW_DOWNLOADS, events::kDownloadsOpened}}) {
    events_.clear();
    std::optional<Run> run = Execute(command);
    ASSERT_TRUE(run) << command << " never reached the command table";
    EXPECT_TRUE(run->claimed) << command;
    EXPECT_TRUE(base::test::RunUntil([&] { return SawEvent(opened); }))
        << command << " did not open its surface (" << opened << ")";
  }
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(TabsShowing("chrome://history"), history_before);
  EXPECT_EQ(TabsShowing("chrome://downloads"), downloads_before);

  // Save Page As is not the table's; Chromium keeps it.
  std::optional<Run> save = Execute(IDC_SAVE_PAGE);
  ASSERT_TRUE(save);
  EXPECT_FALSE(save->claimed);
}

// Review of aef975a: palette and general-menu commands entered Chromium at the
// displayed page's host while keys entered at the window's Browser, so the
// two could disagree (before a presentation commits the palette's owner is
// null, and its New Window did nothing while Cmd+N worked).
IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       PaletteChromiumCommandsEnterTheFunnelWhereKeysDo) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  AddTab(host, /*foreground=*/true);
  base::RunLoop().RunUntilIdle();

  entries_.clear();
  chrome::ExecuteCommand(browser(), IDC_ZOOM_NORMAL);
  Browser *key_entry = FirstEntry(IDC_ZOOM_NORMAL);
  ASSERT_EQ(key_entry, BrowserForInterface(browser()));

  entries_.clear();
  base::DictValue palette;
  palette.Set("type", "browser_command");
  palette.Set("command", IDC_ZOOM_NORMAL);
  view_->OnGpuiEvent(EventJson(std::move(palette)));
  EXPECT_EQ(FirstEntry(IDC_ZOOM_NORMAL), key_entry)
      << "the palette entered at the space host, not where a key enters";
}

// Review of aef975a: Tangent's ids were supported and enabled in every
// Browser, so in a popup or an undocked DevTools window Cmd+S, Cmd+Shift+J
// and Ctrl+1 showed enabled and did nothing.
IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       TangentCommandsAreDisabledWhereNoTangentChromeRunsThem) {
  Browser *popup =
      BrowserForInterface(CreateBrowserForPopup(browser()->GetProfile()));
  ASSERT_NE(popup, nullptr);
  for (int command :
       {TANGENT_COMMAND_TANGENT_TOGGLE_SIDEBAR,
        TANGENT_COMMAND_TANGENT_DOWNLOADS,
        TANGENT_COMMAND_TANGENT_SELECT_SPACE_0}) {
    EXPECT_TRUE(chrome::SupportsCommand(browser(), command)) << command;
    EXPECT_TRUE(chrome::IsCommandEnabled(browser(), command)) << command;
    EXPECT_FALSE(chrome::SupportsCommand(popup, command)) << command;
    EXPECT_FALSE(chrome::IsCommandEnabled(popup, command)) << command;
  }
}

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       CtrlNineSwitchesToTheLastSpaceInRailOrder) {
  const std::string first = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string last = base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(first), nullptr);
  ASSERT_NE(AddBoundSpace(last), nullptr);
  SelectSpace(first);
  base::RunLoop().RunUntilIdle();

  std::optional<Run> run = Execute(TANGENT_COMMAND_TANGENT_SELECT_LAST_SPACE);
  ASSERT_TRUE(run);
  EXPECT_TRUE(run->claimed);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->CommittedSpaceId(view_->viewport_id()) == last;
  })) << "committed: " << service_->CommittedSpaceId(view_->viewport_id());
}

IN_PROC_BROWSER_TEST_F(TangentCommandTableBrowserTest,
                       CtrlTabSelectsTheNextTabTheSidebarShows) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  const std::string first = AddTab(host, /*foreground=*/true);
  const std::string second = AddTab(host, /*foreground=*/false);
  SelectTab(first);
  base::RunLoop().RunUntilIdle();

  std::optional<Run> run = Execute(IDC_CYCLE_TO_NEXT_TAB);
  ASSERT_TRUE(run);
  EXPECT_TRUE(run->claimed);
  content::WebContents *expected = nullptr;
  for (int i = 0; i < host->tab_strip_model()->count(); ++i) {
    content::WebContents *contents = host->tab_strip_model()->GetWebContentsAt(i);
    if (TangentTabId::GetOrCreate(contents).AsLowercaseString() == second) {
      expected = contents;
    }
  }
  ASSERT_NE(expected, nullptr);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == expected;
  }));
}


// Opens that name no window (docs/tab-model.md). Stock code opens pages for a
// profile without naming a window: an extension's options page, a page its
// background opens, the Web Store's report page. EX proved stock lands such
// an open in the viewport shell (which holds no tab) or in a hidden space
// host (never shown). Every one now goes through RouteWindowlessOpen.

// A profile a window shows: the open lands in that window's space host, in
// the background, and the window then displays it. The shell holds nothing
// and no window appears. An open naming the shell itself goes the same way.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowlessOpenLandsInTheShownSpaceAndIsDisplayed) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  const size_t windows = GetAllBrowserWindowInterfaces().size();
  // The harness's launch tab; an open must never add to it.
  const int shell_tabs = browser()->tab_strip_model()->count();

  for (BrowserWindowInterface *named :
       {static_cast<BrowserWindowInterface *>(nullptr), browser()}) {
    const int host_tabs = host->tab_strip_model()->count();
    NavigateParams params(browser()->GetProfile(),
                          GURL("about:blank#windowless"),
                          ui::PAGE_TRANSITION_LINK);
    params.browser = named;
    params.disposition = WindowOpenDisposition::NEW_FOREGROUND_TAB;
    params.window_action = NavigateParams::WindowAction::kShowWindow;
    Navigate(&params);

    content::WebContents *opened = params.navigated_or_inserted_contents;
    ASSERT_NE(opened, nullptr) << (named ? "named shell" : "no window");
    EXPECT_EQ(params.browser.get(), host);
    EXPECT_EQ(host->tab_strip_model()->count(), host_tabs + 1);
    EXPECT_NE(host->tab_strip_model()->GetIndexOfWebContents(opened),
              TabStripModel::kNoTab);
    EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
    EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
    EXPECT_TRUE(base::test::RunUntil([&] {
      return service_->DisplayedContents(view_->viewport_id()) == opened;
    }));
  }
  ExpectSystemInvariants();
}

// Two windows show the profile: the open lands in the space of the one
// active most recently, and follows focus when it moves.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowlessOpenLandsInTheMostRecentlyActiveWindow) {
  const std::string first_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string second_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *first_host = AddBoundSpace(first_space);
  Browser *second_host = AddBoundSpace(second_space);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(second_host, nullptr);
  SelectSpace(first_space);
  TangentBrowserView *second_view = AddViewport();
  base::test::TestFuture<SelectionOutcome> second_selected;
  service_->SelectSpace(second_view->viewport_id(), second_space,
                        second_selected.GetCallback());
  ASSERT_EQ(second_selected.Get(), SelectionOutcome::kCommitted);
  // The harness's launch tabs; an open must never add to them.
  BrowserWindowInterface *second_shell = second_view->browser();
  const int shell_tabs = browser()->tab_strip_model()->count();
  const int second_shell_tabs = second_shell->GetTabStripModel()->count();

  const auto focus = [&](const std::string &viewport_id) {
    base::test::TestFuture<Status> focused;
    service_->SetFocusedViewport(viewport_id, focused.GetCallback());
    EXPECT_EQ(focused.Get(), Status::kOk);
    base::test::TestFuture<Status> cleared;
    service_->ClearFocusedViewport(viewport_id, cleared.GetCallback());
    EXPECT_EQ(cleared.Get(), Status::kOk);
  };
  const auto open = [&](const GURL &url) -> content::WebContents * {
    NavigateParams params(browser()->GetProfile(), url,
                          ui::PAGE_TRANSITION_LINK);
    params.disposition = WindowOpenDisposition::NEW_FOREGROUND_TAB;
    Navigate(&params);
    return params.navigated_or_inserted_contents;
  };

  focus(view_->viewport_id());
  focus(second_view->viewport_id());
  content::WebContents *to_second = open(GURL("about:blank#second"));
  ASSERT_NE(to_second, nullptr);
  EXPECT_NE(second_host->tab_strip_model()->GetIndexOfWebContents(to_second),
            TabStripModel::kNoTab);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(second_view->viewport_id()) ==
           to_second;
  }));

  focus(view_->viewport_id());
  content::WebContents *to_first = open(GURL("about:blank#first"));
  ASSERT_NE(to_first, nullptr);
  EXPECT_NE(first_host->tab_strip_model()->GetIndexOfWebContents(to_first),
            TabStripModel::kNoTab);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == to_first;
  }));
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(second_shell->GetTabStripModel()->count(), second_shell_tabs);
  ExpectSystemInvariants();
}

// A link opened from another app (Tangent as the default browser) is a
// windowless open: it lands in the space the window shows, never in the
// shell, and no window is created.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       LinkFromAnotherAppLandsInTheShownSpace) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  const size_t windows = GetAllBrowserWindowInterfaces().size();
  const int shell_tabs = browser()->tab_strip_model()->count();
  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL url = embedded_test_server()->GetURL("/title1.html");

  [AppController.sharedController application:NSApp
                                     openURLs:@[ net::NSURLWithGURL(url) ]];
  content::WebContents *opened = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    for (int i = 0; i < host->tab_strip_model()->count(); ++i) {
      content::WebContents *contents =
          host->tab_strip_model()->GetWebContentsAt(i);
      if (contents->GetVisibleURL() == url) {
        opened = contents;
      }
    }
    return opened != nullptr;
  }));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == opened;
  }));
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), windows);
  ExpectSystemInvariants();
}

// The shown space has no host yet: it is prepared, then the open lands
// there and is displayed, still without touching the shell.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowlessOpenPreparesTheShownSpacesHost) {
  const std::string hostless_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<workspace::CreateSpaceOutcome> created;
  service_->CreateSpaceForViewport(
      view_->viewport_id(), /*generation=*/77, hostless_space, profile_key_,
      "Hostless", "phosphor:circle", /*theme_colors=*/{"#334455"},
      /*theme_grain=*/0.0, /*theme_appearance=*/0,
      /*theme_translucency=*/0.0, created.GetCallback());
  ASSERT_EQ(created.Get(), workspace::CreateSpaceOutcome::kCommitted);
  ASSERT_FALSE(service_->FindSpace(hostless_space)->host);
  // Preparing the host adds a hidden Browser, never a window.
  const auto windows_shown = [] {
    return std::ranges::count_if(
        GetAllBrowserWindowInterfaces(),
        [](BrowserWindowInterface *b) { return !IsInternalBrowser(b); });
  };
  const auto windows = windows_shown();
  const int shell_tabs = browser()->tab_strip_model()->count();

  const GURL url("about:blank#windowless-hostless");
  NavigateParams params(browser()->GetProfile(), url,
                        ui::PAGE_TRANSITION_LINK);
  params.disposition = WindowOpenDisposition::NEW_FOREGROUND_TAB;
  params.window_action = NavigateParams::WindowAction::kShowWindow;
  Navigate(&params);

  Browser *host = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    host = service_->SpaceHostBrowser(hostless_space);
    return host && host->tab_strip_model()->count() == 1;
  }));
  content::WebContents *opened = host->tab_strip_model()->GetWebContentsAt(0);
  EXPECT_EQ(opened->GetVisibleURL(), url);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == opened;
  }));
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(windows_shown(), windows);
  ExpectSystemInvariants();
}

// Production registers every window as a viewport during its bring-up,
// which browser tests skip; this registers each window a test opens, as it
// is created, so the gateway sees the window it opened.
class ViewportRegistrar : public BrowserCollectionObserver {
public:
  ViewportRegistrar() {
    observation_.Observe(GlobalBrowserCollection::GetInstance());
  }

  void OnBrowserCreated(BrowserWindowInterface *browser) override {
    if (IsInternalBrowser(browser)) {
      return;
    }
    auto *view = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(BrowserForInterface(browser)));
    if (view && view->viewport_id().empty()) {
      view->InitializeWorkspaceViewportForTesting();
    }
  }

private:
  base::ScopedObservation<GlobalBrowserCollection, BrowserCollectionObserver>
      observation_{this};
};

// The viewport other than `except` that shows `space_id`, or "".
std::string OtherViewportShowing(const std::string &space_id,
                                 const std::string &except) {
  for (const DisplayContext &context :
       DisplayContextRegistry::GetInstance()->All()) {
    if (context.viewport_id != except && context.space_id == space_id) {
      return context.viewport_id;
    }
  }
  return std::string();
}

// The tab of `host` showing `url`, or null.
content::WebContents *TabShowing(Browser *host, const GURL &url) {
  for (int i = 0; i < host->tab_strip_model()->count(); ++i) {
    content::WebContents *contents =
        host->tab_strip_model()->GetWebContentsAt(i);
    if (contents->GetVisibleURL() == url) {
      return contents;
    }
  }
  return nullptr;
}

// A profile no window shows: a new window
// opens on the profile's last-used space, not its first, and displays the
// open. The space's host outlives the windows that showed it, so the tab is
// in it when Navigate() returns, as CDP Target.createTarget needs. The
// window the user is in keeps its space, and no shell or other space's host
// gains a tab.
IN_PROC_BROWSER_TEST_F(
    TangentWorkspacePresentationTest,
    WindowlessOpenForAnUnshownProfileOpensAWindowOnItsLastUsedSpace) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  Profile *unshown = CreateProfile(u"Windowless Unshown");
  ASSERT_NE(unshown, nullptr);
  const std::string first_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string last_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *first_host = AddBoundSpaceForProfile(first_space, unshown);
  Browser *last_host = AddBoundSpaceForProfile(last_space, unshown);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(last_host, nullptr);
  // The window shows the profile's second space, then moves on.
  SelectSpace(last_space);
  SelectSpace(space_id);
  const int first_tabs = first_host->tab_strip_model()->count();
  const int host_tabs = host->tab_strip_model()->count();
  const int shell_tabs = browser()->tab_strip_model()->count();
  ViewportRegistrar registrar;

  const GURL url("about:blank#unshown");
  NavigateParams params(unshown, url, ui::PAGE_TRANSITION_LINK);
  params.disposition = WindowOpenDisposition::NEW_FOREGROUND_TAB;
  params.window_action = NavigateParams::WindowAction::kShowWindow;
  Navigate(&params);
  content::WebContents *opened = params.navigated_or_inserted_contents;
  ASSERT_NE(opened, nullptr);
  EXPECT_EQ(TabShowing(last_host, url), opened);

  std::string opened_viewport;
  ASSERT_TRUE(base::test::RunUntil([&] {
    opened_viewport = OtherViewportShowing(last_space, view_->viewport_id());
    return !opened_viewport.empty();
  }));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(opened_viewport) == opened;
  }));
  Browser *opened_shell =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(
          opened_viewport);
  ASSERT_NE(opened_shell, nullptr);
  EXPECT_EQ(opened_shell->tab_strip_model()->count(), 0);
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), space_id);
  EXPECT_EQ(first_host->tab_strip_model()->count(), first_tabs);
  EXPECT_EQ(host->tab_strip_model()->count(), host_tabs);
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  ExpectSystemInvariants();
}

// A link from another app opens for AppController's last profile, which
// follows the profile a window shows. Once no window shows it (its windows
// closed), links open one window on its last-used space; a second link
// joins it.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       LinksFromAnotherAppForAnUnshownProfileOpenOneWindow) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  Profile *other = CreateProfile(u"Link Other");
  ASSERT_NE(other, nullptr);
  const std::string other_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpaceForProfile(other_space, other), nullptr);
  // The window shows this profile's space, then the other profile's, and
  // the last profile stays this one.
  SelectSpace(space_id);
  SelectSpace(other_space);
  [AppController.sharedController
      setLastProfileForTesting:browser()->GetProfile()];
  const int shell_tabs = browser()->tab_strip_model()->count();
  const auto windows_shown = [] {
    return std::ranges::count_if(
        GetAllBrowserWindowInterfaces(),
        [](BrowserWindowInterface *b) { return !IsInternalBrowser(b); });
  };
  const auto windows = windows_shown();
  ViewportRegistrar registrar;
  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL first = embedded_test_server()->GetURL("/title1.html");
  const GURL second = embedded_test_server()->GetURL("/title2.html");

  [AppController.sharedController
            application:NSApp
               openURLs:@[ net::NSURLWithGURL(first), net::NSURLWithGURL(second) ]];
  content::WebContents *opened = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    opened = TabShowing(host, first);
    return opened && TabShowing(host, second);
  }));
  const std::string opened_viewport =
      OtherViewportShowing(space_id, view_->viewport_id());
  ASSERT_FALSE(opened_viewport.empty());
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(opened_viewport) == opened;
  }));
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), other_space);
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_tabs);
  EXPECT_EQ(windows_shown(), windows + 1);
  ExpectSystemInvariants();
}

// An Incognito profile no window shows gets a new Incognito window, which is
// its own space's host and holds the open.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowlessOpenForAnUnshownIncognitoProfileOpensAWindow) {
  Profile *incognito =
      browser()->GetProfile()->GetPrimaryOTRProfile(/*create_if_needed=*/true);
  const GURL url("about:blank#incognito");
  NavigateParams params(incognito, url, ui::PAGE_TRANSITION_LINK);
  params.disposition = WindowOpenDisposition::NEW_FOREGROUND_TAB;
  params.window_action = NavigateParams::WindowAction::kShowWindow;
  Navigate(&params);

  Browser *window = BrowserForInterface(params.browser);
  ASSERT_NE(window, nullptr);
  EXPECT_EQ(window->GetProfile(), incognito);
  ASSERT_NE(params.navigated_or_inserted_contents, nullptr);
  EXPECT_NE(window->tab_strip_model()->GetIndexOfWebContents(
                params.navigated_or_inserted_contents),
            TabStripModel::kNoTab);
}

// The stock window finders answer "this profile's window" with the window
// that SHOWS the profile: never a hidden space host, and never a shell for a
// profile it does not show. Tab work sent to that shell goes through the
// windowless-open gateway (above). A profile no window shows has none.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       StockWindowFindersReturnTheWindowShowingTheProfile) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  SelectSpace(space_id);
  Profile *unshown = CreateProfile(u"Finder Unshown");
  ASSERT_NE(unshown, nullptr);
  ASSERT_NE(AddBoundSpaceForProfile(
                base::Uuid::GenerateRandomV4().AsLowercaseString(), unshown),
            nullptr);

  const auto finders = [](Profile *profile) {
    return std::pair(
        ProfileBrowserCollection::GetForProfile(profile)->FindTabbedBrowser(
            /*match_original_profiles=*/false),
        extensions::browser_window_util::GetLastActiveNormalBrowserWithProfile(
            *profile, /*include_incognito_or_parent=*/false));
  };
  const auto [tabbed, last_active] = finders(browser()->GetProfile());
  EXPECT_EQ(tabbed, browser());
  EXPECT_EQ(last_active, browser());
  const auto [unshown_tabbed, unshown_last_active] = finders(unshown);
  EXPECT_EQ(unshown_tabbed, nullptr);
  EXPECT_EQ(unshown_last_active, nullptr);
}

// peek.md §8 "Command routing": page commands prefer the viewport's attached
// Peek. Each family below runs through the window's one command entry (the
// key path, or the palette's browser_command event), first with a Peek
// attached over a displayed favourite, then with that Peek dismissed. The
// anchor and the Peek are on different hosts so per-host zoom tells them
// apart.
class TangentPeekPageCommandTest : public TangentPeekNavigationBrowserTest {
protected:
  struct AttachedPeek {
    raw_ptr<content::WebContents> anchor = nullptr;
    raw_ptr<content::WebContents> peek = nullptr;
    workspace::PeekCommandTarget target;
  };

  // Displays a favourite at anchor.test and opens a Live Peek of peek.test
  // over it, attached in this window.
  void AttachPeek(AttachedPeek *out) {
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    Browser *space_host = AddBoundSpace(space_id);
    ASSERT_NE(space_host, nullptr);
    const GURL anchor_url =
        embedded_test_server()->GetURL("anchor.test", "/anchor");
    const std::string anchor_tab =
        AddTab(space_host, /*foreground=*/true, anchor_url);
    content::WebContents *anchor = TangentTabId::FindInModel(
        space_host->tab_strip_model(), base::Uuid::ParseLowercase(anchor_tab));
    ASSERT_NE(anchor, nullptr);
    ASSERT_TRUE(content::WaitForLoadStop(anchor));
    ASSERT_EQ(anchor->GetLastCommittedURL(), anchor_url);
    SelectSpace(space_id);
    SelectTab(anchor_tab);

    TangentSavedTabBridge *bridge =
        TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
    ASSERT_NE(bridge, nullptr);
    const base::Uuid saved_id =
        bridge
            ->AddRow(base::Uuid::ParseLowercase(space_id), "Test space",
                     anchor_url, u"Peek anchor", std::nullopt,
                     base::Uuid::ParseLowercase(anchor_tab))
            .value();
    base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
    service_->SetFavorite(SavedTarget(space_id, saved_id.AsLowercaseString()),
                          anchor_tab, /*favorite=*/true,
                          favorited.GetCallback());
    ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
    SelectTab(anchor_tab);

    // Where GPUI would lay the Peek card; the native attach needs it.
    view_->peek_presentation().SetBounds(gfx::Rect(40, 40, 640, 480),
                                         /*corner_radius=*/12);
    workspace::PeekOpenIntent intent;
    intent.source_viewport_id = workspace::ViewportId(view_->viewport_id());
    intent.profile_key = workspace::ProfileKey(profile_key_);
    intent.anchor_saved_id = workspace::SavedId(saved_id.AsLowercaseString());
    intent.anchor_tab_id = workspace::TabId(anchor_tab);
    intent.trigger.favorite_row_url = anchor_url;
    intent.trigger.source_last_committed_url = anchor->GetLastCommittedURL();
    intent.trigger.destination_url =
        embedded_test_server()->GetURL("peek.test", "/peek");
    intent.trigger.disposition = WindowOpenDisposition::CURRENT_TAB;
    intent.trigger.source_is_primary_main_frame = true;
    intent.trigger.source_is_exact_displayed_favorite = true;
    intent.trigger.renderer_initiated = true;
    intent.trigger.initiated_by_link_click = true;
    intent.trigger.has_transient_user_activation = true;
    base::test::TestFuture<workspace::PeekOpenOutcome> opened;
    service_->OpenPeek(std::move(intent), opened.GetCallback());
    ASSERT_EQ(opened.Get(), workspace::PeekOpenOutcome::kOpened);
    const workspace::WorkspaceSnapshot snapshot = service_->CatalogSnapshot();
    ASSERT_EQ(snapshot.peeks.size(), 1u);
    const workspace::PeekRecord opening = snapshot.peeks.front();
    service_->CompletePeekOpening(opening.target(),
                                  PeekResponseDecision::kCommitLive);
    const workspace::PeekRecord *live =
        service_->state().FindPeek(opening.target());
    ASSERT_NE(live, nullptr);
    ASSERT_EQ(live->phase, workspace::PeekPhase::kLive);
    Browser *peek_host =
        TangentPresenterManager::GetInstance()->ResolvePeekHost(
            opening.peek_host_incarnation);
    ASSERT_NE(peek_host, nullptr);
    content::WebContents *peek = TangentTabId::FindInModel(
        peek_host->tab_strip_model(),
        base::Uuid::ParseLowercase(opening.peek_tab_id.value()));
    ASSERT_NE(peek, nullptr);
    ASSERT_TRUE(content::WaitForLoadStop(peek));
    ASSERT_EQ(peek->GetLastCommittedURL().host(), "peek.test");
    PeekOverlayPresenter *presenter =
        view_->transplant_controller()->peek_presenter();
    ASSERT_NE(presenter, nullptr);
    ASSERT_TRUE(base::test::RunUntil([&] {
      return presenter->is_attached() &&
             presenter->target().contents == peek;
    })) << "the Peek must be attached in this window";
    ASSERT_EQ(service_->DisplayedContents(view_->viewport_id()), anchor);
    out->anchor = anchor;
    out->peek = peek;
    out->target = workspace::PeekCommandTarget{
        workspace::ViewportId(view_->viewport_id()), live->anchor.profile_key,
        live->anchor.anchor_tab_id, live->generation, live->peek_tab_id};
  }

  void DismissPeek(const AttachedPeek &peek) {
    base::test::TestFuture<workspace::PeekCommandOutcome> dismissed;
    service_->DismissPeek(peek.target, dismissed.GetCallback());
    ASSERT_EQ(dismissed.Get(), workspace::PeekCommandOutcome::kCommitted);
    ASSERT_TRUE(service_->CatalogSnapshot().peeks.empty());
    ASSERT_FALSE(view_->transplant_controller()->peek_presenter()->is_attached());
    ASSERT_EQ(service_->DisplayedContents(view_->viewport_id()), peek.anchor);
  }

  void RunFromPalette(int command) {
    base::DictValue palette;
    palette.Set("type", "browser_command");
    palette.Set("command", command);
    view_->OnGpuiEvent(EventJson(std::move(palette)));
  }

  static bool FindActive(content::WebContents *contents) {
    find_in_page::FindTabHelper *helper =
        find_in_page::FindTabHelper::FromWebContents(contents);
    return helper && helper->find_ui_active();
  }

  // The last surfaces push to this window's GPUI.
  void RecordSurfacePushes() {
    SetSurfacesPushCallbackForTesting(base::BindLambdaForTesting(
        [this](uintptr_t handle, const std::vector<GpuiSurfaceInfo> &rows) {
          if (handle != view_->gpui_handle()) {
            return;
          }
          pushed_surfaces_.clear();
          for (const GpuiSurfaceInfo &row : rows) {
            pushed_surfaces_.push_back({row.id, row.pane, row.kind});
          }
        }));
  }

  struct PushedSurface {
    uint64_t id = 0;
    uint32_t pane = 0;
    GpuiSurfaceKind kind = GpuiSurfaceKind::kPermission;
  };

  // The find surface this window shows over its Peek, or 0.
  uint64_t PeekFindPushed() const {
    for (const PushedSurface &row : pushed_surfaces_) {
      if (row.pane == kGpuiSurfacePanePeek && row.kind == GpuiSurfaceKind::kFind) {
        return row.id;
      }
    }
    return 0;
  }

  static const surfaces::FindFacts *FindOn(content::WebContents *contents,
                                           uint64_t id,
                                           std::vector<surfaces::Surface> &live) {
    live = surfaces::TangentTabSurfaces::SurfacesOf(contents);
    for (const surfaces::Surface &surface : live) {
      if (surface.id.value() == id) {
        return std::get_if<surfaces::FindFacts>(&surface.facts);
      }
    }
    return nullptr;
  }

  // Runs Find from a key or the palette with a Peek attached, then with it
  // dismissed. With a Peek attached the window shows the Peek's own find bar
  // over the Peek (its Peek pane), the bar's query searches the Peek's page,
  // and the page under the Peek keeps no find.
  void ExpectFindFollowsTheAttachedPeek(bool from_palette) {
    const auto run = [&] {
      if (from_palette) {
        RunFromPalette(IDC_FIND);
      } else {
        chrome::ExecuteCommand(browser(), IDC_FIND);
      }
    };
    surfaces::SurfaceAudit::EnsureStarted();
    RecordSurfacePushes();
    AttachedPeek peek;
    ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
    const std::map<std::string, int> unowned_before =
        surfaces::SurfaceAudit::UnownedCountsForTesting();

    run();
    ASSERT_TRUE(base::test::RunUntil([&] { return PeekFindPushed() != 0; }))
        << "the window must show a find bar over the attached Peek";
    const uint64_t find_id = PeekFindPushed();
    std::vector<surfaces::Surface> live;
    EXPECT_NE(FindOn(peek.peek, find_id, live), nullptr)
        << "the bar over the Peek is the Peek page's own find";
    EXPECT_TRUE(FindActive(peek.peek));
    EXPECT_FALSE(FindActive(peek.anchor))
        << "Find must leave the page under the Peek alone";

    // Typing in the bar searches the Peek's page: the GPUI answer reaches the
    // Peek's find, and Chromium's count comes back as its facts.
    base::DictValue typed;
    typed.Set("type", "surface_action");
    typed.Set("id", base::NumberToString(find_id));
    typed.Set("action", "find");
    typed.Set("query", "only in the peek");
    view_->OnGpuiEvent(EventJson(std::move(typed)));
    EXPECT_TRUE(base::test::RunUntil([&] {
      const surfaces::FindFacts *facts = FindOn(peek.peek, find_id, live);
      return facts && facts->final_update && facts->match_count == 1;
    })) << "the Peek bar's query must find in the Peek's page";
    base::RunLoop().RunUntilIdle();
    EXPECT_TRUE(FindActive(peek.peek)) << "nothing may end a shown find bar";
    EXPECT_EQ(surfaces::SurfaceAudit::UnownedCountsForTesting(),
              unowned_before)
        << "a find bar over a Peek is displayable";

    ASSERT_NO_FATAL_FAILURE(DismissPeek(peek));
    EXPECT_TRUE(base::test::RunUntil([&] { return PeekFindPushed() == 0; }))
        << "a dismissed Peek takes its find bar with it";
    run();
    EXPECT_TRUE(base::test::RunUntil([&] { return FindActive(peek.anchor); }))
        << "with no Peek, Find opens on the displayed page";
    ExpectSystemInvariants();
  }

  void TearDownOnMainThread() override {
    SetSurfacesPushCallbackForTesting({});
    SetZoomPushCallbackForTesting({});
    TangentPeekNavigationBrowserTest::TearDownOnMainThread();
  }

  std::vector<PushedSurface> pushed_surfaces_;
};

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest, CmdFFindsInTheAttachedPeek) {
  ExpectFindFollowsTheAttachedPeek(/*from_palette=*/false);
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       PaletteFindFindsInTheAttachedPeek) {
  ExpectFindFollowsTheAttachedPeek(/*from_palette=*/true);
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       CmdRReloadsTheAttachedPeek) {
  AttachedPeek peek;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
  int anchor_navigations = 0;
  int peek_navigations = 0;
  content::DidFinishNavigationObserver anchor_observer(
      peek.anchor.get(),
      base::BindLambdaForTesting(
          [&](content::NavigationHandle *) { ++anchor_navigations; }));
  content::DidFinishNavigationObserver peek_observer(
      peek.peek.get(),
      base::BindLambdaForTesting(
          [&](content::NavigationHandle *) { ++peek_navigations; }));
  chrome::ExecuteCommand(browser(), IDC_RELOAD);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return peek_navigations == 1 && !peek.peek->IsLoading();
  })) << "Cmd+R must reload the attached Peek's page";
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(anchor_navigations, 0)
      << "Cmd+R must leave the page under the Peek alone";

  ASSERT_NO_FATAL_FAILURE(DismissPeek(peek));
  chrome::ExecuteCommand(browser(), IDC_RELOAD);
  EXPECT_TRUE(base::test::RunUntil([&] { return anchor_navigations == 1; }))
      << "with no Peek, Cmd+R reloads the displayed page";
  ExpectSystemInvariants();
}

// A stock infobar raised for the attached Peek's tab (a kind with its own
// view, not a GPUI card) shows over the top of the Peek PAGE, in Tangent's
// strip window above the Peek layer, and leaves with the attachment
//. The Peek page is a native layer above the
// GPUI overlay, so a strip in the views hierarchy would sit under it.
IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest,
                       StockInfoBarsShowOverTheAttachedPeekPage) {
  AttachedPeek peek;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
  PeekOverlayPresenter *const presenter =
      view_->transplant_controller()->peek_presenter();
  ASSERT_NE(presenter, nullptr);
  ASSERT_TRUE(presenter->is_attached());
  PeekStockInfoBars *const bars = presenter->stock_infobars_for_testing();
  ASSERT_NE(bars, nullptr);

  testing::NiceMock<MockTabSharingUI> sharing_ui;
  infobars::InfoBar *const infobar = TabSharingInfoBarDelegate::Create(
      infobars::ContentInfoBarManager::FromWebContents(peek.peek),
      /*old_infobar=*/nullptr, content::GlobalRenderFrameHostId(),
      content::GlobalRenderFrameHostId(), u"Shared tab", u"Capturer",
      peek.peek, TabSharingInfoBarDelegate::TabRole::kCapturedTab,
      TabSharingInfoBarDelegate::ButtonState::NOT_SHOWN,
      /*captured_surface_control_active=*/false, &sharing_ui,
      TabSharingInfoBarDelegate::TabShareType::CAPTURE);
  ASSERT_NE(infobar, nullptr);
  auto *const infobar_view = static_cast<InfoBarView *>(infobar);
  ASSERT_NE(bars->widget_for_testing(), nullptr)
      << "an infobar on the attached Peek's tab needs the Peek's strip";
  views::Widget *const strip_widget = bars->widget_for_testing();
  EXPECT_EQ(infobar_view->parent(), bars->strip_for_testing())
      << "the Peek's infobar is in the Peek's strip, not a pane's";
  EXPECT_EQ(strip_widget->parent(), view_->GetWidget())
      << "the strip's window is a child of the presenting viewport";
  EXPECT_TRUE(base::test::RunUntil([&] {
    return strip_widget->IsVisible() && infobar_view->IsDrawn() &&
           infobar_view->height() > 0;
  })) << "the Peek's infobar must show, non-empty: window visible="
         << strip_widget->IsVisible()
         << " bounds=" << strip_widget->GetWindowBoundsInScreen().ToString()
         << " strip=" << bars->strip_for_testing()->bounds().ToString()
         << " bar drawn=" << infobar_view->IsDrawn()
         << " height=" << infobar_view->height()
         << " computed=" << infobar->computed_height()
         << " target=" << infobar->target_height() << " animating="
         << std::as_const(*infobar).animation().is_animating() << " at "
         << std::as_const(*infobar).animation().GetCurrentValue();

  gfx::Rect page = presenter->bounds();
  views::View::ConvertRectToScreen(view_->GetWidget()->GetRootView(), &page);
  const gfx::Rect strip_bounds = strip_widget->GetWindowBoundsInScreen();
  EXPECT_EQ(strip_bounds.origin(), page.origin())
      << "the strip hangs from the top of the Peek page: "
      << strip_bounds.ToString() << " vs page " << page.ToString();
  EXPECT_EQ(strip_bounds.width(), page.width());
  EXPECT_GT(strip_bounds.height(), 0);
  EXPECT_LE(strip_bounds.height(), page.height());

  infobars::ContentInfoBarManager::FromWebContents(peek.peek)
      ->RemoveAllInfoBars(/*animate=*/false);
  EXPECT_TRUE(
      base::test::RunUntil([&] { return !strip_widget->IsVisible(); }))
      << "an empty Peek strip hides";

  ASSERT_NO_FATAL_FAILURE(DismissPeek(peek));
  EXPECT_FALSE(bars->widget_for_testing() &&
               bars->widget_for_testing()->IsVisible());
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentPeekPageCommandTest, ZoomZoomsTheAttachedPeek) {
  // Every browser test runs with strict surfaces, so Chromium's own zoom
  // bubble raising anywhere fails this test: the indicator is Tangent's.
  std::optional<std::pair<int, bool>> zoom_pushed;
  SetZoomPushCallbackForTesting(base::BindLambdaForTesting(
      [&](uintptr_t handle, int percent, bool on_peek) {
        if (handle == view_->gpui_handle()) {
          zoom_pushed = {percent, on_peek};
        }
      }));
  AttachedPeek peek;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek));
  const double anchor_level = content::HostZoomMap::GetZoomLevel(peek.anchor);
  const double peek_level = content::HostZoomMap::GetZoomLevel(peek.peek);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed == std::pair<int, bool>(100, true);
  })) << "an attached Peek's zoom is the Peek's indicator";

  chrome::ExecuteCommand(browser(), IDC_ZOOM_PLUS);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return content::HostZoomMap::GetZoomLevel(peek.peek) > peek_level;
  })) << "Zoom In must zoom the attached Peek's page";
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed && zoom_pushed->first > 100 && zoom_pushed->second;
  })) << "the zoomed Peek must show its zoom indicator over the Peek";
  RunFromPalette(IDC_ZOOM_NORMAL);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return content::HostZoomMap::GetZoomLevel(peek.peek) == peek_level;
  })) << "palette Actual Size must reset the attached Peek's page";
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed == std::pair<int, bool>(100, true);
  })) << "a reset Peek shows no zoom indicator";
  EXPECT_EQ(content::HostZoomMap::GetZoomLevel(peek.anchor), anchor_level)
      << "zoom must leave the page under the Peek alone";

  ASSERT_NO_FATAL_FAILURE(DismissPeek(peek));
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed && !zoom_pushed->second;
  })) << "a dismissed Peek hands the indicator back to the window's page";
  chrome::ExecuteCommand(browser(), IDC_ZOOM_PLUS);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return content::HostZoomMap::GetZoomLevel(peek.anchor) > anchor_level;
  })) << "with no Peek, Zoom In zooms the displayed page";
  EXPECT_TRUE(base::test::RunUntil([&] {
    return zoom_pushed && zoom_pushed->first > 100 && !zoom_pushed->second;
  })) << "the window's page shows its own zoom indicator";
  ExpectSystemInvariants();
}


// The site menu's facts are Chromium's PageInfo for the page it opened on,
// pushed under the opening's generation; a toggle goes through PageInfo and
// the next push shows Chromium's new state; another opening's write and a
// write after close change nothing.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SiteMenuPushesPageInfoAndATogglePushesChromiumsNewState) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *space_host = AddBoundSpace(space_id);
  ASSERT_NE(space_host, nullptr);
  SelectSpace(space_id);
  const std::string tab_id = AddTab(space_host, /*foreground=*/true);
  SelectTab(tab_id);
  base::RunLoop().RunUntilIdle();
  content::WebContents *displayed =
      TangentWorkspaceService::GetInstance()->DisplayedContents(
          view_->viewport_id());
  ASSERT_NE(displayed, nullptr);

  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL url = embedded_test_server()->GetURL("/title1.html");
  ASSERT_TRUE(content::NavigateToURL(displayed, url));
  HostContentSettingsMap *settings =
      HostContentSettingsMapFactory::GetForProfile(
          Profile::FromBrowserContext(displayed->GetBrowserContext()));
  settings->SetContentSettingDefaultScope(
      url, url, ContentSettingsType::NOTIFICATIONS, CONTENT_SETTING_ALLOW);

  std::vector<GpuiSiteControls> pushes;
  SetSiteControlsPushCallbackForTesting(base::BindLambdaForTesting(
      [&](uintptr_t, const GpuiSiteControls &controls) {
        pushes.push_back(controls);
      }));
  const auto notifications_row =
      [](const GpuiSiteControls &controls) -> std::optional<size_t> {
    for (size_t row = 0; row < controls.permissions.size(); ++row) {
      if (controls.permissions[row].kind ==
          static_cast<uint32_t>(surfaces::PermissionKind::kNotifications)) {
        return row;
      }
    }
    return std::nullopt;
  };
  const auto control_event = [](uint64_t generation, base::DictValue control) {
    base::DictValue event;
    event.Set("type", "site_control");
    event.Set("generation", static_cast<double>(generation));
    event.Set("control", std::move(control));
    return EventJson(std::move(event));
  };
  const auto toggle = [](size_t row) {
    base::DictValue control;
    control.Set("kind", "permission");
    control.Set("row", static_cast<int>(row));
    return control;
  };

  base::DictValue opened;
  opened.Set("type", "site_controls_opened");
  opened.Set("generation", 7.0);
  view_->OnGpuiEvent(EventJson(std::move(opened)));
  ASSERT_TRUE(base::test::RunUntil([&] { return !pushes.empty(); }))
      << "opening the site menu must push the page's PageInfo facts";
  const GpuiSiteControls first = pushes.back();
  EXPECT_EQ(first.generation, 7u);
  EXPECT_FALSE(first.site.empty());
  const std::optional<size_t> row = notifications_row(first);
  ASSERT_TRUE(row) << "a user-set permission is one of PageInfo's rows";
  EXPECT_TRUE(first.permissions[*row].on);
  EXPECT_TRUE(first.permissions[*row].settable);

  // Another opening's write is refused: nothing changes.
  view_->OnGpuiEvent(control_event(6, toggle(*row)));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(settings->GetContentSetting(url, url,
                                        ContentSettingsType::NOTIFICATIONS),
            CONTENT_SETTING_ALLOW);

  // This opening's toggle is Chromium's own transition, and the push after
  // it carries Chromium's new state.
  const size_t before = pushes.size();
  view_->OnGpuiEvent(control_event(7, toggle(*row)));
  ASSERT_TRUE(base::test::RunUntil([&] {
    if (pushes.size() <= before) {
      return false;
    }
    const std::optional<size_t> now = notifications_row(pushes.back());
    return now && !pushes.back().permissions[*now].on;
  })) << "the toggle's push must show the permission off";
  EXPECT_EQ(pushes.back().generation, 7u);
  EXPECT_EQ(settings->GetContentSetting(url, url,
                                        ContentSettingsType::NOTIFICATIONS),
            CONTENT_SETTING_BLOCK);

  // Closing the menu ends the session: a late write for it does nothing.
  view_->OnGpuiEvent(TypedEvent("transient_ui_closed"));
  base::RunLoop().RunUntilIdle();
  view_->OnGpuiEvent(control_event(7, toggle(*row)));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(settings->GetContentSetting(url, url,
                                        ContentSettingsType::NOTIFICATIONS),
            CONTENT_SETTING_BLOCK);
  SetSiteControlsPushCallbackForTesting({});
  ExpectSystemInvariants();
}

// windows.get, windows.getCurrent and tabs.getAllInWindow carry no Tangent
// code of their own: each answers through the resolved controller's
// CreateWindowValueForExtension/CreateTabList, which the window-controller
// seam makes logical. A committed and a background space both answer with
// their logical window, never a hidden host's SessionID.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WindowReadsAnswerLogicallyThroughTheControllerSeam) {
  const std::string current_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string background_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *current_host = AddBoundSpace(current_space);
  Browser *background_host = AddBoundSpace(background_space);
  ASSERT_NE(current_host, nullptr);
  ASSERT_NE(background_host, nullptr);
  const std::string current_tab = AddTab(current_host, /*foreground=*/true);
  AddTab(background_host, /*foreground=*/true);
  AddTab(background_host, /*foreground=*/false);
  SelectSpace(current_space);
  SelectTab(current_tab);
  ASSERT_TRUE(TangentExtensionApi::Present(view_->viewport_id()));
  Profile *profile = browser()->GetProfile();

  const int current_window = TangentExtensionApi::CurrentLogicalWindowId(
      profile, /*include_incognito=*/false);
  ASSERT_GE(current_window, 0);
  const int background_window = TangentExtensionApi::LogicalWindowId(
      background_host->tab_strip_model()->GetWebContentsAt(0));
  ASSERT_GE(background_window, 0);
  ASSERT_NE(background_window, current_window);
  const std::set<int> host_ids = {current_host->GetSessionID().id(),
                                  background_host->GetSessionID().id()};

  const auto tab_ids = [](const base::ListValue &tabs) {
    std::vector<int> ids;
    for (const base::Value &tab : tabs) {
      ids.push_back(tab.GetDict().FindInt("id").value_or(-1));
    }
    return ids;
  };
  const auto expect_window = [&](const std::optional<base::Value> &window,
                                 int window_id) {
    ASSERT_TRUE(window && window->is_dict());
    EXPECT_EQ(window->GetDict().FindInt("id"), window_id);
    const std::string *type = window->GetDict().FindString("type");
    ASSERT_NE(type, nullptr);
    EXPECT_EQ(*type, "normal");
    const base::ListValue *tabs = window->GetDict().FindList("tabs");
    ASSERT_NE(tabs, nullptr);
    EXPECT_EQ(tab_ids(*tabs),
              tab_ids(TangentExtensionApi::CreateTabList(
                  window_id, /*extension=*/nullptr,
                  extensions::mojom::ContextType::kPrivilegedExtension)));
    for (const base::Value &tab : *tabs) {
      EXPECT_EQ(tab.GetDict().FindInt("windowId"), window_id);
    }
  };

  for (const int window_id : {current_window, background_window}) {
    SCOPED_TRACE(window_id);
    expect_window(extensions::api_test_utils::RunFunctionAndReturnSingleResult(
                      NewExtensionFunction<extensions::WindowsGetFunction>(),
                      base::StringPrintf("[%d, {\"populate\": true}]",
                                         window_id),
                      profile),
                  window_id);
    std::optional<base::Value> tabs =
        extensions::api_test_utils::RunFunctionAndReturnSingleResult(
            NewExtensionFunction<extensions::TabsGetAllInWindowFunction>(),
            base::StringPrintf("[%d]", window_id), profile);
    ASSERT_TRUE(tabs && tabs->is_list());
    EXPECT_EQ(tab_ids(tabs->GetList()),
              tab_ids(TangentExtensionApi::CreateTabList(
                  window_id, /*extension=*/nullptr,
                  extensions::mojom::ContextType::kPrivilegedExtension)));
  }
  EXPECT_EQ(tab_ids(TangentExtensionApi::CreateTabList(
                        background_window, /*extension=*/nullptr,
                        extensions::mojom::ContextType::kPrivilegedExtension))
                .size(),
            2u);

  expect_window(extensions::api_test_utils::RunFunctionAndReturnSingleResult(
                    NewExtensionFunction<extensions::WindowsGetCurrentFunction>(),
                    "[{\"populate\": true}]", profile),
                current_window);
  std::optional<base::Value> current_tabs =
      extensions::api_test_utils::RunFunctionAndReturnSingleResult(
          NewExtensionFunction<extensions::TabsGetAllInWindowFunction>(),
          "[]", profile);
  ASSERT_TRUE(current_tabs && current_tabs->is_list());
  EXPECT_EQ(tab_ids(current_tabs->GetList()),
            tab_ids(TangentExtensionApi::CreateTabList(
                current_window, /*extension=*/nullptr,
                extensions::mojom::ContextType::kPrivilegedExtension)));

  // A hidden host's SessionID names no window.
  for (const int host_id : host_ids) {
    EXPECT_NE(extensions::api_test_utils::RunFunctionAndReturnError(
                  NewExtensionFunction<extensions::WindowsGetFunction>(),
                  base::StringPrintf("[%d]", host_id), profile)
                  .find("No window with id"),
              std::string::npos);
  }
  ExpectSystemInvariants();
}


IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ReorderTabMovesThroughTheGatewayAndRefusesBadIndexes) {
  const std::string space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  const std::string second = AddTab(host, /*foreground=*/false);
  const std::string third = AddTab(host, /*foreground=*/false);
  TabStripModel *model = host->tab_strip_model();
  const int first_index = model->GetIndexOfWebContents(
      service_->Resolve(TabTarget(first)).contents);
  const int last_index = model->count() - 1;
  content::WebContents *active = model->GetActiveWebContents();

  EXPECT_EQ(service_->ReorderTab(TabTarget(first), last_index), last_index);
  EXPECT_EQ(model->GetIndexOfWebContents(
                service_->Resolve(TabTarget(first)).contents),
            last_index);
  EXPECT_EQ(model->GetActiveWebContents(), active)
      << "a reorder does not change which tab is active";
  EXPECT_EQ(service_->ReorderTab(TabTarget(first), last_index), last_index)
      << "already there";

  EXPECT_EQ(service_->ReorderTab(TabTarget(second), -1), std::nullopt);
  EXPECT_EQ(service_->ReorderTab(TabTarget(second), model->count()),
            std::nullopt);
  const std::string missing =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  EXPECT_EQ(service_->ReorderTab(TabTarget(missing), first_index),
            std::nullopt);
  EXPECT_NE(model->GetIndexOfWebContents(
                service_->Resolve(TabTarget(third)).contents),
            TabStripModel::kNoTab);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ActivatingInAHiddenSpaceRefusesASpaceOnScreen) {
  const std::string shown_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string hidden_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *shown_host = AddBoundSpace(shown_space);
  Browser *hidden_host = AddBoundSpace(hidden_space);
  ASSERT_NE(shown_host, nullptr);
  ASSERT_NE(hidden_host, nullptr);
  const std::string shown_first = AddTab(shown_host, /*foreground=*/true);
  const std::string shown_second = AddTab(shown_host, /*foreground=*/false);
  AddTab(hidden_host, /*foreground=*/true);
  const std::string hidden_other = AddTab(hidden_host, /*foreground=*/false);
  SelectSpace(shown_space);
  SelectTab(shown_first);

  content::WebContents *hidden_contents =
      service_->Resolve(TabTarget(hidden_other)).contents;
  ASSERT_NE(hidden_host->tab_strip_model()->GetActiveWebContents(),
            hidden_contents);
  EXPECT_TRUE(service_->ActivateTabInUnpresentedSpace(TabTarget(hidden_other)));
  EXPECT_EQ(hidden_host->tab_strip_model()->GetActiveWebContents(),
            hidden_contents);

  content::WebContents *shown_active =
      shown_host->tab_strip_model()->GetActiveWebContents();
  EXPECT_FALSE(service_->ActivateTabInUnpresentedSpace(TabTarget(shown_second)))
      << "a viewport's selection owns what its committed space shows";
  EXPECT_EQ(shown_host->tab_strip_model()->GetActiveWebContents(),
            shown_active);

  const std::string missing =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  EXPECT_FALSE(service_->ActivateTabInUnpresentedSpace(TabTarget(missing)));
  ExpectSystemInvariants();
}

} // namespace tangent
