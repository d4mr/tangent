// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include <map>

#include "base/compiler_specific.h"
#include "base/containers/span.h"
#include "base/scoped_observation.h"
#include "base/task/single_thread_task_runner.h"
#include "base/time/time.h"
#include "chrome/browser/extensions/extension_action_dispatcher.h"
#include "chrome/browser/themes/theme_service.h"
#include "chrome/browser/themes/theme_service_factory.h"
#include "extensions/browser/disable_reason.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/uninstall_reason.h"
#include "tangent/browser/ui/views/tangent_extensions_controller.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "ui/gfx/codec/png_codec.h"
#include "ui/gfx/image/image.h"
#include "ui/gfx/image/image_skia.h"
#include "ui/gfx/image/image_skia_rep.h"

namespace tangent::presentation_test {

// Every mutation an extension makes through a hidden host's tab list reaches
// TangentTabListGateway, which delegates, translates to the workspace, or
// refuses with an extension error. Each test below fails on a tree that
// registers the stock TabListBridge on Tangent hosts.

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

// The toolbar actions one window pushes to GPUI, and how often. One for each
// window may exist at a time.
class ExtensionActionPushes {
 public:
  struct Action {
    std::string title;
    std::string badge;
    SkColor color;
    int width;
  };

  explicit ExtensionActionPushes(uintptr_t window) : window_(window) {
    if (Recorders().empty()) {
      push_ = Push();
      Push() = &Record;
    }
    CHECK(Recorders().emplace(window_, this).second);
  }
  ~ExtensionActionPushes() {
    Recorders().erase(window_);
    if (Recorders().empty()) {
      Push() = push_;
    }
  }

  // Runs after each push, before anything can change what it showed.
  void set_on_push(base::RepeatingClosure on_push) {
    on_push_ = std::move(on_push);
  }

  size_t count() const { return count_; }
  const std::map<std::string, Action> &last() const { return last_; }

 private:
  using PushFunction = decltype(&tangent_gpui_window_set_extension_actions);
  static PushFunction &Push() {
    return gpui_bridge_internal::g_api.window_set_extension_actions;
  }

  static void Record(void *window, const TangentExtensionActionInfo *actions,
                     size_t count) {
    push_(window, actions, count);
    const auto found = Recorders().find(reinterpret_cast<uintptr_t>(window));
    if (found != Recorders().end()) {
      ExtensionActionPushes *const recorder = found->second;
      ++recorder->count_;
      recorder->last_.clear();
      for (const auto &action : UNSAFE_BUFFERS(base::span(actions, count))) {
        const SkBitmap icon = gfx::PNGCodec::Decode(
            UNSAFE_BUFFERS(base::span(action.icon_png, action.icon_png_len)));
        recorder->last_[action.id] = {
            action.title, action.badge,
            icon.drawsNothing() ? SK_ColorTRANSPARENT : icon.getColor(0, 0),
            icon.width()};
      }
      if (recorder->on_push_) {
        recorder->on_push_.Run();
      }
    }
  }

  static std::map<uintptr_t, ExtensionActionPushes *> &Recorders() {
    static base::NoDestructor<std::map<uintptr_t, ExtensionActionPushes *>>
        recorders;
    return *recorders;
  }

  static inline PushFunction push_ = nullptr;
  const uintptr_t window_;
  base::RepeatingClosure on_push_;
  size_t count_ = 0;
  std::map<std::string, Action> last_;
};

// Counts Chromium's reports of a changed action.
class ExtensionActionReports
    : public extensions::ExtensionActionDispatcher::Observer {
 public:
  explicit ExtensionActionReports(Profile *profile) {
    observation_.Observe(extensions::ExtensionActionDispatcher::Get(profile));
  }
  size_t count() const { return count_; }

 private:
  void OnExtensionActionUpdated(extensions::ExtensionAction *,
                                content::WebContents *,
                                content::BrowserContext *) override {
    ++count_;
  }

  size_t count_ = 0;
  base::ScopedObservation<extensions::ExtensionActionDispatcher,
                          extensions::ExtensionActionDispatcher::Observer>
      observation_{this};
};

void WriteIcon(extensions::TestExtensionDir &dir, SkColor color) {
  SkBitmap icon;
  icon.allocN32Pixels(32, 32);
  icon.eraseColor(color);
  const std::vector<uint8_t> png =
      gfx::PNGCodec::EncodeBGRASkBitmap(icon, /*discard_transparency=*/false)
          .value();
  dir.WriteFile(FILE_PATH_LITERAL("icon.png"),
                std::string(png.begin(), png.end()));
}

// Loads an extension with a one-colour toolbar icon and an idle service worker.
scoped_refptr<const extensions::Extension>
LoadExtensionWithIcon(Profile *profile, extensions::TestExtensionDir &dir,
                      SkColor color = SK_ColorRED) {
  dir.WriteManifest(R"({
    "name": "One colour", "version": "1", "manifest_version": 3,
    "action": {"default_icon": {"32": "icon.png"}},
    "background": {"service_worker": "worker.js"}
  })");
  dir.WriteFile(FILE_PATH_LITERAL("worker.js"), "");
  WriteIcon(dir, color);
  return extensions::ChromeTestExtensionLoader(profile).LoadExtension(
      dir.UnpackedPath());
}

void RunFor(base::TimeDelta time) {
  base::RunLoop loop;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, loop.QuitClosure(), time);
  loop.Run();
}

// Pushes until every icon has loaded, and lets the last retry pass.
bool WaitForRedIcons(TangentExtensionsController *controller,
                     const ExtensionActionPushes &pushes, size_t extensions) {
  const bool loaded = base::test::RunUntil([&] {
    controller->SyncActions();
    return pushes.last().size() == extensions &&
           std::ranges::all_of(pushes.last(), [](const auto &action) {
             return action.second.color == SK_ColorRED;
           });
  });
  RunFor(base::Milliseconds(200));
  return loaded;
}

// Pushes until `id` shows an icon of `color`.
bool WaitForIcon(TangentExtensionsController *controller,
                 const ExtensionActionPushes &pushes, const std::string &id,
                 SkColor color) {
  return base::test::RunUntil([&] {
    controller->SyncActions();
    const auto action = pushes.last().find(id);
    return action != pushes.last().end() && action->second.color == color;
  });
}

// The icon that Chromium's own state gives `extension` on `page`.
SkColor ChromiumIconColor(const extensions::Extension &extension,
                          content::WebContents *page) {
  const extensions::ExtensionAction *action =
      extensions::ExtensionActionManager::Get(page->GetBrowserContext())
          ->GetExtensionAction(extension);
  gfx::Image icon =
      action->GetExplicitlySetIcon(TangentExtensionApi::LogicalTabId(page));
  if (icon.IsEmpty()) {
    icon = action->GetDefaultIconImage();
  }
  const gfx::ImageSkia skia = icon.AsImageSkia();
  return skia.GetRepresentation(2.0f).GetBitmap().getColor(0, 0);
}

// Runs `call`, a promise, in the extension's service worker. `Icon(size,
// color)` is there for it. Answers "done" or the error.
base::Value RunInWorker(const extensions::Extension &extension,
                        Profile *profile, const std::string &call) {
  return extensions::BackgroundScriptExecutor::ExecuteScript(
      profile, extension.id(),
      R"(globalThis.Icon = (size, color) => {
           const canvas = new OffscreenCanvas(size, size).getContext("2d");
           canvas.fillStyle = color;
           canvas.fillRect(0, 0, size, size);
           return {[size]: canvas.getImageData(0, 0, size, size)};
         };
         )" + call +
          R"(.then(() => chrome.test.sendScriptResult("done"))
             .catch(e => chrome.test.sendScriptResult(e.message));)",
      extensions::BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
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

// A group that reached a host model outside the gateway (a Chromium feature, a
// restored session) still reports the logical window it belongs to, never the
// hidden host's SessionID.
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

// With a favorite displayed, the host's physical active tab is a tab the user
// cannot see. No-tabId calls must act on the displayed favorite.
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

// Password-manager pop-outs and wallet prompts open popup windows. A popup is a
// stock popup Browser (its own small window), never a space. A normal window (a
// new space), a tab moved out of its space and an Incognito window are refused
// with an error that says what to do, and nothing is created.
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

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WebRequestIdsRoundTripAcrossSpaces) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const std::string from = base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string to = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *source = AddBoundSpace(from);
  Browser *destination = AddBoundSpace(to);
  ASSERT_TRUE(source && destination);
  const std::string visible = AddTab(source, true);
  const std::string tab = AddTab(source, false);
  AddTab(destination, true);
  SelectSpace(from);
  SelectTab(visible);
  auto *page = service_->Resolve(TabTarget(tab)).contents.get();
  ASSERT_TRUE(page);
  const int id = TangentExtensionApi::LogicalTabId(page);
  ASSERT_GE(id, 0);
  ASSERT_NE(id, sessions::SessionTabHelper::IdForTab(page).id());

  extensions::TestExtensionDir dir;
  dir.WriteManifest(R"({
    "name":"Request identity", "manifest_version":3, "version":"1",
    "permissions":["tabs","webRequest"],
    "host_permissions":["http://127.0.0.1/*"],
    "background":{"service_worker":"worker.js"}
  })");
  dir.WriteFile(FILE_PATH_LITERAL("worker.js"), "");
  auto extension = extensions::ChromeTestExtensionLoader(browser()->GetProfile())
                       .LoadExtension(dir.UnpackedPath());
  ASSERT_TRUE(extension);
  const auto run = [&](const std::string &script) {
    return extensions::BackgroundScriptExecutor::ExecuteScript(
        browser()->GetProfile(), extension->id(), script,
        extensions::BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
  };
  const auto check = [&](const std::string &suffix) {
    const int window = TangentExtensionApi::LogicalWindowId(page);
    ASSERT_GE(window, 0);
    const auto ready = run(base::StringPrintf(R"JS(
      globalThis.seen = [];
      if (globalThis.listener)
        chrome.webRequest.onBeforeRequest.removeListener(listener);
      globalThis.listener = e => seen.push([e.type, e.tabId]);
      chrome.webRequest.onBeforeRequest.addListener(listener, {
        urls:['http://127.0.0.1/*'], types:['main_frame','xmlhttprequest'],
        tabId:%d, windowId:%d
      });
      chrome.test.sendScriptResult(true);
    )JS", id, window));
    ASSERT_EQ(ready, base::Value(true));
    ASSERT_TRUE(content::NavigateToURL(
        page, embedded_test_server()->GetURL("/empty.html?" + suffix)));
    ASSERT_TRUE(content::ExecJs(page, "fetch('/title1.html').then(r=>r.text())"));
    auto result = run(R"JS(
      (async () => {
        const all = await chrome.tabs.query({});
        return Promise.all(seen.map(async ([type, id]) => {
          const tab = await chrome.tabs.get(id);
          return [type, tab.id, tab.windowId, all.some(t =>
            t.id === id && t.windowId === tab.windowId)];
        }));
      })().then(chrome.test.sendScriptResult)
          .catch(e => chrome.test.sendScriptResult(e.message));
    )JS");
    ASSERT_TRUE(result.is_list()) << result;
    ASSERT_EQ(result.GetList().size(), 2u) << result;
    for (size_t i = 0; i < 2; ++i) {
      const auto &row = result.GetList()[i].GetList();
      ASSERT_EQ(row.size(), 4u);
      EXPECT_EQ(row[0].GetString(), i ? "xmlhttprequest" : "main_frame");
      EXPECT_EQ(row[1].GetInt(), id);
      EXPECT_EQ(row[2].GetInt(), window);
      EXPECT_TRUE(row[3].GetBool());
    }
  };
  ASSERT_NO_FATAL_FAILURE(check("before"));
  const int old_window = TangentExtensionApi::LogicalWindowId(page);
  ASSERT_EQ(service_->TryMoveTabBetweenSpacesSynchronously(from, to, tab, 0u),
            workspace::ExternalSavedRowMoveOutcome::kCommitted);
  ASSERT_NE(old_window, TangentExtensionApi::LogicalWindowId(page));
  ASSERT_NO_FATAL_FAILURE(check("after"));
  ExpectSystemInvariants();
}

// A real unpacked MV3 extension pops its vault out the way a password manager
// does: its service worker calls chrome.windows.create({type: "popup"}). As in
// Chrome, the popup is its own window holding the extension page, the extension
// lists it as a "popup" window and can close it, and no space changes. The same
// extension asking for a normal window gets Tangent's refusal, and nothing
// changes.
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

// Chromium reports every extension of a profile when one tab navigates. The
// window pushes once for all of them, and encodes no icon that it has already
// encoded.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionIconsAreNotEncodedAgainByANavigation) {
  constexpr size_t kExtensions = 5;
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab);
  content::WebContents *page = service_->Resolve(TabTarget(tab)).contents.get();
  ASSERT_TRUE(page);
  Profile *profile = browser()->GetProfile();

  ExtensionActionPushes pushes(view_->gpui_handle());
  std::vector<extensions::TestExtensionDir> dirs(kExtensions);
  for (extensions::TestExtensionDir &dir : dirs) {
    ASSERT_TRUE(LoadExtensionWithIcon(profile, dir));
  }
  TangentExtensionsController *controller = view_->extensions_controller();
  ASSERT_TRUE(WaitForRedIcons(controller, pushes, kExtensions));
  base::RunLoop().RunUntilIdle();
  const TangentExtensionIconPngs &icons = controller->icon_pngs_for_testing();

  // What a navigation and a closed tab do to the actions.
  ExtensionActionReports reports(profile);
  size_t pushed = pushes.count();
  const size_t encoded = icons.encodes_for_testing();
  extensions::ExtensionActionDispatcher::Get(profile)->ClearAllValuesForTab(
      page);
  EXPECT_EQ(reports.count(), kExtensions);
  EXPECT_EQ(pushes.count(), pushed);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(pushes.count(), pushed + 1);

  ASSERT_TRUE(embedded_test_server()->Start());
  const size_t reported = reports.count();
  pushed = pushes.count();
  ASSERT_TRUE(content::NavigateToURL(
      page, embedded_test_server()->GetURL("/title1.html")));
  base::RunLoop().RunUntilIdle();
  EXPECT_GE(reports.count() - reported, kExtensions);
  EXPECT_GT(pushes.count(), pushed);
  EXPECT_LT(pushes.count() - pushed, kExtensions);
  EXPECT_EQ(icons.encodes_for_testing(), encoded);
  EXPECT_EQ(pushes.last().size(), kExtensions);
  ExpectSystemInvariants();
}

// A badge, a title and an icon that an extension sets arrive, and only the new
// icon is encoded. A badge for one tab goes when that tab navigates.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionActionChangesArriveAndEncodeOnlyANewIcon) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab);
  content::WebContents *page = service_->Resolve(TabTarget(tab)).contents.get();
  ASSERT_TRUE(page);
  Profile *profile = browser()->GetProfile();

  ExtensionActionPushes pushes(view_->gpui_handle());
  extensions::TestExtensionDir changing_dir, other_dir;
  const auto changing = LoadExtensionWithIcon(profile, changing_dir);
  const auto other = LoadExtensionWithIcon(profile, other_dir);
  ASSERT_TRUE(changing && other);
  TangentExtensionsController *controller = view_->extensions_controller();
  ASSERT_TRUE(WaitForRedIcons(controller, pushes, 2));
  base::RunLoop().RunUntilIdle();
  const TangentExtensionIconPngs &icons = controller->icon_pngs_for_testing();
  const size_t encoded = icons.encodes_for_testing();

  const auto run = [&](const std::string &call) {
    return RunInWorker(*changing, profile, call);
  };
  const auto shown = [&] {
    const auto action = pushes.last().find(changing->id());
    return action == pushes.last().end() ? ExtensionActionPushes::Action()
                                         : action->second;
  };

  ASSERT_EQ(run(R"(chrome.action.setBadgeText({text: "7"}))"),
            base::Value("done"));
  EXPECT_TRUE(base::test::RunUntil([&] { return shown().badge == "7"; }));
  ASSERT_EQ(run(R"(chrome.action.setTitle({title: "Seven"}))"),
            base::Value("done"));
  EXPECT_TRUE(base::test::RunUntil([&] { return shown().title == "Seven"; }));
  EXPECT_EQ(icons.encodes_for_testing(), encoded);

  ASSERT_EQ(run("chrome.action.setIcon({imageData: Icon(32, '#0000ff')})"),
            base::Value("done"));
  EXPECT_TRUE(
      base::test::RunUntil([&] { return shown().color == SK_ColorBLUE; }));
  EXPECT_EQ(icons.encodes_for_testing(), encoded + 1);
  EXPECT_EQ(pushes.last().at(other->id()).color, SK_ColorRED);
  EXPECT_EQ(pushes.last().at(other->id()).badge, "");

  ASSERT_EQ(run(base::StringPrintf(
                R"(chrome.action.setBadgeText({tabId: %d, text: "9"}))",
                TangentExtensionApi::LogicalTabId(page))),
            base::Value("done"));
  EXPECT_TRUE(base::test::RunUntil([&] { return shown().badge == "9"; }));
  ASSERT_TRUE(embedded_test_server()->Start());
  ASSERT_TRUE(content::NavigateToURL(
      page, embedded_test_server()->GetURL("/title1.html")));
  EXPECT_TRUE(base::test::RunUntil([&] { return shown().badge == "7"; }));
  EXPECT_EQ(shown().color, SK_ColorBLUE);
  EXPECT_EQ(icons.encodes_for_testing(), encoded + 1);
  ExpectSystemInvariants();
}

// Every push shows the icon that Chromium's state gives the shown tab, whatever
// changed: an icon for one tab, a disabled action, the colour scheme, the
// display, and an icon that an extension replaces every 100 ms.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionIconsAreAlwaysTheCurrentOnes) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  const std::string second = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first);
  Profile *profile = browser()->GetProfile();
  ExtensionActionPushes pushes(view_->gpui_handle());
  extensions::TestExtensionDir changing_dir, still_dir;
  const auto changing = LoadExtensionWithIcon(profile, changing_dir);
  const auto still = LoadExtensionWithIcon(profile, still_dir);
  ASSERT_TRUE(changing && still);
  TangentExtensionsController *controller = view_->extensions_controller();
  ASSERT_TRUE(WaitForRedIcons(controller, pushes, 2));
  base::RunLoop().RunUntilIdle();
  const TangentExtensionIconPngs &icons = controller->icon_pngs_for_testing();

  size_t compared = 0;
  pushes.set_on_push(base::BindLambdaForTesting([&] {
    content::WebContents *page = view_->EffectiveActiveWebContents();
    ASSERT_TRUE(page);
    ASSERT_EQ(pushes.last().size(), 2u);
    for (const auto &extension : {changing, still}) {
      const auto &shown = pushes.last().at(extension->id());
      EXPECT_EQ(shown.color, ChromiumIconColor(*extension, page));
      EXPECT_EQ(shown.width, 32);
    }
    // The icons of the last push and of this one.
    EXPECT_LE(icons.size_for_testing(), 6u);
    ++compared;
  }));
  const auto color = [&] { return pushes.last().at(changing->id()).color; };
  const auto run = [&](const std::string &call) {
    return RunInWorker(*changing, profile, call);
  };
  const auto becomes = [&](SkColor expected) {
    return base::test::RunUntil([&] { return color() == expected; });
  };

  // An icon for one tab.
  const int first_id = LogicalIdOfHostTab(host, first);
  ASSERT_EQ(run(base::StringPrintf("chrome.action.setIcon({tabId: %d, "
                                   "imageData: Icon(32, '#0000ff')})",
                                   first_id)),
            base::Value("done"));
  EXPECT_TRUE(becomes(SK_ColorBLUE));
  SelectTab(second);
  EXPECT_EQ(color(), SK_ColorRED);
  SelectTab(first);
  EXPECT_EQ(color(), SK_ColorBLUE);

  // A disabled action. Tangent does not grey it out, and it keeps its icon.
  size_t pushed = pushes.count();
  const size_t encoded = icons.encodes_for_testing();
  ASSERT_EQ(run(base::StringPrintf("chrome.action.disable(%d)", first_id)),
            base::Value("done"));
  EXPECT_TRUE(base::test::RunUntil([&] { return pushes.count() > pushed; }));
  EXPECT_EQ(color(), SK_ColorBLUE);
  ASSERT_EQ(run(base::StringPrintf("chrome.action.enable(%d)", first_id)),
            base::Value("done"));

  // The window's display changes.
  [NSNotificationCenter.defaultCenter
      postNotificationName:NSWindowDidChangeBackingPropertiesNotification
                    object:browser()
                               ->GetWindow()
                               ->GetNativeWindow()
                               .GetNativeNSWindow()];
  controller->SyncActions();
  EXPECT_EQ(color(), SK_ColorBLUE);
  EXPECT_EQ(icons.encodes_for_testing(), encoded);

  // The extension follows the colour scheme with an icon of its own.
  ThemeService *theme = ThemeServiceFactory::GetForProfile(profile);
  const auto scheme_before = theme->GetBrowserColorScheme();
  for (const bool dark : {true, false, true}) {
    theme->SetBrowserColorScheme(
        dark ? ThemeService::BrowserColorScheme::kDark
             : ThemeService::BrowserColorScheme::kLight);
    controller->SyncActions();
    ASSERT_EQ(run(base::StringPrintf(
                  "chrome.action.setIcon({tabId: %d, "
                  "imageData: Icon(32, '%s')})",
                  first_id, dark ? "#ffffff" : "#000000")),
              base::Value("done"));
    EXPECT_TRUE(becomes(dark ? SK_ColorWHITE : SK_ColorBLACK));
  }
  theme->SetBrowserColorScheme(scheme_before);

  // An animated icon.
  constexpr int kFrames = 20;
  const size_t encoded_before = icons.encodes_for_testing();
  pushed = pushes.count();
  ASSERT_EQ(run(base::StringPrintf(
                R"((async () => {
                  for (let i = 1; i <= %d; ++i) {
                    await chrome.action.setIcon({tabId: %d,
                        imageData: Icon(32, `rgb(${i}, 0, 255)`)});
                    await new Promise(done => setTimeout(done, 100));
                  }
                })())",
                kFrames, first_id)),
            base::Value("done"));
  EXPECT_TRUE(becomes(SkColorSetRGB(kFrames, 0, 255)));
  EXPECT_GT(pushes.count(), pushed + 1);
  EXPECT_LE(icons.encodes_for_testing() - encoded_before,
            static_cast<size_t>(kFrames));
  base::RunLoop().RunUntilIdle();
  // The animated icon, the default icon behind it, and the other extension's.
  EXPECT_EQ(icons.size_for_testing(), 3u);

  // The tab's icon goes when the tab navigates.
  ASSERT_TRUE(embedded_test_server()->Start());
  ASSERT_TRUE(content::NavigateToURL(
      service_->DisplayedContents(view_->viewport_id()),
      embedded_test_server()->GetURL("/title1.html")));
  EXPECT_TRUE(becomes(SK_ColorRED));
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(icons.size_for_testing(), 2u);
  EXPECT_GT(compared, 10u);
  pushes.set_on_push({});
  ExpectSystemInvariants();
}

// An extension keeps its ID when it is updated, or removed and installed again.
// Its old icon does not come back with the ID.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionIconIsNewAfterUpdateAndReinstall) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab);
  Profile *profile = browser()->GetProfile();
  // An unpacked extension stays enabled only in Developer Mode.
  profile->GetPrefs()->SetBoolean(prefs::kExtensionsUIDeveloperMode, true);
  ExtensionActionPushes pushes(view_->gpui_handle());
  TangentExtensionsController *controller = view_->extensions_controller();
  const TangentExtensionIconPngs &icons = controller->icon_pngs_for_testing();
  auto *registrar = extensions::ExtensionRegistrar::Get(profile);

  extensions::TestExtensionDir dir;
  const auto installed = LoadExtensionWithIcon(profile, dir);
  ASSERT_TRUE(installed);
  const std::string id = installed->id();
  ASSERT_TRUE(WaitForIcon(controller, pushes, id, SK_ColorRED));

  WriteIcon(dir, SK_ColorBLUE);
  registrar->ReloadExtension(id);
  EXPECT_TRUE(WaitForIcon(controller, pushes, id, SK_ColorBLUE));

  registrar->DisableExtension(
      id, {extensions::disable_reason::DISABLE_USER_ACTION});
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(pushes.last().contains(id));
  EXPECT_EQ(icons.size_for_testing(), 0u);
  registrar->EnableExtension(id);
  EXPECT_TRUE(WaitForIcon(controller, pushes, id, SK_ColorBLUE));

  std::u16string error;
  ASSERT_TRUE(registrar->UninstallExtension(
      id, extensions::UNINSTALL_REASON_USER_INITIATED, &error));
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(pushes.last().contains(id));
  EXPECT_EQ(icons.size_for_testing(), 0u);

  const auto again = LoadExtensionWithIcon(profile, dir, SK_ColorGREEN);
  ASSERT_TRUE(again);
  ASSERT_EQ(again->id(), id);
  EXPECT_TRUE(WaitForIcon(controller, pushes, id, SK_ColorGREEN));
  EXPECT_EQ(icons.size_for_testing(), 1u);
  ExpectSystemInvariants();
}

// A new extension's icon is blank until it has loaded, and Chromium does not
// say when that is. It arrives without anything else happening in the window.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionIconArrivesWhenItHasLoaded) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab);
  ExtensionActionPushes pushes(view_->gpui_handle());
  extensions::TestExtensionDir dir;
  const auto extension = LoadExtensionWithIcon(browser()->GetProfile(), dir);
  ASSERT_TRUE(extension);
  EXPECT_TRUE(base::test::RunUntil([&] {
    const auto action = pushes.last().find(extension->id());
    return action != pushes.last().end() &&
           action->second.color == SK_ColorRED;
  }));
  // It pushes no more once the icon is there.
  RunFor(base::Milliseconds(200));
  const size_t pushed = pushes.count();
  RunFor(base::Seconds(1));
  EXPECT_EQ(pushes.count(), pushed);
  ExpectSystemInvariants();
}

// An extension with only a small icon used to make its window push every
// 120 ms for a sharper one that never came.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionWithOnlyASmallIconDoesNotKeepPushing) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string tab = AddTab(host, /*foreground=*/true);
  SelectSpace(space_id);
  SelectTab(tab);
  Profile *profile = browser()->GetProfile();
  ExtensionActionPushes pushes(view_->gpui_handle());
  extensions::TestExtensionDir dir;
  const auto extension = LoadExtensionWithIcon(profile, dir);
  ASSERT_TRUE(extension);
  TangentExtensionsController *controller = view_->extensions_controller();
  ASSERT_TRUE(WaitForRedIcons(controller, pushes, 1));
  base::RunLoop().RunUntilIdle();

  for (const int size : {16, 19}) {
    ASSERT_EQ(RunInWorker(*extension, profile,
                          base::StringPrintf("chrome.action.setIcon({"
                                             "imageData: Icon(%d, '#0000ff')})",
                                             size)),
              base::Value("done"));
    EXPECT_TRUE(base::test::RunUntil([&] {
      const auto &shown = pushes.last().at(extension->id());
      return shown.color == SK_ColorBLUE && shown.width == size;
    }));
    // One more push looks once for a sharper icon.
    const size_t pushed = pushes.count();
    RunFor(base::Seconds(1));
    EXPECT_LE(pushes.count() - pushed, 1u);
    EXPECT_EQ(pushes.last().at(extension->id()).color, SK_ColorBLUE);
  }
  ExpectSystemInvariants();
}

// Two windows show two tabs of one space. Each has every icon, and one can
// close while both have a push pending.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionIconsInTwoWindowsAndAWindowThatCloses) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  const std::string first = AddTab(host, /*foreground=*/true);
  const std::string second = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(first);
  Profile *profile = browser()->GetProfile();
  extensions::TestExtensionDir changing_dir, still_dir;
  const auto changing = LoadExtensionWithIcon(profile, changing_dir);
  const auto still = LoadExtensionWithIcon(profile, still_dir);
  ASSERT_TRUE(changing && still);
  ExtensionActionPushes pushes(view_->gpui_handle());
  TangentExtensionsController *controller = view_->extensions_controller();
  ASSERT_TRUE(WaitForRedIcons(controller, pushes, 2));

  TangentBrowserView *other_view = AddViewport();
  auto other_pushes =
      std::make_unique<ExtensionActionPushes>(other_view->gpui_handle());
  base::test::TestFuture<SelectionOutcome> space_selected;
  service_->SelectSpace(other_view->viewport_id(), space_id,
                        space_selected.GetCallback());
  ASSERT_EQ(space_selected.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> tab_selected;
  service_->SelectTab(other_view->viewport_id(), TabTarget(second),
                      tab_selected.GetCallback());
  ASSERT_EQ(tab_selected.Get(), TabSelectionOutcome::kSelected);
  // The icons have loaded, so the second window has them without being asked.
  ASSERT_EQ(other_pushes->last().size(), 2u);
  for (const auto &[id, action] : other_pushes->last()) {
    EXPECT_EQ(action.color, SK_ColorRED);
  }

  // An icon for the second window's tab, and then one for every tab.
  const auto shows = [&](const ExtensionActionPushes &window, SkColor color) {
    return window.last().size() == 2u &&
           window.last().at(changing->id()).color == color &&
           window.last().at(still->id()).color == SK_ColorRED;
  };
  ASSERT_EQ(RunInWorker(*changing, profile,
                        base::StringPrintf(
                            "chrome.action.setIcon({tabId: %d, "
                            "imageData: Icon(32, '#0000ff')})",
                            LogicalIdOfHostTab(host, second))),
            base::Value("done"));
  EXPECT_TRUE(
      base::test::RunUntil([&] { return shows(*other_pushes, SK_ColorBLUE); }));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(shows(pushes, SK_ColorRED));
  ASSERT_EQ(RunInWorker(*changing, profile,
                        "chrome.action.setIcon("
                        "{imageData: Icon(32, '#00ff00')})"),
            base::Value("done"));
  EXPECT_TRUE(
      base::test::RunUntil([&] { return shows(pushes, SK_ColorGREEN); }));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(shows(*other_pushes, SK_ColorBLUE));

  // Both windows have a push pending when the second closes.
  auto *dispatcher = extensions::ExtensionActionDispatcher::Get(profile);
  content::WebContents *page =
      service_->Resolve(TabTarget(first)).contents.get();
  ASSERT_TRUE(page);
  size_t pushed = pushes.count();
  const size_t other_pushed = other_pushes->count();
  dispatcher->ClearAllValuesForTab(page);
  EXPECT_EQ(pushes.count(), pushed);
  EXPECT_EQ(other_pushes->count(), other_pushed);
  BrowserWindowInterface *const closing = other_view->browser();
  other_view = nullptr;
  CloseBrowserSynchronously(closing);
  other_pushes.reset();
  base::RunLoop().RunUntilIdle();
  EXPECT_GT(pushes.count(), pushed);
  EXPECT_TRUE(shows(pushes, SK_ColorGREEN));

  // The same for the object that has the push pending: it goes first, and the
  // push does not run. Only the window's own controller pushes.
  auto doomed = std::make_unique<TangentExtensionsController>(*view_);
  doomed->FollowProfile(profile);
  base::RunLoop().RunUntilIdle();
  pushed = pushes.count();
  dispatcher->ClearAllValuesForTab(page);
  doomed.reset();
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(pushes.count(), pushed + 1);
  EXPECT_TRUE(shows(pushes, SK_ColorGREEN));
  ExpectSystemInvariants();
}

// Two windows show two profiles, each with an extension of its own.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ExtensionIconsOfTwoProfilesStayApart) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  const std::string other_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Profile *profile = browser()->GetProfile();
  Profile *other_profile = CreateProfile(u"Other icons");
  ASSERT_NE(other_profile, nullptr);
  ASSERT_NE(AddBoundSpace(space_id), nullptr);
  ASSERT_NE(AddBoundSpaceForProfile(other_space, other_profile), nullptr);
  SelectSpace(space_id);
  TangentBrowserView *other_view = AddViewport();
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(other_view->viewport_id(), other_space,
                        selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);

  ExtensionActionPushes pushes(view_->gpui_handle());
  ExtensionActionPushes other_pushes(other_view->gpui_handle());
  extensions::TestExtensionDir red_dir, green_dir;
  const auto red = LoadExtensionWithIcon(profile, red_dir);
  const auto green =
      LoadExtensionWithIcon(other_profile, green_dir, SK_ColorGREEN);
  ASSERT_TRUE(red && green);
  TangentExtensionsController *controller = view_->extensions_controller();
  TangentExtensionsController *other = other_view->extensions_controller();
  EXPECT_TRUE(WaitForIcon(controller, pushes, red->id(), SK_ColorRED));
  EXPECT_TRUE(WaitForIcon(other, other_pushes, green->id(), SK_ColorGREEN));
  EXPECT_EQ(pushes.last().size(), 1u);
  EXPECT_EQ(other_pushes.last().size(), 1u);

  // The first window goes to the other profile and back.
  SelectSpace(other_space);
  EXPECT_EQ(pushes.last().size(), 1u);
  EXPECT_TRUE(WaitForIcon(controller, pushes, green->id(), SK_ColorGREEN));
  EXPECT_EQ(controller->icon_pngs_for_testing().size_for_testing(), 1u);
  SelectSpace(space_id);
  EXPECT_EQ(pushes.last().size(), 1u);
  EXPECT_TRUE(WaitForIcon(controller, pushes, red->id(), SK_ColorRED));
  EXPECT_EQ(controller->icon_pngs_for_testing().size_for_testing(), 1u);
  ExpectSystemInvariants();
}

}  // namespace tangent::presentation_test
