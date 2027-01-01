// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Downloads: the profile's DownloadManager is the authority, and the window's
// downloads controller only projects it and executes commands on it. These
// tests drive the controller the way GPUI does (downloads_* events) and read
// the answer from the DownloadItems themselves, or from the two pushes GPUI
// receives:
//   - pause, resume, cancel and retry act on the download;
//   - a command the download does not offer right now is refused;
//   - a running download cannot be removed out from under its Cancel;
//   - every in-flight download is pushed, each with its own controls;
//   - a closed Library receives progress without a full history push;
//   - a download held for approval shows its card on the tab in view, even
//     when it was held while no tab was;
//   - the Library reaches every match a page at a time.
//
// Downloads come from content::SlowDownloadHttpResponse, which sends a first
// chunk and then holds the response open, so a download stays in progress
// for as long as a test needs it.

#include <algorithm>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <variant>
#include <vector>

#include "base/files/file_util.h"
#include "base/json/json_writer.h"
#include "base/memory/raw_ptr.h"
#include "base/run_loop.h"
#include "base/task/single_thread_task_runner.h"
#include "base/task/thread_pool/thread_pool_instance.h"
#include "base/strings/stringprintf.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/threading/thread_restrictions.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "base/values.h"
#include "chrome/browser/download/download_core_service.h"
#include "chrome/browser/download/download_core_service_factory.h"
#include "chrome/browser/download/download_test_file_activity_observer.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "components/download/public/common/download_features.h"
#include "components/download/public/common/download_item.h"
#include "components/download/public/common/download_url_parameters.h"
#include "components/prefs/pref_service.h"
#include "components/safe_browsing/core/common/safe_browsing_prefs.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/test/slow_download_http_response.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "net/test/embedded_test_server/http_response.h"
#include "net/traffic_annotation/network_traffic_annotation_test_helper.h"
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_downloads_controller.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "ui/views/view_utils.h"
#include "url/gurl.h"

namespace tangent {
namespace {

using download::DownloadItem;

std::string CommandEvent(uint32_t id, std::string command) {
  base::DictValue event;
  event.Set("type", "downloads_command");
  event.Set("id", static_cast<int>(id));
  event.Set("command", std::move(command));
  std::string json;
  CHECK(base::JSONWriter::Write(event, &json));
  return json;
}

std::string TypedEvent(std::string type) {
  base::DictValue event;
  event.Set("type", std::move(type));
  std::string json;
  CHECK(base::JSONWriter::Write(event, &json));
  return json;
}

std::string QueryEvent(std::string query) {
  base::DictValue event;
  event.Set("type", "downloads_query");
  event.Set("query", std::move(query));
  std::string json;
  CHECK(base::JSONWriter::Write(event, &json));
  return json;
}

class TangentDownloadsTest : public TangentBrowserTestBase {
 public:
  TangentDownloadsTest() {
    features_.InitAndEnableFeature(
        download::features::kDeferredDownloadHistoryLoading);
  }

 protected:
  base::test::ScopedFeatureList features_;

  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        &content::SlowDownloadHttpResponse::HandleSlowDownloadRequest));
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        [](const net::test_server::HttpRequest& request)
            -> std::unique_ptr<net::test_server::HttpResponse> {
          if (request.relative_url != "/Installer.dmg") {
            return nullptr;
          }
          auto response = std::make_unique<net::test_server::BasicHttpResponse>();
          response->set_content_type("application/x-apple-diskimage");
          response->AddCustomHeader("Content-Disposition", "attachment");
          response->set_content("A test fixture, never opened.");
          return response;
        }));
    ASSERT_TRUE(embedded_test_server()->Start());

    view_ = views::AsViewClass<TangentBrowserView>(
        BrowserView::GetBrowserViewForBrowser(browser()));
    ASSERT_NE(view_, nullptr);
    view_->InitializeWorkspaceViewportForTesting();
    ASSERT_TRUE(view_->has_gpui_bridge());

    // The controller follows the profile of the space the window displays.
    TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
    const std::string profile_key = ProfileRuntimeKey(browser()->GetProfile());
    service->EnsureCatalogInitialized(profile_key);
    const std::string space_id =
        base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::test::TestFuture<workspace::Status> created;
    service->CreateDetachedSpace(space_id, profile_key, "Downloads",
                                 "phosphor:planet", created.GetCallback());
    ASSERT_EQ(created.Get(), workspace::Status::kOk);
    base::test::TestFuture<workspace::SelectionOutcome> selected;
    service->SelectSpace(view_->viewport_id(), space_id,
                         selected.GetCallback());
    ASSERT_EQ(selected.Get(), workspace::SelectionOutcome::kCommitted);
    ASSERT_EQ(view_->DisplayedProfile(), browser()->GetProfile());
  }

  void TearDownOnMainThread() override {
    SetActiveDownloadsPushCallbackForTesting({});
    SetDownloadsListPushCallbackForTesting({});
    for (DownloadItem* item : Downloads()) {
      if (item->GetState() == DownloadItem::IN_PROGRESS) {
        item->Cancel(/*user_cancel=*/false);
      }
    }
    view_ = nullptr;
    TangentBrowserTestBase::TearDownOnMainThread();
  }

  content::DownloadManager* manager() {
    return browser()->GetProfile()->GetDownloadManager();
  }

  std::vector<DownloadItem*> Downloads() {
    content::DownloadManager::DownloadVector items;
    manager()->GetAllDownloads(&items);
    return std::vector<DownloadItem*>(items.begin(), items.end());
  }

  // Starts one slow download and waits until it holds its first chunk, so
  // its target is chosen and Pause / Cancel are real transitions.
  DownloadItem* StartSlowDownload() {
    std::set<uint32_t> before_ids;
    for (DownloadItem* existing : Downloads()) {
      before_ids.insert(existing->GetId());
    }
    manager()->DownloadUrl(std::make_unique<download::DownloadUrlParameters>(
        embedded_test_server()->GetURL(
            content::SlowDownloadHttpResponse::kUnknownSizeUrl),
        TRAFFIC_ANNOTATION_FOR_TESTS));
    DownloadItem* started = nullptr;
    CHECK(base::test::RunUntil([&] {
      for (DownloadItem* item : Downloads()) {
        if (before_ids.contains(item->GetId())) {
          continue;
        }
        started = item;
        return started->GetState() == DownloadItem::IN_PROGRESS &&
               !started->GetTargetFilePath().empty() &&
               started->GetReceivedBytes() > 0;
      }
      return false;
    }));
    return started;
  }

  void Command(DownloadItem* item, std::string command) {
    view_->OnGpuiEvent(CommandEvent(item->GetId(), std::move(command)));
  }

  content::WebContents* DisplayedPage() {
    return TangentWorkspaceService::GetInstance()->DisplayedContents(
        view_->viewport_id());
  }

  content::WebContents* OpenPage(const std::string& url) {
    base::DictValue event;
    event.Set("type", "navigate");
    event.Set("target", "new_tab");
    event.Set("input", url);
    std::string json;
    CHECK(base::JSONWriter::Write(event, &json));
    view_->OnGpuiEvent(json);
    CHECK(base::test::RunUntil([&] { return DisplayedPage() != nullptr; }));
    CHECK(content::WaitForLoadStop(DisplayedPage()));
    return DisplayedPage();
  }

  // The file type alone decides, so a disk image from a site never visited
  // before is held.
  void HoldDiskImages() {
    browser()->GetProfile()->GetPrefs()->SetBoolean(
        prefs::kSafeBrowsingEnabled, false);
  }

  bool WaitForHeldDownload() {
    return base::test::RunUntil([&] {
      return Downloads().size() == 1u && Downloads().front()->IsDangerous();
    });
  }

  // Answers the one card on `page` with its `index`th button.
  void AnswerCard(content::WebContents* page, size_t index) {
    ASSERT_TRUE(base::test::RunUntil([&] {
      return surfaces::TangentTabSurfaces::SurfacesOf(page).size() == 1u;
    })) << "the held download has no card on the page in view";
    const surfaces::Surface card =
        surfaces::TangentTabSurfaces::SurfacesOf(page)[0];
    const auto* facts =
        std::get_if<surfaces::DownloadWarningFacts>(&card.facts);
    ASSERT_NE(facts, nullptr);
    EXPECT_EQ(facts->file_name, "Installer.dmg");
    ASSERT_GT(facts->actions.size(), index);
    EXPECT_TRUE(surfaces::TangentTabSurfaces::Dispatch(
        page, card.id,
        surfaces::SurfaceAnswer(surfaces::SurfaceAction::kChoose,
                                {facts->actions[index].key})));
  }

  raw_ptr<TangentBrowserView> view_ = nullptr;
};

// A link that opens a tab only to download closes that tab at once. While the
// window goes back to the page it shows no tab, and the card used to look for
// one only then: the row said "Waiting for approval" with nothing to approve.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       ALinkThatOpensATabToDownloadAsksOnItsPage) {
  HoldDiskImages();
  content::WebContents* page = OpenPage("about:blank");
  ASSERT_TRUE(content::NavigateToURL(
      page, embedded_test_server()->GetURL("/title1.html")));
  ASSERT_TRUE(content::ExecJs(page, R"JS(
    const link = document.createElement('a');
    link.href = '/Installer.dmg';
    link.target = '_blank';
    link.rel = 'noopener noreferrer';
    document.body.append(link);
    link.click();
  )JS"));
  ASSERT_TRUE(WaitForHeldDownload());
  ASSERT_TRUE(base::test::RunUntil([&] { return DisplayedPage() == page; }));
  AnswerCard(page, 1);
  EXPECT_TRUE(base::test::RunUntil([&] {
    return Downloads().front()->GetState() == DownloadItem::COMPLETE;
  }));
  EXPECT_TRUE(surfaces::TangentTabSurfaces::SurfacesOf(page).empty());
}

// The same two facts forced apart: the download is held while the window
// shows no tab at all. It stays held, undecided, and asks on the first tab
// the window shows, once.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       ADownloadHeldWithNoTabAsksOnTheNextOne) {
  HoldDiskImages();
  ASSERT_EQ(DisplayedPage(), nullptr);
  manager()->DownloadUrl(std::make_unique<download::DownloadUrlParameters>(
      embedded_test_server()->GetURL("/Installer.dmg"),
      TRAFFIC_ANNOTATION_FOR_TESTS));
  ASSERT_TRUE(WaitForHeldDownload());
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(Downloads().front()->GetState(), DownloadItem::IN_PROGRESS);

  content::WebContents* first = OpenPage("about:blank");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return surfaces::TangentTabSurfaces::SurfacesOf(first).size() == 1u;
  }));
  // Another tab takes neither the card nor a second one.
  view_->OnGpuiEvent(
      R"({"type":"navigate","target":"new_tab","input":"about:blank"})");
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return DisplayedPage() && DisplayedPage() != first; }));
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(
      surfaces::TangentTabSurfaces::SurfacesOf(DisplayedPage()).empty());
  AnswerCard(first, 0);
  EXPECT_TRUE(base::test::RunUntil([&] { return Downloads().empty(); }));
}

// The row answers where there is no card at all, through the same warning. A
// command the live download does not take is refused, and a second answer to a
// settled question does nothing.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest, AHeldRowAnswersWithNoTab) {
  HoldDiskImages();
  std::vector<GpuiDownloadRowInfo> rows;
  SetActiveDownloadsPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::vector<GpuiDownloadRowInfo>& list) { rows = list; }));
  for (const bool keep : {true, false}) {
    ASSERT_EQ(DisplayedPage(), nullptr);
    manager()->DownloadUrl(std::make_unique<download::DownloadUrlParameters>(
        embedded_test_server()->GetURL("/Installer.dmg"),
        TRAFFIC_ANNOTATION_FOR_TESTS));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return rows.size() == 1u && rows[0].state == GpuiDownloadState::kHeld &&
             rows[0].actions ==
                 (kGpuiDownloadActionKeep | kGpuiDownloadActionDiscard);
    }));
    EXPECT_FALSE(rows[0].reason.empty());
    const uint32_t id = rows[0].id;
    DownloadItem* item = manager()->GetDownload(id);
    ASSERT_NE(item, nullptr);
    Command(item, "cancel");
    view_->OnGpuiEvent(
        base::StringPrintf(R"({"type":"downloads_remove","id":%u})", id));
    EXPECT_EQ(item->GetState(), DownloadItem::IN_PROGRESS);
    EXPECT_TRUE(item->IsDangerous());
    view_->OnGpuiEvent(CommandEvent(id, keep ? "keep" : "discard"));
    ASSERT_TRUE(base::test::RunUntil([&] { return rows.empty(); }));
    if (keep) {
      ASSERT_TRUE(base::test::RunUntil(
          [&] { return item->GetState() == DownloadItem::COMPLETE; }));
      view_->OnGpuiEvent(CommandEvent(id, "discard"));
      EXPECT_EQ(manager()->GetDownload(id), item);
      EXPECT_EQ(item->GetState(), DownloadItem::COMPLETE);
      item->Remove();
    } else {
      EXPECT_EQ(manager()->GetDownload(id), nullptr);
    }
  }
}

// Answering in the row takes the card off the page.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest, AHeldRowsAnswerEndsTheCard) {
  HoldDiskImages();
  content::WebContents* page = OpenPage("about:blank");
  manager()->DownloadUrl(std::make_unique<download::DownloadUrlParameters>(
      embedded_test_server()->GetURL("/Installer.dmg"),
      TRAFFIC_ANNOTATION_FOR_TESTS));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return surfaces::TangentTabSurfaces::SurfacesOf(page).size() == 1u;
  }));
  Command(Downloads().front(), "keep");
  EXPECT_TRUE(surfaces::TangentTabSurfaces::SurfacesOf(page).empty());
  EXPECT_TRUE(base::test::RunUntil([&] {
    return Downloads().front()->GetState() == DownloadItem::COMPLETE;
  }));
}

// The accessor can be null until the first transfer. Opening an empty
// Library must already have requested and finished the history replay.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest, HistoryLoadsBeforeFirstTransfer) {
  view_->OnGpuiEvent(TypedEvent("downloads_opened"));
  auto* core = DownloadCoreServiceFactory::GetForBrowserContext(
      view_->DisplayedProfile());
  ASSERT_NE(core->GetDownloadHistory(), nullptr);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return manager()->IsManagerInitialized(); }));
  EXPECT_TRUE(Downloads().empty());
}

IN_PROC_BROWSER_TEST_F(TangentDownloadsTest, FileMenuRechecksBindingAndHidesOnlyHistory) {
  DownloadTestFileActivityObserver chooser(view_->DisplayedProfile());
  chooser.EnableFileChooser(true);
  manager()->DownloadUrl(std::make_unique<download::DownloadUrlParameters>(
      embedded_test_server()->GetURL("/pdf/test.pdf"),
      TRAFFIC_ANNOTATION_FOR_TESTS));
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto items = Downloads();
    return items.size() == 1 && items.front()->GetState() == DownloadItem::COMPLETE;
  }));
  using Menu = TangentDownloadsController::FileMenu;
  using Action = TangentDownloadsController::FileAction;
  const uint32_t id = Downloads().front()->GetId();
  const auto path = Downloads().front()->GetTargetFilePath();
  auto* controller = view_->downloads_controller_for_testing();
  base::test::TestFuture<Menu> first;
  controller->PrepareFileMenu(id, first.GetCallback());
  Menu stale = first.Take();
  EXPECT_EQ(stale.copy_label, u"Copy PDF");
  EXPECT_FALSE(stale.open_label.empty());
  controller->RebindProfile(nullptr);
  controller->RebindProfile(view_->DisplayedProfile());
  std::move(stale.execute).Run(Action::kHide);
  ASSERT_TRUE(manager()->GetDownload(id));

  base::test::TestFuture<Menu> second;
  controller->PrepareFileMenu(id, second.GetCallback());
  std::move(second.Take().execute).Run(Action::kHide);
  EXPECT_FALSE(manager()->GetDownload(id));
  base::ScopedAllowBlockingForTesting allow;
  EXPECT_TRUE(base::PathExists(path));
}

IN_PROC_BROWSER_TEST_F(TangentDownloadsTest, DiskImageHasFileActionsAfterApproval) {
  DownloadTestFileActivityObserver chooser(view_->DisplayedProfile());
  chooser.EnableFileChooser(true);
  manager()->DownloadUrl(std::make_unique<download::DownloadUrlParameters>(
      embedded_test_server()->GetURL("/Installer.dmg"),
      TRAFFIC_ANNOTATION_FOR_TESTS));
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto items = Downloads();
    return items.size() == 1 && (items.front()->IsDangerous() ||
                                 items.front()->GetState() == DownloadItem::COMPLETE);
  }));
  auto* item = Downloads().front();
  if (item->IsDangerous()) {
    item->ValidateDangerousDownload();
  }
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return item->GetState() == DownloadItem::COMPLETE; }));
  const uint32_t id = item->GetId();
  const auto path = item->GetTargetFilePath();
  auto* controller = view_->downloads_controller_for_testing();
  using Menu = TangentDownloadsController::FileMenu;
  base::test::TestFuture<Menu> first;
  controller->PrepareFileMenu(id, first.GetCallback());
  auto menu = first.Take();
  EXPECT_TRUE(menu.file_available);
  EXPECT_EQ(menu.copy_label, u"Copy DMG");
  EXPECT_FALSE(menu.open_label.empty());

  // A missing file still has its own menu. Neither a path nor a successful
  // application lookup can stand in for the identity of the original file.
  {
    base::ScopedAllowBlockingForTesting allow;
    ASSERT_TRUE(base::Move(path, path.AddExtension("moved")));
    ASSERT_TRUE(base::WriteFile(path, "replacement"));
  }
  std::move(menu.execute).Run(TangentDownloadsController::FileAction::kTrash);
  base::ThreadPoolInstance::Get()->FlushForTesting();
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(manager()->GetDownload(id));
  {
    base::ScopedAllowBlockingForTesting allow;
    ASSERT_TRUE(base::PathExists(path));
    ASSERT_TRUE(base::DeleteFile(path));
  }
  base::test::TestFuture<Menu> second;
  controller->PrepareFileMenu(id, second.GetCallback());
  auto missing = second.Take();
  EXPECT_FALSE(missing.file_available);
  std::move(missing.execute).Run(TangentDownloadsController::FileAction::kHide);
  EXPECT_FALSE(manager()->GetDownload(id));
}

// Exercise the viewer button itself. A successful file-picker write alone
// would never create the DownloadItem that a Library row must name.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest, PRE_OriginalPdfReachesOpenLibrary) {
  DownloadTestFileActivityObserver chooser(view_->DisplayedProfile());
  chooser.EnableFileChooser(true);
  view_->OnGpuiEvent(
      R"({"type":"navigate","target":"new_tab","input":"about:blank"})");
  auto* service = TangentWorkspaceService::GetInstance();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return service->DisplayedContents(view_->viewport_id()) != nullptr; }));
  auto* page = service->DisplayedContents(view_->viewport_id());
  const GURL url = embedded_test_server()->GetURL("/pdf/test.pdf");
  ASSERT_TRUE(content::NavigateToURL(page, url));
  content::RenderFrameHost* viewer = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    viewer = content::ChildFrameAt(page->GetPrimaryMainFrame(), 0);
    return viewer && viewer->GetLastCommittedURL().SchemeIs("chrome-extension");
  }));
  std::vector<GpuiDownloadRowInfo> rows;
  SetDownloadsListPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::vector<GpuiDownloadRowInfo>& list, size_t) { rows = list; }));
  view_->OnGpuiEvent(TypedEvent("downloads_opened"));
  EXPECT_TRUE(rows.empty());
  ASSERT_TRUE(content::ExecJs(viewer, R"JS(
    (async () => {
      await customElements.whenDefined('pdf-viewer');
      const viewer = document.getElementById('viewer');
      // viewer.loaded only tracks subsequent loads. The first plugin can
      // still be unattached after the extension page commits.
      while (!viewer.getLoadSucceededForTesting()) {
        await new Promise(resolve => setTimeout(resolve, 20));
      }
      const toolbar = viewer.shadowRoot.getElementById('toolbar');
      const downloads = toolbar.shadowRoot.getElementById('downloads');
      downloads.shadowRoot.getElementById('save').click();
    })()
  )JS"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return rows.size() == 1 && rows.front().state == GpuiDownloadState::kComplete;
  }));
  EXPECT_TRUE(chooser.TestAndResetDidShowFileChooser());
  ASSERT_EQ(Downloads().size(), 1u);
  EXPECT_EQ(rows.front().id, Downloads().front()->GetId());
  EXPECT_EQ(rows.front().filename, "test.pdf");
  EXPECT_EQ(Downloads().front()->GetURL(), url);
  EXPECT_GT(rows.front().received_bytes, 0);
}

// Restart with the same profile, without starting another transfer.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest, OriginalPdfReachesOpenLibrary) {
  std::vector<GpuiDownloadRowInfo> rows;
  SetDownloadsListPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::vector<GpuiDownloadRowInfo>& list, size_t) { rows = list; }));
  view_->OnGpuiEvent(TypedEvent("downloads_opened"));
  ASSERT_TRUE(base::test::RunUntil([&] { return rows.size() == 1; }));
  EXPECT_EQ(rows.front().filename, "test.pdf");
  EXPECT_EQ(rows.front().state, GpuiDownloadState::kComplete);
  EXPECT_GT(rows.front().received_bytes, 0);
}

// GPUI can pause, resume and cancel a download.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       PauseResumeAndCancelActOnTheDownload) {
  DownloadItem* item = StartSlowDownload();

  Command(item, "pause");
  EXPECT_TRUE(item->IsPaused());
  EXPECT_EQ(item->GetState(), DownloadItem::IN_PROGRESS);

  Command(item, "resume");
  EXPECT_FALSE(item->IsPaused());
  EXPECT_EQ(item->GetState(), DownloadItem::IN_PROGRESS);

  Command(item, "cancel");
  EXPECT_EQ(item->GetState(), DownloadItem::CANCELLED);
}

// Retry downloads the same URL again; the cancelled download stays listed.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       RetryDownloadsACancelledDownloadAgain) {
  DownloadItem* item = StartSlowDownload();
  const GURL url = item->GetURL();
  Command(item, "cancel");
  ASSERT_EQ(item->GetState(), DownloadItem::CANCELLED);

  Command(item, "retry");
  ASSERT_TRUE(base::test::RunUntil([&] { return Downloads().size() == 2u; }));
  DownloadItem* again = Downloads()[0] == item ? Downloads()[1] : Downloads()[0];
  EXPECT_EQ(again->GetURL(), url);
  EXPECT_NE(again->GetState(), DownloadItem::CANCELLED);
  EXPECT_EQ(item->GetState(), DownloadItem::CANCELLED);
}

// The gateway re-checks the live download: a control drawn from a stale row
// (or a forged event) does nothing.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       ACommandTheDownloadDoesNotOfferIsRefused) {
  DownloadItem* item = StartSlowDownload();

  // Running: no resume, no retry.
  Command(item, "resume");
  Command(item, "retry");
  EXPECT_FALSE(item->IsPaused());
  EXPECT_EQ(item->GetState(), DownloadItem::IN_PROGRESS);

  // Paused: no second pause.
  Command(item, "pause");
  ASSERT_TRUE(item->IsPaused());
  Command(item, "pause");
  EXPECT_TRUE(item->IsPaused());

  // Cancelled: nothing but retry.
  Command(item, "cancel");
  ASSERT_EQ(item->GetState(), DownloadItem::CANCELLED);
  Command(item, "pause");
  Command(item, "resume");
  Command(item, "cancel");
  EXPECT_EQ(item->GetState(), DownloadItem::CANCELLED);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(Downloads().size(), 1u);

  // An unknown command or an unknown download is malformed, not a crash.
  Command(item, "delete");
  view_->OnGpuiEvent(CommandEvent(item->GetId() + 1000, "cancel"));
  EXPECT_EQ(Downloads().size(), 1u);
}

// Every in-flight download is pushed, newest first, each carrying the controls
// the host accepts for it.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       EveryInFlightDownloadIsPushedWithItsControls) {
  std::vector<GpuiDownloadRowInfo> pushed;
  SetActiveDownloadsPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::vector<GpuiDownloadRowInfo>& rows) { pushed = rows; }));
  view_->OnGpuiEvent(TypedEvent("downloads_opened"));
  auto row_of = [&](DownloadItem* item) -> std::optional<GpuiDownloadRowInfo> {
    auto it = std::find_if(pushed.begin(), pushed.end(),
                           [&](const GpuiDownloadRowInfo& row) {
                             return row.id == item->GetId();
                           });
    return it == pushed.end() ? std::nullopt
                              : std::optional<GpuiDownloadRowInfo>(*it);
  };

  DownloadItem* first = StartSlowDownload();
  DownloadItem* second = StartSlowDownload();
  ASSERT_TRUE(base::test::RunUntil([&] { return pushed.size() == 2u; }));
  for (DownloadItem* item : {first, second}) {
    const std::optional<GpuiDownloadRowInfo> row = row_of(item);
    ASSERT_TRUE(row);
    EXPECT_EQ(row->state, GpuiDownloadState::kInProgress);
    EXPECT_EQ(row->actions,
              kGpuiDownloadActionPause | kGpuiDownloadActionCancel);
    EXPECT_GT(row->received_bytes, 0);
  }

  Command(first, "pause");
  ASSERT_TRUE(base::test::RunUntil([&] {
    const std::optional<GpuiDownloadRowInfo> row = row_of(first);
    return row && row->state == GpuiDownloadState::kPaused;
  }));
  EXPECT_EQ(row_of(first)->actions,
            kGpuiDownloadActionResume | kGpuiDownloadActionCancel);
  EXPECT_EQ(row_of(second)->state, GpuiDownloadState::kInProgress);

  // A cancelled download leaves the in-flight set (it stays in the Library,
  // where it offers Retry).
  Command(first, "cancel");
  ASSERT_TRUE(base::test::RunUntil([&] { return pushed.size() == 1u; }));
  EXPECT_FALSE(row_of(first));
  EXPECT_TRUE(row_of(second));
  Command(second, "cancel");
  ASSERT_TRUE(base::test::RunUntil([&] { return pushed.empty(); }));
}

// Remove on a running download would cancel it. The row hides the control and
// the gateway refuses a stale or forged event by the same rule.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       ARunningDownloadCannotBeRemoved) {
  DownloadItem* item = StartSlowDownload();
  const uint32_t id = item->GetId();

  base::DictValue remove;
  remove.Set("type", "downloads_remove");
  remove.Set("id", static_cast<int>(id));
  std::string json;
  ASSERT_TRUE(base::JSONWriter::Write(remove, &json));

  view_->OnGpuiEvent(json);
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(manager()->GetDownload(id), item);
  EXPECT_EQ(item->GetState(), DownloadItem::IN_PROGRESS);

  // Once cancelled it offers Retry, not Cancel, and may leave the list.
  Command(item, "cancel");
  ASSERT_EQ(item->GetState(), DownloadItem::CANCELLED);
  item = nullptr;
  view_->OnGpuiEvent(json);
  EXPECT_EQ(manager()->GetDownload(id), nullptr);
}

// The footer and hover panel stay live independently of Library history.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       ClosedLibraryKeepsTransfersLiveWithoutPagingHistory) {
  int list_pushes = 0;
  std::vector<GpuiDownloadRowInfo> active;
  SetActiveDownloadsPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::vector<GpuiDownloadRowInfo>& rows) {
        active = rows;
      }));
  SetDownloadsListPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::vector<GpuiDownloadRowInfo>&, size_t) { ++list_pushes; }));

  DownloadItem* item = StartSlowDownload();
  Command(item, "pause");
  ASSERT_TRUE(item->IsPaused());
  // Longer than the Library's 400ms debounce, so a stray push would land.
  base::RunLoop run_loop;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, run_loop.QuitClosure(), base::Milliseconds(600));
  run_loop.Run();
  ASSERT_EQ(active.size(), 1u);
  EXPECT_EQ(active[0].id, item->GetId());
  EXPECT_EQ(active[0].state, GpuiDownloadState::kPaused);
  EXPECT_EQ(list_pushes, 0);

  view_->OnGpuiEvent(TypedEvent("downloads_opened"));
  EXPECT_EQ(list_pushes, 1);
  ASSERT_EQ(active.size(), 1u);
  EXPECT_EQ(active[0].id, item->GetId());
  EXPECT_EQ(active[0].state, GpuiDownloadState::kPaused);

  view_->OnGpuiEvent(TypedEvent("downloads_closed"));
  Command(item, "resume");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return active.size() == 1u && active[0].id == item->GetId() &&
           active[0].state == GpuiDownloadState::kInProgress;
  }));
  Command(item, "cancel");
  ASSERT_TRUE(base::test::RunUntil([&] { return active.empty(); }));
  EXPECT_EQ(list_pushes, 1);
}

// The Library says how many match, and pages to them.
IN_PROC_BROWSER_TEST_F(TangentDownloadsTest,
                       TheLibraryReachesEveryMatchPageByPage) {
  std::vector<GpuiDownloadRowInfo> rows;
  size_t total = 0;
  SetDownloadsListPushCallbackForTesting(base::BindLambdaForTesting(
      [&](const std::vector<GpuiDownloadRowInfo>& pushed_rows,
          size_t pushed_total) {
        rows = pushed_rows;
        total = pushed_total;
      }));
  view_->downloads_controller_for_testing()->SetPageSizeForTesting(2);
  for (int i = 0; i < 3; ++i) {
    StartSlowDownload();
  }

  view_->OnGpuiEvent(TypedEvent("downloads_opened"));
  EXPECT_EQ(rows.size(), 2u);
  EXPECT_EQ(total, 3u);

  view_->OnGpuiEvent(TypedEvent("downloads_show_more"));
  EXPECT_EQ(rows.size(), 3u);
  EXPECT_EQ(total, 3u);

  // A new search starts over at one page, and counts only its matches.
  view_->OnGpuiEvent(QueryEvent("no-such-download"));
  EXPECT_TRUE(rows.empty());
  EXPECT_EQ(total, 0u);
  view_->OnGpuiEvent(QueryEvent(""));
  EXPECT_EQ(rows.size(), 2u);
  EXPECT_EQ(total, 3u);

  // Closing the Library drops its search and its pages: reopening starts
  // over on the first page of every download.
  view_->OnGpuiEvent(TypedEvent("downloads_show_more"));
  view_->OnGpuiEvent(QueryEvent("no-such-download"));
  ASSERT_TRUE(rows.empty());
  view_->OnGpuiEvent(TypedEvent("downloads_closed"));
  view_->OnGpuiEvent(TypedEvent("downloads_opened"));
  EXPECT_EQ(rows.size(), 2u);
  EXPECT_EQ(total, 3u);
}

}  // namespace
}  // namespace tangent
