// Copyright 2026 The Tangent Authors

// Restart proofs for each Tangent persistence channel in the foundation
// inventory. Every PRE_ test writes only through a production mutation
// gateway. Its paired test runs in a fresh process over the same user-data
// directory and compares the newly parsed authority with exact constants
// (plus a test-only sidecar for UUIDs minted by Chromium). A same-process
// write/read is not restart evidence.

#import <Cocoa/Cocoa.h>

#include <algorithm>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <tuple>
#include <vector>

#include "base/command_line.h"
#include "base/json/json_writer.h"
#include "components/prefs/pref_service.h"
#include "tangent/browser/sync/preference_recorder.h"
#include "base/files/file_enumerator.h"
#include "chrome/browser/profiles/profiles_state.h"
#include "chrome/common/chrome_switches.h"
#include "tangent/browser/profile_directory.h"
#include "base/files/file_util.h"
#include "base/path_service.h"
#include "base/memory/raw_ptr.h"
#include "base/run_loop.h"
#include "base/strings/string_split.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "chrome/browser/app_controller_mac.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/extensions/chrome_test_extension_loader.h"
#include "chrome/browser/extensions/extension_garbage_collector.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/sessions/tab_restore_service_factory.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/views/session_restore_infobar/session_restore_infobar_controller.h"
#include "chrome/browser/ui/views/session_restore_infobar/session_restore_infobar_manager.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/pref_names.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "components/infobars/content/content_infobar_manager.h"
#include "components/infobars/core/infobar.h"
#include "components/sessions/core/session_id.h"
#include "components/sessions/core/tab_restore_service.h"
#include "components/sessions/core/tab_restore_types.h"
#include "components/split_tabs/split_tab_id.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/common/extension.h"
#include "extensions/test/test_extension_dir.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_options.h"
#include "net/cookies/cookie_partition_key_collection.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/session/tangent_tab_restore_scope.h"
#include "tangent/browser/session/tangent_window_tag_controller.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_browser_for_interface.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_content_transplant.h"
#include "tangent/browser/ui/views/tangent_saved_tabs_controller.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/gfx/native_ui_types.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"
#include "url/gurl.h"

namespace tangent {
namespace {

using workspace::FavoriteMutationOutcome;
using workspace::SelectionOutcome;
using workspace::SpaceRecord;
using workspace::Status;
using workspace::TabSelectionOutcome;
using workspace::WorkspaceSnapshot;

constexpr char kFirstSpaceId[] = "10000000-0000-4000-8000-000000000001";
constexpr char kSecondSpaceId[] = "20000000-0000-4000-8000-000000000002";
constexpr char kFirstSpaceName[] = "Restore Alpha";
constexpr char kSecondSpaceName[] = "Restore Beta";
constexpr char kFirstSpaceIcon[] = "phosphor:planet";
constexpr char kSecondSpaceIcon[] = "🧭";
constexpr char kFolderIcon[] = "phosphor:folder-open";
constexpr char kQuoteSpaceId[] = "30000000-0000-4000-8000-000000000003";
constexpr char kBackslashSpaceId[] = "40000000-0000-4000-8000-000000000004";
constexpr char kNewlineSpaceId[] = "50000000-0000-4000-8000-000000000005";
constexpr char kUnicodeSpaceId[] = "60000000-0000-4000-8000-000000000006";
constexpr char kPathSpaceId[] = "70000000-0000-4000-8000-000000000007";
constexpr char kLongSpaceId[] = "80000000-0000-4000-8000-000000000008";
constexpr char kEmptySpaceId[] = "90000000-0000-4000-8000-000000000009";

constexpr char kSavedTabA[] = "a0000000-0000-4000-8000-000000000001";
constexpr char kSavedTabB[] = "b0000000-0000-4000-8000-000000000002";
constexpr char kSavedTabC[] = "c0000000-0000-4000-8000-000000000003";
constexpr char kSavedTabD[] = "d0000000-0000-4000-8000-000000000004";
constexpr char kSavedTabE[] = "e0000000-0000-4000-8000-000000000005";

constexpr char kCatalogIcon[] = "\"🧭\"\\path/\nicon";
// Namespaced anything-but-phosphor is not a durable icon shape.
constexpr char kRejectedIcon[] = "emoji:🧭";

struct AdversarialSpaceCase {
  const char* id;
  std::string name;
};

std::vector<AdversarialSpaceCase> AdversarialSpaceCases() {
  return {
      {kQuoteSpaceId, "Quotes: \"double\" and 'single'"},
      {kBackslashSpaceId, R"(Backslashes: \\server\share\Tangent)"},
      {kNewlineSpaceId, "Line one\nLine two\r\nLine three"},
      {kUnicodeSpaceId, "東京 🧭 café Ελληνικά"},
      {kPathSpaceId, "../../Library/Application Support/Tangent\\Profile"},
      // The startup parser's valid boundary is 1024 bytes. This is long
      // enough to exercise the encoded representation without testing a
      // rejected value.
      {kLongSpaceId, std::string(1024, 'L')},
      {kEmptySpaceId, std::string()},
  };
}

class TangentRestoreBrowserTest : public TangentBrowserTestBase {
 protected:
  void SetUpOnMainThread() override {
    InProcessBrowserTest::SetUpOnMainThread();
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        [](const net::test_server::HttpRequest& request)
            -> std::unique_ptr<net::test_server::HttpResponse> {
          auto response =
              std::make_unique<net::test_server::BasicHttpResponse>();
          response->set_code(net::HTTP_OK);
          response->set_content_type("text/html");
          response->set_content("<html><title>Tangent restore</title></html>");
          return response;
        }));
    ASSERT_TRUE(embedded_test_server()->Start());
    BrowserView* browser_view =
        BrowserView::GetBrowserViewForBrowser(browser());
    view_ = browser_view ? views::AsViewClass<TangentBrowserView>(browser_view)
                         : nullptr;
    ASSERT_NE(view_, nullptr);
    if (view_->viewport_id().empty()) {
      view_->InitializeWorkspaceViewportForTesting();
    }
    // The bridge is created BY the init above (browser-test windows take the
    // AddedToWidget early-out); assert only after it ran.
    ASSERT_TRUE(view_->has_gpui_bridge())
        << "The GPUI dylib/bridge must load before restore assertions";
    ASSERT_FALSE(view_->viewport_id().empty());

    profile_key_ = browser()->GetProfile()->GetBaseName().AsUTF8Unsafe();
    service_ = TangentWorkspaceService::GetInstance();
    service_->EnsureCatalogInitialized(profile_key_);
    saved_ = TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
    ASSERT_NE(saved_, nullptr);
    ASSERT_TRUE(saved_->ready());
  }

  void AddSpaceForTesting(const std::string& space_id,
                const std::string& name,
                const std::string& icon) {
    base::test::TestFuture<Status> result;
    service_->AddSpaceForTesting(space_id, profile_key_, name, icon,
                       /*theme_colors=*/{}, /*theme_grain=*/0.0,
                       /*theme_appearance=*/0,
                       /*theme_translucency=*/0.0, result.GetCallback());
    ASSERT_EQ(result.Get(), Status::kOk);
  }

  void RenameSpace(const std::string& space_id, const std::string& name) {
    base::test::TestFuture<Status> result;
    service_->RenameSpace(space_id, name, result.GetCallback());
    ASSERT_EQ(result.Get(), Status::kOk) << space_id;
  }

  void SetSpaceIcon(const std::string& space_id, const std::string& icon) {
    base::test::TestFuture<Status> result;
    service_->SetSpaceIcon(space_id, icon, result.GetCallback());
    ASSERT_EQ(result.Get(), Status::kOk);
  }

  void ExpectSpaceIconRejected(const std::string& space_id,
                               const std::string& icon) {
    base::test::TestFuture<Status> result;
    service_->SetSpaceIcon(space_id, icon, result.GetCallback());
    // kInvalidArgument, not kPersistenceFailed: an unsupported icon shape is
    // refused before it can reach durable state.
    ASSERT_EQ(result.Get(), Status::kInvalidArgument);
  }

  void SetSpaceTheme(const std::string& space_id) {
    base::test::TestFuture<Status> result;
    service_->SetSpaceTheme(
        space_id, {"#012345", "#abcdef", "#aa09ff"},
        /*grain=*/0.125, /*appearance=*/1, /*translucency=*/0.375,
        result.GetCallback());
    ASSERT_EQ(result.Get(), Status::kOk);
  }

  void ReorderSpace(const std::string& space_id, size_t to_index) {
    base::test::TestFuture<Status> result;
    service_->ReorderSpace(space_id, to_index, result.GetCallback());
    ASSERT_EQ(result.Get(), Status::kOk);
  }

  void FocusViewport() {
    base::test::TestFuture<Status> result;
    service_->SetFocusedViewport(view_->viewport_id(), result.GetCallback());
    ASSERT_EQ(result.Get(), Status::kOk);
  }

  Browser* CreateAndBindHost(const std::string& space_id) {
    std::optional<TangentPresenterManager::RegisteredSpaceHost> registered =
        TangentPresenterManager::GetInstance()->CreateSpaceBrowser(
            space_id, browser()->GetProfile());
    EXPECT_TRUE(registered);
    if (!registered) {
      return nullptr;
    }
    base::test::TestFuture<Status> bound;
    service_->BindHost(space_id, profile_key_, registered->handle,
                       bound.GetCallback());
    EXPECT_EQ(bound.Get(), Status::kOk);
    return registered->browser.get();
  }

  std::string AddTab(Browser* host, const GURL& url, bool foreground) {
    chrome::AddTabAt(host, url, -1, foreground);
    content::WebContents* contents = host->tab_strip_model()->GetWebContentsAt(
        host->tab_strip_model()->count() - 1);
    // Session restore's AddTabsToWindows drops every SessionTab whose
    // navigation vector is empty. Await the owned test-server receipt so PRE
    // proves SessionService persistence, not merely in-memory strip occupancy.
    EXPECT_TRUE(content::WaitForLoadStop(contents));
    EXPECT_EQ(contents->GetLastCommittedURL(), url);
    return TangentTabId::GetOrCreate(contents).AsLowercaseString();
  }

  void SelectSpace(const std::string& space_id) {
    base::test::TestFuture<SelectionOutcome> result;
    service_->SelectSpace(view_->viewport_id(), space_id, result.GetCallback());
    ASSERT_EQ(result.Get(), SelectionOutcome::kCommitted);
  }

  void SelectTab(const std::string& tab_id) {
    base::test::TestFuture<TabSelectionOutcome> result;
    service_->SelectTab(
        view_->viewport_id(),
        workspace::TabTarget{
            workspace::ProfileKey(
                browser()->GetProfile()->GetBaseName().AsUTF8Unsafe()),
            workspace::TabId(tab_id)},
        result.GetCallback());
    ASSERT_EQ(result.Get(), TabSelectionOutcome::kSelected);
  }

  const SpaceRecord* FindSpace(const WorkspaceSnapshot& snapshot,
                               const std::string& space_id) {
    auto it = std::ranges::find(snapshot.spaces, workspace::SpaceId(space_id),
                                &SpaceRecord::id);
    return it == snapshot.spaces.end() ? nullptr : &*it;
  }

  base::FilePath OraclePath(const char* basename) const {
    return browser()->GetProfile()->GetPath().AppendASCII(basename);
  }

  void WriteOracle(const char* basename,
                   const std::vector<std::string>& lines) {
    std::string contents;
    for (const std::string& line : lines) {
      contents.append(line);
      contents.push_back('\n');
    }
    ASSERT_TRUE(base::WriteFile(OraclePath(basename), contents));
  }

  std::vector<std::string> ReadOracle(const char* basename) {
    std::string contents;
    EXPECT_TRUE(base::ReadFileToString(OraclePath(basename), &contents));
    return base::SplitString(contents, "\n", base::KEEP_WHITESPACE,
                             base::SPLIT_WANT_NONEMPTY);
  }

  std::optional<base::Uuid> AddSavedRow(
      const std::string& space_id,
      const std::string& space_name,
      const GURL& url,
      const std::u16string& title,
      const std::string& tab_id) {
    return saved_->AddRow(base::Uuid::ParseLowercase(space_id), space_name, url,
                          title, /*before=*/std::nullopt,
                          base::Uuid::ParseLowercase(tab_id));
  }

  void SetFavorite(const std::string& space_id,
                   const base::Uuid& saved_id,
                   const std::string& tab_id) {
    base::test::TestFuture<FavoriteMutationOutcome> favorited;
    service_->SetFavorite(
        workspace::SavedTarget{workspace::ProfileKey(profile_key_),
                               workspace::SpaceId(space_id),
                               workspace::SavedId(
                                   saved_id.AsLowercaseString())},
        tab_id, true, favorited.GetCallback());
    ASSERT_EQ(favorited.Get(), FavoriteMutationOutcome::kCommitted);
  }

  void WaitForProfileRestore() {
    SelectSpace(kFirstSpaceId);
    SelectSpace(kSecondSpaceId);
    base::RunLoop().RunUntilIdle();
    ASSERT_TRUE(service_->IsProfileRestoreCompleteForTesting(profile_key_));
  }

  void WaitForInitialProfileRestore() {
    const std::string initial = service_->InitialSpaceId();
    ASSERT_FALSE(initial.empty());
    SelectSpace(initial);
    base::RunLoop().RunUntilIdle();
    ASSERT_TRUE(service_->IsProfileRestoreCompleteForTesting(profile_key_));
  }

  std::vector<std::string> TabPaths(Browser* host) {
    std::vector<std::string> paths;
    if (!host) {
      return paths;
    }
    for (int index = 0; index < host->tab_strip_model()->count(); ++index) {
      paths.emplace_back(host->tab_strip_model()
                             ->GetWebContentsAt(index)
                             ->GetLastCommittedURL()
                             .path());
    }
    return paths;
  }

  std::map<std::string, std::string> TabIdsByPath(Browser* host) {
    std::map<std::string, std::string> ids;
    if (!host) {
      return ids;
    }
    for (int index = 0; index < host->tab_strip_model()->count(); ++index) {
      content::WebContents* contents =
          host->tab_strip_model()->GetWebContentsAt(index);
      const base::Uuid* tab_id = TangentTabId::Get(contents);
      EXPECT_NE(tab_id, nullptr);
      if (tab_id) {
        ids[std::string(contents->GetLastCommittedURL().path())] =
            tab_id->AsLowercaseString();
      }
    }
    return ids;
  }

  void ExpectCleanInvariants() {
    const TangentInvariantResult result = TangentInvariants::Check();
    EXPECT_TRUE(result.ok())
        << (result.errors.empty() ? std::string() : result.errors.front());
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
  raw_ptr<TangentWorkspaceService> service_ = nullptr;
  raw_ptr<TangentSavedTabBridge> saved_ = nullptr;
  std::string profile_key_;
};

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_CatalogRoundTripsAdversarialValues) {
  const std::vector<AdversarialSpaceCase> cases = AdversarialSpaceCases();
  for (const AdversarialSpaceCase& entry : cases) {
    AddSpaceForTesting(entry.id, "before restart", "phosphor:circle");
    // Every adversarial value goes through rename, the production transaction
    // it would arrive by.
    RenameSpace(entry.id, entry.name);
  }
  SetSpaceIcon(kPathSpaceId, kCatalogIcon);
  ExpectSpaceIconRejected(kPathSpaceId, kRejectedIcon);
  SetSpaceTheme(kQuoteSpaceId);
  ReorderSpace(kLongSpaceId, 0);

  // Runtime windows have independent selections, but startup policy persists
  // only the focused viewport's committed space as the next process's single
  // default. Pin that documented fact down separately from catalog ordering.
  FocusViewport();
  SelectSpace(kPathSpaceId);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), kPathSpaceId);
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       CatalogRoundTripsAdversarialValues) {
  const WorkspaceSnapshot hydrated = service_->CatalogSnapshot();
  const std::vector<AdversarialSpaceCase> cases = AdversarialSpaceCases();
  for (const AdversarialSpaceCase& expected : cases) {
    const SpaceRecord* restored = FindSpace(hydrated, expected.id);
    ASSERT_NE(restored, nullptr) << expected.id;
    EXPECT_EQ(restored->name, expected.name) << expected.id;
    EXPECT_EQ(restored->profile_key.value(), profile_key_) << expected.id;
  }

  const SpaceRecord* themed = FindSpace(hydrated, kQuoteSpaceId);
  ASSERT_NE(themed, nullptr);
  EXPECT_EQ(
      themed->theme_colors,
      (std::vector<std::string>{"#012345", "#abcdef", "#aa09ff"}));
  EXPECT_EQ(themed->theme_grain, 0.125);
  EXPECT_EQ(themed->theme_appearance, 1);
  EXPECT_EQ(themed->theme_translucency, 0.375);
  const SpaceRecord* icon = FindSpace(hydrated, kPathSpaceId);
  ASSERT_NE(icon, nullptr);
  EXPECT_EQ(icon->icon, kCatalogIcon);

  const std::set<std::string> tested_ids = {
      kQuoteSpaceId, kBackslashSpaceId, kNewlineSpaceId, kUnicodeSpaceId,
      kPathSpaceId,  kLongSpaceId,      kEmptySpaceId,
  };
  std::vector<std::string> restored_order;
  for (const SpaceRecord& space : hydrated.spaces) {
    if (tested_ids.contains(space.id.value())) {
      restored_order.push_back(space.id.value());
    }
  }
  EXPECT_EQ(restored_order,
            (std::vector<std::string>{
                kLongSpaceId, kQuoteSpaceId, kBackslashSpaceId, kNewlineSpaceId,
                kUnicodeSpaceId, kPathSpaceId, kEmptySpaceId}));

  // FinishStartupInitialization must consume the freshly parsed startup hint
  // through the yielding production selection gateway.
  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->CommittedSpaceId(view_->viewport_id()) == kPathSpaceId;
  }));
  EXPECT_EQ(service_->InitialSpaceId(), kPathSpaceId);
}

// Three real process lifetimes. Only the first may install the extension.
// The candidate must read the old data before writing anything of its own.
class TangentProfileUpgradeTest : public TangentRestoreBrowserTest {
 protected:
  static constexpr char kOracle[] = "TangentUpgradeExtension.txt";
  const GURL original_{"https://original.upgrade.test/"};
  const GURL added_{"https://added.upgrade.test/"};

  void CheckSession(const GURL& url, const std::string& expected) {
    // The default content::GetCookies helper omits HttpOnly cookies.
    base::test::TestFuture<const net::CookieAccessResultList&,
                           const net::CookieAccessResultList&> result;
    browser()->GetProfile()->GetDefaultStoragePartition()
        ->GetCookieManagerForBrowserProcess()
        ->GetCookieList(url, net::CookieOptions::MakeAllInclusive(),
                        net::CookiePartitionKeyCollection::ContainsAll(),
                        result.GetCallback());
    const auto& cookies = std::get<0>(result.Get());
    ASSERT_EQ(1u, cookies.size());
    const auto& cookie = cookies.front().cookie;
    EXPECT_EQ("session", cookie.Name());
    EXPECT_EQ(expected, cookie.Value());
    EXPECT_TRUE(cookie.IsHttpOnly());
    EXPECT_TRUE(cookie.IsSecure());
    EXPECT_TRUE(cookie.IsPersistent());
  }

  void RunInExtension(const std::string& script) {
    Profile* profile = browser()->GetProfile();
    const auto ids = ReadOracle(kOracle);
    ASSERT_EQ(1u, ids.size());
    const auto* extension = extensions::ExtensionRegistry::Get(profile)
                                ->enabled_extensions().GetByID(ids[0]);
    ASSERT_TRUE(extension) << "Installed extension missing or disabled";
    // Opening an extension page exercises its installed resources without
    // relying on an MV3 worker still running after the browser restarts.
    auto page = content::WebContents::Create(
        content::WebContents::CreateParams(profile));
    const auto url = extension->GetResourceURL("check.html");
    ASSERT_TRUE(content::NavigateToURL(page.get(), url));
    ASSERT_EQ(url, page->GetLastCommittedURL());
    ASSERT_EQ(true, content::EvalJs(page.get(),
                                    "(async () => {" + script + "})()"));
  }

  void CheckOriginalData() {
    CheckSession(original_, "original");
    RunInExtension(R"JS(
      const data = await chrome.storage.local.get("original");
      return data.original === "before upgrade";
    )JS");
  }
};

IN_PROC_BROWSER_TEST_F(TangentProfileUpgradeTest, PRE_PRE_ProfileData) {
  Profile* profile = browser()->GetProfile();
  ASSERT_TRUE(content::SetCookie(
      profile, original_, "session=original; Secure; HttpOnly; Max-Age=86400"));
  extensions::TestExtensionDir dir;
  dir.WriteManifest(R"({
    "manifest_version": 3, "name": "Upgrade fixture", "version": "1",
    "permissions": ["storage"]
  })");
  dir.WriteFile(FILE_PATH_LITERAL("check.html"), "<!doctype html><title>Check</title>");
  extensions::ChromeTestExtensionLoader loader(profile);
  loader.set_pack_extension(true);
  auto extension = loader.LoadExtension(dir.UnpackedPath());
  ASSERT_TRUE(extension);
  ASSERT_TRUE(profile->GetPath().IsParent(extension->path()));
  WriteOracle(kOracle, {extension->id()});
  ASSERT_NO_FATAL_FAILURE(RunInExtension(R"JS(
    await chrome.storage.local.set({original: "before upgrade"});
    return true;
  )JS"));
  CheckOriginalData();
}

IN_PROC_BROWSER_TEST_F(TangentProfileUpgradeTest, PRE_ProfileData) {
  ASSERT_NO_FATAL_FAILURE(CheckOriginalData());
  Profile* profile = browser()->GetProfile();
  ASSERT_TRUE(content::SetCookie(
      profile, added_, "session=added; Secure; HttpOnly; Max-Age=86400"));
  ASSERT_NO_FATAL_FAILURE(RunInExtension(R"JS(
    await chrome.storage.local.set({added: "after upgrade"});
    return true;
  )JS"));
  // Exercise startup cleanup before the next launch without a 30s sleep.
  auto* collector = extensions::ExtensionGarbageCollector::Get(profile);
  ASSERT_TRUE(collector);
  collector->GarbageCollectExtensionsForTest();
  base::RunLoop().RunUntilIdle();
}

IN_PROC_BROWSER_TEST_F(TangentProfileUpgradeTest, ProfileData) {
  ASSERT_NO_FATAL_FAILURE(CheckOriginalData());
  CheckSession(added_, "added");
  RunInExtension(R"JS(
    const data = await chrome.storage.local.get("added");
    return data.added === "after upgrade";
  )JS");
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest, PRE_SavedFolderDisclosure) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  SelectSpace(kFirstSpaceId);
  const auto space = base::Uuid::ParseLowercase(kFirstSpaceId);
  const auto first = saved_->CreateFolder(space, kFirstSpaceName, u"Imported");
  const auto second = saved_->CreateFolder(space, kFirstSpaceName, u"Neighbour");
  ASSERT_TRUE(first && second);
  base::DictValue target;
  target.Set("profile_key", profile_key_);
  target.Set("space_id", kFirstSpaceId);
  target.Set("saved_id", first->AsLowercaseString());
  base::DictValue event;
  event.Set("type", "saved_folder_toggled");
  event.Set("target", std::move(target));
  view_->OnGpuiEvent(base::WriteJson(event).value());
  WriteOracle("SavedFolderDisclosure.txt",
              {first->AsLowercaseString(), second->AsLowercaseString()});
  base::RunLoop().RunUntilIdle();
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest, SavedFolderDisclosure) {
  SelectSpace(kFirstSpaceId);
  const auto ids = ReadOracle("SavedFolderDisclosure.txt");
  ASSERT_EQ(ids.size(), 2u);
  const auto rows = saved_->RowsForSpace(base::Uuid::ParseLowercase(kFirstSpaceId));
  ASSERT_EQ(rows.size(), 2u);
  EXPECT_EQ(rows[0].saved_id.AsLowercaseString(), ids[0]);
  EXPECT_EQ(rows[1].saved_id.AsLowercaseString(), ids[1]);
  auto* prefs = browser()->GetProfile()->GetPrefs();
  ASSERT_TRUE(prefs->FindPreference(kOpenSavedFolders));
  EXPECT_EQ(prefs->GetDict(kOpenSavedFolders).FindBool(ids[0]), true);
  EXPECT_FALSE(prefs->GetDict(kOpenSavedFolders).contains(ids[1]));
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest, SavedFolderManualAndDelete) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  SelectSpace(kFirstSpaceId);
  TangentSavedTabsController controller(*view_);
  controller.CreateFolder(workspace::ProfileKey(profile_key_), kFirstSpaceId);
  const auto space = base::Uuid::ParseLowercase(kFirstSpaceId);
  const auto rows = saved_->RowsForSpace(space);
  ASSERT_EQ(rows.size(), 1u);
  const auto id = rows.front().saved_id;
  auto* prefs = browser()->GetProfile()->GetPrefs();
  ASSERT_TRUE(prefs->FindPreference(kOpenSavedFolders));
  ASSERT_EQ(prefs->GetDict(kOpenSavedFolders).FindBool(id.AsLowercaseString()), true);
  const auto nested = saved_->CreateNestedFolder(space, id, u"Nested");
  ASSERT_TRUE(nested);
  controller.BeginNewFolderRename(*saved_, workspace::ProfileKey(profile_key_),
                                  kFirstSpaceId, *nested);
  ASSERT_TRUE(saved_->IsFolderOpen(*nested));
  ASSERT_TRUE(saved_->DeleteFolderWithContents(space, id));
  EXPECT_FALSE(prefs->GetDict(kOpenSavedFolders).contains(id.AsLowercaseString()));
  EXPECT_FALSE(prefs->GetDict(kOpenSavedFolders).contains(nested->AsLowercaseString()));
  auto* model = BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const auto root = saved_->SpaceFolderUuid(space);
  ASSERT_TRUE(root);
  const auto* parent = model->GetNodeByUuid(
      *root, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_TRUE(parent);
  ASSERT_TRUE(model->AddFolder(parent, 0, u"Restored", nullptr, std::nullopt, id));
  EXPECT_FALSE(saved_->IsFolderOpen(id));
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest, SavedFolderDisclosureIsLocal) {
  auto* prefs = browser()->GetProfile()->GetPrefs();
  ASSERT_TRUE(prefs->FindPreference(kOpenSavedFolders));
  EXPECT_FALSE(PreferenceRecorder::IsSetting(kOpenSavedFolders));
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  SelectSpace(kFirstSpaceId);
  const auto space = base::Uuid::ParseLowercase(kFirstSpaceId);
  const auto id = saved_->CreateFolder(space, kFirstSpaceName, u"Imported");
  ASSERT_TRUE(id);
  const auto* folder = saved_->ResolveNodeForCommand(space, *id);
  ASSERT_TRUE(folder);
  const auto metadata = [&] {
    const auto* map = folder->GetMetaInfoMap();
    return map ? *map : bookmarks::BookmarkNode::MetaInfoMap();
  };
  const auto before = metadata();
  ASSERT_TRUE(saved_->ChangeFolderDisclosure(
      space, *id, TangentSavedTabBridge::Disclosure::kToggle));
  EXPECT_TRUE(saved_->IsFolderOpen(*id));
  EXPECT_EQ(metadata(), before);
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest, SavedFolderDropIntoClosed) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  SelectSpace(kFirstSpaceId);
  const auto space = base::Uuid::ParseLowercase(kFirstSpaceId);
  const auto folder = saved_->CreateFolder(space, kFirstSpaceName, u"Target");
  const auto other = saved_->CreateFolder(space, kFirstSpaceName, u"Other");
  const auto row = AddSavedRow(kFirstSpaceId, kFirstSpaceName,
                               GURL("https://drop.example/"), u"Drop", kSavedTabA);
  ASSERT_TRUE(folder && other && row);
  ASSERT_FALSE(saved_->IsFolderOpen(*folder));
  TangentSavedTabsController controller(*view_);
  controller.MoveToFolder(
      {workspace::ProfileKey(profile_key_), workspace::SpaceId(kFirstSpaceId),
       workspace::SavedId(row->AsLowercaseString())},
      folder->AsLowercaseString(), std::nullopt);
  const auto* moved = saved_->ResolveNodeForCommand(space, *row);
  ASSERT_TRUE(moved);
  EXPECT_EQ(moved->parent()->uuid(), *folder);
  EXPECT_TRUE(saved_->IsFolderOpen(*folder));
  EXPECT_FALSE(saved_->IsFolderOpen(*other));
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_SavedRowsAndFavoritesRoundTripExact) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  AddSpaceForTesting(kSecondSpaceId, kSecondSpaceName, kSecondSpaceIcon);
  const base::Uuid first_space = base::Uuid::ParseLowercase(kFirstSpaceId);
  const base::Uuid second_space = base::Uuid::ParseLowercase(kSecondSpaceId);

  const std::optional<base::Uuid> outer = saved_->CreateFolder(
      first_space, kFirstSpaceName, u"Folder \"quoted\" \\\\ path 東京");
  const std::optional<base::Uuid> inner =
      saved_->CreateFolder(first_space, kFirstSpaceName, u"Nested/Folder");
  ASSERT_TRUE(outer);
  ASSERT_TRUE(inner);
  ASSERT_TRUE(saved_->SetNodeIcon(first_space, *outer, kFolderIcon));

  const std::optional<base::Uuid> favorite_a =
      AddSavedRow(kFirstSpaceId, kFirstSpaceName,
                  GURL("https://saved.example/a?quote=%22&slash=%5C"),
                  u"Favorite A \"quoted\" \\\\ 日本語", kSavedTabA);
  const std::optional<base::Uuid> nested_b = AddSavedRow(
      kFirstSpaceId, kFirstSpaceName, GURL("https://saved.example/b/path"),
      u"Nested B", kSavedTabB);
  const std::optional<base::Uuid> root_c = AddSavedRow(
      kFirstSpaceId, kFirstSpaceName, GURL("https://saved.example/c"),
      std::u16string(), kSavedTabC);
  ASSERT_TRUE(favorite_a);
  ASSERT_TRUE(nested_b);
  ASSERT_TRUE(root_c);
  ASSERT_TRUE(saved_->MoveRow(first_space, *inner, outer, std::nullopt));
  ASSERT_TRUE(saved_->MoveRow(first_space, *nested_b, inner, std::nullopt));
  SetFavorite(kFirstSpaceId, *favorite_a, kSavedTabA);

  const std::optional<base::Uuid> favorite_d =
      AddSavedRow(kSecondSpaceId, kSecondSpaceName,
                  GURL("https://saved.example/d"), u"Favorite D", kSavedTabD);
  const std::optional<base::Uuid> second_e = AddSavedRow(
      kSecondSpaceId, kSecondSpaceName, GURL("https://saved.example/e"),
      u"Second-space root", kSavedTabE);
  ASSERT_TRUE(favorite_d);
  ASSERT_TRUE(second_e);
  SetFavorite(kSecondSpaceId, *favorite_d, kSavedTabD);
  ASSERT_TRUE(saved_->ReorderFavorite(
      *favorite_d, TangentSavedTabBridge::InsertBefore(*favorite_a)));

  WriteOracle("TangentSavedRestartOracle.txt",
              {outer->AsLowercaseString(), inner->AsLowercaseString(),
               favorite_a->AsLowercaseString(), nested_b->AsLowercaseString(),
               root_c->AsLowercaseString(), favorite_d->AsLowercaseString(),
               second_e->AsLowercaseString()});
  WaitForProfileRestore();
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       SavedRowsAndFavoritesRoundTripExact) {
  WaitForProfileRestore();
  const std::vector<std::string> ids =
      ReadOracle("TangentSavedRestartOracle.txt");
  ASSERT_EQ(ids.size(), 7u);
  const std::vector<TangentSavedTabBridge::Row> first_rows =
      saved_->RowsForSpace(base::Uuid::ParseLowercase(kFirstSpaceId));
  ASSERT_EQ(first_rows.size(), 4u);

  const auto expect_row = [](const TangentSavedTabBridge::Row& row,
                             const std::string& saved_id,
                             const std::string& tab_id, const GURL& url,
                             const std::u16string& title, bool is_folder,
                             int depth, const std::string& icon) {
    EXPECT_EQ(row.saved_id.AsLowercaseString(), saved_id);
    EXPECT_EQ(row.tab_id, tab_id.empty() ? base::Uuid()
                                         : base::Uuid::ParseLowercase(tab_id));
    EXPECT_EQ(row.url, url);
    EXPECT_EQ(row.title, title);
    EXPECT_FALSE(row.is_favorite);
    EXPECT_EQ(row.is_folder, is_folder);
    EXPECT_EQ(row.depth, depth);
    EXPECT_EQ(row.icon, icon);
  };
  expect_row(first_rows[0], ids[0], std::string(), GURL(),
             u"Folder \"quoted\" \\\\ path 東京", /*is_folder=*/true,
             /*depth=*/0, kFolderIcon);
  expect_row(first_rows[1], ids[1], std::string(), GURL(), u"Nested/Folder",
             /*is_folder=*/true, /*depth=*/1, std::string());
  expect_row(first_rows[2], ids[3], kSavedTabB,
             GURL("https://saved.example/b/path"), u"Nested B",
             /*is_folder=*/false, /*depth=*/2, std::string());
  expect_row(first_rows[3], ids[4], kSavedTabC, GURL("https://saved.example/c"),
             std::u16string(),
             /*is_folder=*/false, /*depth=*/0, std::string());

  const std::vector<TangentSavedTabBridge::Row> second_rows =
      saved_->RowsForSpace(base::Uuid::ParseLowercase(kSecondSpaceId));
  ASSERT_EQ(second_rows.size(), 1u);
  expect_row(second_rows[0], ids[6], kSavedTabE,
             GURL("https://saved.example/e"), u"Second-space root",
             /*is_folder=*/false, /*depth=*/0, std::string());

  const std::vector<TangentSavedTabBridge::Row> favorites =
      saved_->FavoriteRows();
  ASSERT_EQ(favorites.size(), 2u);
  EXPECT_EQ(favorites[0].saved_id.AsLowercaseString(), ids[5]);
  EXPECT_EQ(favorites[0].tab_id, base::Uuid::ParseLowercase(kSavedTabD));
  EXPECT_EQ(favorites[0].url, GURL("https://saved.example/d"));
  EXPECT_EQ(favorites[0].title, u"Favorite D");
  EXPECT_TRUE(favorites[0].is_favorite);
  EXPECT_EQ(favorites[1].saved_id.AsLowercaseString(), ids[2]);
  EXPECT_EQ(favorites[1].tab_id, base::Uuid::ParseLowercase(kSavedTabA));
  EXPECT_EQ(favorites[1].url,
            GURL("https://saved.example/a?quote=%22&slash=%5C"));
  EXPECT_EQ(favorites[1].title, u"Favorite A \"quoted\" \\\\ 日本語");
  EXPECT_TRUE(favorites[1].is_favorite);
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_PermanentHostsAndTabsRoundTripExact) {
  // Tangent's production prepare gate explicitly restores the profile session
  // when the paired process selects either space. The load-bearing harness
  // condition is therefore not a startup preference: every tab must have a
  // committed NavigationEntry before PRE_ exits. AddTab waits for that exact
  // receipt; the session parser discards a tab with no persisted navigation.
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  AddSpaceForTesting(kSecondSpaceId, kSecondSpaceName, kSecondSpaceIcon);
  Browser* first_host = CreateAndBindHost(kFirstSpaceId);
  Browser* second_host = CreateAndBindHost(kSecondSpaceId);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(second_host, nullptr);

  const std::string alpha_one =
      AddTab(first_host, embedded_test_server()->GetURL("/alpha/one"),
             /*foreground=*/true);
  const std::string alpha_two =
      AddTab(first_host, embedded_test_server()->GetURL("/alpha/two"),
             /*foreground=*/false);
  const std::string alpha_three =
      AddTab(first_host, embedded_test_server()->GetURL("/alpha/three"),
             /*foreground=*/false);
  const std::string beta_one =
      AddTab(second_host, embedded_test_server()->GetURL("/beta/one"),
             /*foreground=*/true);
  const std::string beta_two =
      AddTab(second_host, embedded_test_server()->GetURL("/beta/two"),
             /*foreground=*/false);
  const std::string beta_three =
      AddTab(second_host, embedded_test_server()->GetURL("/beta/three"),
             /*foreground=*/false);

  const std::optional<base::Uuid> alpha_favorite =
      AddSavedRow(kFirstSpaceId, kFirstSpaceName,
                  embedded_test_server()->GetURL("/alpha/one"),
                  u"Alpha favorite carrier", alpha_one);
  const std::optional<base::Uuid> beta_favorite =
      AddSavedRow(kSecondSpaceId, kSecondSpaceName,
                  embedded_test_server()->GetURL("/beta/one"),
                  u"Beta favorite carrier", beta_one);
  ASSERT_TRUE(alpha_favorite);
  ASSERT_TRUE(beta_favorite);
  SetFavorite(kFirstSpaceId, *alpha_favorite, alpha_one);
  SetFavorite(kSecondSpaceId, *beta_favorite, beta_one);

  Browser* favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);
  ASSERT_EQ(first_host->tab_strip_model()->count(), 2);
  ASSERT_EQ(second_host->tab_strip_model()->count(), 2);
  ASSERT_EQ(favorites_host->tab_strip_model()->count(), 2);
  first_host->tab_strip_model()->SetTabPinned(0, true);
  first_host->tab_strip_model()->ActivateTabAt(1);
  second_host->tab_strip_model()->ActivateTabAt(0);
  favorites_host->tab_strip_model()->ActivateTabAt(1);

  WriteOracle("TangentSessionRestartOracle.txt",
              {"/alpha/one", alpha_one, "/alpha/two", alpha_two, "/alpha/three",
               alpha_three, "/beta/one", beta_one, "/beta/two", beta_two,
               "/beta/three", beta_three});
  ExpectCleanInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PermanentHostsAndTabsRoundTripExact) {
  WaitForProfileRestore();
  Browser* first_host = service_->SpaceHostBrowser(kFirstSpaceId);
  Browser* second_host = service_->SpaceHostBrowser(kSecondSpaceId);
  ASSERT_NE(first_host, nullptr);
  ASSERT_NE(second_host, nullptr);

  // This lookup happens before any saved-row activation. A non-null host here
  // is evidence that SessionService restored and Tangent adopted the PRE_
  // favorites host itself; lazy materialization cannot make the assertion
  // pass.
  Browser* favorites_host =
      TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
          browser()->GetProfile());
  ASSERT_NE(favorites_host, nullptr);

  std::map<std::string, int> space_host_count;
  int favorites_host_count = 0;
  std::set<std::string> live_tab_ids;
  size_t live_tab_count = 0;
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    Browser* candidate =
        window ? tangent::BrowserForInterface(window) : nullptr;
    if (!candidate || candidate->GetProfile() != browser()->GetProfile()) {
      continue;
    }
    const InternalBrowserInfo* info =
        GetInternalBrowserInfo(candidate->GetSessionID().id());
    if (!info || (info->role != InternalBrowserRole::kSpace &&
                  info->role != InternalBrowserRole::kFavoritesHost)) {
      continue;
    }
    if (info->role == InternalBrowserRole::kSpace) {
      ++space_host_count[info->space_id];
    } else {
      ++favorites_host_count;
    }
    for (int index = 0; index < candidate->tab_strip_model()->count();
         ++index) {
      content::WebContents* contents =
          candidate->tab_strip_model()->GetWebContentsAt(index);
      const base::Uuid* tab_id = TangentTabId::Get(contents);
      ASSERT_NE(tab_id, nullptr);
      ASSERT_TRUE(tab_id->is_valid());
      ++live_tab_count;
      EXPECT_TRUE(live_tab_ids.insert(tab_id->AsLowercaseString()).second)
          << "duplicate TangentTabId " << tab_id->AsLowercaseString();
    }
  }
  EXPECT_EQ(space_host_count[kFirstSpaceId], 1);
  EXPECT_EQ(space_host_count[kSecondSpaceId], 1);
  EXPECT_EQ(space_host_count.size(), 2u);
  EXPECT_EQ(favorites_host_count, 1);
  EXPECT_EQ(live_tab_count, 6u);

  EXPECT_EQ(TabPaths(first_host),
            (std::vector<std::string>{"/alpha/two", "/alpha/three"}));
  EXPECT_EQ(TabPaths(second_host),
            (std::vector<std::string>{"/beta/two", "/beta/three"}));
  EXPECT_EQ(TabPaths(favorites_host),
            (std::vector<std::string>{"/alpha/one", "/beta/one"}));
  EXPECT_EQ(first_host->tab_strip_model()
                ->GetActiveWebContents()
                ->GetLastCommittedURL()
                .path(),
            "/alpha/three");
  EXPECT_EQ(second_host->tab_strip_model()
                ->GetActiveWebContents()
                ->GetLastCommittedURL()
                .path(),
            "/beta/two");
  EXPECT_EQ(favorites_host->tab_strip_model()
                ->GetActiveWebContents()
                ->GetLastCommittedURL()
                .path(),
            "/beta/one");
  EXPECT_TRUE(first_host->tab_strip_model()->IsTabPinned(0));
  EXPECT_FALSE(first_host->tab_strip_model()->IsTabPinned(1));

  const std::vector<std::string> oracle =
      ReadOracle("TangentSessionRestartOracle.txt");
  ASSERT_EQ(oracle.size(), 12u);
  std::map<std::string, std::string> expected_ids;
  for (size_t index = 0; index < oracle.size(); index += 2) {
    expected_ids[oracle[index]] = oracle[index + 1];
  }
  std::map<std::string, std::string> restored_ids = TabIdsByPath(first_host);
  std::map<std::string, std::string> second_ids = TabIdsByPath(second_host);
  std::map<std::string, std::string> favorite_ids =
      TabIdsByPath(favorites_host);
  restored_ids.merge(second_ids);
  restored_ids.merge(favorite_ids);
  EXPECT_EQ(restored_ids, expected_ids);
  ExpectCleanInvariants();
}

// Space hosts of this profile with `space_id` that are alive and not closing,
// adopted or not.
std::vector<Browser*> LiveSpaceHosts(Profile* profile,
                                     const std::string& space_id) {
  std::vector<Browser*> hosts;
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    Browser* candidate =
        window ? tangent::BrowserForInterface(window) : nullptr;
    if (!candidate || candidate->GetProfile() != profile ||
        candidate->IsDeleteScheduled()) {
      continue;
    }
    const InternalBrowserInfo* info =
        GetInternalBrowserInfo(candidate->GetSessionID().id());
    if (info && info->role == InternalBrowserRole::kSpace &&
        info->space_id == space_id) {
      hosts.push_back(candidate);
    }
  }
  return hosts;
}

// Three launches over one user-data directory: a space host with tabs; a launch
// whose catalog file is damaged and has no backup; then a launch with the file
// repaired. The middle launch cannot judge the restored host, so it must keep
// it and write nothing, and the last launch must get the space back with its
// tabs.
class TangentUnreadableCatalogRestoreBrowserTest
    : public TangentRestoreBrowserTest {
 protected:
  static constexpr char kDamaged[] = "{\"spaces\": [unreadable";

  static base::FilePath CatalogFile(const std::string& suffix = "") {
    return base::PathService::CheckedGet(chrome::DIR_USER_DATA)
        .AppendASCII("TangentSpaces.json" + suffix);
  }

  static std::string ReadCatalogFile(const std::string& suffix = "") {
    std::string contents;
    EXPECT_TRUE(base::ReadFileToString(CatalogFile(suffix), &contents));
    return contents;
  }

  // The space is the newest change to the catalog when the launch ends.
  void AddSpaceWithTwoTabs() {
    AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
    Browser* host = CreateAndBindHost(kFirstSpaceId);
    ASSERT_NE(host, nullptr);
    AddTab(host, embedded_test_server()->GetURL("/kept/one"),
           /*foreground=*/true);
    AddTab(host, embedded_test_server()->GetURL("/kept/two"),
           /*foreground=*/false);
    ASSERT_EQ(TabPaths(host),
              (std::vector<std::string>{"/kept/one", "/kept/two"}));
    base::RunLoop().RunUntilIdle();
    EXPECT_FALSE(CatalogAlertSheet());
  }

  void ExpectSpaceWithTwoTabs() {
    ASSERT_FALSE(service_->catalog_authority_unestablished());
    SelectSpace(kFirstSpaceId);
    base::RunLoop().RunUntilIdle();
    ASSERT_TRUE(service_->IsProfileRestoreCompleteForTesting(profile_key_));
    EXPECT_EQ(TabPaths(service_->SpaceHostBrowser(kFirstSpaceId)),
              (std::vector<std::string>{"/kept/one", "/kept/two"}));
    EXPECT_EQ(LiveSpaceHosts(browser()->GetProfile(), kFirstSpaceId).size(),
              1u);
    ExpectCleanInvariants();
    EXPECT_FALSE(CatalogAlertSheet());
  }

  // An unreadable catalog is Tangent's own alert: a native sheet on the window
  // in GPUI's words, never a Views dialog, which strict surfaces would fail the
  // test on.
  NSWindow* BrowserNSWindow() {
    return browser()->GetWindow()->GetNativeWindow().GetNativeNSWindow();
  }

  NSWindow* CatalogAlertSheet() {
    NSWindow* sheet = BrowserNSWindow().attachedSheet;
    return sheet && SheetSays(sheet.contentView,
                              @"Saved Spaces are unavailable")
               ? sheet
               : nil;
  }

  static bool SheetSays(NSView* view, NSString* text) {
    if ([view isKindOfClass:[NSTextField class]] &&
        [[(NSTextField*)view stringValue] isEqualToString:text]) {
      return true;
    }
    for (NSView* child in view.subviews) {
      if (SheetSays(child, text)) {
        return true;
      }
    }
    return false;
  }

  bool SetUpUserDataDirectory() override {
    switch (GetTestPreCount()) {
      case 1:
        return base::CopyFile(CatalogFile(), CatalogFile(".tm1")) &&
               base::WriteFile(CatalogFile(), kDamaged) &&
               base::DeleteFile(CatalogFile(".bak"));
      case 0:
        return base::CopyFile(CatalogFile(".tm1"), CatalogFile());
      default:
        return true;
    }
  }
};

// The same damage with the backup every save leaves beside the catalog.
class TangentCatalogBackupRestoreBrowserTest
    : public TangentUnreadableCatalogRestoreBrowserTest {
 protected:
  bool SetUpUserDataDirectory() override {
    return GetTestPreCount() != 0 || base::WriteFile(CatalogFile(), kDamaged);
  }
};

// Directory identity survives both ordinary restart and loss of Local State.
// The sidecar is an independent witness of the first run's actual UUIDs.
class TangentProfileDirectoryTest : public TangentRestoreBrowserTest {
 protected:
  base::FilePath Root() const {
    return base::PathService::CheckedGet(chrome::DIR_USER_DATA);
  }

  void ExpectSingleProfile() {
    EXPECT_TRUE(base::Uuid::ParseLowercase(profile_key_).is_valid());
    EXPECT_EQ(InitialProfileDirectory(),
              browser()->GetProfile()->GetBaseName());
    EXPECT_FALSE(base::PathExists(Root().AppendASCII("Default")));
    base::FileEnumerator dirs(Root(), false, base::FileEnumerator::DIRECTORIES);
    std::vector<std::string> ids;
    for (auto path = dirs.Next(); !path.empty(); path = dirs.Next()) {
      if (IsProfileId(path.BaseName())) {
        ids.push_back(path.BaseName().AsUTF8Unsafe());
      }
    }
    EXPECT_EQ(ids, std::vector<std::string>{profile_key_});
  }

  void CheckRestart() {
    ExpectSingleProfile();
    std::string witness;
    ASSERT_TRUE(
        base::ReadFileToString(Root().AppendASCII("first-profile"), &witness));
    auto catalog = service_->CatalogSnapshot();
    ASSERT_EQ(catalog.spaces.size(), 1u);
    EXPECT_EQ(catalog.spaces.front().profile_key.value(), profile_key_);
    EXPECT_EQ(witness, profile_key_ + "/" + catalog.spaces.front().id.value());
  }
};

class TangentProfileRestartTest : public TangentProfileDirectoryTest {
 protected:
  bool SetUpUserDataDirectory() override {
    return GetTestPreCount() != 0 ||
           base::DeleteFile(Root().AppendASCII("Local State"));
  }
};

IN_PROC_BROWSER_TEST_F(TangentProfileRestartTest, PRE_PRE_PermanentIdentity) {
  ExpectSingleProfile();
  auto catalog = service_->CatalogSnapshot();
  ASSERT_EQ(catalog.spaces.size(), 1u);
  ASSERT_EQ(catalog.spaces.front().profile_key.value(), profile_key_);
  ASSERT_TRUE(
      base::WriteFile(Root().AppendASCII("first-profile"),
                      profile_key_ + "/" + catalog.spaces.front().id.value()));
}

IN_PROC_BROWSER_TEST_F(TangentProfileRestartTest, PRE_PermanentIdentity) {
  CheckRestart();
}

IN_PROC_BROWSER_TEST_F(TangentProfileRestartTest, PermanentIdentity) {
  CheckRestart();
}

class TangentInterruptedProfileTest : public TangentProfileDirectoryTest {
 protected:
  static constexpr char kInterrupted[] = "a9950e03-2705-43da-bf4a-e6ccd56711a3";

  bool SetUpUserDataDirectory() override {
    return base::CreateDirectory(Root().AppendASCII(kInterrupted));
  }
};

IN_PROC_BROWSER_TEST_F(TangentInterruptedProfileTest, RecoversDirectoryAlone) {
  ExpectSingleProfile();
  EXPECT_EQ(profile_key_, kInterrupted);
}

class TangentInvalidProfileSwitchTest : public TangentProfileDirectoryTest {
 protected:
  void SetUpCommandLine(base::CommandLine* line) override {
    TangentProfileDirectoryTest::SetUpCommandLine(line);
    line->AppendSwitchASCII(switches::kProfileDirectory, "Default");
  }
};

IN_PROC_BROWSER_TEST_F(TangentInvalidProfileSwitchTest, RejectsDefault) {
  ExpectSingleProfile();
  EXPECT_FALSE(
      profiles::IsValidProfileDirectoryName(base::FilePath("Default")));
}

class TangentOlderCatalogTest
    : public TangentUnreadableCatalogRestoreBrowserTest {
 protected:
  static constexpr char kOld[] = R"({"schema_version":1,"spaces":[]})";
  static constexpr char kBackup[] = R"({"schema_version":2,"spaces":[]})";

  bool SetUpUserDataDirectory() override {
    const auto root = base::PathService::CheckedGet(chrome::DIR_USER_DATA);
    return base::WriteFile(root.AppendASCII("TangentSpaces.json"), kOld) &&
           base::WriteFile(root.AppendASCII("TangentSpaces.json.bak"), kBackup);
  }
};

IN_PROC_BROWSER_TEST_F(TangentOlderCatalogTest, PreservesBothFilesAndExplains) {
  ASSERT_TRUE(service_->catalog_authority_unestablished());
  ASSERT_TRUE(base::test::RunUntil([&] {
    NSWindow* sheet = BrowserNSWindow().attachedSheet;
    return sheet && SheetSays(sheet.contentView,
                              @"These Spaces were made by an older Tangent");
  }));
  [BrowserNSWindow() endSheet:BrowserNSWindow().attachedSheet];
  const auto root = base::PathService::CheckedGet(chrome::DIR_USER_DATA);
  std::string contents;
  ASSERT_TRUE(base::ReadFileToString(root.AppendASCII("TangentSpaces.json"),
                                     &contents));
  EXPECT_EQ(contents, kOld);
  ASSERT_TRUE(base::ReadFileToString(root.AppendASCII("TangentSpaces.json.bak"),
                                     &contents));
  EXPECT_EQ(contents, kBackup);
  EXPECT_FALSE(
      base::PathExists(root.AppendASCII("TangentSpaces.json.corrupt")));
}

IN_PROC_BROWSER_TEST_F(TangentUnreadableCatalogRestoreBrowserTest,
                       PRE_PRE_RestoredHostsSurviveAnUnreadableCatalog) {
  AddSpaceWithTwoTabs();
}

IN_PROC_BROWSER_TEST_F(TangentUnreadableCatalogRestoreBrowserTest,
                       PRE_RestoredHostsSurviveAnUnreadableCatalog) {
  ASSERT_TRUE(service_->catalog_authority_unestablished());
  ASSERT_TRUE(base::test::RunUntil([&] { return CatalogAlertSheet() != nil; }))
      << "the catalog failure never reached the window as Tangent's alert";
  NSWindow* sheet = CatalogAlertSheet();
  EXPECT_EQ(views::Widget::GetWidgetForNativeWindow(gfx::NativeWindow(sheet)),
            nullptr)
      << "the alert is a Views dialog, not a native one";
  [BrowserNSWindow() endSheet:sheet];
  Profile* profile = browser()->GetProfile();
  // Startup replayed the primary profile's session (the default startup type
  // is LAST), as in production.
  ASSERT_TRUE(profile->restored_last_session());
  base::RunLoop().RunUntilIdle();

  const std::vector<Browser*> hosts = LiveSpaceHosts(profile, kFirstSpaceId);
  ASSERT_EQ(hosts.size(), 1u)
      << "an unestablished catalog discarded the restored space host";
  EXPECT_EQ(TabPaths(hosts.front()),
            (std::vector<std::string>{"/kept/one", "/kept/two"}));
  // Kept, not adopted: nothing in this launch presents or mutates it.
  EXPECT_EQ(service_->SpaceHostBrowser(kFirstSpaceId), nullptr);
  EXPECT_EQ(ReadCatalogFile(), kDamaged);
  EXPECT_FALSE(base::PathExists(CatalogFile(".bak")));
  EXPECT_FALSE(base::PathExists(CatalogFile(".corrupt")));
}

IN_PROC_BROWSER_TEST_F(TangentUnreadableCatalogRestoreBrowserTest,
                       RestoredHostsSurviveAnUnreadableCatalog) {
  ExpectSpaceWithTwoTabs();
}

IN_PROC_BROWSER_TEST_F(TangentCatalogBackupRestoreBrowserTest,
                       PRE_NewestSpaceSurvivesADamagedCatalog) {
  AddSpaceWithTwoTabs();
}

IN_PROC_BROWSER_TEST_F(TangentCatalogBackupRestoreBrowserTest,
                       NewestSpaceSurvivesADamagedCatalog) {
  ExpectSpaceWithTwoTabs();
  // The damaged bytes are set aside, and both files hold the catalog again.
  EXPECT_EQ(ReadCatalogFile(".corrupt"), kDamaged);
  EXPECT_NE(ReadCatalogFile(), kDamaged);
  EXPECT_EQ(ReadCatalogFile(), ReadCatalogFile(".bak"));
}

// Only a tab the user closed is history. Closing a host as a whole (here a
// space host's window; in production quit, space delete, rebind or a discarded
// record) must not turn its live tabs into closed-tab entries.
IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       HostTeardownRecordsNoClosedTabs) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  Browser* host = CreateAndBindHost(kFirstSpaceId);
  ASSERT_NE(host, nullptr);
  AddTab(host, embedded_test_server()->GetURL("/closed/by-user"),
         /*foreground=*/true);
  AddTab(host, embedded_test_server()->GetURL("/open/one"),
         /*foreground=*/false);
  AddTab(host, embedded_test_server()->GetURL("/open/two"),
         /*foreground=*/false);

  sessions::TabRestoreService* journal =
      TabRestoreServiceFactory::GetForProfile(browser()->GetProfile());
  ASSERT_NE(journal, nullptr);
  journal->ClearEntries();
  const auto space_entries = [&] {
    size_t count = 0;
    for (const auto& entry : journal->entries()) {
      ++count;
      EXPECT_EQ(entry->type, sessions::tab_restore::Type::TAB);
      if (entry->type == sessions::tab_restore::Type::TAB) {
        const auto& tab =
            static_cast<const sessions::tab_restore::Tab&>(*entry);
        auto tagged = tab.extra_data.find(kClosedTabSpaceKey);
        EXPECT_TRUE(tagged != tab.extra_data.end() &&
                    tagged->second == kFirstSpaceId);
      }
    }
    return count;
  };

  // A user close of one tab is recorded, tagged with its space.
  host->tab_strip_model()->CloseWebContentsAt(
      0, TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
  ASSERT_EQ(space_entries(), 1u);

  const base::WeakPtr<BrowserWindowInterface> closing = host->GetWeakPtr();
  host->GetWindow()->Close();
  ASSERT_TRUE(base::test::RunUntil([&] { return !closing; }));
  EXPECT_EQ(space_entries(), 1u)
      << "closing the host recorded its live tabs as closed tabs";
}

// History › Recently Closed restores the entry it names into that entry's own
// space host and shows it there, while the window is on another space. The
// stock path restores into whichever tabbed Browser the profile finds first: a
// hidden host of another space, or the viewport shell.
IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       RecentlyClosedRestoresIntoItsOwnSpace) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  AddSpaceForTesting(kSecondSpaceId, kSecondSpaceName, kSecondSpaceIcon);
  SelectSpace(kFirstSpaceId);
  Browser* first = service_->SpaceHostBrowser(kFirstSpaceId);
  SelectSpace(kSecondSpaceId);
  Browser* second = service_->SpaceHostBrowser(kSecondSpaceId);
  ASSERT_NE(first, nullptr);
  ASSERT_NE(second, nullptr);
  AddTab(first, embedded_test_server()->GetURL("/first/open"),
         /*foreground=*/true);
  const std::string closed =
      AddTab(second, embedded_test_server()->GetURL("/second/closed"),
             /*foreground=*/true);
  AddTab(second, embedded_test_server()->GetURL("/second/open"),
         /*foreground=*/false);

  sessions::TabRestoreService* journal =
      TabRestoreServiceFactory::GetForProfile(browser()->GetProfile());
  ASSERT_NE(journal, nullptr);
  journal->ClearEntries();
  TabStripModel* second_model = second->tab_strip_model();
  second_model->CloseWebContentsAt(
      second_model->GetIndexOfWebContents(TangentTabId::FindInModel(
          second_model, base::Uuid::ParseLowercase(closed))),
      TabCloseTypes::CLOSE_CREATE_HISTORICAL_TAB);
  ASSERT_EQ(journal->entries().size(), 1u);
  const SessionID entry = journal->entries().front()->id;

  SelectSpace(kFirstSpaceId);
  const int first_count = first->tab_strip_model()->count();
  const int shell_count = browser()->tab_strip_model()->count();

  app_controller_mac::TabRestorer::RestoreByID(browser()->GetProfile(), entry);

  ASSERT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedTabId(view_->viewport_id()) == closed;
  })) << "the restored tab was not shown in the window";
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), kSecondSpaceId);
  EXPECT_NE(TangentTabId::FindInModel(second_model,
                                      base::Uuid::ParseLowercase(closed)),
            nullptr);
  EXPECT_EQ(first->tab_strip_model()->count(), first_count);
  EXPECT_EQ(browser()->tab_strip_model()->count(), shell_count);
  EXPECT_FALSE(second->GetWindow()->IsVisible());
  EXPECT_TRUE(journal->entries().empty());
  ExpectCleanInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       RestoresFourPanesWithoutDividingAnotherSplit) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  SelectSpace(kFirstSpaceId);
  auto* host = service_->SpaceHostBrowser(kFirstSpaceId);
  ASSERT_TRUE(host);
  auto* model = host->tab_strip_model();
  const int start = model->count();
  std::vector<workspace::TabTarget> targets;
  for (int i = 0; i < 9; ++i) {
    const auto id = AddTab(host, embedded_test_server()->GetURL(
                                     "/split/" + std::to_string(i)), i == 0);
    targets.push_back({workspace::ProfileKey(profile_key_), workspace::TabId(id)});
  }
  const auto first = split_tabs::SplitTabId::GenerateNew();
  const auto second = split_tabs::SplitTabId::GenerateNew();
  model->RestoreSplit(first, {start, start + 1, start + 2, start + 3},
                      split_tabs::SplitTabVisualData());
  model->RestoreSplit(second, {start + 4, start + 5, start + 6, start + 7},
                      split_tabs::SplitTabVisualData());
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(model->ContainsSplit(first));
  ASSERT_TRUE(model->ContainsSplit(second));
  SelectTab(targets[0].tab_id.value());

  // Exercise the inverse of an insertion after the model has committed.
  const auto member = model->GetTabAtIndex(start + 2)->GetHandle();
  const auto collection = model->GetSplitData(first)->GetCollectionHandle();
  EXPECT_FALSE(model->MoveTabForSplit(first, member, start + 5,
                                      TabStripModel::SplitMembership::kLeave));
  ASSERT_TRUE(model->MoveTabForSplit(first, member, start + 3,
                                     TabStripModel::SplitMembership::kLeave));
  EXPECT_FALSE(model->GetSplitForTab(start + 3));
  ASSERT_TRUE(model->MoveTabForSplit(first, member, start + 2,
                                     TabStripModel::SplitMembership::kJoin));
  EXPECT_EQ(model->GetSplitData(first)->GetCollectionHandle(), collection);

  // A destination in the middle of a split snaps beyond all four members.
  auto* single = model->GetWebContentsAt(start + 8);
  service_->RestoreTabPositionsInHost(kFirstSpaceId, host, {single}, start + 1);
  EXPECT_EQ(model->GetIndexOfWebContents(single), start + 4);
  service_->RestoreTabPositionsInHost(kFirstSpaceId, host, {single}, start + 6);
  EXPECT_EQ(model->GetIndexOfWebContents(single), start + 8);
  ASSERT_TRUE(model->ContainsSplit(second));

  auto* journal = TabRestoreServiceFactory::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(journal);
  journal->ClearEntries();
  targets.erase(targets.begin() + 4, targets.end());
  auto stale = targets;
  std::swap(stale[1], stale[2]);
  EXPECT_FALSE(service_->CloseSplitTabs(view_->viewport_id(), stale));
  EXPECT_TRUE(journal->entries().empty());
  ASSERT_TRUE(service_->CloseSplitTabs(view_->viewport_id(), targets));
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(journal->entries().size(), 1u);
  const auto& entry = *journal->entries().front();
  ASSERT_EQ(entry.type, sessions::tab_restore::Type::SPLIT);
  ASSERT_EQ(static_cast<const sessions::tab_restore::Split&>(entry).tabs.size(), 4u);
  app_controller_mac::TabRestorer::RestoreByID(browser()->GetProfile(), entry.id);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return model->count() == start + 9 && model->ContainsSplit(first);
  }));
  for (int i = 0; i < 4; ++i) {
    EXPECT_EQ(model->GetSplitForTab(start + i), first);
    EXPECT_EQ(model->GetSplitForTab(start + 4 + i), second);
    EXPECT_EQ(model->GetWebContentsAt(start + i), TangentTabId::FindInModel(
        model, base::Uuid::ParseLowercase(targets[i].tab_id.value())));
  }
  EXPECT_TRUE(journal->entries().empty());
  ExpectCleanInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       SavedSplitsRestoreEveryPaneInOrder) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  SelectSpace(kFirstSpaceId);
  auto* host = service_->SpaceHostBrowser(kFirstSpaceId);
  ASSERT_TRUE(host);
  auto* model = host->tab_strip_model();
  auto* native = view_->transplant_controller();
  TangentSavedTabsController controller(*view_);
  const auto space = base::Uuid::ParseLowercase(kFirstSpaceId);
  const workspace::ProfileKey profile(profile_key_);
  const auto kept = AddTab(host, embedded_test_server()->GetURL("/kept"), true);
  SelectTab(kept);
  for (int count : {2, 3, 4}) {
    SCOPED_TRACE(count);
    const int start = model->count();
    std::vector<int> indices;
    std::vector<workspace::TabTarget> targets;
    std::vector<base::Uuid> ids;
    for (int i = 0; i < count; ++i) {
      const auto id = AddTab(
          host, embedded_test_server()->GetURL("/saved/" + std::to_string(i)),
          false);
      targets.push_back({profile, workspace::TabId(id)});
      ids.push_back(base::Uuid::ParseLowercase(id));
      indices.push_back(start + i);
    }
    const auto split_id = split_tabs::SplitTabId::GenerateNew();
    model->RestoreSplit(split_id, indices, split_tabs::SplitTabVisualData());
    ASSERT_TRUE(model->ContainsSplit(split_id));
    SelectTab(targets.back().tab_id.value());
    ASSERT_TRUE(controller.SaveSplit(targets.back(), std::nullopt));
    const auto split = saved_->SavedSplitForTabId(space, ids.back());
    ASSERT_TRUE(split);
    ASSERT_EQ(split->TabIds(), ids);
    const workspace::SavedTarget folder{
        profile, workspace::SpaceId(kFirstSpaceId),
        workspace::SavedId(split->folder_id.AsLowercaseString())};
    auto last = folder;
    last.saved_id =
        workspace::SavedId(split->panes.back().saved_id.AsLowercaseString());
    ASSERT_EQ(controller.LoadedSavedSplitPanes(targets.back()), targets);
    controller.Unload(folder);
    base::RunLoop().RunUntilIdle();
    ASSERT_EQ(model->count(), start);
    SelectTab(kept);
    controller.SetSplitLayout(folder, workspace::SplitLayout::kStacked);
    native->FailNextAttachmentReadBackForTesting();
    controller.Activate(last);
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(model->count(), start);
    EXPECT_EQ(native->pane_count(), 1u);
    EXPECT_TRUE(saved_->GetSavedSplit(space, split->folder_id));

    controller.Activate(last);
    base::RunLoop().RunUntilIdle();
    ASSERT_EQ(model->count(), start + count);
    ASSERT_EQ(native->pane_count(), ids.size());
    const auto restored = model->GetSplitForTab(start);
    ASSERT_TRUE(restored);
    EXPECT_EQ(model->GetSplitData(*restored)->visual_data()->split_layout(),
              split_tabs::SplitTabLayout::kStacked);
    for (int i = 0; i < count; ++i) {
      EXPECT_EQ(model->GetSplitForTab(start + i), restored);
      EXPECT_EQ(native->pane_contents(i), model->GetWebContentsAt(start + i));
      EXPECT_EQ(TangentTabId::GetOrCreate(native->pane_contents(i)), ids[i]);
    }
    EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()),
              native->pane_contents(count - 1));
    SelectTab(kept);
    controller.Activate(folder);
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()),
              native->pane_contents(0));
    controller.Activate(last);
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(model->count(), start + count);
    EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()),
              native->pane_contents(count - 1));
    if (count == 3) {
      controller.Unload(last);
      base::RunLoop().RunUntilIdle();
      ASSERT_EQ(model->count(), start);
    }
    controller.UnsaveSplit(folder);
    base::RunLoop().RunUntilIdle();
    EXPECT_FALSE(saved_->GetSavedSplit(space, split->folder_id));
    ASSERT_EQ(model->count(), start + count);
    const auto unsaved = model->GetSplitForTab(start);
    ASSERT_TRUE(unsaved);
    if (count != 3) {
      EXPECT_EQ(unsaved, restored);
    }
    ASSERT_TRUE(controller.SaveSplit(targets.front(), std::nullopt));
    const auto again = controller.SavedSplitFolderOf(targets.back());
    ASSERT_TRUE(again);
    SelectTab(kept);
    if (count == 4) {
      native->FailNextAttachmentReadBackForTesting();
      controller.SeparateSplit(*again, targets.back());
      base::RunLoop().RunUntilIdle();
      EXPECT_TRUE(model->ContainsSplit(*unsaved));
      EXPECT_TRUE(controller.SavedSplitOf(*again));
    }
    controller.SeparateSplit(*again, targets.back());
    base::RunLoop().RunUntilIdle();
    EXPECT_FALSE(model->ContainsSplit(*unsaved));
    for (const auto& id : ids) {
      EXPECT_TRUE(saved_->RowForTabId(space, id));
      EXPECT_FALSE(saved_->SavedSplitForTabId(space, id));
    }
    ExpectCleanInvariants();
  }

  // Removing an unloaded folder must leave the neighboring saved rows intact.
  const auto before = saved_->RowsForSpace(space).size();
  std::vector<TangentSavedTabBridge::SavedSplitPane> unloaded;
  for (int i = 0; i < 4; ++i) {
    unloaded.push_back({embedded_test_server()->GetURL("/unloaded"), u"Pane",
                        base::Uuid::GenerateRandomV4()});
  }
  const auto folder_id = saved_->CreateSavedSplit(
      space, kFirstSpaceName, unloaded, SavedSplitLayout::kSideBySide, 0.5,
      std::nullopt);
  ASSERT_TRUE(folder_id);
  controller.Remove({profile, workspace::SpaceId(kFirstSpaceId),
                     workspace::SavedId(folder_id->AsLowercaseString())});
  EXPECT_FALSE(saved_->GetSavedSplit(space, *folder_id));
  EXPECT_EQ(saved_->RowsForSpace(space).size(), before);
  ExpectCleanInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_FourPaneHistorySurvivesRestart) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  SelectSpace(kFirstSpaceId);
  auto* host = service_->SpaceHostBrowser(kFirstSpaceId);
  ASSERT_TRUE(host);
  std::vector<workspace::TabTarget> targets;
  for (int i = 0; i < 4; ++i) {
    auto id = AddTab(host, embedded_test_server()->GetURL(
                               "/history/" + std::to_string(i)), i == 0);
    targets.push_back({workspace::ProfileKey(profile_key_), workspace::TabId(id)});
  }
  AddTab(host, embedded_test_server()->GetURL("/kept"), false);
  SelectTab(targets[0].tab_id.value());
  base::test::TestFuture<TabSelectionOutcome> created;
  service_->CreateSplit(view_->viewport_id(), targets[1], created.GetCallback());
  ASSERT_EQ(created.Get(), TabSelectionOutcome::kSelected);
  for (size_t i = 2; i < targets.size(); ++i) {
    base::test::TestFuture<TabSelectionOutcome> inserted;
    service_->ReplaceSplitPane(view_->viewport_id(), targets[i - 1], targets[i],
                               true, inserted.GetCallback(),
                               workspace::SplitSide::kRight);
    ASSERT_EQ(inserted.Get(), TabSelectionOutcome::kSelected);
  }
  auto* journal = TabRestoreServiceFactory::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(journal);
  journal->LoadTabsFromLastSession();
  ASSERT_TRUE(base::test::RunUntil([&] { return journal->IsLoaded(); }));
  journal->ClearEntries();
  ASSERT_TRUE(service_->CloseSplitTabs(view_->viewport_id(), targets));
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(journal->entries().size(), 1u);
  ASSERT_EQ(journal->entries().front()->type, sessions::tab_restore::Type::SPLIT);
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       FourPaneHistorySurvivesRestart) {
  SelectSpace(kFirstSpaceId);
  auto* host = service_->SpaceHostBrowser(kFirstSpaceId);
  ASSERT_TRUE(host);
  auto* journal = TabRestoreServiceFactory::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(journal);
  journal->LoadTabsFromLastSession();
  ASSERT_TRUE(base::test::RunUntil([&] { return journal->IsLoaded(); }));
  const auto& entries = journal->entries();
  const auto it = std::ranges::find_if(entries, [](const auto& entry) {
    return entry->type == sessions::tab_restore::Type::SPLIT;
  });
  ASSERT_NE(it, entries.end());
  const auto& split = static_cast<const sessions::tab_restore::Split&>(**it);
  ASSERT_EQ(split.tabs.size(), 4u);
  const auto id = split.split_id;
  ASSERT_TRUE(id);
  app_controller_mac::TabRestorer::RestoreByID(browser()->GetProfile(), split.id);
  auto* model = host->tab_strip_model();
  ASSERT_TRUE(base::test::RunUntil([&] { return model->ContainsSplit(*id); }));
  const auto members = model->GetSplitData(*id)->ListTabs();
  ASSERT_EQ(members.size(), 4u);
  for (size_t i = 0; i < members.size(); ++i) {
    EXPECT_EQ(members[i]->GetContents()->GetVisibleURL().path(),
              "/history/" + std::to_string(i));
  }
  ExpectCleanInvariants();
}

// A favorite's identity belongs to its Favorites row. Closed-tab and crash
// restore both admit identities through chrome::AddRestoredTab, which refuses a
// favorite's identity in a space host and mints the tab afresh. Otherwise the
// favorite would have a second, space-owned carrier.
IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       RestoreRefusesAFavoritesIdentityInASpaceHost) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  Browser* host = CreateAndBindHost(kFirstSpaceId);
  ASSERT_NE(host, nullptr);
  const std::optional<base::Uuid> row = AddSavedRow(
      kFirstSpaceId, kFirstSpaceName, GURL("https://favorite.example/"),
      u"Favorite", base::Uuid::GenerateRandomV4().AsLowercaseString());
  ASSERT_TRUE(row);
  const std::vector<TangentSavedTabBridge::Row> before =
      saved_->RowsForSpace(base::Uuid::ParseLowercase(kFirstSpaceId));
  ASSERT_EQ(before.size(), 1u);
  SetFavorite(kFirstSpaceId, *row, before.front().tab_id.AsLowercaseString());
  const std::vector<TangentSavedTabBridge::Row> favorites =
      saved_->FavoriteRows();
  ASSERT_EQ(favorites.size(), 1u);
  const std::string favorite = favorites.front().tab_id.AsLowercaseString();

  const auto restore_into = [&](Browser* destination,
                                const std::string& persisted) {
    std::unique_ptr<content::WebContents> contents =
        content::WebContents::Create(
            content::WebContents::CreateParams(destination->GetProfile()));
    const bool admitted = AdmitRestoredTabIdentity(
        destination, contents.get(),
        {{std::string(TangentTabId::kExtraDataKey), persisted}});
    const base::Uuid* attached = TangentTabId::Get(contents.get());
    return std::make_pair(admitted, attached ? attached->AsLowercaseString()
                                             : std::string());
  };
  EXPECT_EQ(restore_into(host, favorite), std::make_pair(false, std::string()))
      << "a space host admitted a favorite's identity";
  const std::string ordinary =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  EXPECT_EQ(restore_into(host, ordinary), std::make_pair(true, ordinary));
}

// A favorite toggle that runs while an external bookmark move is still awaiting
// its workspace receipt. The bridge withholds its published projection for that
// whole window, so the favorite backend must not read its receipt back through
// that projection.
IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       FavoriteToggleCommitsWhileAnExternalMoveIsPending) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  AddSpaceForTesting(kSecondSpaceId, kSecondSpaceName, kSecondSpaceIcon);
  Browser* host = CreateAndBindHost(kFirstSpaceId);
  ASSERT_NE(host, nullptr);
  const std::string live_tab =
      AddTab(host, embedded_test_server()->GetURL("/favorite/live"),
             /*foreground=*/true);
  const std::optional<base::Uuid> live_row =
      AddSavedRow(kFirstSpaceId, kFirstSpaceName,
                  embedded_test_server()->GetURL("/favorite/live"),
                  u"Live row", live_tab);
  const std::optional<base::Uuid> moved_row =
      AddSavedRow(kFirstSpaceId, kFirstSpaceName,
                  GURL("https://saved.example/moved"), u"Moved row",
                  kSavedTabB);
  const std::optional<base::Uuid> second_seed =
      AddSavedRow(kSecondSpaceId, kSecondSpaceName,
                  GURL("https://saved.example/seed"), u"Second seed",
                  kSavedTabC);
  ASSERT_TRUE(live_row);
  ASSERT_TRUE(moved_row);
  ASSERT_TRUE(second_seed);

  bookmarks::BookmarkModel* model =
      BookmarkModelFactory::GetForBrowserContext(browser()->GetProfile());
  const bookmarks::BookmarkNode* moving = model->GetNodeByUuid(
      *moved_row,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  const bookmarks::BookmarkNode* second_seed_node = model->GetNodeByUuid(
      *second_seed,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  ASSERT_NE(moving, nullptr);
  ASSERT_NE(second_seed_node, nullptr);
  // An external writer moves a row across spaces. Its completion is posted,
  // so the bridge projection stays withheld for the rest of this task.
  model->Move(moving, second_seed_node->parent(), 0);
  ASSERT_FALSE(saved_->RowForSavedId(
      base::Uuid::ParseLowercase(kFirstSpaceId), *live_row));

  SetFavorite(kFirstSpaceId, *live_row, live_tab);

  base::RunLoop().RunUntilIdle();
  const std::optional<TangentSavedTabBridge::Row> favorite =
      saved_->RowForSavedId(base::Uuid::ParseLowercase(kFirstSpaceId),
                            *live_row);
  ASSERT_TRUE(favorite);
  EXPECT_TRUE(favorite->is_favorite);
  ExpectCleanInvariants();
}

// Every durable visible window, by session id, with its view.
std::vector<std::pair<SessionID, TangentBrowserView*>> VisibleViewports() {
  std::vector<std::pair<SessionID, TangentBrowserView*>> views;
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled() || IsInternalBrowser(window)) {
      continue;
    }
    BrowserView* browser_view =
        BrowserView::GetBrowserViewForBrowser(BrowserForInterface(window));
    auto* view = browser_view
                     ? views::AsViewClass<TangentBrowserView>(browser_view)
                     : nullptr;
    if (view) {
      views.emplace_back(window->GetSessionID(), view);
    }
  }
  return views;
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_RestoresWithoutStartupInfoBar) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  Browser* host = CreateAndBindHost(kFirstSpaceId);
  ASSERT_NE(host, nullptr);
  AddTab(host, embedded_test_server()->GetURL("/continued"), /*foreground=*/true);
  SelectSpace(kFirstSpaceId);
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       RestoresWithoutStartupInfoBar) {
  Profile* profile = browser()->GetProfile();
  ASSERT_TRUE(profile->restored_last_session());
  Browser* host = service_->SpaceHostBrowser(kFirstSpaceId);
  ASSERT_NE(host, nullptr);
  ASSERT_EQ(TabPaths(host), std::vector<std::string>{"/continued"});

  // --test-type skips startup infobars. Exercise the normal clean-launch
  // decision with an untouched startup preference and no previous impressions.
  PrefService* profile_prefs = profile->GetPrefs();
  ASSERT_TRUE(profile_prefs->FindPreference(prefs::kRestoreOnStartup)
                  ->IsDefaultValue());
  ASSERT_EQ(profile_prefs->GetInteger(prefs::kSessionRestoreInfoBarTimesShown),
            0);
  auto* controller =
      session_restore_infobar::SessionRestoreInfobarController::From(browser());
  ASSERT_NE(controller, nullptr);
  controller->MaybeShowInfoBar(*profile, /*is_post_crash_launch=*/false);

  auto* manager =
      session_restore_infobar::SessionRestoreInfoBarManager::GetInstance();
  auto* bars = infobars::ContentInfoBarManager::FromWebContents(
      host->tab_strip_model()->GetWebContentsAt(0));
  ASSERT_NE(bars, nullptr);
  const auto expect_no_notice = [&] {
    EXPECT_TRUE(manager->GetMessageText().empty()) << manager->GetMessageText();
    for (infobars::InfoBar* bar : bars->infobars()) {
      EXPECT_NE(bar->delegate()->GetIdentifier(),
                infobars::InfoBarDelegate::SESSION_RESTORE_INFOBAR_DELEGATE);
    }
  };
  expect_no_notice();
  EXPECT_EQ(profile_prefs->GetInteger(prefs::kSessionRestoreInfoBarTimesShown),
            0);

  // The new-tab default that selects the other message is unreachable in
  // Tangent. Request it directly, as a caller bypassing startup could do.
  manager->ShowInfoBar(
      *profile, session_restore_infobar::InfobarMessageType::kTurnOnSessionRestore);
  expect_no_notice();
  EXPECT_EQ(TabPaths(host), std::vector<std::string>{"/continued"});
}

// Two windows, each on its own space. The session must carry each window's
// SpaceId, beside its bounds, through quit.
IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_EveryWindowRestoresOnItsOwnSpace) {
  AddSpaceForTesting(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  AddSpaceForTesting(kSecondSpaceId, kSecondSpaceName, kSecondSpaceIcon);
  SelectSpace(kFirstSpaceId);

  Browser* second = BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  auto* second_view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(second));
  ASSERT_NE(second_view, nullptr);
  if (second_view->viewport_id().empty()) {
    second_view->InitializeWorkspaceViewportForTesting();
  }
  base::test::TestFuture<SelectionOutcome> selected;
  service_->SelectSpace(second_view->viewport_id(), kSecondSpaceId,
                        selected.GetCallback());
  ASSERT_EQ(selected.Get(), SelectionOutcome::kCommitted);

  EXPECT_EQ(ViewportSessionSpace(browser()), kFirstSpaceId);
  EXPECT_EQ(ViewportSessionSpace(second), kSecondSpaceId);
}

// Relaunch brings both windows back and each selects its own space; the startup
// reduction keeps both.
IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       EveryWindowRestoresOnItsOwnSpace) {
  // Startup replays the primary profile's session: Tangent's default startup
  // type is LAST. With DEFAULT nothing restores at startup, the lazy restore
  // sweeps the restored windows as stale, and a relaunch shows no window.
  Profile* profile = browser()->GetProfile();
  ASSERT_TRUE(profile->restored_last_session())
      << "startup did not restore the primary profile's session";

  // The restored windows are the ones carrying a session SpaceId.
  const auto restored_viewports = [&] {
    std::vector<std::pair<SessionID, TangentBrowserView*>> restored;
    for (const auto& viewport : VisibleViewports()) {
      if (service_->RestoredViewportSpace(viewport.first)) {
        restored.push_back(viewport);
      }
    }
    return restored;
  };
  const std::vector<std::pair<SessionID, TangentBrowserView*>> restored =
      restored_viewports();
  ASSERT_EQ(restored.size(), 2u)
      << "a window came back without its session SpaceId";
  std::set<std::string> restored_spaces;
  for (const auto& [session_id, view] : restored) {
    restored_spaces.insert(*service_->RestoredViewportSpace(session_id));
    if (view->viewport_id().empty()) {
      view->InitializeWorkspaceViewportForTesting();
    }
  }
  EXPECT_EQ(restored_spaces,
            (std::set<std::string>{kFirstSpaceId, kSecondSpaceId}));

  // Each window's posted startup selection commits its own space.
  ASSERT_TRUE(base::test::RunUntil([&] {
    const auto views = restored_viewports();
    return views.size() == 2u && std::ranges::all_of(views, [&](const auto& v) {
             return !v.second->viewport_id().empty() &&
                    service_->CommittedSpaceId(v.second->viewport_id()) ==
                        service_->RestoredViewportSpace(v.first).value_or("");
           });
  })) << "a restored window was culled or did not select its own space";
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(restored_viewports().size(), 2u);
  ExpectCleanInvariants();
}

}  // namespace
}  // namespace tangent
