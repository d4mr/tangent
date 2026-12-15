// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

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

}  // namespace tangent::presentation_test
