// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Sleeping tabs (docs/tab-model.md), through Chromium's own Memory Saver
// policy: its timer runs out and it asks its own rules. Only the time is
// short here (--tangent-sleep-after).

#import <AppKit/AppKit.h>

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/files/file_path.h"
#include "base/functional/callback_helpers.h"
#include "base/strings/strcat.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/simple_test_clock.h"
#include "base/test/test_future.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/content_settings/host_content_settings_map_factory.h"
#include "chrome/browser/media/webrtc/media_capture_devices_dispatcher.h"
#include "chrome/browser/media/webrtc/media_stream_capture_indicator.h"
#include "chrome/browser/performance_manager/policies/memory_saver_mode_policy.h"
#include "chrome/browser/tab_contents/form_interaction_tab_helper.h"
#include "components/content_settings/core/browser/host_content_settings_map.h"
#include "components/performance_manager/public/graph/page_node.h"
#include "components/performance_manager/public/performance_manager.h"
#include "components/performance_manager/public/user_tuning/prefs.h"
#include "components/prefs/pref_service.h"
#include "components/tabs/public/tab_interface.h"
#include "components/variations/variations_switches.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/download_request_utils.h"
#include "content/public/browser/media_stream_request.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/render_process_host.h"
#include "content/public/common/content_switches.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/test/slow_download_http_response.h"
#include "content/public/test/url_loader_interceptor.h"
#include "media/base/media_switches.h"
#include "net/traffic_annotation/network_traffic_annotation_test_helper.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/archive/tab_archiver.h"
#include "tangent/browser/surfaces/tangent_tab_capture.h"
#include "tangent/browser/sync/tab_reporter.h"
#include "tangent/browser/tangent_switches.h"
#include "tangent/browser/test/agent_test_util.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "third_party/blink/public/common/mediastream/media_stream_request.h"

namespace tangent::presentation_test {
namespace {

using control_test::Find;
using control_test::Frames;
namespace memory_saver = performance_manager::user_tuning::prefs;

constexpr char kSpace[] = "a1000000-0000-4000-8000-000000000001";

performance_manager::policies::MemorySaverModePolicy& Policy() {
  return *performance_manager::policies::MemorySaverModePolicy::GetInstance();
}

class TangentTabSleepDefaultTest : public TangentWorkspacePresentationTest {
 protected:
  // The app is built without Chromium's testing config, a test build is not.
  // One of its experiments keeps a sleeping tab's WebContents.
  void SetUpCommandLine(base::CommandLine* line) override {
    TangentWorkspacePresentationTest::SetUpCommandLine(line);
    line->AppendSwitch(variations::switches::kDisableFieldTrialTestingConfig);
  }
  static PrefService& local_state() {
    return *g_browser_process->local_state();
  }
  // What the switch in Settings writes.
  static void LetTabsSleep(bool on) {
    using State = memory_saver::MemorySaverModeState;
    local_state().SetInteger(
        memory_saver::kMemorySaverModeState,
        static_cast<int>(on ? State::kEnabled : State::kDisabled));
  }
};

IN_PROC_BROWSER_TEST_F(TangentTabSleepDefaultTest, PRE_AChoiceStays) {
  EXPECT_TRUE(local_state()
                  .FindPreference(memory_saver::kMemorySaverModeState)
                  ->IsDefaultValue());
  EXPECT_TRUE(Policy().IsMemorySaverDiscardingEnabled());
  EXPECT_EQ(Policy().GetTimeBeforeDiscardForTesting(), base::Hours(2));
  LetTabsSleep(false);
  EXPECT_FALSE(Policy().IsMemorySaverDiscardingEnabled());
}

IN_PROC_BROWSER_TEST_F(TangentTabSleepDefaultTest, AChoiceStays) {
  EXPECT_FALSE(Policy().IsMemorySaverDiscardingEnabled());
}

class TangentTabSleepTest : public TangentTabSleepDefaultTest {
 protected:
  void SetUpCommandLine(base::CommandLine* line) override {
    TangentTabSleepDefaultTest::SetUpCommandLine(line);
    line->AppendSwitch(::switches::kMuteAudio);
    line->AppendSwitchASCII(switches::kTangentSleepAfter, "1");
  }

  void SetUpInProcessBrowserTestFixture() override {
    TangentTabSleepDefaultTest::SetUpInProcessBrowserTestFixture();
    // A fixed address, so that a page is the same one after a restart. It
    // answers before the browser starts, which can load a restored tab at once.
    pages_ = std::make_unique<content::URLLoaderInterceptor>(
        base::BindRepeating([](content::URLLoaderInterceptor::RequestParams*
                                   params) {
          const GURL& url = params->url_request.url;
          if (url.host() != "sleep.test") {
            return false;
          }
          const std::string name(url.path().substr(1));
          content::URLLoaderInterceptor::WriteResponse(
              "HTTP/1.1 200 OK\nContent-Type: text/html\n\n",
              base::StrCat({"<title>Page ", name,
                            "</title><link rel=icon href=\"data:image/svg+xml,"
                            "<svg xmlns='http://www.w3.org/2000/svg'><rect "
                            "width='16' height='16' fill='%23d40'/></svg>\">"
                            "<input id=field><p>",
                            name, "<div style='height:9000px'></div>"}),
              params->client.get());
          return true;
        }));
  }

  void SetUpOnMainThread() override {
    TangentTabSleepDefaultTest::SetUpOnMainThread();
    // Each test puts its tabs in place first.
    LetTabsSleep(false);
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        &content::SlowDownloadHttpResponse::HandleSlowDownloadRequest));
    host_resolver()->AddRule("*", "127.0.0.1");
  }

  void TearDownOnMainThread() override {
    TabArchiver::GetInstance()->SetClockForTesting(nullptr);
    host_ = nullptr;
    pages_.reset();
    TangentTabSleepDefaultTest::TearDownOnMainThread();
  }

  // A space with one tab on screen. Whatever else opens is behind it.
  void ShowSpace() {
    host_ = AddBoundSpace(kSpace);
    ASSERT_TRUE(host_);
    SelectSpace(kSpace);
    front_ = Open("front");
    SelectTab(front_);
  }

  static GURL Url(const std::string& name) {
    return GURL("http://sleep.test/" + name);
  }
  std::string Open(const std::string& name) { return Open(Url(name)); }
  std::string Open(const GURL& url) {
    const std::string id = AddTab(host_, false, url);
    EXPECT_TRUE(content::WaitForLoadStop(Page(id)));
    return id;
  }
  // The page a tab has now. A tab gets another one when it falls asleep.
  content::WebContents* Page(const std::string& id) {
    return TangentTabId::FindLive(profile_key_, base::Uuid::ParseLowercase(id));
  }
  bool Sleeps(const std::string& id) {
    content::WebContents* const page = Page(id);
    return page && page->WasDiscarded() &&
           !page->GetPrimaryMainFrame()->IsRenderFrameLive();
  }
  bool FallsAsleep(const std::string& id) {
    return base::test::RunUntil([&] { return Sleeps(id); });
  }
  bool IsShown(const std::string& id) {
    return service_->DisplayedContents(view_->viewport_id()) == Page(id);
  }

  NSWindow* Window() {
    return view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  }
  void BringForward() {
    Window().level = NSFloatingWindowLevel;
    [Window() orderFront:nil];
    Find(Window(), @"Address");
    Frames(500);
  }
  void ClickRow(const std::string& tab, NSString* label) {
    const id row = control_test::Await(Window(), label);
    ASSERT_TRUE(row) << base::SysNSStringToUTF8(label);
    const NSRect rect = [row accessibilityFrame];
    const NSPoint at = [Window()
        convertPointFromScreen:NSMakePoint(NSMidX(rect), NSMidY(rect))];
    control_test::ChromeControl(view_, nil).Move(
        NSMakePoint(NSMidX(rect), NSMidY(rect)));
    for (NSEventType type : {NSEventTypeLeftMouseDown, NSEventTypeLeftMouseUp}) {
      [NSApp sendEvent:[NSEvent
                           mouseEventWithType:type
                                     location:at
                                modifierFlags:0
                                    timestamp:NSProcessInfo.processInfo
                                                  .systemUptime
                                 windowNumber:Window().windowNumber
                                      context:nil
                                  eventNumber:1
                                   clickCount:1
                                     pressure:1]];
      Frames(60);
    }
    ASSERT_TRUE(base::test::RunUntil([&] { return IsShown(tab); }));
    ASSERT_TRUE(content::WaitForLoadStop(Page(tab)));
  }
  int ScrollY(const std::string& id) {
    return content::EvalJs(Page(id), "Math.round(scrollY)").ExtractInt();
  }

  std::unique_ptr<content::URLLoaderInterceptor> pages_;
  raw_ptr<Browser> host_ = nullptr;
  std::string front_;
};

IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, SleepsAndComesBackWhereItWas) {
  ShowSpace();
  const std::string away = Open("before");
  SelectTab(away);
  ASSERT_TRUE(content::NavigateToURL(Page(away), Url("away")));
  ASSERT_TRUE(content::ExecJs(Page(away), R"(
    field.value = 'kept';
    scrollTo(0, 2500);
    new Promise(done => requestAnimationFrame(() => setTimeout(done, 1500))))"));
  ASSERT_EQ(ScrollY(away), 2500);
  SelectTab(front_);
  BringForward();

  std::string report;
  TabReporter reporter(
      *host_->tab_strip_model(), kSpace,
      base::BindLambdaForTesting(
          [&](base::DictValue value) { report = EventJson(std::move(value)); }));
  reporter.Loaded();
  ASSERT_TRUE(base::test::RunUntil([&] { return !report.empty(); }));
  const std::string open_tabs = std::exchange(report, "");
  const base::Time used = Page(away)->GetLastActiveTime();
  const raw_ptr<content::WebContents, DisableDanglingPtrDetection> awake =
      Page(away);
  content::RenderProcessHostWatcher process(
      awake->GetPrimaryMainFrame()->GetProcess(),
      content::RenderProcessHostWatcher::WATCH_FOR_HOST_DESTRUCTION);
  control_test::ChromeControl controls(view_, nil);
  const auto picture_of_row = [&] {
    // The pointer elsewhere, so no row is lit.
    controls.Move(NSMakePoint(NSMaxX(Window().frame) - 80,
                              NSMidY(Window().frame)));
    Frames(700);
    return control_test::Cut(
        controls.Save(nil), Window(),
        [Find(Window(), @"Page away") accessibilityFrame]);
  };
  NSBitmapImageRep* const before = control_test::AtRest(picture_of_row);
  ASSERT_TRUE(before);

  LetTabsSleep(true);
  ASSERT_TRUE(FallsAsleep(away));
  process.Wait();
  EXPECT_NE(awake, Page(away));
  EXPECT_FALSE(Sleeps(front_));

  // Asleep it is the same tab, for the person and for everyone else.
  EXPECT_EQ(Page(away)->GetTitle(), u"Page away");
  EXPECT_EQ(Page(away)->GetLastCommittedURL(), Url("away"));
  EXPECT_EQ(Page(away)->GetLastActiveTime(), used);
  EXPECT_EQ(host_->tab_strip_model()->count(), 2);
  EXPECT_LE(control_test::DifferenceOnceLike(before, picture_of_row, 2), 2);
  EXPECT_TRUE(report.empty() || report == open_tabs) << report;
  ExpectSystemInvariants();

  // A press on its row, more than once: it can sleep again.
  for (int time = 0; time < 2; ++time) {
    SCOPED_TRACE(time);
    ASSERT_TRUE(FallsAsleep(away));
    ASSERT_NO_FATAL_FAILURE(ClickRow(away, @"Page away"));
    EXPECT_TRUE(content::EvalJs(Page(away), "document.wasDiscarded")
                    .ExtractBool());
    EXPECT_TRUE(
        base::test::RunUntil([&] { return ScrollY(away) == 2500; }));
    EXPECT_EQ(content::EvalJs(Page(away), "field.value"), "kept");
    EXPECT_GT(Page(away)->GetLastActiveTime(), used);
    ExpectSystemInvariants();
    if (time == 0) {
      Frames(1500);
      SelectTab(front_);
    }
  }
  content::NavigationController& history = Page(away)->GetController();
  ASSERT_TRUE(history.CanGoBack());
  content::TestNavigationObserver back(Page(away));
  history.GoBack();
  back.Wait();
  EXPECT_EQ(Page(away)->GetLastCommittedURL(), Url("before"));
}

// Chromium ends a load that is still going after the sleeping page has taken
// over the tab's identity and before it has taken its place in the strip. The
// extensions hear about that load, and ask which tab it was.
IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, AnExtensionAsksWhileItFallsAsleep) {
  ShowSpace();
  const std::string tab = Open("loading");
  content::WebContents* const page = Page(tab);
  TabStripModel* const model = host_->tab_strip_model();
  const int id = extensions::ExtensionTabUtil::GetTabId(page);
  ASSERT_NE(id, -1);
  auto asleep = content::WebContents::Create(
      content::WebContents::CreateParams(browser()->GetProfile()));
  content::WebContents* const sleeping = asleep.get();
  page->AboutToBeDiscarded(sleeping);
  EXPECT_EQ(extensions::ExtensionTabUtil::GetTabId(page), id);
  const auto gone = model->DiscardWebContents(page, std::move(asleep));
  ASSERT_EQ(Page(tab), sleeping);
  EXPECT_EQ(extensions::ExtensionTabUtil::GetTabId(sleeping), id);
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, AMutedTabComesBackMuted) {
  ShowSpace();
  const std::string muted = Open("muted"), other = Open("other");
  Page(muted)->SetAudioMuted(true);
  LetTabsSleep(true);
  ASSERT_TRUE(FallsAsleep(muted));
  ASSERT_TRUE(FallsAsleep(other));
  EXPECT_TRUE(Page(muted)->IsAudioMuted());
  EXPECT_FALSE(Page(other)->IsAudioMuted());
  SelectTab(muted);
  ASSERT_TRUE(content::WaitForLoadStop(Page(muted)));
  EXPECT_TRUE(Page(muted)->IsAudioMuted());
}

IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, TheArchiveCountsOnWhileItSleeps) {
  ShowSpace();
  TabArchive* const archive =
      TabArchive::GetForProfile(browser()->GetProfile());
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return archive->state() == TabArchive::State::kReady; }));
  const std::string old = Open("old");
  const base::Time due =
      Page(old)->GetLastActiveTime() + kDefaultArchiveAfter;
  LetTabsSleep(true);
  ASSERT_TRUE(FallsAsleep(old));
  base::SimpleTestClock clock;
  TabArchiver& archiver = *TabArchiver::GetInstance();
  archiver.SetClockForTesting(&clock);
  const auto check = [&] {
    archiver.CheckForTesting();
    ASSERT_TRUE(
        base::test::RunUntil([&] { return archiver.IsIdleForTesting(); }));
  };
  clock.SetNow(due - base::Milliseconds(1));
  check();
  EXPECT_TRUE(Sleeps(old));
  clock.SetNow(due);
  check();
  EXPECT_FALSE(Page(old));
  ASSERT_EQ(archive->entries().size(), 1u);
  EXPECT_EQ(archive->entries()[0].pages[0].title, "Page old");
  EXPECT_EQ(archive->entries()[0].pages[0].url, Url("old"));
}

IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, WhatIsInUseStaysAwake) {
  ASSERT_TRUE(embedded_test_server()->Start());
  ShowSpace();
  auto* const bridge =
      TangentSavedTabBridge::GetForProfile(browser()->GetProfile());
  const auto save = [&](const std::string& id, const std::string& name) {
    return bridge->AddRow(base::Uuid::ParseLowercase(kSpace), "Test space",
                          Url(name), u"Kept", std::nullopt,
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

  // Another window shows two of them side by side.
  const std::string left = Open("left"), right = Open("right");
  TangentBrowserView* const second = AddViewport();
  base::test::TestFuture<SelectionOutcome> space_shown;
  service_->SelectSpace(second->viewport_id(), kSpace,
                        space_shown.GetCallback());
  ASSERT_EQ(space_shown.Get(), SelectionOutcome::kCommitted);
  base::test::TestFuture<TabSelectionOutcome> tab_shown;
  service_->SelectTab(second->viewport_id(), TabTarget(left),
                      tab_shown.GetCallback());
  ASSERT_EQ(tab_shown.Get(), TabSelectionOutcome::kSelected);
  base::test::TestFuture<TabSelectionOutcome> split;
  service_->CreateSplit(second->viewport_id(), TabTarget(right),
                        split.GetCallback());
  ASSERT_EQ(split.Get(), TabSelectionOutcome::kSelected);

  const std::string sounding = Open("sounding");
  // Without a sound: somebody may sit at this Mac.
  base::ScopedClosureRunner sound = Page(sounding)->MarkAudible();
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Page(sounding)->IsCurrentlyAudible(); }));

  // Not a camera: that puts Chromium's icon into this Mac's menu bar.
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

  const std::string calling = Open("calling");
  // A connection counts from its start to its close. This one never finds its
  // other end, because a test has no network address to offer.
  ASSERT_TRUE(content::ExecJs(Page(calling), R"((async () => {
    window.ends = [new RTCPeerConnection(), new RTCPeerConnection()];
    const [a, b] = ends;
    a.createDataChannel('call');
    await a.setLocalDescription();
    await b.setRemoteDescription(a.localDescription);
    await b.setLocalDescription();
    await a.setRemoteDescription(b.localDescription);
  })())"));

  // The slow server holds the last part of the file back.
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

  // How a page guards an upload or work it hasn't saved.
  const std::string asks = Open("asks");
  ASSERT_TRUE(content::ExecJs(
      Page(asks), "onbeforeunload = event => event.preventDefault()"));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Page(asks)->NeedToFireBeforeUnload(); }));

  const std::string typed = Open("typed");
  SelectTab(typed);
  ASSERT_TRUE(content::ExecJs(Page(typed), "field.focus()"));
  // A page takes no keys until it has painted once, so the first can be lost.
  ASSERT_TRUE(base::test::RunUntil([&] {
    content::SimulateKeyPress(Page(typed), ui::DomKey::FromCharacter('a'),
                              ui::DomCode::US_A, ui::VKEY_A, false, false,
                              false, false);
    return content::EvalJs(Page(typed), "field.value !== ''").ExtractBool();
  }));
  ASSERT_TRUE(base::test::RunUntil([&] {
    const auto* const forms = FormInteractionTabHelper::From(
        tabs::TabInterface::GetFromContents(Page(typed)));
    return forms && forms->had_form_interaction();
  }));
  SelectTab(front_);

  // An agent's session and an inspector's are the same to a page.
  const std::string driven = Open("driven");
  agent_test::RawClient agent(
      content::DevToolsAgentHost::GetOrCreateFor(Page(driven)));
  ASSERT_TRUE(agent.Attach());

  const GURL chat =
      embedded_test_server()->GetURL("chat.localhost", "/empty.html");
  HostContentSettingsMapFactory::GetForProfile(browser()->GetProfile())
      ->SetContentSettingDefaultScope(chat, chat,
                                      ContentSettingsType::NOTIFICATIONS,
                                      CONTENT_SETTING_ALLOW);
  const std::string notifying = Open(chat);

  const std::string counting = Open("counting");
  const std::string unused = Open("unused");
  // An unread count, once the page has come to rest. Before that Chromium takes
  // a new title for a part of loading.
  ASSERT_TRUE(base::test::RunUntil([&] {
    return performance_manager::PerformanceManager::
               GetPrimaryPageNodeForWebContents(Page(counting))
                   ->GetLoadingState() ==
           performance_manager::PageNode::LoadingState::kLoadedIdle;
  }));
  ASSERT_TRUE(content::ExecJs(Page(counting), "document.title = '(1) Chat'"));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return Page(counting)->GetTitle() == u"(1) Chat"; }));

  LetTabsSleep(true);
  ASSERT_TRUE(FallsAsleep(unused));
  ASSERT_TRUE(FallsAsleep(saved));
  // Every timer started together, so the others have run out as well.
  Frames(1500);
  for (const auto& [id, what] :
       std::vector<std::pair<std::string, std::string>>{
           {front_, "on screen"},
           {left, "on screen in another window"},
           {right, "the other pane of a split"},
           {favorite, "a favorite"},
           {sounding, "playing sound"},
           {capturing, "capturing"},
           {calling, "in a call"},
           {downloading, "downloading"},
           {asks, "asks before it closes"},
           {typed, "something was typed"},
           {driven, "an agent works in it"},
           {notifying, "may notify"},
           {counting, "changed its title in the background"}}) {
    ASSERT_TRUE(Page(id)) << what;
    EXPECT_FALSE(Page(id)->WasDiscarded()) << what;
    EXPECT_TRUE(Page(id)->GetPrimaryMainFrame()->IsRenderFrameLive()) << what;
  }
  ExpectSystemInvariants();

  // Once it is over they are like any other tab, from the next time on that
  // the time starts.
  sound.RunAndReset();
  capture.reset();
  agent.Detach();
  transfer->Cancel(/*user_cancel=*/true);
  ASSERT_TRUE(content::ExecJs(Page(asks), "onbeforeunload = null"));
  ASSERT_TRUE(
      content::ExecJs(Page(calling), "ends.forEach(end => end.close())"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !Page(sounding)->IsCurrentlyAudible() &&
           !Page(asks)->NeedToFireBeforeUnload() &&
           !surfaces::TabCaptureFlags(Page(capturing));
  }));
  LetTabsSleep(false);
  LetTabsSleep(true);
  EXPECT_TRUE(FallsAsleep(capturing));
  EXPECT_TRUE(FallsAsleep(calling));
  EXPECT_TRUE(FallsAsleep(downloading));
  EXPECT_TRUE(FallsAsleep(asks));
  EXPECT_TRUE(FallsAsleep(driven));
  EXPECT_FALSE(Sleeps(favorite));
}

IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, AVideoInPictureInPictureStaysAwake) {
  ASSERT_TRUE(embedded_test_server()->Start());
  ShowSpace();
  const std::string watched =
      Open(embedded_test_server()->GetURL("/empty.html"));
  SelectTab(watched);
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
  const std::string unused = Open("unused");
  LetTabsSleep(true);
  ASSERT_TRUE(FallsAsleep(unused));
  Frames(1500);
  EXPECT_FALSE(Page(watched)->WasDiscarded());
}

IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, APeekAndItsFavoriteStayAwake) {
  AttachedPeek peek;
  std::string prior;
  ASSERT_NO_FATAL_FAILURE(AttachPeek(&peek, &prior));
  const std::string anchor = peek.target.anchor_tab_id.value();
  const std::string card = peek.target.peek_tab_id.value();
  // The page under the Peek leaves the screen with it.
  SelectTab(prior);
  host_ = service_->SpaceHostBrowser(
      service_->CommittedSpaceId(view_->viewport_id()));
  ASSERT_TRUE(host_);
  const std::string unused = Open("unused");
  LetTabsSleep(true);
  ASSERT_TRUE(FallsAsleep(unused));
  Frames(1500);
  EXPECT_FALSE(Page(anchor)->WasDiscarded());
  EXPECT_FALSE(Page(card)->WasDiscarded());
  EXPECT_FALSE(service_->CatalogSnapshot().peeks.empty());
}

IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, PRE_ARestartKeepsASleepingTab) {
  ShowSpace();
  const std::string away = Open("away");
  SelectTab(away);
  ASSERT_TRUE(content::ExecJs(Page(away), R"(
    scrollTo(0, 2500);
    new Promise(done => requestAnimationFrame(() => setTimeout(done, 1500))))"));
  SelectTab(front_);
  LetTabsSleep(true);
  ASSERT_TRUE(FallsAsleep(away));
}

IN_PROC_BROWSER_TEST_F(TangentTabSleepTest, ARestartKeepsASleepingTab) {
  SelectSpace(kSpace);
  host_ = service_->SpaceHostBrowser(kSpace);
  ASSERT_TRUE(host_);
  content::WebContents* page = nullptr;
  ASSERT_TRUE(base::test::RunUntil([&] {
    TabStripModel* const model = host_->tab_strip_model();
    for (int i = 0; i < model->count(); ++i) {
      if (model->GetWebContentsAt(i)->GetVisibleURL() == Url("away")) {
        page = model->GetWebContentsAt(i);
      }
    }
    return page != nullptr;
  }));
  const std::string away = TangentTabId::Get(page)->AsLowercaseString();
  EXPECT_EQ(host_->tab_strip_model()->count(), 2);
  EXPECT_EQ(page->GetTitle(), u"Page away");
  EXPECT_LT(base::Time::Now() - page->GetLastActiveTime(), base::Minutes(10));
  BringForward();
  ASSERT_NO_FATAL_FAILURE(ClickRow(away, @"Page away"));
  EXPECT_TRUE(base::test::RunUntil([&] { return ScrollY(away) == 2500; }));
  ExpectSystemInvariants();
}

}  // namespace
}  // namespace tangent::presentation_test
