// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include "base/apple/scoped_objc_class_swizzler.h"
#include "base/auto_reset.h"
#include "base/no_destructor.h"
#include "base/test/run_until.h"
#include "chrome/browser/ui/views/overlay/back_to_tab_button.h"
#include "chrome/browser/ui/views/overlay/close_image_button.h"
#include "chrome/browser/ui/views/overlay/minimize_button.h"
#include "chrome/browser/ui/views/overlay/overlay_window_live_caption_button.h"
#include "chrome/browser/ui/views/overlay/playback_image_button.h"
#include "chrome/browser/ui/views/overlay/simple_overlay_window_image_button.h"
#include "chrome/browser/ui/views/overlay/toggle_mute_button.h"
#include "chrome/browser/ui/views/overlay/video_overlay_window_views.h"
#include "services/media_session/public/cpp/media_position.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "ui/gfx/image/image_skia_rep.h"

// Stands for the pointer, which belongs to whoever uses this Mac.
@interface TangentTestPointer : NSObject
@property(class) NSPoint mouseLocation;
@end
@implementation TangentTestPointer
static NSPoint gTestPointer;
+ (NSPoint)mouseLocation {
  return gTestPointer;
}
+ (void)setMouseLocation:(NSPoint)point {
  gTestPointer = point;
}
@end

namespace tangent::presentation_test {
namespace {

// What the drags of a test did to the pointer.
struct PointerCalls {
  bool hidden = false;
  std::vector<gfx::PointF> landings;
};
PointerCalls& Pointer() {
  static base::NoDestructor<PointerCalls> calls;
  return *calls;
}

}  // namespace

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       FrameRateMonitorFollowsOnlyThisWindowsPage) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const std::string space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto url = embedded_test_server()->GetURL("/empty.html");
  const auto tab = AddTab(host, true, url);
  SelectSpace(space);
  SelectTab(tab);
  auto* page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  auto* other = AddViewport();
  auto panel = [](TangentBrowserView* view) -> NSView* {
    NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    for (NSView* overlay in window.contentView.subviews) {
      for (NSView* child in overlay.subviews) {
        if ([child.identifier isEqualToString:@"TangentFrameRateMonitor"]) {
          return child;
        }
      }
    }
    return nil;
  };
  auto toggle = [&] { view_->OnGpuiEvent(TypedEvent("toggle_frame_rate_monitor")); };
  EXPECT_FALSE(panel(view_));
  toggle();
  NSView* graph = panel(view_);
  ASSERT_TRUE(graph);
  EXPECT_FALSE(panel(other));
  EXPECT_FALSE([graph hitTest:NSMakePoint(NSMidX(graph.frame), NSMidY(graph.frame))]);
  ASSERT_TRUE(content::ExecJs(page, R"JS(
    const box = document.body.appendChild(document.createElement('div'));
    box.style.cssText = 'background:blue;width:40px;height:40px';
    box.animate({transform:['translateX(0px)', 'translateX(160px)']},
                {duration:500, iterations:Infinity});
  )JS"));
  ASSERT_TRUE(base::test::RunUntil([&] {
    NSString* value = graph.accessibilityValue;
    return [value hasPrefix:@"Page "] && [[value substringFromIndex:5] intValue] > 0;
  }));
  // Switching sinks must discard the moving page's history and baseline.
  SelectTab(AddTab(host, true, url));
  ASSERT_TRUE(base::test::RunUntil([&] {
    return [graph.accessibilityValue hasPrefix:@"Page 0 FPS,"];
  }));
  view_->SetWindowVisibleForTesting(false);
  EXPECT_TRUE(graph.hidden);
  view_->SetWindowVisibleForTesting(true);
  EXPECT_FALSE(graph.hidden);
  EXPECT_TRUE([graph.accessibilityValue hasPrefix:@"Page — FPS,"]);
  toggle();  // Retire the view with a sample in flight.
  EXPECT_FALSE(graph.superview);
  EXPECT_FALSE(panel(view_));
  EXPECT_FALSE(panel(other));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       FullscreenNoticeIsAuditedByInstalledContents) {
  surfaces::SurfaceAudit::EnsureStarted();
  const std::string name = "SubtleNotificationView";
  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(name);
  const auto& counts = surfaces::SurfaceAudit::UnownedCountsForTesting();
  const int before = counts.contains(name) ? counts.at(name) : 0;
  const int generic = counts.contains("View") ? counts.at("View") : 0;
  auto notice = std::make_unique<SubtleNotificationView>();
  notice->UpdateContent(u"To exit full screen, press |esc|");
  // CreatePopupWidget uses WIDGET_OWNS_NATIVE_WIDGET. Closing the native
  // window leaves the caller responsible for the Widget and its views.
  std::unique_ptr<views::Widget> popup(SubtleNotificationView::CreatePopupWidget(
      view_->GetWidget()->GetNativeView(), std::move(notice)));
  popup->SetBounds(gfx::Rect(80, 80, 360, 48));
  popup->ShowInactive();
  EXPECT_EQ(counts.contains(name) ? counts.at(name) : 0, before + 1);
  EXPECT_EQ(counts.contains("View") ? counts.at("View") : 0, generic);
  EXPECT_EQ(surfaces::SurfaceAudit::Classify(popup.get(), name),
            surfaces::SurfaceDisposition::kUnowned);
  popup->CloseNow();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       FullscreenNoticePreservesOriginAndShortcut) {
  SubtleNotificationView notice;
  notice.UpdateContent(u"www.youtube.com – To exit full screen, press |esc|");
  EXPECT_EQ(notice.GetViewAccessibility().GetCachedName(),
            u"www.youtube.com – To exit full screen, press esc");
  const gfx::Size size = notice.GetPreferredSize({});
  EXPECT_GT(size.height(), 24);
  EXPECT_LT(size.height(), 50);
  EXPECT_LT(size.width(), 440);
  notice.UpdateContent(u"");
  EXPECT_TRUE(notice.GetInstructionTextForTest().empty());
}

// The curves of a MacBook Pro's trackpad for three values of the pointer's
// slider and two of the scroll slider's. Two fingers must take the video as
// far as one finger takes the pointer.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PipDragGoesAsFastAsThePointer) {
  const auto curve = [](double index, double linear, double parabolic,
                        double cubic, double line, double root) {
    const auto fixed = [](double value) { return @(std::lround(value * 65536)); };
    return @{
      @"HIDAccelIndex" : fixed(index),
      @"HIDAccelGainLinear" : fixed(linear),
      @"HIDAccelGainParabolic" : fixed(parabolic),
      @"HIDAccelGainCubic" : fixed(cubic),
      @"HIDAccelTangentSpeedLinear" : fixed(line),
      @"HIDAccelTangentSpeedParabolicRoot" : fixed(root),
    };
  };
  NSArray* pointer = @[
    curve(0.6875, 0.96, 0.83, 0.12, 7.1, 18),
    curve(1.5, 0.89, 1.3, 0.21, 7, 15), curve(3, 1, 1.88, 0.36, 7, 12)
  ];
  NSArray* scroll = @[
    curve(0.125, 0.95, 0.6, 0, 6.2, 12), curve(0.5, 0.9, 0.9, 0, 6.4, 12)
  ];
  // Points for each 1/120 s step that macOS makes of fingers at 1, 5 and
  // 20 cm/s, and how much farther the pointer goes.
  struct Step {
    double slider, points, gain;
  };
  for (const Step& step : std::initializer_list<Step>{
           {0.6875, 0.343, 1.01}, {0.6875, 2.80, 0.97}, {0.6875, 27.35, 0.93},
           {1.5, 0.343, 1.15},    {1.5, 2.80, 1.55},    {1.5, 27.35, 1.96},
           {3, 0.343, 1.62},      {3, 2.80, 2.78},      {3, 27.35, 4.02}}) {
    const auto to = PipDragSpeed::CurveFor(pointer, step.slider);
    const auto from = PipDragSpeed::CurveFor(scroll, 0.3125);
    ASSERT_TRUE(to && from);
    PipDragSpeed speed(*to, *from, 400, 120);
    for (int i = 1; i < 4; ++i) {
      EXPECT_NEAR(speed.GainFor(step.points, 100 + i / 120.0), step.gain, 0.02)
          << step.slider << " " << step.points;
    }
  }
  EXPECT_FALSE(PipDragSpeed::CurveFor(nil, 1));
  EXPECT_FALSE(PipDragSpeed::CurveFor(pointer, 0.1));
  // Without a trackpad AppKit's own steps are used.
  EXPECT_EQ(PipDragSpeed().GainFor(12, 100), 1);
}

// Two fingers on the video, as the events a trackpad sends.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       TwoFingersTakeTheVideoAsFarAsThePointerGoes) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const std::string space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const std::string tab =
      AddTab(host, true, embedded_test_server()->GetURL("/empty.html"));
  SelectSpace(space);
  SelectTab(tab);
  auto* page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  {
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting pip_window(
        "PictureInPictureWindow");
    ASSERT_TRUE(content::ExecJs(page, R"JS(
      (async () => {
        const video = document.body.appendChild(document.createElement('video'));
        video.src = '/media/bigbuck.webm';
        await video.play();
      })()
    )JS"));
    ASSERT_TRUE(content::ExecJs(
        page, "document.querySelector('video').requestPictureInPicture()"));
  }
  auto* window = static_cast<VideoOverlayWindowViews*>(
      content::PictureInPictureWindowController::
          GetOrCreateVideoPictureInPictureController(page)
              ->GetWindowForTesting());
  ASSERT_TRUE(window);
  // In the middle, and never near an edge: a video dragged over it lands on
  // the next screen, which may be the one that a person is looking at.
  const gfx::Rect area = window->GetWorkAreaBoundsInScreen();
  window->SetBounds(gfx::Rect(area.CenterPoint().x() - 142,
                              area.CenterPoint().y() - 80, 284, 160));
  control_test::Frames(300);

  NSWindow* native = window->GetNativeWindow().GetNativeNSWindow();
  TangentTestPointer.mouseLocation =
      NSMakePoint(NSMidX(native.frame), NSMidY(native.frame));
  base::apple::ScopedObjCClassSwizzler pointer(
      NSEvent.class, [TangentTestPointer class], @selector(mouseLocation));
  Pointer() = {};
  base::AutoReset<PipDragPointer::Screen> screen(
      &PipDragPointer::TheScreen(),
      PipDragPointer::Screen{
          [](bool hidden) {
            EXPECT_NE(Pointer().hidden, hidden);
            Pointer().hidden = hidden;
          },
          [](CGPoint point) {
            // Moved while hidden, so nobody sees it jump.
            EXPECT_TRUE(Pointer().hidden);
            Pointer().landings.emplace_back(point.x, point.y);
          }});

  const auto step = [&](int phase, int right, int down, double seconds) {
    CGEventRef wheel = CGEventCreateScrollWheelEvent(
        nullptr, kCGScrollEventUnitPixel, 2, down, right);
    CGEventSetIntegerValueField(wheel, kCGScrollWheelEventScrollPhase, phase);
    CGEventSetTimestamp(wheel, static_cast<uint64_t>(seconds * 1e9));
    NSEvent* event = [NSEvent eventWithCGEvent:wheel];
    CFRelease(wheel);
    EXPECT_TRUE(event.hasPreciseScrollingDeltas);
    [NSApp postEvent:event atStart:NO];
    control_test::Frames(20);
    return event;
  };
  PipDragSpeed speed = PipDragSpeed::OfThisMac();
  const gfx::Point from = window->GetBounds().origin();
  gfx::PointF expected(from);
  double plain = 0;
  int steps = 0;
  gfx::Rect inside = area;
  inside.Inset(120);
  for (; steps < 12 && inside.Contains(window->GetBounds()); ++steps) {
    const int i = steps;
    NSEvent* event = step(i ? kCGScrollPhaseChanged : kCGScrollPhaseBegan, 16,
                          12, 1000 + i / 120.0);
    const double way = event.directionInvertedFromDevice ? 1 : -1;
    const double x = event.scrollingDeltaX * way;
    const double y = event.scrollingDeltaY * way;
    const double gain = speed.GainFor(std::hypot(x, y), event.timestamp);
    expected.Offset(x * gain, y * gain);
    plain += std::hypot(x, y);
    EXPECT_TRUE(Pointer().hidden);
  }
  EXPECT_GE(steps, 4);
  const gfx::Point to = window->GetBounds().origin();
  EXPECT_NE(from, to);
  EXPECT_NEAR(to.x(), expected.x(), 1);
  EXPECT_NEAR(to.y(), expected.y(), 1);
  LOG(INFO) << "PipDrag points=" << plain << " moved="
            << std::hypot(to.x() - from.x(), to.y() - from.y());
  EXPECT_TRUE(Pointer().landings.empty());
  // The fingers lift: the pointer is in the middle of the video.
  const auto rest_in_middle = [&] {
    const gfx::PointF middle = gfx::RectF(window->GetBounds()).CenterPoint();
    EXPECT_FALSE(Pointer().hidden);
    ASSERT_EQ(Pointer().landings.size(), 1u);
    EXPECT_NEAR(Pointer().landings[0].x(), middle.x(), 1);
    EXPECT_NEAR(Pointer().landings[0].y(), middle.y(), 1);
    Pointer().landings.clear();
    TangentTestPointer.mouseLocation =
        NSMakePoint(NSMidX(native.frame), NSMidY(native.frame));
  };
  step(kCGScrollPhaseEnded, 0, 0, 1001);
  rest_in_middle();
  // As it is when macOS ends the gesture itself.
  step(kCGScrollPhaseBegan, -16, -12, 1002);
  EXPECT_TRUE(Pointer().hidden);
  step(kCGScrollPhaseCancelled, 0, 0, 1003);
  rest_in_middle();
  // A mouse moved in between has the pointer, and keeps it where it is.
  step(kCGScrollPhaseBegan, -16, -12, 1004);
  EXPECT_TRUE(Pointer().hidden);
  TangentTestPointer.mouseLocation =
      NSMakePoint(NSMidX(native.frame) + 5, NSMidY(native.frame));
  control_test::Frames(150);
  EXPECT_FALSE(Pointer().hidden);
  step(kCGScrollPhaseChanged, -16, -12, 1004.1);
  step(kCGScrollPhaseEnded, 0, 0, 1005);
  EXPECT_FALSE(Pointer().hidden);
  EXPECT_TRUE(Pointer().landings.empty());
  // The video closes under the fingers.
  TangentTestPointer.mouseLocation =
      NSMakePoint(NSMidX(native.frame), NSMidY(native.frame));
  step(kCGScrollPhaseBegan, -16, -12, 1006);
  EXPECT_TRUE(Pointer().hidden);
  ASSERT_TRUE(content::ExecJs(page, "document.exitPictureInPicture()"));
  EXPECT_TRUE(base::test::RunUntil([] { return !Pointer().hidden; }));
  EXPECT_TRUE(Pointer().landings.empty());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SidebarMuteTargetsVideoWithoutMutingTabOrOtherAudio) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const std::string space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const std::string tab =
      AddTab(host, true, embedded_test_server()->GetURL("/empty.html"));
  SelectSpace(space);
  SelectTab(tab);
  auto* page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  ASSERT_TRUE(content::ExecJs(page, R"JS(
    window.video = document.body.appendChild(document.createElement('video'));
    video.src = '/media/bigbuck.webm';
    window.audio = document.body.appendChild(new Audio('/extensions/long_audio.ogg'));
    video.loop = audio.loop = true;
    Promise.all([video.play(), audio.play()]).then(() => true);
  )JS"));
  auto* session = content::MediaSession::Get(page);
  auto can_mute = [&] {
    return std::ranges::contains(
        session->GetMediaSessionActionsSync(),
        media_session::mojom::MediaSessionAction::kSetMute);
  };
  auto control = [&](const char* action) {
    content::MediaSession::FlushObserversForTesting(page);
    base::DictValue event;
    event.Set("type", "media_control");
    event.Set("target", TabTargetJson(tab));
    event.Set("control", action);
    view_->OnGpuiEvent(EventJson(std::move(event)));
  };
  ASSERT_TRUE(base::test::RunUntil([&] {
    const auto info = session->GetMediaSessionInfoSync();
    return info->audio_video_states && info->audio_video_states->size() == 2 &&
           can_mute();
  }));
  control("mute");
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return session->GetMediaSessionInfoSync()->muted; }));
  EXPECT_EQ(true, content::EvalJs(
                      page, "video.muted && !audio.muted && !audio.paused"));
  EXPECT_FALSE(page->IsAudioMuted());

  // An unrelated element cannot change the mini-player's mute indicator.
  ASSERT_TRUE(
      content::ExecJs(page, "audio.muted = true; audio.muted = false;"));
  EXPECT_TRUE(session->GetMediaSessionInfoSync()->muted);
  control("unmute");
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return !session->GetMediaSessionInfoSync()->muted; }));
  EXPECT_EQ(true, content::EvalJs(page, "!video.muted && !audio.muted"));
  EXPECT_FALSE(page->IsAudioMuted());

  // Page controls feed back into the same indicator.
  ASSERT_TRUE(content::ExecJs(page, "video.muted = true;"));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return session->GetMediaSessionInfoSync()->muted; }));
  ASSERT_TRUE(content::ExecJs(page, R"JS(
    window.other = document.body.appendChild(document.createElement('video'));
    other.src = '/media/bigbuck.webm';
    other.play();
  )JS"));
  ASSERT_TRUE(base::test::RunUntil([&] { return !can_mute(); }));
  control("unmute");
  EXPECT_EQ(true, content::EvalJs(
                      page, "video.muted && !other.muted && !audio.muted"));
  EXPECT_FALSE(page->IsAudioMuted());
}

// X names a video after its whole post, with the post's line breaks.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SidebarPlayerShowsATitleOfSeveralLinesOnOne) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const std::string space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto url = embedded_test_server()->GetURL("/empty.html");
  const std::string tab = AddTab(host, true, url);
  SelectSpace(space);
  SelectTab(tab);
  auto* page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  // Paused, so that only the title differs between the pictures.
  ASSERT_TRUE(content::ExecJs(page, R"JS(
    (async () => {
      window.video = document.body.appendChild(document.createElement('video'));
      video.src = '/media/bigbuck.webm';
      video.volume = 0.00001;
      await video.play();
      video.pause();
    })()
  )JS"));
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  const auto level = window.level;
  window.level = NSFloatingWindowLevel;
  [window orderFront:nil];
  control_test::ChromeControl controls(
      view_, NSProcessInfo.processInfo.environment[@"TANGENT_MEDIA_CAPTURE"]);
  control_test::Find(window, @"Address");  // Turns accessibility on.
  auto name = [&](const std::string& title, NSString* shown) {
    ASSERT_TRUE(content::ExecJs(
        page, content::JsReplace(
                  "navigator.mediaSession.metadata = "
                  "new MediaMetadata({title: $1}); true",
                  title)));
    content::MediaSession::FlushObserversForTesting(page);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return control_test::Find(window, shown) != nil; }))
        << title;
  };
  NSString* const label = @"Go to He rang the old shop. \"They asked about all "
                          @"100 cameras? And I told them no.\"";
  // The card's own part of the window, with the pointer on its Play button.
  auto picture = [&](NSString* shot, NSString* card) -> NSBitmapImageRep* {
    const NSRect play =
        [control_test::Find(window, @"Play") accessibilityFrame];
    EXPECT_FALSE(NSIsEmptyRect(play));
    controls.Move(NSMakePoint(NSMidX(play), NSMidY(play)), 700);
    const NSRect rect = [control_test::Find(window, card) accessibilityFrame];
    EXPECT_GT(NSHeight(rect), 80) << "the card is open";
    return control_test::Cut(controls.Save(shot), window, rect);
  };
  ASSERT_NO_FATAL_FAILURE(
      name("He rang the old shop. \"They asked about all 100 cameras? And I "
           "told them no.\"",
           label));
  NSBitmapImageRep* one_line =
      control_test::AtRest([&] { return picture(@"one-line", label); });
  ASSERT_TRUE(one_line);
  ASSERT_NO_FATAL_FAILURE(name("Something else", @"Go to Something else"));
  EXPECT_GT(control_test::DifferenceOnceUnlike(
                one_line,
                [&] { return picture(@"other", @"Go to Something else"); }),
            60)
      << "the picture shows the title";
  ASSERT_NO_FATAL_FAILURE(
      name("He rang the old shop.\n\n\"They asked about all 100 cameras?\r\n"
           "And I told them no.\"",
           label));
  EXPECT_LE(control_test::DifferenceOnceLike(
                one_line, [&] { return picture(@"several-lines", label); }),
            4);

  // The title still leads to its tab.
  const std::string elsewhere = AddTab(host, true, url);
  SelectTab(elsewhere);
  ASSERT_NE(service_->DisplayedContents(view_->viewport_id()), page);
  const NSRect card = [control_test::Find(window, label) accessibilityFrame];
  ASSERT_FALSE(NSIsEmptyRect(card));
  controls.Move(NSMakePoint(NSMinX(card) + 50, NSMidY(card)), 700);
  const NSRect open = [control_test::Find(window, label) accessibilityFrame];
  const NSPoint title = NSMakePoint(NSMinX(open) + 30, NSMaxY(open) - 17);
  controls.Drag(title, title, 1, [](int) {});
  EXPECT_TRUE(base::test::RunUntil([&] {
    return service_->DisplayedContents(view_->viewport_id()) == page;
  }));
  window.level = level;
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PipControlsStayCenteredWhenSeekReturns) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const std::string space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const std::string tab =
      AddTab(host, true, embedded_test_server()->GetURL("/empty.html"));
  SelectSpace(space);
  SelectTab(tab);
  auto* page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  {
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting pip_window(
        "PictureInPictureWindow");
    ASSERT_TRUE(content::ExecJs(page, R"JS(
      (async () => {
        const video = document.body.appendChild(document.createElement('video'));
        video.src = '/media/bigbuck.webm';
        await video.play();
      })()
    )JS"));
    ASSERT_TRUE(content::ExecJs(
        page, "document.querySelector('video').requestPictureInPicture()"));
  }
  auto* controller = content::PictureInPictureWindowController::
      GetOrCreateVideoPictureInPictureController(page);
  auto* window = static_cast<VideoOverlayWindowViews*>(
      controller->GetWindowForTesting());
  ASSERT_TRUE(window);
  window->SetSize(gfx::Size(465, 262));
  window->OnUpdateControlsBounds();
  auto* back = window->replay_10_seconds_button_for_testing();
  auto* forward = window->forward_10_seconds_button_for_testing();
  auto* play = window->play_pause_controls_view_for_testing();
  auto* minimize = window->minimize_button_for_testing();
  auto* to_tab = window->back_to_tab_button_for_testing();
  auto* close = window->close_button_for_testing();
  auto* captions = window->live_caption_button_for_testing();
  auto* mute = window->toggle_mute_button_for_testing();
  ASSERT_TRUE(mute);
  const auto center = gfx::Rect(window->GetBounds().size()).CenterPoint();
  EXPECT_EQ(center, play->bounds().CenterPoint());
  EXPECT_EQ(close->bounds().CenterPoint().x(),
            captions->bounds().CenterPoint().x());
  EXPECT_EQ(to_tab->bounds().CenterPoint().x(),
            mute->bounds().CenterPoint().x());
  EXPECT_EQ(minimize->bounds().CenterPoint().y(),
            window->origin_for_testing()->bounds().CenterPoint().y());

  // Live playback collapses both seek buttons to zero size. The very first
  // layout after returning to recorded media must place them symmetrically.
  window->SetMediaPosition({1, base::TimeDelta::Max(), base::Seconds(0), false});
  EXPECT_TRUE(back->size().IsEmpty());
  window->SetMediaPosition({1, base::Seconds(60), base::Seconds(0), false});
  ASSERT_FALSE(back->size().IsEmpty());
  EXPECT_EQ(center.y(), back->bounds().CenterPoint().y());
  EXPECT_EQ(center.y(), forward->bounds().CenterPoint().y());
  EXPECT_EQ(center.x() - back->bounds().CenterPoint().x(),
            forward->bounds().CenterPoint().x() - center.x());

  // Centering a button alone cannot catch a baseline-aligned minimize glyph.
  auto check_ink = [](views::ImageButton* button) {
    SCOPED_TRACE(button->GetClassName());
    const auto image = button->GetImage(views::Button::STATE_NORMAL);
    ASSERT_FALSE(image.isNull());
    for (int scale : {1, 2}) {
      const auto& pixels = image.GetRepresentation(scale).GetBitmap();
      gfx::Rect ink;
      for (int y = 0; y < pixels.height(); ++y) {
        for (int x = 0; x < pixels.width(); ++x) {
          if (SkColorGetA(pixels.getColor(x, y)) > 32) {
            ink.Union(gfx::Rect(x, y, 1, 1));
          }
        }
      }
      ASSERT_FALSE(ink.IsEmpty());
      EXPECT_NEAR(ink.x(), pixels.width() - ink.right(), scale);
      EXPECT_NEAR(ink.y(), pixels.height() - ink.bottom(), scale);
    }
  };
  check_ink(minimize);
  check_ink(to_tab);
  check_ink(close);
  check_ink(back);
  check_ink(forward);
  check_ink(captions);
  check_ink(mute);
  window->SetMediaMuted(true);
  check_ink(mute);
  window->SetPlaybackState(content::VideoOverlayWindow::kPlaying);
  check_ink(play);

  window->SetSize(gfx::Size(284, 160));
  window->OnUpdateControlsBounds();
  EXPECT_LE(play->bounds().bottom(), window->progress_view_for_testing()->y());
  EXPECT_EQ(play->bounds().CenterPoint().y(), back->bounds().CenterPoint().y());
  ASSERT_TRUE(content::ExecJs(page, "document.exitPictureInPicture()"));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PipMuteTracksOnlyThePresentedPlayer) {
  ASSERT_TRUE(embedded_test_server()->Start());
  const std::string space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const std::string tab = AddTab(
      host, true, embedded_test_server()->GetURL("/empty.html"));
  SelectSpace(space);
  SelectTab(tab);
  auto *page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  ASSERT_TRUE(content::ExecJs(page, R"JS(
    async function video() {
      const v = document.body.appendChild(document.createElement('video'));
      v.preload = 'auto';
      await new Promise((resolve, reject) => {
        v.onloadeddata = resolve;
        v.onerror = () => reject(v.error.message);
        v.src = '/media/bigbuck.webm';
      });
      return v;
    }
    (async () => {
      window.first = await video();
      window.second = await video();
    })()
  )JS"));
  {
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting pip_window(
        "PictureInPictureWindow");
    ASSERT_TRUE(content::ExecJs(page, "first.requestPictureInPicture()"));
  }
  auto *pip = content::PictureInPictureWindowController::
      GetOrCreateVideoPictureInPictureController(page);
  ASSERT_TRUE(pip);
  EXPECT_FALSE(pip->GetMuteStatus());
  pip->RequestMute(true);
  ASSERT_TRUE(base::test::RunUntil([&] { return pip->GetMuteStatus(); }));
  EXPECT_EQ(true, content::EvalJs(page, "first.muted && !second.muted"));
  EXPECT_FALSE(page->IsAudioMuted());
  ASSERT_TRUE(content::ExecJs(page, "second.muted = true; second.muted = false;"));
  EXPECT_EQ(true, content::EvalJs(page, "first.muted && !second.muted"));
  EXPECT_TRUE(pip->GetMuteStatus());
  pip->RequestMute(!pip->GetMuteStatus());
  ASSERT_TRUE(base::test::RunUntil([&] { return !pip->GetMuteStatus(); }));
  EXPECT_EQ(true, content::EvalJs(page, "!first.muted && !second.muted"));
  EXPECT_FALSE(page->IsAudioMuted());
  // The original host stays active. Returning to its page, even across
  // strips, hands playback back to the inline element.
  const auto other_space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser* other_host = AddBoundSpace(other_space);
  ASSERT_TRUE(other_host);
  const auto other_tab = AddTab(other_host, true);
  SelectSpace(other_space);
  SelectTab(other_tab);
  auto* sibling = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(sibling && sibling != page);
  EXPECT_EQ(host->tab_strip_model()->GetActiveWebContents(), page);
  EXPECT_EQ(true, content::EvalJs(page, "document.pictureInPictureElement === first"));
  SelectSpace(space);
  SelectTab(tab);
  ASSERT_TRUE(base::test::RunUntil([&] { return !page->HasPictureInPictureVideo(); }));
  EXPECT_EQ(other_host->tab_strip_model()->GetActiveWebContents(), sibling);

}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       FullscreenUsesViewportAndKeepsFramesFlowing) {
  const std::string space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const std::string tab = AddTab(host, true, GURL(
      "data:text/html,<!doctype html><body style='height:9000px'>"
      "<div id='player' style='background:green'>Player</div>"));
  const std::string other = AddTab(host, false);
  SelectSpace(space);
  SelectTab(tab);
  auto *page = service_->DisplayedContents(view_->viewport_id());
  ASSERT_TRUE(page);
  ASSERT_TRUE(content::WaitForLoadStop(page));
  auto *presenter = ExclusiveAccessManager::From(view_->browser())
                        ->fullscreen_controller();
  auto *owner = ExclusiveAccessManager::From(host)->fullscreen_controller();
  auto *frame = page->GetPrimaryMainFrame();
  ASSERT_TRUE(page->GetDelegate()->CanEnterFullscreenModeForTab(frame));
  ASSERT_TRUE(presenter->CanEnterFullscreenModeForTab(frame));
  ASSERT_FALSE(owner->CanEnterFullscreenModeForTab(frame));
  auto *hidden = BrowserView::GetBrowserViewForBrowser(host)->GetWidget();
  ASSERT_FALSE(hidden->IsVisible());

  surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting exit_hint(
      "SubtleNotificationView");
  for (int cycle = 1; cycle <= 2; ++cycle) {
    SCOPED_TRACE(cycle);
    ASSERT_TRUE(content::ExecJs(page, "player.requestFullscreen()"));
    base::test::TestFuture<void> entered;
    presenter->RunOrDeferUntilTransitionIsComplete(entered.GetCallback());
    ASSERT_TRUE(entered.Wait());
    EXPECT_EQ(presenter->exclusive_access_tab(), page);
    EXPECT_TRUE(view_->IsFullscreen());
    EXPECT_TRUE(page->IsFullscreen());
    EXPECT_FALSE(owner->IsWindowFullscreenForTabOrPending());
    EXPECT_FALSE(hidden->IsVisible());

    ASSERT_TRUE(content::ExecJs(page, "document.exitFullscreen()"));
    base::test::TestFuture<void> exited;
    presenter->RunOrDeferUntilTransitionIsComplete(exited.GetCallback());
    ASSERT_TRUE(exited.Wait());
    EXPECT_FALSE(view_->IsFullscreen());
    EXPECT_FALSE(page->IsFullscreen());
    EXPECT_FALSE(hidden->IsVisible());
    ASSERT_EQ(service_->DisplayedContents(view_->viewport_id()), page);
    EXPECT_EQ(page->GetVisibility(), content::Visibility::VISIBLE);
    content::RenderFrameSubmissionObserver frames(page);
    const int css_offset = 100 * cycle;
    ASSERT_TRUE(content::ExecJs(page, content::JsReplace(
        "window.scrollTo(0, $1)", css_offset)));
    EXPECT_EQ(css_offset, content::EvalJs(page, "window.scrollY"));
    // Chromium's frame metadata is in physical pixels, including on Retina.
    const float scale = page->GetRenderWidgetHostView()->GetDeviceScaleFactor();
    frames.WaitForScrollOffset(gfx::PointF(0, css_offset * scale));
  }
  SelectTab(other);
  EXPECT_FALSE(page->GetDelegate()->CanEnterFullscreenModeForTab(frame));
  ExpectSystemInvariants();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       PasskeyQrDialogUsesPresentingPaneWithOwnerDelegate) {
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_TRUE(host);
  const std::string active = AddTab(host, /*foreground=*/true);
  const std::string other = AddTab(host, /*foreground=*/false);
  SelectSpace(space_id);
  SelectTab(active);
  auto *transplant = view_->transplant_controller();
  auto check_flow = [&](int index) {
    SCOPED_TRACE(index);
    auto *page = transplant->pane_contents(index);
    ASSERT_TRUE(page);
    ASSERT_TRUE(content::WaitForLoadStop(page));
    auto *pane = transplant->StockDialogHostFor(page);
    ASSERT_TRUE(pane);

    // Browser::SetAsDelegate can assign the physical owner's delegate on
    // insertion. The modal manager reparents again after Widget::Init.
    auto *manager =
        web_modal::WebContentsModalDialogManager::FromWebContents(page);
    ASSERT_TRUE(manager);
    manager->SetDelegate(BrowserWindowModalDialogDelegate::From(host));
    EXPECT_EQ(manager->delegate()->GetWebContentsModalDialogHost(page), pane);

    using Model = AuthenticatorRequestDialogModel;
    using Transport = Model::Mechanism::Transport;
    auto model = base::MakeRefCounted<Model>(page->GetPrimaryMainFrame());
    model->relying_party_id = "example.test";
    model->cable_qr_string = "fido://qrcode";
    model->mechanisms.emplace_back(Transport(AuthenticatorTransport::kHybrid),
                                   u"Phone", kMobileIcon, base::DoNothing());
    model->mechanisms.emplace_back(
        Transport(AuthenticatorTransport::kUsbHumanInterfaceDevice),
        u"Security key", kSecurityKeyIcon, base::DoNothing());
    const std::string name = "AuthenticatorRequestDialogView";
    surfaces::SurfaceAudit::ScopedExpectedUnownedForTesting expected(name);
    model->SetStep(Model::Step::kPasskeyAutofill);
    EXPECT_FALSE(page->ShouldIgnoreInputEventsForTesting());
    for (auto step : {Model::Step::kMechanismSelection,
                      Model::Step::kCableV2QRCode}) {
      SCOPED_TRACE(static_cast<int>(step));
      model->SetStep(step);
      // Chromium's queue can go idle before AppKit attaches or orders
      // the sheet. Wait for its native presentation, including the pane.
      gfx::Rect dialog_bounds;
      gfx::Rect page_bounds;
      const bool visible = base::test::RunUntil([&] {
        NSWindow *window =
            view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
        page_bounds = transplant->pane_host_view(index)->GetBoundsInScreen();
        for (NSWindow *child in window.childWindows) {
          auto *widget =
              views::Widget::GetWidgetForNativeWindow(gfx::NativeWindow(child));
          if (!widget || widget->GetName() != name) {
            continue;
          }
          dialog_bounds = widget->GetWindowBoundsInScreen();
          if (child.isVisible && !dialog_bounds.IsEmpty() &&
              page_bounds.Contains(dialog_bounds.CenterPoint()) &&
              std::abs(dialog_bounds.CenterPoint().x() -
                       page_bounds.CenterPoint().x()) <= 2) {
            return true;
          }
        }
        return false;
      });
      EXPECT_TRUE(visible) << "Expected a visible blocking dialog centered over "
                           << page_bounds.ToString() << ", got "
                           << dialog_bounds.ToString();
      EXPECT_TRUE(manager->IsDialogActive());
      EXPECT_TRUE(page->ShouldIgnoreInputEventsForTesting());
    }
    model->SetStep(Model::Step::kClosed);
    base::RunLoop().RunUntilIdle();
    EXPECT_FALSE(manager->IsDialogActive());
    EXPECT_FALSE(page->ShouldIgnoreInputEventsForTesting());
  };
  check_flow(0);

  // A pending request in the other pane must follow that exact tab.
  view_->HandleSplitCreateForTesting(TabTarget(other));
  base::RunLoop().RunUntilIdle();
  const auto *split = ExpectSplit(space_id, active, other, active, host);
  ASSERT_TRUE(split);
  check_flow(1 - split->active_pane);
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

}  // namespace tangent::presentation_test
