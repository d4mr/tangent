// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Archiving unused tabs (docs/tab-model.md), over the real strips, session
// file, Local State and History. The archiver's clock is the test's: nothing
// here waits for hours to pass.

#include "tangent/browser/archive/tab_archiver.h"

#import <AppKit/AppKit.h>

#include <algorithm>
#include <iterator>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <vector>

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/sys_string_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/simple_test_clock.h"
#include "base/test/test_future.h"
#include "base/threading/thread_restrictions.h"
#include "base/timer/timer.h"
#include "chrome/app/chrome_command_ids.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/browsing_data/chrome_browsing_data_remover_constants.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/media/webrtc/media_capture_devices_dispatcher.h"
#include "chrome/browser/media/webrtc/media_stream_capture_indicator.h"
#include "chrome/browser/sessions/session_service.h"
#include "chrome/browser/sessions/session_service_factory.h"
#include "chrome/browser/sessions/tab_restore_service_factory.h"
#include "chrome/browser/tab_contents/form_interaction_tab_helper.h"
#include "chrome/browser/ui/browser_commands.h"
#include "components/history/core/browser/history_service.h"
#include "components/prefs/pref_service.h"
#include "components/sessions/content/session_tab_helper.h"
#include "components/sessions/core/tab_restore_service.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/browsing_data_remover.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/download_request_utils.h"
#include "content/public/browser/media_stream_request.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/common/content_switches.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/test/browsing_data_remover_test_util.h"
#include "content/public/test/slow_download_http_response.h"
#include "media/base/media_switches.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "net/traffic_annotation/network_traffic_annotation_test_helper.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/surfaces/tangent_tab_capture.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_context_menus.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent_gpui.h"
#include "third_party/blink/public/common/mediastream/media_stream_request.h"
#include "ui/base/ime/input_method.h"
#include "ui/base/ime/text_input_client.h"
#include "ui/views/widget/widget.h"

namespace tangent::presentation_test {
namespace {

using control_test::Find;
using control_test::Frames;

constexpr char kSpace[] = "a1000000-0000-4000-8000-000000000001";
constexpr char kOtherSpace[] = "a2000000-0000-4000-8000-000000000002";
constexpr base::TimeDelta kMoment = base::Milliseconds(1);
constexpr NSString* kHistoryPage = @"Tangent History";

class TangentTabArchiveTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpCommandLine(base::CommandLine* line) override {
    TangentWorkspacePresentationTest::SetUpCommandLine(line);
    line->AppendSwitch(::switches::kMuteAudio);
  }

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        &content::SlowDownloadHttpResponse::HandleSlowDownloadRequest));
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        [](const net::test_server::HttpRequest& request)
            -> std::unique_ptr<net::test_server::HttpResponse> {
          // The other two are AttachPeek's.
          if (!request.relative_url.starts_with("/tab/") &&
              request.relative_url != "/anchor" &&
              request.relative_url != "/peek") {
            return nullptr;
          }
          auto response =
              std::make_unique<net::test_server::BasicHttpResponse>();
          response->set_content_type("text/html");
          response->set_content(base::StrCat(
              {"<title>Page ", request.relative_url.substr(5),
               "</title><input id=field><p>", request.relative_url}));
          return response;
        }));
    host_resolver()->AddRule("*", "127.0.0.1");
    ASSERT_TRUE(embedded_test_server()->Start());
    archiver().SetClockForTesting(&clock_);
    clock_.SetNow(base::Time::Now());
    ASSERT_TRUE(archive());
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return archive()->state() == TabArchive::State::kReady; }));
  }

  void TearDownOnMainThread() override {
    archiver().SetClockForTesting(nullptr);
    host_ = nullptr;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  // A space with one tab on screen. Whatever else opens is behind it.
  void ShowSpace() {
    host_ = AddBoundSpace(kSpace);
    ASSERT_TRUE(host_);
    SelectSpace(kSpace);
    front_ = Open("front");
    SelectTab(front_);
  }

  static TabArchiver& archiver() { return *TabArchiver::GetInstance(); }
  TabArchive* archive() {
    return TabArchive::GetForProfile(browser()->GetProfile());
  }
  const TabArchive::Entries& entries() { return archive()->entries(); }
  static PrefService& local_state() {
    return *g_browser_process->local_state();
  }

  GURL Url(const std::string& name) {
    return embedded_test_server()->GetURL("/tab/" + name);
  }

  // A tab opened in the background, loaded.
  std::string Open(const std::string& name, Browser* host = nullptr) {
    host = host ? host : host_.get();
    const std::string id = AddTab(host, false, Url(name));
    content::WebContents* const page = TangentTabId::FindInModel(
        host->tab_strip_model(), base::Uuid::ParseLowercase(id));
    EXPECT_TRUE(page && content::WaitForLoadStop(page));
    return id;
  }

  content::WebContents* Page(const std::string& id) {
    const auto tab = service_->Resolve(TabTarget(id));
    return tab ? tab.contents.get() : nullptr;
  }
  bool IsOpen(const std::string& id) { return Page(id) != nullptr; }
  base::Time LastUsed(const std::string& id) {
    return Page(id)->GetLastActiveTime();
  }

  bool IsArchived(const std::string& id) {
    return std::ranges::any_of(entries(), [&](const ArchivedTab& tab) {
      return std::ranges::any_of(tab.pages, [&](const ArchivedPage& page) {
        return page.tab_id.AsLowercaseString() == id;
      });
    });
  }

  // One timed check, through to the last closed tab.
  void Check() {
    archiver().CheckForTesting();
    Settle();
  }
  void Settle() {
    ASSERT_TRUE(
        base::test::RunUntil([] { return archiver().IsIdleForTesting(); }));
    base::test::TestFuture<void> written;
    archive()->FlushForTesting(written.GetCallback());
    ASSERT_TRUE(written.Wait());
    base::RunLoop().RunUntilIdle();
  }

  bool InRecentlyClosed(const std::string& name) {
    auto* const closed =
        TabRestoreServiceFactory::GetForProfile(browser()->GetProfile());
    return std::ranges::any_of(closed->entries(), [&](const auto& entry) {
      if (entry->type != sessions::tab_restore::Type::TAB) {
        return false;
      }
      const auto& tab = static_cast<const sessions::tab_restore::Tab&>(*entry);
      return !tab.navigations.empty() &&
             tab.navigations.back().virtual_url() == Url(name);
    });
  }

  // Chooses `label` in the tab's right-click menu. The menu is real; only
  // AppKit's tracking at the person's pointer is left out.
  void ChooseInTabMenu(const std::string& id, const std::u16string& label) {
    TangentContextMenus menus(*view_);
    bool chosen = false;
    menus.SetMenuTrackingForTesting(base::BindLambdaForTesting([&] {
      ui::SimpleMenuModel* const menu = menus.menu_for_testing();
      for (size_t i = 0; i < menu->GetItemCount(); ++i) {
        if (menu->GetTypeAt(i) == ui::MenuModel::TYPE_COMMAND &&
            menu->GetLabelAt(i) == label) {
          ASSERT_TRUE(menu->IsEnabledAt(i));
          chosen = true;
          menu->ActivatedAt(i);
          return;
        }
      }
    }));
    menus.ShowTabContextMenu(TabTarget(id));
    EXPECT_TRUE(chosen) << label;
  }

  NSWindow* Window(TangentBrowserView* view = nullptr) {
    return (view ? view : view_.get())
        ->GetWidget()
        ->GetNativeWindow()
        .GetNativeNSWindow();
  }
  // Plain words, which have no accessibility label of their own.
  static bool Says(id node, NSString* words, int depth = 0) {
    if (depth > 64 ||
        ![node respondsToSelector:@selector(accessibilityChildren)]) {
      return false;
    }
    if ([node respondsToSelector:@selector(accessibilityValue)] &&
        [[node accessibilityValue] isEqual:words]) {
      return true;
    }
    for (id child in [node accessibilityChildren]) {
      if (Says(child, words, depth + 1)) {
        return true;
      }
    }
    return false;
  }
  // Accessibility names come from Secant's own tree, so what is found is drawn.
  bool Shows(NSString* label, TangentBrowserView* view = nullptr) {
    NSWindow* const window = Window(view);
    return base::test::RunUntil(
        [&] { return Find(window, label) != nil || Says(window, label); });
  }
  // Whether the control is inside the part of the page one can see.
  bool InSight(NSString* label) {
    const id control = Find(Window(), label);
    return control && NSContainsRect(NSInsetRect(Window().frame, 0, 20),
                                     [control accessibilityFrame]);
  }
  bool Loses(NSString* label, TangentBrowserView* view = nullptr) {
    NSWindow* const window = Window(view);
    return base::test::RunUntil([&] { return Find(window, label) == nil; });
  }
  // Gone from History; a tab that came back is in the sidebar by that name.
  bool Unlists(NSString* label, TangentBrowserView* view) {
    NSWindow* const window = Window(view);
    return base::test::RunUntil([&] {
      const id history = Find(window, kHistoryPage);
      return history && !Find(history, label);
    });
  }
  // In History itself; an open tab is in the sidebar by the same name.
  static id Row(NSWindow* window, NSString* label) {
    const id history = Find(window, kHistoryPage);
    return history ? Find(history, label) : nil;
  }
  bool Lists(NSString* label, TangentBrowserView* view = nullptr) {
    NSWindow* const window = Window(view);
    return base::test::RunUntil([&] { return Row(window, label) != nil; });
  }
  // The wheel over the middle of History; down the list is negative.
  void WheelHistory(int points) {
    NSWindow* const window = Window();
    const NSRect content = window.contentView.bounds;
    const CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    for (int left = std::abs(points); left > 0; left -= 400) {
      CGEventRef wheel = CGEventCreateScrollWheelEvent(
          nullptr, kCGScrollEventUnitPixel, 1,
          (points < 0 ? -1 : 1) * std::min(left, 400));
      // An event without a window has its place in the window's own terms.
      CGEventSetLocation(wheel, CGPointMake(NSMidX(content),
                                            top - NSMidY(content)));
      [(NSView*)gpui_bridge_internal::HostViewFor(view_->gpui_handle())
          scrollWheel:[NSEvent eventWithCGEvent:wheel]];
      CFRelease(wheel);
      Frames(20);
    }
    Frames(500);
  }
  void BringForward() {
    Window().level = NSFloatingWindowLevel;
    [Window() orderFront:nil];
    Find(Window(), @"Address");
    Frames(500);
  }
  // Another window on another space, which has a History tab of its own. The
  // first window doesn't cover all of it: macOS has a covered window draw
  // nothing.
  TangentBrowserView* ShowSecondWindow() {
    if (!AddBoundSpace(kOtherSpace)) {
      return nullptr;
    }
    TangentBrowserView* const second = AddViewport();
    base::test::TestFuture<SelectionOutcome> selected;
    service_->SelectSpace(second->viewport_id(), kOtherSpace,
                          selected.GetCallback());
    if (selected.Get() != SelectionOutcome::kCommitted) {
      return nullptr;
    }
    const NSRect frame = Window().frame;
    [Window(second) setFrame:NSOffsetRect(frame, 80, -80) display:YES];
    BringForward();
    return second;
  }
  void Run(int command, TangentBrowserView* view = nullptr) {
    WindowRunCommandGpuiMac((view ? view : view_.get())->gpui_handle(),
                            command);
    Frames(600);
  }
  void OpenHistory() {
    ASSERT_TRUE(chrome::ExecuteCommand(view_->browser(), IDC_SHOW_HISTORY));
    Frames(600);
  }
  // The tabs of the shown space that show History.
  std::vector<content::WebContents*> HistoryTabs(Browser* host = nullptr) {
    TabStripModel* const model =
        (host ? host : host_.get())->tab_strip_model();
    std::vector<content::WebContents*> tabs;
    for (int i = 0; i < model->count(); ++i) {
      if (model->GetWebContentsAt(i)->GetVisibleURL() ==
          GURL("about:blank#tangent-history")) {
        tabs.push_back(model->GetWebContentsAt(i));
      }
    }
    return tabs;
  }
  // Command-W, as its accelerator runs it.
  void CloseShownTab() {
    ASSERT_TRUE(chrome::ExecuteCommand(view_->browser(), IDC_CLOSE_TAB));
    Frames(600);
  }
  // History as the notice opens it, with only the archived tabs.
  void OpenArchived(TangentBrowserView* view = nullptr) {
    Run(TANGENT_COMMAND_TANGENT_ARCHIVED_HISTORY, view);
  }
  // What every control named `label` adds to its name, top to bottom.
  static std::vector<std::string> Notes(id node, NSString* label) {
    std::vector<std::string> notes;
    if (![node respondsToSelector:@selector(accessibilityChildren)]) {
      return notes;
    }
    if ([node respondsToSelector:@selector(accessibilityHelp)] &&
        ([[node accessibilityLabel] isEqual:label] ||
         [[node accessibilityTitle] isEqual:label])) {
      notes.push_back(base::SysNSStringToUTF8([node accessibilityHelp]));
      return notes;
    }
    for (id child in [node accessibilityChildren]) {
      std::ranges::move(Notes(child, label), std::back_inserter(notes));
    }
    return notes;
  }
  bool HasNotes(NSString* label, const std::vector<std::string>& notes) {
    const auto listed = [&] {
      return Notes(Find(Window(), kHistoryPage), label);
    };
    const bool found =
        base::test::RunUntil([&] { return listed() == notes; });
    EXPECT_EQ(listed(), notes);
    return found;
  }
  history::HistoryService* Visits() {
    return HistoryServiceFactory::GetForProfile(
        browser()->GetProfile(), ServiceAccessType::EXPLICIT_ACCESS);
  }
  void Visit(const std::string& name, std::vector<base::Time> times) {
    for (base::Time time : times) {
      Visits()->AddPage(Url(name), time, history::SOURCE_BROWSED);
    }
    Visits()->SetPageTitle(Url(name),
                           base::ASCIIToUTF16(base::StrCat({"Page ", name})));
  }
  void Type(const std::u16string& text) {
    ui::TextInputClient* const field =
        view_->GetWidget()->GetInputMethod()->GetTextInputClient();
    ASSERT_TRUE(field);
    field->InsertText(
        text,
        ui::TextInputClient::InsertTextCursorBehavior::kMoveCursorAfterText);
    Frames(300);
  }
  void UseLightTheme() {
    service_->SetSpaceTheme(kSpace, {"#b2bef5"}, 0, /*appearance=*/1, 0,
                            base::DoNothing());
    Frames(700);
  }
  // Pictures go where TANGENT_ARCHIVE_PICTURES says, if anywhere.
  static NSString* Pictures(NSString* name) {
    NSString* const folder =
        NSProcessInfo.processInfo.environment[@"TANGENT_ARCHIVE_PICTURES"];
    return folder ? [folder stringByAppendingPathComponent:name] : nil;
  }

  ArchivedTab Entry(const std::string& name,
                    base::TimeDelta ago = base::TimeDelta(),
                    const std::string& space = kSpace) {
    ArchivedTab tab;
    tab.space_id = space;
    tab.archived = base::Time::Now() - ago;
    tab.pages.push_back(ArchivedPage{.tab_id = base::Uuid::GenerateRandomV4(),
                                     .url = Url(name),
                                     .title = "Page " + name,
                                     .visited = base::Time::Now() - ago});
    return tab;
  }
  void Put(std::vector<ArchivedTab> tabs) {
    base::test::TestFuture<bool> saved;
    archive()->Add(std::move(tabs), saved.GetCallback());
    ASSERT_TRUE(saved.Get());
  }

  // A tab of the shown space with this page, when it is on screen.
  content::WebContents* ShownPage(const std::string& name) {
    content::WebContents* const page =
        service_->DisplayedContents(view_->viewport_id());
    return page && page->GetVisibleURL() == Url(name) ? page : nullptr;
  }

  base::SimpleTestClock clock_;
  raw_ptr<Browser> host_ = nullptr;
  std::string front_;
};

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, GoesAtTheLimitAndNotBefore) {
  ShowSpace();
  EXPECT_EQ(kDefaultArchiveAfter, base::Hours(12));
  EXPECT_EQ(local_state().GetInteger(kArchiveAfterHours), 12);
  const std::string old = Open("old");
  Frames(20);
  const std::string young = Open("young");
  ASSERT_LT(LastUsed(old) + kMoment, LastUsed(young));

  const base::Time due = LastUsed(old) + kDefaultArchiveAfter;
  clock_.SetNow(due - kMoment);
  Check();
  EXPECT_TRUE(IsOpen(old));
  EXPECT_TRUE(entries().empty());

  clock_.SetNow(due);
  Check();
  EXPECT_FALSE(IsOpen(old));
  EXPECT_TRUE(IsOpen(young));
  EXPECT_TRUE(IsOpen(front_));
  ASSERT_EQ(entries().size(), 1u);
  const ArchivedTab& tab = entries().front();
  EXPECT_EQ(tab.space_id, kSpace);
  EXPECT_EQ(tab.archived, due);
  ASSERT_EQ(tab.pages.size(), 1u);
  EXPECT_EQ(tab.pages[0].url, Url("old"));
  EXPECT_EQ(tab.pages[0].title, "Page old");
  EXPECT_EQ(tab.pages[0].tab_id.AsLowercaseString(), old);
  EXPECT_FALSE(InRecentlyClosed("old"));

  // In front once more, a tab counts from when it left the screen.
  SelectTab(young);
  Frames(100);
  const base::Time leaving = base::Time::Now();
  SelectTab(front_);
  ASSERT_TRUE(base::test::RunUntil([&] { return LastUsed(young) >= leaving; }));
  clock_.SetNow(LastUsed(young) + kDefaultArchiveAfter - kMoment);
  Check();
  EXPECT_TRUE(IsOpen(young));
  clock_.Advance(kMoment);
  Check();
  EXPECT_FALSE(IsOpen(young));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, WhatIsInUseStays) {
  ShowSpace();
  auto* const bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  const base::Uuid space = base::Uuid::ParseLowercase(kSpace);
  const auto save = [&](const std::string& id, const std::string& name) {
    return bridge->AddRow(space, "Test space", Url(name), u"Kept", std::nullopt,
                          base::Uuid::ParseLowercase(id));
  };
  const std::string saved = Open("saved");
  ASSERT_TRUE(save(saved, "saved"));
  const std::string favorite = Open("favorite");
  const auto row = save(favorite, "favorite");
  ASSERT_TRUE(row);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(kSpace, row->AsLowercaseString()), favorite,
                        true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);

  // Another window shows it.
  const std::string elsewhere = Open("elsewhere");
  TangentBrowserView* const second = AddViewport();
  base::test::TestFuture<SelectionOutcome> space_shown;
  service_->SelectSpace(second->viewport_id(), kSpace,
                        space_shown.GetCallback());
  ASSERT_EQ(space_shown.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> tab_shown;
  service_->SelectTab(second->viewport_id(), TabTarget(elsewhere),
                      tab_shown.GetCallback());
  ASSERT_EQ(tab_shown.Get(), TabSelectionOutcome::kSelected);

  const std::string sounding = Open("sounding");
  // Without a sound: somebody may sit at this Mac.
  base::ScopedClosureRunner sound = Page(sounding)->MarkAudible();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Page(sounding)->IsCurrentlyAudible(); }));

  // A tab capture and not a camera: a camera puts Chromium's icon into the
  // menu bar of the person at this Mac. TabCaptureFlags answers for both.
  const std::string capturing = Open("capturing");
  blink::mojom::StreamDevices devices;
  devices.video_device = blink::MediaStreamDevice(
      blink::mojom::MediaStreamType::GUM_TAB_VIDEO_CAPTURE, "tab", "tab");
  auto capture = MediaCaptureDevicesDispatcher::GetInstance()
                     ->GetMediaStreamCaptureIndicator()
                     ->RegisterMediaStream(Page(capturing), devices);
  capture->OnStarted(base::RepeatingClosure(),
                     content::MediaStreamUI::SourceCallback(), "", {},
                     content::MediaStreamUI::StateChangeCallback());

  const std::string downloading = Open("downloading");
  content::DownloadManager* const downloads =
      browser()->GetProfile()->GetDownloadManager();
  downloads->DownloadUrl(
      content::DownloadRequestUtils::CreateDownloadForWebContentsMainFrame(
          Page(downloading),
          embedded_test_server()->GetURL(
              content::SlowDownloadHttpResponse::kUnknownSizeUrl),
          TRAFFIC_ANNOTATION_FOR_TESTS));
  download::DownloadItem* transfer = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    content::DownloadManager::DownloadVector all;
    downloads->GetAllDownloads(&all);
    transfer = all.empty() ? nullptr : all.front().get();
    return transfer && transfer->GetReceivedBytes() > 0;
  }));

  const std::string asks = Open("asks");
  ASSERT_TRUE(content::ExecJs(
      Page(asks), "onbeforeunload = event => event.preventDefault()"));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Page(asks)->NeedToFireBeforeUnload(); }));

  const std::string typed = Open("typed");
  SelectTab(typed);
  ASSERT_NO_FATAL_FAILURE(control_test::Drawn(Page(typed)));
  ASSERT_TRUE(content::ExecJs(Page(typed), "field.focus()"));
  content::SimulateKeyPress(Page(typed), ui::DomKey::FromCharacter('a'),
                            ui::DomCode::US_A, ui::VKEY_A, false, false, false,
                            false);
  ASSERT_TRUE(base::test::RunUntil([&] {
    const auto* const forms = FormInteractionTabHelper::From(
        tabs::TabInterface::GetFromContents(Page(typed)));
    return forms && forms->had_form_interaction();
  }));
  SelectTab(front_);

  const std::string blank = AddTab(host_, false);
  const std::string unused = Open("unused");

  clock_.SetNow(LastUsed(unused) + 100 * kDefaultArchiveAfter);
  Check();
  EXPECT_FALSE(IsOpen(unused));
  for (const auto& [id, what] :
       std::vector<std::pair<std::string, std::string>>{
           {front_, "on screen"},
           {elsewhere, "on screen in another window"},
           {favorite, "a favorite"},
           {saved, "a saved tab"},
           {sounding, "playing sound"},
           {capturing, "capturing"},
           {downloading, "downloading"},
           {asks, "asks before it closes"},
           {typed, "something was typed"},
           {blank, "nothing to open again"}}) {
    EXPECT_TRUE(IsOpen(id)) << what;
  }
  EXPECT_EQ(entries().size(), 1u);

  // Once it is over they are like any other tab. The archiver also looks by
  // itself, so one can be gone before the next line.
  sound.RunAndReset();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !IsOpen(sounding) || !Page(sounding)->IsCurrentlyAudible();
  }));
  capture.reset();
  transfer->Cancel(/*user_cancel=*/true);
  ASSERT_TRUE(content::ExecJs(Page(asks), "onbeforeunload = null"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return (!IsOpen(asks) || !Page(asks)->NeedToFireBeforeUnload()) &&
           (!IsOpen(capturing) || !surfaces::TabCaptureFlags(Page(capturing)));
  }));
  Check();
  EXPECT_FALSE(IsOpen(sounding));
  EXPECT_FALSE(IsOpen(capturing));
  EXPECT_FALSE(IsOpen(downloading));
  EXPECT_FALSE(IsOpen(asks));
  EXPECT_TRUE(IsOpen(saved));
  EXPECT_TRUE(IsOpen(favorite));
  EXPECT_TRUE(IsOpen(typed));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, AVideoInPictureInPictureStays) {
  ShowSpace();
  const std::string watched =
      AddTab(host_, false, embedded_test_server()->GetURL("/empty.html"));
  SelectTab(watched);
  ASSERT_TRUE(content::WaitForLoadStop(Page(watched)));
  {
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting window(
        "PictureInPictureWindow");
    ASSERT_TRUE(content::ExecJs(Page(watched), R"JS((async () => {
      const video = document.body.appendChild(document.createElement('video'));
      video.src = '/media/bigbuck.webm';
      video.muted = true;
      video.loop = true;
      await video.play();
    })())JS"));
    // On its own: a press counts for five seconds, and a busy Mac can take
    // longer to start a video.
    ASSERT_TRUE(content::ExecJs(
        Page(watched),
        "document.querySelector('video').requestPictureInPicture()"));
  }
  SelectTab(front_);
  clock_.SetNow(LastUsed(watched) + base::Days(3));
  Check();
  EXPECT_TRUE(IsOpen(watched));
  // The app's own check can archive it as soon as the video is back, and then
  // there is no page to answer.
  content::ExecuteScriptAsync(Page(watched), "document.exitPictureInPicture()");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !IsOpen(watched) || !Page(watched)->HasPictureInPictureVideo();
  }));
  Check();
  EXPECT_FALSE(IsOpen(watched));
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, PeekAndItsPageStay) {
  AttachedPeek peek;
  std::string prior;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek, &prior));
  // The page under the Peek leaves the screen with it.
  const std::string anchor = peek.target.anchor_tab_id.value();
  SelectTab(prior);
  clock_.SetNow(base::Time::Now() + base::Days(90));
  Check();
  EXPECT_TRUE(IsOpen(anchor));
  EXPECT_FALSE(service_->CatalogSnapshot().peeks.empty());
  EXPECT_TRUE(entries().empty());
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, APrivateWindowIsLeftAlone) {
  ShowSpace();
  Browser* const window =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  TangentBrowserView* const view = TangentBrowserView::ForBrowser(window);
  ASSERT_TRUE(view);
  view->InitializeWorkspaceViewportForTesting();
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !service_->CommittedSpaceId(view->viewport_id()).empty();
  }));
  EXPECT_FALSE(TabArchive::GetForProfile(window->GetProfile()));
  Browser* const host = service_->SpaceHostBrowser(
      service_->CommittedSpaceId(view->viewport_id()));
  ASSERT_TRUE(host);
  const std::string secret = Open("secret", host);
  Open("shown", host);
  const workspace::TabTarget target{
      workspace::ProfileKey(ProfileRuntimeKey(window->GetProfile())),
      workspace::TabId(secret)};
  ASSERT_TRUE(service_->Resolve(target));
  clock_.SetNow(base::Time::Now() + base::Days(90));
  Check();
  EXPECT_TRUE(service_->Resolve(target));
  EXPECT_TRUE(entries().empty());

  // Its menu doesn't promise an archive, and closing writes nothing.
  EXPECT_FALSE(archiver().CanArchive(target));
  const std::vector<workspace::TabTarget> targets = {target};
  EXPECT_EQ(archiver().ArchiveTabs(targets), targets);
  Settle();
  EXPECT_TRUE(entries().empty());

  OpenArchived(view);
  EXPECT_TRUE(Shows(@"Tabs in a private window are never archived.", view));
}

// The two starts below share a folder: what a quit keeps.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest,
                       PRE_ARestartKeepsTimesAndTheArchive) {
  ShowSpace();
  const std::string gone = Open("gone");
  clock_.SetNow(LastUsed(gone) + kDefaultArchiveAfter);
  Check();
  ASSERT_TRUE(IsArchived(gone));
  // Six hours and three hours ago, as the session file has it.
  SessionService* const session =
      SessionServiceFactory::GetForProfile(browser()->GetProfile());
  const base::Time now = base::Time::Now();
  std::string last;
  for (const auto& [name, ago] :
       {std::pair("six", base::Hours(6)), std::pair("three", base::Hours(3))}) {
    last = Open(name);
    session->SetLastActiveTime(
        sessions::SessionTabHelper::IdForWindowContainingTab(Page(last)),
        sessions::SessionTabHelper::IdForTab(Page(last)), now - ago);
  }
  // A crash between the record and the close: the tab is still open.
  ArchivedTab twice = Entry("three");
  twice.pages[0].tab_id = base::Uuid::ParseLowercase(last);
  Put({twice});
  ASSERT_EQ(entries().size(), 2u);
  // It has archived for months.
  local_state().SetTime(kArchiveSince, now - base::Days(90));
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, ARestartKeepsTimesAndTheArchive) {
  EXPECT_EQ(base::ClampRound(
                (base::Time::Now() - local_state().GetTime(kArchiveSince)) /
                base::Days(1)),
            90);
  SelectSpace(kSpace);
  host_ = service_->SpaceHostBrowser(kSpace);
  ASSERT_TRUE(host_);
  content::WebContents* six = nullptr;
  content::WebContents* three = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    TabStripModel* const model = host_->tab_strip_model();
    for (int i = 0; i < model->count(); ++i) {
      content::WebContents* const page = model->GetWebContentsAt(i);
      const std::string_view path = page->GetVisibleURL().path();
      if (path == "/tab/six") {
        six = page;
      } else if (path == "/tab/three") {
        three = page;
      }
    }
    return six && three;
  }));
  const std::string six_id = TangentTabId::Get(six)->AsLowercaseString();
  const std::string three_id = TangentTabId::Get(three)->AsLowercaseString();
  // Nobody has looked at them in this run, though Chromium may have loaded them
  // in the background. So their times can only be the session file's.
  EXPECT_LT((base::Time::Now() - LastUsed(six_id) - base::Hours(6)).magnitude(),
            base::Minutes(5));
  EXPECT_LT(
      (base::Time::Now() - LastUsed(three_id) - base::Hours(3)).magnitude(),
      base::Minutes(5));
  // The archive is as it was, without the tab that came back.
  ASSERT_TRUE(base::test::RunUntil([&] { return entries().size() == 1; }));
  EXPECT_EQ(entries()[0].pages[0].title, "Page gone");

  clock_.SetNow(LastUsed(six_id) + kDefaultArchiveAfter - kMoment);
  Check();
  EXPECT_TRUE(IsOpen(six_id));
  clock_.Advance(kMoment);
  Check();
  EXPECT_FALSE(IsOpen(six_id));
  EXPECT_TRUE(IsOpen(three_id));
  ASSERT_EQ(entries().size(), 2u);
  // Newest first: the other one went at a later hour of the test clock.
  EXPECT_EQ(entries()[1].pages[0].url.path(), "/tab/six");
  ExpectSystemInvariants();
}

// The update that brings archiving finds tabs nobody opened for days.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest,
                       PRE_AnUpdateStartsCountingThenAndNotBefore) {
  ShowSpace();
  SessionService* const session =
      SessionServiceFactory::GetForProfile(browser()->GetProfile());
  for (const char* name : {"one", "two", "three"}) {
    const std::string id = Open(name);
    session->SetLastActiveTime(
        sessions::SessionTabHelper::IdForWindowContainingTab(Page(id)),
        sessions::SessionTabHelper::IdForTab(Page(id)),
        base::Time::Now() - base::Days(5));
  }
  local_state().ClearPref(kArchiveSince);
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest,
                       AnUpdateStartsCountingThenAndNotBefore) {
  const base::Time since = local_state().GetTime(kArchiveSince);
  EXPECT_LT((base::Time::Now() - since).magnitude(), base::Minutes(5));
  SelectSpace(kSpace);
  host_ = service_->SpaceHostBrowser(kSpace);
  ASSERT_TRUE(host_);
  BringForward();
  TabStripModel* const model = host_->tab_strip_model();
  ASSERT_EQ(model->count(), 4);
  int old = 0;
  for (int i = 0; i < model->count(); ++i) {
    old += base::Time::Now() - model->GetWebContentsAt(i)->GetLastActiveTime() >
           base::Days(4);
  }
  ASSERT_EQ(old, 3);
  content::WebContents* const shown =
      service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(shown);

  clock_.SetNow(base::Time::Now());
  Check();
  EXPECT_EQ(model->count(), 4) << "at the update itself";
  clock_.SetNow(since + kDefaultArchiveAfter - kMoment);
  Check();
  EXPECT_EQ(model->count(), 4) << "a moment before the limit";
  EXPECT_TRUE(entries().empty());

  // The Mac sleeps past the limit. The page it was left on stays.
  clock_.SetNow(since + base::Hours(14));
  archiver().OnResume();
  EXPECT_EQ(model->count(), 4) << "in the middle of waking up";
  base::test::ScopedRunLoopTimeout longer(FROM_HERE, base::Seconds(40));
  ASSERT_TRUE(base::test::RunUntil([&] { return model->count() == 1; }));
  Settle();
  EXPECT_EQ(model->GetWebContentsAt(0), shown);
  EXPECT_EQ(entries().size(), 3u);
  EXPECT_TRUE(Shows(@"3 unused tabs are in History"));
  ExpectSystemInvariants();
}

// The very first night with the default, on a Mac that goes to sleep.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest,
                       PRE_TheFirstTimeIsSaidOnceAndOpensHistory) {
  ShowSpace();
  BringForward();
  const std::string one = Open("one");
  const std::string two = Open("two");
  Check();
  EXPECT_TRUE(IsOpen(one));
  EXPECT_FALSE(local_state().GetDict(kArchiveNotice).contains("tabs"));
  clock_.SetNow(LastUsed(two) + base::Hours(14));
  archiver().OnResume();
  base::test::ScopedRunLoopTimeout longer(FROM_HERE, base::Seconds(40));
  ASSERT_TRUE(base::test::RunUntil([&] { return !IsOpen(two); }));
  Settle();
  EXPECT_TRUE(IsOpen(front_));
  ASSERT_TRUE(Shows(@"2 unused tabs are in History"));
  Frames(700);
  control_test::ChromeControl(view_, Pictures(@"notice")).Save(@"dark");
  // More go before anybody answers: the same card counts on.
  const std::string three = Open("three");
  clock_.SetNow(LastUsed(three) + base::Hours(14));
  Check();
  EXPECT_FALSE(IsOpen(three));
  EXPECT_TRUE(Shows(@"3 unused tabs are in History"));
  // Quit without an answer.
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest,
                       TheFirstTimeIsSaidOnceAndOpensHistory) {
  SelectSpace(kSpace);
  host_ = service_->SpaceHostBrowser(kSpace);
  ASSERT_TRUE(host_);
  BringForward();
  ASSERT_TRUE(Shows(@"3 unused tabs are in History"));
  Frames(700);
  control_test::ChromeControl controls(view_, nil);
  controls.Click({.label = @"Show in History",
                  .shot = @"open",
                  .ends_on_down = false,
                  .navigates = true});
  EXPECT_TRUE(Shows(@"Page three"));
  EXPECT_TRUE(Loses(@"3 unused tabs are in History"));
  EXPECT_TRUE(local_state().GetDict(kArchiveNotice).contains("done"));

  // Never again.
  const std::string later = Open("later");
  clock_.SetNow(LastUsed(later) + base::Days(1));
  Check();
  EXPECT_FALSE(IsOpen(later));
  Frames(1500);
  EXPECT_TRUE(control_test::Goes(Window(), @"1 unused tab is in History"));
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TheNoticeLeadsToTheSetting) {
  ShowSpace();
  BringForward();
  const std::string one = Open("one");
  clock_.SetNow(LastUsed(one) + kDefaultArchiveAfter);
  Check();
  ASSERT_TRUE(Shows(@"1 unused tab is in History"));
  Frames(700);
  control_test::ChromeControl(view_, nil)
      .Click(
          {.label = @"Change Setting", .shot = @"setting", .navigates = true});
  ASSERT_TRUE(Shows(@"12 hours"));
  EXPECT_TRUE(base::test::RunUntil([&] { return InSight(@"12 hours"); }));
  Frames(700);
  control_test::ChromeControl(view_, Pictures(@"setting-from-notice"))
      .Save(@"dark");
  EXPECT_TRUE(Loses(@"1 unused tab is in History"));
  EXPECT_TRUE(local_state().GetDict(kArchiveNotice).contains("done"));
}

// The notice, its two destinations and their controls in the smallest window,
// by day.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, EverythingFitsASmallWindow) {
  ShowSpace();
  UseLightTheme();
  BringForward();
  NSRect frame = Window().frame;
  // TangentBrowserViewLayout's minimum.
  frame.size = NSMakeSize(600, 400);
  [Window() setFrame:frame display:YES];
  Frames(700);
  const std::string one = Open("one");
  clock_.SetNow(LastUsed(one) + kDefaultArchiveAfter);
  Check();
  ASSERT_TRUE(Shows(@"1 unused tab is in History"));
  Frames(700);
  control_test::ChromeControl controls(view_, Pictures(@"small"));
  controls.Save(@"notice");
  for (NSString* label in
       @[ @"Change Setting", @"Show in History", @"Dismiss" ]) {
    EXPECT_TRUE(InSight(label)) << base::SysNSStringToUTF8(label);
  }
  controls.Click(
      {.label = @"Change Setting", .shot = @"change", .navigates = true});
  ASSERT_TRUE(base::test::RunUntil([&] { return InSight(@"12 hours"); }));
  Frames(700);
  controls.Save(@"setting");
  for (NSString* label in
       @[ @"12 hours", @"24 hours", @"7 days", @"30 days", @"Never" ]) {
    EXPECT_TRUE(InSight(label)) << base::SysNSStringToUTF8(label);
  }
  OpenArchived();
  ASSERT_TRUE(Shows(@"Page one"));
  controls.Save(@"archived");
  for (NSString* label in @[
         @"Page one", @"Delete Page one", @"All", @"Archived", @"Select"
       ]) {
    EXPECT_TRUE(InSight(label)) << base::SysNSStringToUTF8(label);
  }
  controls.Click({.label = @"All", .shot = @"all", .navigates = true});
  ASSERT_TRUE(Shows(@"Page one"));
  ASSERT_EQ(Notes(Window(), @"Page one").size(), 1u);
  EXPECT_TRUE(Notes(Window(), @"Page one")[0].starts_with("Archived "));
  Frames(400);
  controls.Save(@"all");
  EXPECT_TRUE(InSight(@"Page one"));
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TheNoticeCanBeDismissed) {
  ShowSpace();
  BringForward();
  const std::string one = Open("one");
  clock_.SetNow(LastUsed(one) + kDefaultArchiveAfter);
  Check();
  ASSERT_TRUE(Shows(@"1 unused tab is in History"));
  Frames(700);
  ASSERT_TRUE(
      control_test::ChromeControl(view_, nil).TabTo(@"Dismiss", @"dismiss"));
  control_test::ChromeControl(view_, nil).Key(ui::VKEY_RETURN);
  EXPECT_TRUE(Loses(@"1 unused tab is in History"));
  EXPECT_TRUE(local_state().GetDict(kArchiveNotice).contains("done"));
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TheSettingTakesEffectAtOnce) {
  ShowSpace();
  BringForward();
  const std::string old = Open("old");
  clock_.SetNow(LastUsed(old) + kDefaultArchiveAfter - base::Hours(1));
  Check();
  ASSERT_TRUE(IsOpen(old));
  EXPECT_TRUE(archiver().IsTimerRunningForTesting());

  Run(TANGENT_COMMAND_TANGENT_ARCHIVE_SETTING);
  ASSERT_TRUE(Shows(@"12 hours"));
  control_test::ChromeControl controls(view_, Pictures(@"setting"));
  EXPECT_TRUE(base::test::RunUntil([&] { return InSight(@"12 hours"); }));
  ASSERT_TRUE(controls.TabTo(@"24 hours", @"focus"));
  Frames(400);
  const auto press = [&](NSString* label, int hours) {
    controls.Click({.label = label,
                    .shot = [label stringByReplacingOccurrencesOfString:@" "
                                                             withString:@"-"],
                    .navigates = true});
    EXPECT_EQ(local_state().GetInteger(kArchiveAfterHours), hours);
  };
  press(@"24 hours", 24);
  clock_.Advance(base::Hours(5));
  Check();
  EXPECT_TRUE(IsOpen(old)) << "16 hours, and 24 are allowed";
  press(@"Never", 0);
  EXPECT_FALSE(archiver().IsTimerRunningForTesting());
  clock_.Advance(base::Days(20));
  Check();
  EXPECT_TRUE(IsOpen(old)) << "Never";
  EXPECT_FALSE(archiver().IsTimerRunningForTesting());
  // A choice acts by itself a few seconds later.
  press(@"30 days", 720);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return archiver().IsTimerRunningForTesting(); }));
  EXPECT_TRUE(IsOpen(old)) << "20 days, and 30 are allowed";
  press(@"7 days", 168);
  ASSERT_TRUE(base::test::RunUntil([&] { return !IsOpen(old); }));
  EXPECT_FALSE(IsOpen(front_)) << "Settings covers it all that time";
  EXPECT_EQ(host_->tab_strip_model()->count(), 1) << "Settings is on screen";
  // With the keyboard.
  ASSERT_TRUE(controls.TabTo(@"12 hours", @"focus-12"));
  controls.Key(ui::VKEY_RETURN);
  EXPECT_EQ(local_state().GetInteger(kArchiveAfterHours), 12);
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TheMenuItemsArchive) {
  ShowSpace();
  const std::string a = Open("a"), b = Open("b"), c = Open("c"), d = Open("d"),
                    e = Open("e"), f = Open("f");
  auto* const journal =
      TabRestoreServiceFactory::GetForProfile(browser()->GetProfile());
  journal->LoadTabsFromLastSession();
  ASSERT_TRUE(base::test::RunUntil([&] { return journal->IsLoaded(); }));

  ChooseInTabMenu(a, u"Archive Tab");
  Settle();
  EXPECT_FALSE(IsOpen(a));
  EXPECT_TRUE(IsArchived(a));
  EXPECT_TRUE(InRecentlyClosed("a"));

  // Command-W is an ordinary close.
  SelectTab(b);
  EXPECT_TRUE(view_->HandleBrowserCommand(IDC_CLOSE_TAB));
  ASSERT_TRUE(base::test::RunUntil([&] { return !IsOpen(b); }));
  Settle();
  EXPECT_FALSE(IsArchived(b));
  EXPECT_TRUE(InRecentlyClosed("b"));
  SelectTab(front_);

  TangentContextMenus menus(*view_);
  auto menu = menus.BuildMultiTabMenu(kSpace, {TabTarget(c), TabTarget(d)}, {});
  ASSERT_TRUE(menu);
  size_t item = 0;
  while (item < menu->GetItemCount() &&
         menu->GetLabelAt(item) != u"Archive Tabs") {
    ++item;
  }
  ASSERT_LT(item, menu->GetItemCount());
  menu->ActivatedAt(item);
  Settle();
  EXPECT_TRUE(!IsOpen(c) && !IsOpen(d) && IsArchived(c) && IsArchived(d));
  EXPECT_EQ(entries().size(), 3u);

  // Below `e` is `f`.
  ChooseInTabMenu(e, u"Archive Tabs Below");
  Settle();
  EXPECT_TRUE(IsOpen(e));
  EXPECT_TRUE(!IsOpen(f) && IsArchived(f));

  // Reopened from Recently Closed it is a tab again and no longer a record.
  EXPECT_TRUE(view_->HandleBrowserCommand(IDC_RESTORE_TAB));
  ASSERT_TRUE(base::test::RunUntil([&] { return !IsArchived(f); }));
  EXPECT_TRUE(IsOpen(f));

  // What the archive can't open again isn't called archiving.
  const std::string blank = AddTab(host_, false);
  ChooseInTabMenu(blank, u"Close Tab");
  ASSERT_TRUE(base::test::RunUntil([&] { return !IsOpen(blank); }));
  Settle();
  EXPECT_FALSE(IsArchived(blank));
  ExpectSystemInvariants();
}

// Which tabs below are saved is read once, however many tabs there are.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TabsBelowAreLookedUpInOnePass) {
  ShowSpace();
  TangentSavedTabBridge* const saved =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(saved && saved->ready());
  const auto save = [&](const std::string& tab) {
    return saved
        ->AddRow(base::Uuid::ParseLowercase(kSpace), "Space", Url("saved"),
                 u"Saved", std::nullopt, base::Uuid::ParseLowercase(tab))
        .has_value();
  };
  for (int i = 0; i < 10; ++i) {
    ASSERT_TRUE(save(base::Uuid::GenerateRandomV4().AsLowercaseString()));
  }
  const auto nodes_read_for_menu = [&] {
    TangentContextMenus menus(*view_);
    menus.SetMenuTrackingForTesting(base::DoNothing());
    const size_t before = saved->tab_id_nodes_read_for_testing();
    menus.ShowTabContextMenu(TabTarget(front_));
    return saved->tab_id_nodes_read_for_testing() - before;
  };
  const std::string first = Open("first");
  const size_t with_one = nodes_read_for_menu();
  EXPECT_GT(with_one, 0u);
  const std::string second = Open("second"), third = Open("third"),
                    fourth = Open("fourth"), pinned = Open("pinned");
  EXPECT_EQ(nodes_read_for_menu(), with_one);

  // A saved tab is not one of the tabs below.
  ASSERT_TRUE(save(pinned));
  ChooseInTabMenu(front_, u"Archive Tabs Below");
  Settle();
  EXPECT_TRUE(IsOpen(front_) && IsOpen(pinned));
  EXPECT_FALSE(IsOpen(first) || IsOpen(second) || IsOpen(third) ||
               IsOpen(fourth));
  ExpectSystemInvariants();
}

// A space whose only tab goes: into Favorites, and into the archive.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TheOnlyTabOfASpaceGoes) {
  ShowSpace();
  Browser* const other = AddBoundSpace(kOtherSpace);
  ASSERT_TRUE(other);
  const std::string only = Open("only", other);
  ASSERT_EQ(other->tab_strip_model()->count(), 1);
  clock_.SetNow(LastUsed(only) + kDefaultArchiveAfter);
  Check();
  EXPECT_FALSE(IsOpen(only));
  ASSERT_TRUE(IsArchived(only));
  EXPECT_EQ(entries()[0].space_id, kOtherSpace);
  EXPECT_TRUE(IsOpen(front_));

  // It comes back, on screen, and becomes a favorite.
  archiver().Restore(browser()->GetProfile(), entries()[0].id(),
                     view_->viewport_id());
  ASSERT_TRUE(
      base::test::RunUntil([&] { return ShownPage("only") != nullptr; }));
  Settle();
  EXPECT_TRUE(entries().empty());
  const std::string back =
      TangentTabId::Get(ShownPage("only"))->AsLowercaseString();
  const auto row = TangentSavedTabBridge::GetForProfile(browser()->GetProfile())
                       ->AddRow(base::Uuid::ParseLowercase(kOtherSpace),
                                "Other space", Url("only"), u"Only",
                                std::nullopt, base::Uuid::ParseLowercase(back));
  ASSERT_TRUE(row);
  base::test::TestFuture<workspace::FavoriteMutationOutcome> favorited;
  service_->SetFavorite(SavedTarget(kOtherSpace, row->AsLowercaseString()),
                        back, true, favorited.GetCallback());
  ASSERT_EQ(favorited.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  SelectSpace(kSpace);
  clock_.SetNow(base::Time::Now() + base::Days(90));
  Check();
  EXPECT_TRUE(IsOpen(back)) << "a favorite";
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, AFailedWriteLosesNothing) {
  ShowSpace();
  const std::string old = Open("old");
  clock_.SetNow(LastUsed(old) + kDefaultArchiveAfter);
  archive()->FailNextWriteForTesting();
  Check();
  EXPECT_TRUE(IsOpen(old));
  EXPECT_TRUE(entries().empty());
  // The person said to go: it goes, to Recently Closed.
  archive()->FailNextWriteForTesting();
  ChooseInTabMenu(old, u"Archive Tab");
  ASSERT_TRUE(base::test::RunUntil([&] { return !IsOpen(old); }));
  EXPECT_TRUE(entries().empty());
  EXPECT_TRUE(InRecentlyClosed("old"));
}

// What syncing asks of the file.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TheFileSaysWhatItHolds) {
  base::ScopedAllowBlockingForTesting blocking;
  base::ScopedTempDir folder;
  ASSERT_TRUE(folder.CreateUniqueTempDir());
  const auto open = [&] {
    auto file =
        std::make_unique<TabArchive>(nullptr, folder.GetPath(), nullptr);
    EXPECT_TRUE(base::test::RunUntil(
        [&] { return file->state() == TabArchive::State::kReady; }));
    return file;
  };
  const ArchivedTab now = Entry("now"), old = Entry("old", base::Days(2));
  ArchivedTab older = Entry("older", base::Days(3), "");
  older.pages[0].popup = true;
  auto file = open();
  EXPECT_FALSE(file->found());
  for (const ArchivedTab& tab : {old, now, older}) {
    base::test::TestFuture<bool> saved;
    file->Add({tab}, saved.GetCallback());
    ASSERT_TRUE(saved.Get());
  }
  EXPECT_EQ(file->entries(), (TabArchive::Entries{now, old, older}));
  EXPECT_FALSE(file->found());
  file = open();
  EXPECT_TRUE(file->found());
  EXPECT_EQ(file->entries().size(), 3u);
  EXPECT_FALSE(file->entries()[1].pages[0].popup);
  EXPECT_TRUE(file->entries()[2].pages[0].popup);
  EXPECT_TRUE(file->entries()[2].space_id.empty());
  file.reset();
  ASSERT_TRUE(base::WriteFile(folder.GetPath().Append("Tangent Tab Archive"),
                              "damaged"));
  file = open();
  EXPECT_FALSE(file->found());
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, ATabUsedMeanwhileStays) {
  ShowSpace();
  const std::string old = Open("old");
  clock_.SetNow(LastUsed(old) + kDefaultArchiveAfter);
  // Between the record and the close.
  archiver().CheckForTesting();
  SelectTab(old);
  Settle();
  EXPECT_TRUE(IsOpen(old));
  EXPECT_FALSE(IsArchived(old));
}

// History has a row for each day a page was visited. The one the tab was
// archived from says so and brings the tab back; the others stay ordinary.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, HistorySaysWhenATabWasArchived) {
  ShowSpace();
  ASSERT_TRUE(AddBoundSpace(kOtherSpace));
  BringForward();
  local_state().SetDict(kArchiveNotice, base::DictValue().Set("done", true));
  const base::Time today = base::Time::Now().LocalMidnight();
  const base::Time yesterday = (today - base::Hours(12)).LocalMidnight();
  const auto archived = [&](const std::string& name, base::Time visited,
                            base::Time when) {
    ArchivedTab tab = Entry(name, {}, kOtherSpace);
    tab.archived = when;
    tab.pages[0].visited = visited;
    return tab;
  };
  Visit("tides", {yesterday - base::Hours(12), yesterday + base::Hours(12),
                  base::Time::Now()});
  // Visited once more on the day its tab went.
  Visit("maps", {yesterday + base::Hours(10), yesterday + base::Hours(15)});
  Visit("letters", {yesterday + base::Hours(9)});
  ArchivedTab letters = archived("letters", yesterday + base::Hours(9), today);
  letters.pages[0].title = "Mum";
  letters.pages[0].renamed = true;
  Put({letters,
       archived("tides", yesterday + base::Hours(12),
                yesterday + base::Hours(13)),
       archived("maps", yesterday + base::Hours(10),
                yesterday + base::Hours(11))});

  OpenHistory();
  ASSERT_TRUE(Shows(@"Page tides"));
  EXPECT_TRUE(HasNotes(@"Page tides", {"", "Archived 1:00 PM", ""}));
  EXPECT_TRUE(HasNotes(@"Page maps", {"Archived 11:00 AM"}));
  NSDateFormatter* const format = [[NSDateFormatter alloc] init];
  format.locale = [NSLocale localeWithLocaleIdentifier:@"en_US_POSIX"];
  format.dateFormat = @"MMM d";
  const std::string date =
      base::SysNSStringToUTF8([format stringFromDate:today.ToNSDate()]);
  EXPECT_TRUE(HasNotes(@"Page letters",
                       {base::StrCat({"Archived ", date, ", 12:00 AM"})}));
  control_test::ChromeControl controls(view_, Pictures(@"history"), kHistoryPage);
  Frames(400);
  controls.Save(@"all-dark");

  // The marked row: its space, its own name. The visit stays, unmarked.
  controls.Click(
      {.label = @"Page letters", .shot = @"open", .navigates = true});
  ASSERT_TRUE(
      base::test::RunUntil([&] { return ShownPage("letters") != nullptr; }));
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), kOtherSpace);
  EXPECT_EQ(TangentTabId::CustomTitle(ShownPage("letters")), u"Mum");
  Settle();
  EXPECT_EQ(entries().size(), 2u);
  // History lists what was visited by the time it opens.
  ASSERT_TRUE(content::WaitForLoadStop(ShownPage("letters")));
  OpenHistory();
  EXPECT_TRUE(HasNotes(@"Page letters", {"", ""}));

  // An ordinary row opens its page in a new tab and leaves the archive alone.
  TabStripModel* const model =
      service_->SpaceHostBrowser(kOtherSpace)->tab_strip_model();
  const int before = model->count();
  controls.Click(
      {.label = @"Page letters", .shot = @"ordinary", .navigates = true});
  ASSERT_TRUE(
      base::test::RunUntil([&] { return model->count() == before + 1; }));
  EXPECT_EQ(entries().size(), 2u);

  // Removing the visits removes the tab.
  OpenHistory();
  ASSERT_TRUE(Shows(@"Page maps"));
  controls.Click(
      {.label = @"Delete Page maps",
       .shot = @"delete",
       // Its row lights up with it.
       .guard = [Find(Window(), @"Delete Page maps") accessibilityFrame],
       .navigates = true});
  ASSERT_TRUE(Shows(@"Remove"));
  Frames(300);
  controls.Click({.label = @"Remove", .shot = @"remove", .navigates = true});
  EXPECT_TRUE(Loses(@"Page maps"));
  EXPECT_TRUE(base::test::RunUntil([&] { return entries().size() == 1; }));
  EXPECT_EQ(entries()[0].pages[0].url, Url("tides"));
  EXPECT_TRUE(HasNotes(@"Page tides", {"", "Archived 1:00 PM", ""}));
  CloseShownTab();
  EXPECT_TRUE(Loses(@"Search history…"));
  EXPECT_TRUE(HistoryTabs(service_->SpaceHostBrowser(kOtherSpace)).empty());
  ExpectSystemInvariants();
}

// History is a tab: Command-Y goes to it, what a person opens from it gets a
// tab of its own, and Command-W closes History and nothing behind it.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, HistoryIsATabLikeSettings) {
  ShowSpace();
  BringForward();
  local_state().SetDict(kArchiveNotice, base::DictValue().Set("done", true));
  const std::string behind = Open("behind");
  const base::Time start = base::Time::Now() - base::Minutes(5);
  for (int i = 0; i < 60; ++i) {
    Visit("row" + base::NumberToString(i), {start - base::Seconds(i)});
  }
  TabStripModel* const model = host_->tab_strip_model();
  const int before = model->count();
  OpenHistory();
  ASSERT_TRUE(Lists(@"Page row0"));
  ASSERT_EQ(HistoryTabs().size(), 1u);
  EXPECT_EQ(service_->DisplayedContents(view_->viewport_id()),
            HistoryTabs()[0]);
  control_test::ChromeControl controls(view_, Pictures(@"tab"));
  controls.Save(@"history");
  // The sidebar is beside it, live.
  EXPECT_TRUE(control_test::Appears(Window(), @"Close History"));

  // As it was left, from any tab.
  WheelHistory(-800);
  ASSERT_TRUE(Unlists(@"Page row0", view_));
  NSString* middle = nil;
  for (int i = 1; i < 60 && !middle; ++i) {
    NSString* const label = [NSString stringWithFormat:@"Page row%d", i];
    if (Row(Window(), label) &&
        std::abs(NSMidY([Row(Window(), label) accessibilityFrame]) -
                 NSMidY(Window().frame)) < 60) {
      middle = label;
    }
  }
  ASSERT_TRUE(middle);
  const NSRect place = [Row(Window(), middle) accessibilityFrame];
  SelectTab(behind);
  EXPECT_TRUE(Loses(kHistoryPage));
  Visit("later", {base::Time::Now()});
  OpenHistory();
  EXPECT_EQ(model->count(), before + 1);
  ASSERT_TRUE(Lists(middle));
  EXPECT_TRUE(NSEqualRects([Row(Window(), middle) accessibilityFrame], place));
  WheelHistory(4000);
  EXPECT_TRUE(Lists(@"Page later"));

  // Find is for its search.
  controls.Key(ui::VKEY_ESCAPE);
  ASSERT_TRUE(chrome::ExecuteCommand(view_->browser(), IDC_FIND));
  Frames(400);
  Type(u"row7");
  EXPECT_TRUE(Unlists(@"Page later", view_));
  ASSERT_TRUE(Lists(@"Page row7"));
  controls.Key(ui::VKEY_RETURN);
  ASSERT_TRUE(
      base::test::RunUntil([&] { return ShownPage("row7") != nullptr; }));
  EXPECT_EQ(model->count(), before + 2);
  EXPECT_EQ(HistoryTabs().size(), 1u);

  // The search is still there. Back in the same tab, too.
  OpenHistory();
  ASSERT_TRUE(Lists(@"Page row7"));
  EXPECT_FALSE(Row(Window(), @"Page later"));
  content::WebContents* const tab = HistoryTabs()[0];
  ASSERT_TRUE(content::NavigateToURL(tab, Url("instead")));
  EXPECT_TRUE(Loses(kHistoryPage));
  tab->GetController().GoBack();
  ASSERT_TRUE(Lists(@"Page row7"));
  EXPECT_FALSE(Row(Window(), @"Page later"));
  // So is what a reload reads.
  Visits()->DeleteURLs({Url("row7")});
  ASSERT_TRUE(Unlists(@"Page row7", view_));
  ASSERT_TRUE(chrome::ExecuteCommand(view_->browser(), IDC_RELOAD));
  Frames(600);
  EXPECT_TRUE(control_test::Appears(Window(), @"Search history…"));
  EXPECT_FALSE(Row(Window(), @"Page later"));

  CloseShownTab();
  EXPECT_TRUE(Loses(kHistoryPage));
  EXPECT_TRUE(HistoryTabs().empty());
  EXPECT_TRUE(IsOpen(behind));
  EXPECT_EQ(model->count(), before + 1);
  ExpectSystemInvariants();
}

// The typed address is the same page, not Chromium's.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, HistorysAddressOpensIt) {
  ShowSpace();
  BringForward();
  for (const char* address : {"tangent://history", "chrome://history"}) {
    view_->OnGpuiEvent(base::StrCat(
        {R"({"type":"navigate","target":"new_tab","input":")", address,
         R"("})"}));
    EXPECT_TRUE(Lists(@"Page front")) << address;
    EXPECT_TRUE(Shows(@"Close History")) << address;
    CloseShownTab();
    EXPECT_TRUE(Loses(kHistoryPage)) << address;
  }
}

// What is visited while History is open joins it, in every window that shows
// it, and what is deleted leaves.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, AnOpenHistoryListsNewVisits) {
  ShowSpace();
  local_state().SetDict(kArchiveNotice, base::DictValue().Set("done", true));
  TangentBrowserView* const second = ShowSecondWindow();
  ASSERT_TRUE(second);
  const base::Time earlier = base::Time::Now() - base::Minutes(5);
  Visit("maps", {earlier});
  OpenHistory();
  Run(TANGENT_COMMAND_IDC_SHOW_HISTORY, second);
  ASSERT_TRUE(Lists(@"Page maps"));
  ASSERT_TRUE(Lists(@"Page maps", second));

  // A real page, in a tab behind History.
  Open("tides");
  EXPECT_TRUE(Lists(@"Page tides"));
  EXPECT_TRUE(Lists(@"Page tides", second));
  const auto top = [&](NSString* label) {
    return NSMaxY([Row(Window(), label) accessibilityFrame]);
  };
  EXPECT_GT(top(@"Page tides"), top(@"Page maps"));
  // Its title, and another visit to a page that is listed.
  Visits()->SetPageTitle(Url("tides"), u"High water");
  EXPECT_TRUE(Lists(@"High water"));
  EXPECT_TRUE(Unlists(@"Page tides", view_));
  Visit("maps", {base::Time::Now()});
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return top(@"Page maps") > top(@"High water"); }));

  // A search takes only what matches it.
  Type(u"chart");
  ASSERT_TRUE(Unlists(@"Page maps", view_));
  Visit("bread", {base::Time::Now()});
  Visit("charts", {base::Time::Now()});
  EXPECT_TRUE(Lists(@"Page charts"));
  EXPECT_FALSE(Row(Window(), @"Page bread"));
  EXPECT_TRUE(Lists(@"Page bread", second));
  // Deleted in the other window, or anywhere else.
  second->OnGpuiEvent(
      base::StrCat({R"({"type":"history_delete","urls":[")",
                    Url("charts").spec(), R"("],"generation":1})"}));
  EXPECT_TRUE(Unlists(@"Page charts", second));
  EXPECT_TRUE(Unlists(@"Page charts", view_));
  Visits()->DeleteURLs({Url("bread")});
  EXPECT_TRUE(Unlists(@"Page bread", second));
  ExpectSystemInvariants();
}

// Nothing moves under what someone scrolled to. What is new waits at the top.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, AScrolledHistoryStaysInPlace) {
  ShowSpace();
  local_state().SetDict(kArchiveNotice, base::DictValue().Set("done", true));
  TangentBrowserView* const second = ShowSecondWindow();
  ASSERT_TRUE(second);
  const base::Time start = base::Time::Now();
  for (int i = 0; i < 60; ++i) {
    Visit("row" + base::NumberToString(i), {start - base::Seconds(i)});
  }
  OpenHistory();
  Run(TANGENT_COMMAND_IDC_SHOW_HISTORY, second);
  ASSERT_TRUE(Lists(@"Page row0"));
  ASSERT_TRUE(Lists(@"Page row0", second));
  WheelHistory(-800);
  ASSERT_TRUE(Unlists(@"Page row0", view_));
  // Whatever is in the middle now.
  NSString* middle = nil;
  const auto frame = [&](NSString* label) {
    return [Row(Window(), label) accessibilityFrame];
  };
  for (int i = 1; i < 60 && !middle; ++i) {
    NSString* const label = [NSString stringWithFormat:@"Page row%d", i];
    if (Row(Window(), label) &&
        std::abs(NSMidY(frame(label)) - NSMidY(Window().frame)) < 60) {
      middle = label;
    }
  }
  ASSERT_TRUE(middle);
  const NSRect before = frame(middle);

  Visit("late", {base::Time::Now()});
  ASSERT_TRUE(Lists(@"Page late", second));
  Frames(800);
  EXPECT_TRUE(NSEqualRects(frame(middle), before));
  WheelHistory(4000);
  EXPECT_TRUE(Lists(@"Page late"));

  // What is deleted doesn't wait.
  WheelHistory(-800);
  ASSERT_TRUE(Lists(middle));
  Visits()->DeleteURLs({Url(
      base::SysNSStringToUTF8([middle substringFromIndex:@"Page ".length]))});
  EXPECT_TRUE(Unlists(middle, view_));
  ExpectSystemInvariants();
}

// "Show more" pressed just as the list is read again isn't lost.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, MoreHistoryComesDuringARead) {
  ShowSpace();
  local_state().SetDict(kArchiveNotice, base::DictValue().Set("done", true));
  BringForward();
  const base::Time start = base::Time::Now();
  for (int i = 0; i < 130; ++i) {
    Visit("row" + base::NumberToString(i), {start - base::Seconds(i)});
  }
  OpenHistory();
  ASSERT_TRUE(Lists(@"Page row0"));
  WheelHistory(-20000);
  ASSERT_TRUE(Lists(@"Show more"));
  EXPECT_FALSE(Row(Window(), @"Page row129"));
  // The read starts with the next task, and its answer comes after the one
  // that follows.
  view_->OnGpuiEvent(base::StrCat({R"({"type":"history_delete","urls":[")",
                                   Url("row90").spec(),
                                   R"("],"generation":1})"}));
  ASSERT_EQ(HistoryTabs().size(), 1u);
  const base::Uuid* const history = TangentTabId::Get(HistoryTabs()[0]);
  ASSERT_TRUE(history);
  auto more = base::DictValue()
                  .Set("type", "history_query")
                  .Set("target", TabTargetJson(history->AsLowercaseString()))
                  .Set("text", "")
                  .Set("generation", 1)
                  .Set("more", true);
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindLambdaForTesting(
                     [&] { view_->OnGpuiEvent(*base::WriteJson(more)); }));
  ASSERT_TRUE(Unlists(@"Show more", view_));
  WheelHistory(-20000);
  EXPECT_TRUE(Lists(@"Page row129"));
  EXPECT_FALSE(Row(Window(), @"Page row90"));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TheFilterListsArchivedTabs) {
  ShowSpace();
  BringForward();
  local_state().SetDict(kArchiveNotice, base::DictValue().Set("done", true));
  ArchivedTab split = Entry("maps", base::Hours(3));
  split.pages.push_back(Entry("charts", base::Hours(3)).pages[0]);
  // A page that is never in history.
  ArchivedTab settings = Entry("settings", base::Days(1));
  settings.pages[0].url = GURL("chrome://settings/");
  settings.pages[0].title = "Settings";
  Put({Entry("tides", base::Minutes(5)), split, settings,
       Entry("bread", base::Days(80))});
  OpenHistory();
  const auto lists_front = [&] {
    // The sidebar has the open tab under the same name.
    return Row(Window(), @"Page front") != nil;
  };
  ASSERT_TRUE(base::test::RunUntil(lists_front));
  EXPECT_TRUE(control_test::Goes(Window(), @"Page tides"));
  control_test::ChromeControl controls(view_, Pictures(@"filter"), kHistoryPage);
  controls.Click(
      {.label = @"Archived", .shot = @"archived", .navigates = true});
  ASSERT_TRUE(Shows(@"Page tides"));
  EXPECT_FALSE(lists_front());
  Frames(400);
  controls.Save(@"dark");
  // Newest archived first.
  const auto top = [&](NSString* label) {
    return NSMaxY([Find(Window(), label) accessibilityFrame]);
  };
  EXPECT_GT(top(@"Page tides"), top(@"Page maps + Page charts"));
  EXPECT_GT(top(@"Page maps + Page charts"), top(@"Delete Settings"));
  EXPECT_GT(top(@"Delete Settings"), top(@"Page bread"));

  // Together with the search.
  Type(u"CHART");
  EXPECT_TRUE(Loses(@"Page tides"));
  EXPECT_TRUE(control_test::Appears(Window(), @"Page maps + Page charts"));
  Type(u"x");
  EXPECT_TRUE(Shows(@"No matching archived tabs"));
  controls.Click(
      {.label = @"Clear search", .shot = @"clear", .navigates = true});
  ASSERT_TRUE(Shows(@"Page tides"));

  // One row's own button, for a page history knows nothing about.
  const auto remove = [&](NSString* answer) {
    controls.Click(
        {.label = @"Delete Settings",
         .shot = @"delete",
         .guard = [Find(Window(), @"Delete Settings") accessibilityFrame],
         .navigates = true});
    ASSERT_TRUE(Shows(@"Remove this tab and all visits to its pages?"));
    Frames(300);
    controls.Click({.label = answer, .shot = answer, .navigates = true});
  };
  remove(@"Cancel");
  EXPECT_TRUE(Shows(@"Page tides"));
  EXPECT_EQ(entries().size(), 4u);
  remove(@"Remove");
  EXPECT_TRUE(Loses(@"Delete Settings"));
  Settle();
  EXPECT_EQ(entries().size(), 3u);

  // A split comes back as a split.
  controls.Click({.label = @"Page maps + Page charts",
                  .shot = @"split",
                  .navigates = true});
  ASSERT_TRUE(base::test::RunUntil([&] { return entries().size() == 2; }));
  EXPECT_EQ(view_->transplant_controller()->pane_count(), 2u);

  // The keyboard alone: the filter, then a row.
  OpenHistory();
  ASSERT_TRUE(controls.TabTo(@"Archived", @"archived-focus"));
  controls.Key(ui::VKEY_RETURN);
  ASSERT_TRUE(Shows(@"Page tides"));
  Frames(400);
  ASSERT_TRUE(controls.TabTo(@"Page tides", @"row-focus"));
  controls.Key(ui::VKEY_RETURN);
  ASSERT_TRUE(
      base::test::RunUntil([&] { return ShownPage("tides") != nullptr; }));
  Settle();
  EXPECT_EQ(entries().size(), 1u);

  // Select what is left, and remove it.
  UseLightTheme();
  OpenArchived();
  ASSERT_TRUE(Shows(@"Page bread"));
  controls.Save(@"light");
  controls.Click({.label = @"Select", .shot = @"select", .navigates = true});
  ASSERT_TRUE(Shows(@"Select all shown"));
  controls.Click({.label = @"Page bread", .shot = @"check", .navigates = true});
  ASSERT_TRUE(Shows(@"Remove (1)"));
  controls.Click(
      {.label = @"Remove (1)", .shot = @"remove-1", .navigates = true});
  ASSERT_TRUE(Shows(@"Remove"));
  Frames(300);
  controls.Click({.label = @"Remove", .shot = @"yes", .navigates = true});
  EXPECT_TRUE(Shows(@"No archived tabs"));
  Settle();
  EXPECT_TRUE(entries().empty());
  Frames(400);
  controls.Save(@"empty-light");
  controls.Click({.label = @"All", .shot = @"all", .navigates = true});
  EXPECT_TRUE(base::test::RunUntil(lists_front));
  CloseShownTab();
  EXPECT_TRUE(Loses(@"Search history…"));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TabsComeBackWhereTheyBelong) {
  ShowSpace();
  Browser* const other = AddBoundSpace(kOtherSpace);
  ASSERT_TRUE(other);
  Open("kept", other);
  const auto restore = [&](const ArchivedTab& tab) {
    archiver().Restore(browser()->GetProfile(), tab.id(), view_->viewport_id());
  };

  // Its own space, which the window goes to.
  const ArchivedTab own = Entry("own", {}, kOtherSpace);
  Put({own});
  restore(own);
  // A second press while it opens isn't a second tab.
  restore(own);
  ASSERT_TRUE(
      base::test::RunUntil([&] { return ShownPage("own") != nullptr; }));
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), kOtherSpace);
  EXPECT_EQ(other->tab_strip_model()->count(), 2);
  Settle();
  EXPECT_TRUE(entries().empty());

  // That space is deleted: the one on screen.
  const ArchivedTab orphan = Entry("orphan", {}, kOtherSpace);
  Put({orphan});
  SelectSpace(kSpace);
  base::test::TestFuture<Status> removed;
  service_->RemoveSpace(kOtherSpace, removed.GetCallback());
  ASSERT_EQ(removed.Get(), Status::kOk);
  restore(orphan);
  ASSERT_TRUE(
      base::test::RunUntil([&] { return ShownPage("orphan") != nullptr; }));
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), kSpace);
  Settle();
  EXPECT_TRUE(entries().empty());

  // Another profile has its own archive, and can't open this one's tabs.
  Profile* const work = CreateProfile(u"Work");
  ASSERT_TRUE(work);
  const std::string work_space =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_TRUE(AddBoundSpaceForProfile(work_space, work));
  const ArchivedTab here = Entry("here");
  Put({here});
  ASSERT_NE(TabArchive::GetForProfile(work), archive());
  SelectSpace(work_space);
  archiver().Restore(work, here.id(), view_->viewport_id());
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(entries().size(), 1u);
  // Asked for its own profile, it goes home from there.
  restore(here);
  ASSERT_TRUE(
      base::test::RunUntil([&] { return ShownPage("here") != nullptr; }));
  EXPECT_EQ(service_->CommittedSpaceId(view_->viewport_id()), kSpace);
  Settle();
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, ASplitGoesAndComesBackAsOne) {
  ShowSpace();
  const std::string left = Open("left"), right = Open("right");
  SelectTab(left);
  base::test::TestFuture<TabSelectionOutcome> split;
  service_->CreateSplit(view_->viewport_id(), TabTarget(right),
                        split.GetCallback());
  ASSERT_EQ(split.Get(), TabSelectionOutcome::kSelected);
  SelectTab(front_);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !service_->IsTabDisplayedInAnyViewport(Page(right)); }));
  const base::Time due =
      std::max(LastUsed(left), LastUsed(right)) + kDefaultArchiveAfter;
  ASSERT_TRUE(content::ExecJs(
      Page(right), "onbeforeunload = event => event.preventDefault()"));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Page(right)->NeedToFireBeforeUnload(); }));
  clock_.SetNow(due);
  Check();
  EXPECT_TRUE(IsOpen(left) && IsOpen(right)) << "one pane has to stay";
  ASSERT_TRUE(content::ExecJs(Page(right), "onbeforeunload = null"));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !Page(right)->NeedToFireBeforeUnload(); }));
  clock_.SetNow(due - kMoment);
  Check();
  EXPECT_TRUE(IsOpen(left) && IsOpen(right)) << "one pane was used later";
  clock_.SetNow(due);
  Check();
  EXPECT_FALSE(IsOpen(left) || IsOpen(right));
  ASSERT_EQ(entries().size(), 1u);
  ASSERT_EQ(entries()[0].pages.size(), 2u);

  archiver().Restore(browser()->GetProfile(), entries()[0].id(),
                     view_->viewport_id());
  ASSERT_TRUE(base::test::RunUntil([&] { return entries().empty(); }));
  const ViewportRecord* const record = Record();
  ASSERT_TRUE(record && record->displayed);
  const auto* const shown = std::get_if<DisplayedSplit>(&*record->displayed);
  ASSERT_TRUE(shown);
  EXPECT_EQ(view_->transplant_controller()->pane_count(), 2u);
  EXPECT_EQ(Page(shown->panes[0].tab_id.value())->GetVisibleURL(), Url("left"));
  EXPECT_EQ(Page(shown->panes[1].tab_id.value())->GetVisibleURL(),
            Url("right"));
  ExpectSystemInvariants();
}

// A row that can't be opened says so in the window it was pressed in, stays,
// and opens at the next press once nothing is in the way.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, ATabThatCannotOpenSaysSo) {
  NSString* const message = @"Couldn’t open this tab. It’s still in History.";
  ShowSpace();
  local_state().SetDict(kArchiveNotice, base::DictValue().Set("done", true));
  TangentBrowserView* const second = ShowSecondWindow();
  ASSERT_TRUE(second);
  Put({Entry("tides", base::Minutes(5)), Entry("maps", base::Hours(3))});
  OpenArchived(second);
  ASSERT_TRUE(Shows(@"Page tides", second));
  OpenArchived();
  control_test::ChromeControl controls(view_, Pictures(@"cannot-open"));
  const int before = host_->tab_strip_model()->count();
  const auto press = [&](NSString* shot) {
    OpenArchived();
    // Off the row, which the last press left the pointer on.
    controls.Move([Window() convertPointToScreen:NSMakePoint(600, 12)]);
    ASSERT_TRUE(Shows(@"Page tides"));
    EXPECT_TRUE(control_test::Goes(Window(), message)) << "an old message";
    controls.Click({.label = @"Page tides", .shot = shot, .navigates = true});
  };

  service_->FailNextOpenTabForTesting();
  press(@"fails");
  ASSERT_TRUE(Shows(message));
  Frames(400);
  controls.Save(@"message");
  EXPECT_TRUE(control_test::Goes(Window(second), message));
  EXPECT_TRUE(control_test::Appears(Window(second), @"Page tides"));
  EXPECT_EQ(entries().size(), 2u);
  EXPECT_EQ(host_->tab_strip_model()->count(), before);

  // It goes with a click, and with the keyboard alone.
  controls.Click({.label = message, .shot = @"dismiss", .navigates = true});
  EXPECT_TRUE(Loses(message));
  service_->FailNextOpenTabForTesting();
  press(@"fails-again");
  ASSERT_TRUE(Shows(message));
  Frames(400);
  ASSERT_TRUE(controls.TabTo(message, @"message-focus"));
  controls.Key(ui::VKEY_RETURN);
  EXPECT_TRUE(Loses(message));
  EXPECT_EQ(entries().size(), 2u);

  // Nothing is in the way any more.
  service_->FailNextOpenTabForTesting();
  press(@"fails-last");
  ASSERT_TRUE(Shows(message));
  press(@"opens");
  ASSERT_TRUE(
      base::test::RunUntil([&] { return ShownPage("tides") != nullptr; }));
  Settle();
  EXPECT_TRUE(control_test::Goes(Window(), message));
  EXPECT_EQ(entries().size(), 1u);
  EXPECT_EQ(host_->tab_strip_model()->count(), before + 1);
  EXPECT_TRUE(Unlists(@"Page tides", second));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TwoWindowsListTheSameTabs) {
  ShowSpace();
  local_state().SetDict(kArchiveNotice, base::DictValue().Set("done", true));
  TangentBrowserView* const second = ShowSecondWindow();
  ASSERT_TRUE(second);
  OpenArchived();
  OpenArchived(second);
  ASSERT_TRUE(Shows(@"No archived tabs"));
  ASSERT_TRUE(Shows(@"No archived tabs", second));
  Frames(400);
  control_test::ChromeControl(view_, Pictures(@"filter"), kHistoryPage)
      .Save(@"empty-dark");

  const std::string old = Open("old");
  clock_.SetNow(LastUsed(old) + kDefaultArchiveAfter);
  Check();
  EXPECT_TRUE(Shows(@"Page old"));
  EXPECT_TRUE(Shows(@"Page old", second));
  // Both windows press the row. One tab comes back.
  const int before = host_->tab_strip_model()->count();
  const std::string open =
      base::StrCat({R"({"type":"history_open","url":")", Url("old").spec(),
                    R"(","archived":")", old, R"("})"});
  view_->OnGpuiEvent(open);
  second->OnGpuiEvent(open);
  // The page behind History was due as well, and stays archived.
  ASSERT_TRUE(base::test::RunUntil([&] { return !IsArchived(old); }));
  Settle();
  EXPECT_TRUE(IsArchived(front_));
  EXPECT_EQ(host_->tab_strip_model()->count(), before + 1);
  EXPECT_TRUE(Unlists(@"Page old", second));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, ClearingHistoryClearsTheArchive) {
  ShowSpace();
  Put({Entry("now"), Entry("yesterday", base::Days(1)),
       Entry("shared", base::Days(2)), Entry("old", base::Days(8))});
  const auto titles = [&] {
    std::vector<std::string> names;
    for (const ArchivedTab& tab : entries()) {
      names.push_back(tab.pages[0].title);
    }
    return names;
  };
  const auto clear = [&](base::Time from) {
    content::BrowsingDataRemover* const remover =
        browser()->GetProfile()->GetBrowsingDataRemover();
    content::BrowsingDataRemoverCompletionObserver done(remover);
    remover->RemoveAndReply(
        from, base::Time::Max(),
        chrome_browsing_data_remover::DATA_TYPE_HISTORY,
        content::BrowsingDataRemover::ORIGIN_TYPE_UNPROTECTED_WEB, &done);
    done.BlockUntilCompletion();
    Settle();
  };
  clear(base::Time::Now() - base::Hours(1));
  EXPECT_EQ(titles(), (std::vector<std::string>{"Page yesterday", "Page shared",
                                                "Page old"}));
  // One page removed in History.
  Visit("shared", {base::Time::Now() - base::Days(2)});
  Visits()->DeleteURLs({Url("shared")});
  ASSERT_TRUE(base::test::RunUntil([&] { return entries().size() == 2; }));
  EXPECT_EQ(titles(), (std::vector<std::string>{"Page yesterday", "Page old"}));
  clear(base::Time());
  EXPECT_TRUE(entries().empty());
}

// Two hundred tabs are due in the same moment, forty of them loaded.
IN_PROC_BROWSER_TEST_F(TangentTabArchiveTest, TwoHundredAtOnceStaySmooth) {
  ShowSpace();
  BringForward();
  for (int i = 0; i < 40; ++i) {
    Open(base::StrCat({"live", base::NumberToString(i)}));
  }
  for (int i = 0; i < 160; ++i) {
    // As session restore leaves a tab nobody has opened since.
    content::WebContents::CreateParams params(browser()->GetProfile());
    params.initially_hidden = true;
    params.last_active_time = base::Time::Now();
    params.last_active_time_ticks = base::TimeTicks::Now();
    std::unique_ptr<content::WebContents> page =
        content::WebContents::Create(params);
    std::vector<std::unique_ptr<content::NavigationEntry>> history;
    history.push_back(content::NavigationController::CreateNavigationEntry(
        Url(base::StrCat({"cold", base::NumberToString(i)})),
        content::Referrer(), std::nullopt, std::nullopt,
        ui::PAGE_TRANSITION_LINK,
        /*is_renderer_initiated=*/false, std::string(), browser()->GetProfile(),
        nullptr));
    page->GetController().Restore(0, content::RestoreType::kRestored, &history);
    host_->tab_strip_model()->AppendWebContents(std::move(page), false);
  }
  ASSERT_EQ(host_->tab_strip_model()->count(), 201);
  Frames(2000);

  // The longest time the main thread was away, as a timer on it sees it.
  base::TimeTicks last;
  base::TimeDelta longest;
  base::RepeatingTimer pulse;
  const auto watch = [&](base::FunctionRef<void()> work) {
    longest = {};
    last = base::TimeTicks::Now();
    pulse.Start(FROM_HERE, base::Milliseconds(1),
                base::BindLambdaForTesting([&] {
                  const base::TimeTicks now = base::TimeTicks::Now();
                  longest = std::max(longest, now - last);
                  last = now;
                }));
    work();
    pulse.Stop();
    return longest;
  };
  const base::TimeDelta idle = watch([] { Frames(1500); });
  archiver().TakeLongestCloseForTesting();
  clock_.SetNow(base::Time::Now() + kDefaultArchiveAfter);
  const base::TimeTicks start = base::TimeTicks::Now();
  base::TimeDelta check;
  base::TimeDelta took;
  const base::TimeDelta busy = watch([&] {
    archiver().CheckForTesting();
    check = base::TimeTicks::Now() - start;
    base::RunLoop run;
    base::RepeatingTimer poll;
    poll.Start(FROM_HERE, base::Milliseconds(4),
               base::BindLambdaForTesting([&] {
                 if (archiver().IsIdleForTesting()) {
                   took = base::TimeTicks::Now() - start;
                   run.Quit();
                 }
               }));
    run.Run();
    Frames(500);
  });
  Settle();
  EXPECT_EQ(host_->tab_strip_model()->count(), 1);
  EXPECT_EQ(entries().size(), 200u);
  const base::TimeDelta slice = archiver().TakeLongestCloseForTesting();
  LOG(INFO) << "ARCHIVE 200: check " << check << ", longest close task "
            << slice << ", longest away " << busy << " (idle " << idle
            << "), all closed after " << took;
  EXPECT_LT(slice, base::Milliseconds(50));
  ExpectSystemInvariants();
}

}  // namespace
}  // namespace tangent::presentation_test
