// Copyright 2026 The Tangent Authors

// Restart proofs for each Tangent persistence channel in the foundation
// inventory. Every PRE_ test writes only through a production mutation
// gateway. Its paired test runs in a fresh process over the same user-data
// directory and compares the newly parsed authority with exact constants
// (plus a test-only sidecar for UUIDs minted by Chromium). A same-process
// write/read is not restart evidence.

#include <algorithm>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <vector>

#include "base/files/file_util.h"
#include "base/memory/raw_ptr.h"
#include "base/run_loop.h"
#include "base/strings/string_split.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/test/base/in_process_browser_test.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "tangent/browser/boosts/boost_registry.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/tabs/tangent_presenter_manager.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/test/tangent_invariants.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "ui/views/view_utils.h"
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
constexpr char kBoostOneOrigin[] = "https://restart-one.example";
constexpr char kBoostTwoOrigin[] = "https://restart-two.example";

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

std::string BoostOneCss() {
  return "body::before { content: \"quote\\\\slash\\n東京\"; }\n"
         "a[href^=\"/path/\"] { color: rebeccapurple; }";
}

std::string BoostOneJs() {
  return "globalThis.__tangent = \"line one\\nline two\\\\東京\";\n" +
         std::string(64 * 1024, 'x');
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

    profile_key_ = browser()->profile()->GetBaseName().AsUTF8Unsafe();
    service_ = TangentWorkspaceService::GetInstance();
    service_->EnsureCatalogInitialized(profile_key_);
    saved_ = TangentSavedTabBridge::GetForProfile(browser()->profile());
    ASSERT_NE(saved_, nullptr);
    ASSERT_TRUE(saved_->ready());
  }

  void AddSpace(const std::string& space_id,
                const std::string& name,
                const std::string& icon) {
    base::test::TestFuture<Status> result;
    service_->AddSpace(space_id, profile_key_, name, icon,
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
            space_id, browser()->profile());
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
                browser()->profile()->GetBaseName().AsUTF8Unsafe()),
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
    return browser()->profile()->GetPath().AppendASCII(basename);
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
      const std::string& tab_id,
      std::optional<size_t> position = std::nullopt) {
    return saved_->AddRow(base::Uuid::ParseLowercase(space_id), space_name, url,
                          title, position, base::Uuid::ParseLowercase(tab_id));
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
    const std::string initial = service_->InitialSpaceId(profile_key_);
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
    AddSpace(entry.id, "before restart", "phosphor:circle");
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
  EXPECT_EQ(service_->InitialSpaceId(profile_key_), kPathSpaceId);
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_BoostsRoundTripExactRows) {
  WaitForInitialProfileRestore();
  BoostRegistry* boosts = BoostRegistry::GetInstance();
  ASSERT_TRUE(boosts->boosts().empty());
  BoostMutationReceipt first = boosts->SetBoost(
      profile_key_, kBoostOneOrigin, BoostOneCss(), BoostOneJs(),
      /*enabled=*/false);
  ASSERT_EQ(first.status, BoostMutationStatus::kCommitted) << first.error;
  BoostMutationReceipt second =
      boosts->SetBoost(profile_key_, kBoostTwoOrigin, std::string(),
                       std::string(), /*enabled=*/true);
  ASSERT_EQ(second.status, BoostMutationStatus::kCommitted) << second.error;
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest, BoostsRoundTripExactRows) {
  WaitForInitialProfileRestore();
  const std::vector<Boost> boosts =
      BoostRegistry::GetInstance()->BoostsForProfile(profile_key_);
  ASSERT_EQ(boosts.size(), 2u);
  EXPECT_EQ(boosts[0].origin, kBoostOneOrigin);
  EXPECT_EQ(boosts[0].css, BoostOneCss());
  EXPECT_EQ(boosts[0].js, BoostOneJs());
  EXPECT_FALSE(boosts[0].enabled);
  EXPECT_EQ(boosts[1].origin, kBoostTwoOrigin);
  EXPECT_TRUE(boosts[1].css.empty());
  EXPECT_TRUE(boosts[1].js.empty());
  EXPECT_TRUE(boosts[1].enabled);
}

IN_PROC_BROWSER_TEST_F(TangentRestoreBrowserTest,
                       PRE_SavedRowsAndFavoritesRoundTripExact) {
  AddSpace(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  AddSpace(kSecondSpaceId, kSecondSpaceName, kSecondSpaceIcon);
  const base::Uuid first_space = base::Uuid::ParseLowercase(kFirstSpaceId);
  const base::Uuid second_space = base::Uuid::ParseLowercase(kSecondSpaceId);

  const std::optional<base::Uuid> outer = saved_->CreateFolder(
      first_space, kFirstSpaceName, u"Folder \"quoted\" \\\\ path 東京");
  const std::optional<base::Uuid> inner =
      saved_->CreateFolder(first_space, kFirstSpaceName, u"Nested/Folder");
  ASSERT_TRUE(outer);
  ASSERT_TRUE(inner);
  ASSERT_TRUE(saved_->SetFolderIcon(first_space, *outer, kFolderIcon));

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
  ASSERT_TRUE(saved_->ReorderFavorite(*favorite_d, 0));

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
  AddSpace(kFirstSpaceId, kFirstSpaceName, kFirstSpaceIcon);
  AddSpace(kSecondSpaceId, kSecondSpaceName, kSecondSpaceIcon);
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
          browser()->profile());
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
          browser()->profile());
  ASSERT_NE(favorites_host, nullptr);

  std::map<std::string, int> space_host_count;
  int favorites_host_count = 0;
  std::set<std::string> live_tab_ids;
  size_t live_tab_count = 0;
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    Browser* candidate =
        window ? window->GetBrowserForMigrationOnly() : nullptr;
    if (!candidate || candidate->profile() != browser()->profile()) {
      continue;
    }
    const InternalBrowserInfo* info =
        GetInternalBrowserInfo(candidate->session_id().id());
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

}  // namespace
}  // namespace tangent
