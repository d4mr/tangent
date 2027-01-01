// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Document Picture-in-Picture (e.g. Google Meet) and Auto-PiP permission card
// visual and layout contracts, with optional PNG render capture when
// TANGENT_DOC_PIP_RENDERS_DIR is set.

#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#include <dlfcn.h>

#include <cstdlib>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/run_loop.h"
#include "base/strings/sys_string_conversions.h"
#include "base/test/run_until.h"
#include "base/threading/thread_restrictions.h"
#include "chrome/browser/picture_in_picture/auto_pip_setting_overlay_view.h"
#include "chrome/browser/picture_in_picture/auto_pip_setting_view.h"
#include "chrome/browser/picture_in_picture/picture_in_picture_window_manager.h"
#include "chrome/browser/ui/views/frame/browser_view.h"
#include "chrome/browser/ui/views/frame/picture_in_picture_browser_frame_view.h"
#include "chrome/browser/ui/views/overlay/constants.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/test/browser_test_utils.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/pip_fingers_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_document_pip_views.h"
#include "tangent/browser/ui/views/tangent_pip_motion.h"
#include "ui/views/bubble/bubble_border.h"
#include "ui/views/controls/button/button.h"
#include "ui/views/test/button_test_api.h"
#include "ui/views/view_utils.h"
#include "ui/views/widget/widget.h"
#include "url/gurl.h"

namespace tangent::presentation_test {
namespace {

constexpr char kMeetMockPageHtml[] = R"HTML(
<!doctype html>
<html>
<head><meta charset="utf-8"><title>Meet</title></head>
<body style="margin:0;background:#0f1014;color:#fff;font-family:-apple-system,sans-serif;">
  <button id="open">Open PiP</button>
  <script>
    window.openDocPip = async (width, height) => {
      const pipWin = await documentPictureInPicture.requestWindow({width, height});
      pipWin.document.body.style.cssText =
        'margin:0;height:100vh;background:#111216;display:flex;flex-direction:column;' +
        'justify-content:space-between;padding:12px 14px 14px;box-sizing:border-box;' +
        'font-family:-apple-system,BlinkMacSystemFont,sans-serif;color:#fff;overflow:hidden;';
      pipWin.document.body.innerHTML = `
        <div style="flex:1;position:relative;border-radius:14px;overflow:hidden;
          background:radial-gradient(circle at 52% 38%, #47413c 0%, #242126 52%, #15151a 100%);
          border:1px solid rgba(255,255,255,0.08);display:flex;align-items:center;justify-content:center;">
          <div style="width:92px;height:92px;border-radius:46px;
            background:linear-gradient(145deg,#6f86ff,#3b56c4);
            display:flex;align-items:center;justify-content:center;
            font-size:32px;font-weight:600;letter-spacing:-0.02em;
            box-shadow:0 10px 28px rgba(0,0,0,0.45);">DC</div>
          <div style="position:absolute;left:12px;bottom:10px;padding:4px 10px;
            border-radius:999px;background:rgba(12,13,18,0.68);
            border:1px solid rgba(255,255,255,0.12);font-size:12.5px;font-weight:500;">
            Deformer CR
          </div>
          <div style="position:absolute;top:10px;right:10px;padding:3px 8px;
            border-radius:999px;background:rgba(239,68,68,0.88);
            font-size:10.5px;font-weight:600;letter-spacing:0.04em;">LIVE</div>
        </div>
        <div style="display:flex;align-items:center;justify-content:center;gap:10px;padding-top:12px;">
          <div style="width:40px;height:40px;border-radius:20px;background:#262830;border:1px solid rgba(255,255,255,0.08);display:flex;align-items:center;justify-content:center;font-size:15px;">&#127908;</div>
          <div style="width:40px;height:40px;border-radius:20px;background:#262830;border:1px solid rgba(255,255,255,0.08);display:flex;align-items:center;justify-content:center;font-size:15px;">&#127909;</div>
          <div style="width:40px;height:40px;border-radius:20px;background:#262830;border:1px solid rgba(255,255,255,0.08);display:flex;align-items:center;justify-content:center;font-size:15px;">&#8679;</div>
          <div style="width:40px;height:40px;border-radius:20px;background:#262830;border:1px solid rgba(255,255,255,0.08);display:flex;align-items:center;justify-content:center;font-size:15px;">&#9995;</div>
          <div style="width:52px;height:40px;border-radius:20px;background:#dc3b33;display:flex;align-items:center;justify-content:center;font-size:15px;font-weight:700;">&#10005;</div>
        </div>`;
      return true;
    };
  </script>
</body>
</html>
)HTML";

void CaptureWindowToPngIfRequested(NSWindow* window,
                                   const std::string& filename) {
  const char* dir = std::getenv("TANGENT_DOC_PIP_RENDERS_DIR");
  if (!dir || !*dir || !window) {
    return;
  }

  using Capture = CGImageRef (*)(CGRect, CGWindowListOption, CGWindowID,
                                 CGWindowImageOption);
  static auto capture =
      reinterpret_cast<Capture>(dlsym(RTLD_DEFAULT, "CGWindowListCreateImage"));
  if (!capture) {
    return;
  }

  // Pump Cocoa/compositor frames so layers and shadows settle before capture.
  base::RunLoop pump;
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, pump.QuitClosure(), base::Milliseconds(350));
  pump.Run();

  // Capture the on-screen region around the window so rounded corners, drop
  // shadow, and any child bubble widgets (AutoPipSettingView) composite
  // accurately on the offscreen display.
  const NSRect frame = [window frame];
  const CGFloat primary_h =
      NSScreen.screens.count > 0 ? NSHeight(NSScreen.screens.firstObject.frame)
                                 : 0;
  const CGRect rect =
      CGRectMake(frame.origin.x - 16,
                 primary_h - NSMaxY(frame) - 16,
                 frame.size.width + 32,
                 frame.size.height + 32);
  CGImageRef cg = capture(rect, kCGWindowListOptionOnScreenOnly,
                          kCGNullWindowID, kCGWindowImageBestResolution);
  if (!cg) {
    return;
  }

  NSBitmapImageRep* rep = [[NSBitmapImageRep alloc] initWithCGImage:cg];
  CGImageRelease(cg);
  NSData* png = [rep representationUsingType:NSBitmapImageFileTypePNG
                                  properties:@{}];
  if (!png) {
    return;
  }

  base::ScopedAllowBlockingForTesting allow;
  const base::FilePath out_dir(dir);
  base::CreateDirectory(out_dir);
  const base::FilePath out_path = out_dir.AppendASCII(filename);
  [png writeToFile:base::SysUTF8ToNSString(out_path.value()) atomically:YES];
}

class TangentDocumentPipTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    embedded_test_server()->RegisterRequestHandler(
        base::BindRepeating(&TangentDocumentPipTest::ServePage));
    ASSERT_TRUE(embedded_test_server()->Start());

    ASSERT_TRUE(content::NavigateToURL(
        contents(), embedded_test_server()->GetURL("/meet")));
  }

  static std::unique_ptr<net::test_server::HttpResponse> ServePage(
      const net::test_server::HttpRequest& request) {
    if (request.relative_url != "/meet") {
      return nullptr;
    }
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    response->set_content_type("text/html; charset=utf-8");
    response->set_content(kMeetMockPageHtml);
    return response;
  }

  content::WebContents* contents() {
    return browser()->tab_strip_model()->GetActiveWebContents();
  }

  PictureInPictureBrowserFrameView* OpenDocPipFrom(
      content::WebContents* opener,
      int width,
      int height) {
    const std::string js =
        base::StringPrintf("window.openDocPip(%d, %d)", width, height);
    EXPECT_EQ(true, content::EvalJs(opener, js));
    content::WebContents* pip_contents = nullptr;
    EXPECT_TRUE(base::test::RunUntil([&] {
      pip_contents =
          PictureInPictureWindowManager::GetInstance()->GetChildWebContents();
      return pip_contents != nullptr;
    }));
    if (!pip_contents) {
      return nullptr;
    }
    auto* browser_view = BrowserView::GetBrowserViewForNativeWindow(
        pip_contents->GetTopLevelNativeWindow());
    EXPECT_NE(browser_view, nullptr);
    if (!browser_view) {
      return nullptr;
    }
    return views::AsViewClass<PictureInPictureBrowserFrameView>(
        browser_view->browser_widget()->GetFrameView());
  }

  PictureInPictureBrowserFrameView* OpenDocPip(int width, int height) {
    return OpenDocPipFrom(contents(), width, height);
  }

  // One in the middle of the screen, never near an edge: a window dragged over
  // it lands on the next screen, which may be the one a person is looking at.
  views::Widget* OpenInTheMiddle() {
    PictureInPictureWindowManager::GetInstance()->ClearCachedBounds();
    auto* frame = OpenDocPip(360, 260);
    if (!frame) {
      return nullptr;
    }
    views::Widget* window = frame->GetWidget();
    const gfx::Point middle =
        window->GetWorkAreaBoundsInScreen().CenterPoint();
    window->SetBounds(gfx::Rect(middle.x() - 180, middle.y() - 150, 360, 300));
    EXPECT_TRUE(content::WaitForRenderFrameReady(
        PipPage()->GetPrimaryMainFrame()));
    control_test::Frames(400);
    return window;
  }

  static content::WebContents* PipPage() {
    return PictureInPictureWindowManager::GetInstance()->GetChildWebContents();
  }
};

IN_PROC_BROWSER_TEST_F(TangentDocumentPipTest,
                       DocumentPipMatchesTangentGlassChromeAndRenders) {
  auto* pip_frame = OpenDocPip(440, 320);
  ASSERT_NE(pip_frame, nullptr);
  pip_frame->SetWindowTitleForTesting(u"meet.google.com");
  pip_frame->GetWidget()->LayoutRootViewIfNecessary();

  // Top bar height and button geometry match Tangent's Video PiP metrics.
  EXPECT_EQ(pip_frame->GetTopAreaHeight(), tangent::kTangentDocPipTopBarHeight);

  views::View* back_to_tab = pip_frame->GetBackToTabButtonForTesting();
  views::View* close_btn = pip_frame->GetCloseButtonForTesting();
  ASSERT_NE(back_to_tab, nullptr);
  ASSERT_NE(close_btn, nullptr);
  EXPECT_EQ(back_to_tab->width(), tangent::kTangentDocPipActionSize);
  EXPECT_EQ(back_to_tab->height(), tangent::kTangentDocPipActionSize);
  EXPECT_EQ(close_btn->width(), tangent::kTangentDocPipActionSize);
  EXPECT_EQ(close_btn->height(), tangent::kTangentDocPipActionSize);

  const gfx::Rect back_bounds = pip_frame->GetBackToTabControlsBounds();
  const gfx::Rect close_bounds = pip_frame->GetCloseControlsBounds();
  EXPECT_EQ(close_bounds.x() - back_bounds.right(),
            tangent::kTangentDocPipActionSpacing);
  EXPECT_EQ(pip_frame->width() - close_bounds.right(),
            tangent::kTangentDocPipHorizontalInset);
  EXPECT_FALSE(pip_frame->GetLocationIconViewBounds().Intersects(back_bounds));

  // macOS NSWindow carries Tangent's continuous 14pt rounding and floating
  // popup traits (matching VideoOverlayWindowNativeWidgetMac).
  NSWindow* ns_window =
      pip_frame->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_NE(ns_window, nil);
  EXPECT_FALSE([ns_window isOpaque]);
  EXPECT_TRUE([ns_window hasShadow]);
  EXPECT_TRUE([[ns_window accessibilitySubrole]
      isEqualToString:NSAccessibilityUnknownSubrole]);
  CALayer* content_layer = [[ns_window contentView] layer];
  ASSERT_NE(content_layer, nil);
  EXPECT_FLOAT_EQ(content_layer.cornerRadius, kTangentPipCornerRadius);
  EXPECT_TRUE(
      [content_layer.cornerCurve isEqualToString:kCACornerCurveContinuous]);

  // Pump once so initial navigation settles, size to realistic Meet PiP
  // dimensions, set the origin label, and capture the active window.
  pip_frame->GetWidget()->SetSize(gfx::Size(460, 340));
  {
    base::RunLoop settle;
    base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE, settle.QuitClosure(), base::Milliseconds(250));
    settle.Run();
  }
  pip_frame->SetWindowTitleForTesting(u"meet.google.com");
  pip_frame->GetWidget()->LayoutRootViewIfNecessary();
  CaptureWindowToPngIfRequested(ns_window, "doc_pip_active.png");

  // Also render the Auto-PiP permission prompt card over the live Document PiP
  // window and verify its three actions (Allow, Allow this time, Don't allow).
  std::optional<AutoPipSettingView::UiResult> chosen;
  auto overlay = std::make_unique<AutoPipSettingOverlayView>(
      base::BindOnce(
          [](std::optional<AutoPipSettingView::UiResult>* out,
             AutoPipSettingView::UiResult result) { *out = result; },
          &chosen),
      GURL("https://meet.google.com/abc-defg-hij"),
      pip_frame->GetLocationIconView()->parent()->parent(),
      views::BubbleBorder::TOP_CENTER);
  auto* overlay_ptr = pip_frame->AddChildView(std::move(overlay));
  const gfx::Rect full = pip_frame->GetLocalBounds();
  overlay_ptr->SetBoundsRect(
      gfx::Rect(0, pip_frame->GetTopAreaHeight(), full.width(),
                full.height() - pip_frame->GetTopAreaHeight()));
  overlay_ptr->ShowBubble(pip_frame->GetWidget()->GetNativeView());

  ASSERT_TRUE(base::test::RunUntil([&] {
    auto* view = overlay_ptr->get_view_for_testing();
    return view && view->GetWidget() && view->GetWidget()->IsVisible();
  }));

  CaptureWindowToPngIfRequested(ns_window, "doc_pip_autopip_prompt.png");

  auto* setting_view = overlay_ptr->get_view_for_testing();
  ASSERT_NE(setting_view, nullptr);
  EXPECT_EQ(setting_view->get_origin_text_for_testing(), u"meet.google.com");

  // Pressing Allow delivers kAllowOnEveryVisit and hides the overlay.
  setting_view->simulate_button_press_for_testing(
      AutoPipSettingView::UiResult::kAllowOnEveryVisit);
  base::RunLoop().RunUntilIdle();
  ASSERT_TRUE(chosen.has_value());
  EXPECT_EQ(*chosen, AutoPipSettingView::UiResult::kAllowOnEveryVisit);
  EXPECT_FALSE(overlay_ptr->GetVisible());

  // Cleanly close the Document PiP window before test teardown.
  PictureInPictureWindowManager::GetInstance()->ExitPictureInPicture();
  base::RunLoop().RunUntilIdle();
}

IN_PROC_BROWSER_TEST_F(TangentDocumentPipTest,
                       AutoPipCardHandlesAllowOnceAndBlockInNarrowWindow) {
  PictureInPictureWindowManager::GetInstance()->ClearCachedBounds();
  auto* pip_frame = OpenDocPip(320, 260);
  ASSERT_NE(pip_frame, nullptr);
  pip_frame->GetWidget()->SetSize(gfx::Size(320, 280));
  pip_frame->SetWindowTitleForTesting(u"meet.google.com");
  pip_frame->GetWidget()->LayoutRootViewIfNecessary();

  // Origin pill must never collide with the right-side glass controls even at
  // narrow width.
  EXPECT_FALSE(pip_frame->GetLocationIconViewBounds().Intersects(
      pip_frame->GetBackToTabControlsBounds()));

  auto run_choice = [&](AutoPipSettingView::UiResult expected,
                        const std::string& capture_name) {
    std::optional<AutoPipSettingView::UiResult> chosen;
    auto overlay = std::make_unique<AutoPipSettingOverlayView>(
        base::BindOnce(
            [](std::optional<AutoPipSettingView::UiResult>* out,
               AutoPipSettingView::UiResult result) { *out = result; },
            &chosen),
        GURL("https://meet.google.com/abc-defg-hij"),
        pip_frame->GetLocationIconView()->parent()->parent(),
        views::BubbleBorder::TOP_CENTER);
    auto* overlay_ptr = pip_frame->AddChildView(std::move(overlay));
    const gfx::Rect full = pip_frame->GetLocalBounds();
    overlay_ptr->SetBoundsRect(
        gfx::Rect(0, pip_frame->GetTopAreaHeight(), full.width(),
                  full.height() - pip_frame->GetTopAreaHeight()));
    overlay_ptr->ShowBubble(pip_frame->GetWidget()->GetNativeView());

    ASSERT_TRUE(base::test::RunUntil([&] {
      auto* view = overlay_ptr->get_view_for_testing();
      return view && view->GetWidget() && view->GetWidget()->IsVisible();
    }));

    if (!capture_name.empty()) {
      pip_frame->SetWindowTitleForTesting(u"meet.google.com");
      pip_frame->GetWidget()->LayoutRootViewIfNecessary();
      CaptureWindowToPngIfRequested(
          pip_frame->GetWidget()->GetNativeWindow().GetNativeNSWindow(),
          capture_name);
    }

    overlay_ptr->get_view_for_testing()->simulate_button_press_for_testing(
        expected);
    base::RunLoop().RunUntilIdle();
    ASSERT_TRUE(chosen.has_value());
    EXPECT_EQ(*chosen, expected);
    EXPECT_FALSE(overlay_ptr->GetVisible());
    pip_frame->RemoveChildViewT(overlay_ptr);
  };

  run_choice(AutoPipSettingView::UiResult::kAllowOnce, "doc_pip_narrow_autopip.png");
  run_choice(AutoPipSettingView::UiResult::kBlock, "");

  PictureInPictureWindowManager::GetInstance()->ExitPictureInPicture();
  base::RunLoop().RunUntilIdle();
}

// Google Meet's window goes with two fingers as the video's does, and as far.
IN_PROC_BROWSER_TEST_F(TangentDocumentPipTest, TwoFingersMoveAndPinchResizes) {
  views::Widget* window = OpenInTheMiddle();
  ASSERT_TRUE(window);
  control_test::PipFingers fingers(
      window->GetNativeWindow().GetNativeNSWindow());
  // On the bar there is no page to ask, so it goes at the first step.
  for (const bool on_bar : {true, false}) {
    SCOPED_TRACE(on_bar ? "bar" : "page");
    fingers.Point(0, on_bar ? -130 : 20);
    PipDragSpeed speed = PipDragSpeed::OfThisMac();
    gfx::PointF expected(window->GetWindowBoundsInScreen().origin());
    const int way = on_bar ? 1 : -1;
    const double start = on_bar ? 1000 : 2000;
    for (int i = 0; i < 6; ++i) {
      NSEvent* event =
          fingers.Step(i ? kCGScrollPhaseChanged : kCGScrollPhaseBegan,
                       8 * way, 6 * way, start + i / 120.0);
      const double sign = event.directionInvertedFromDevice ? 1 : -1;
      const double x = event.scrollingDeltaX * sign;
      const double y = event.scrollingDeltaY * sign;
      const double gain = speed.GainFor(std::hypot(x, y), event.timestamp);
      expected.Offset(x * gain, y * gain);
      if (on_bar) {
        EXPECT_TRUE(fingers.hidden());
      }
    }
    // Nothing is lost while the page is asked.
    EXPECT_TRUE(base::test::RunUntil([&] {
      const gfx::Point at = window->GetWindowBoundsInScreen().origin();
      return std::abs(at.x() - expected.x()) <= 1 &&
             std::abs(at.y() - expected.y()) <= 1;
    })) << window->GetWindowBoundsInScreen().ToString()
        << " expected " << expected.ToString();
    EXPECT_TRUE(fingers.hidden());
    fingers.Step(kCGScrollPhaseEnded, 0, 0, start + 1);
    EXPECT_FALSE(fingers.hidden());
    const gfx::PointF middle =
        gfx::RectF(window->GetWindowBoundsInScreen()).CenterPoint();
    ASSERT_EQ(fingers.landings().size(), 1u);
    EXPECT_NEAR(fingers.landings()[0].x(), middle.x(), 1);
    EXPECT_NEAR(fingers.landings()[0].y(), middle.y(), 1);
    fingers.landings().clear();
  }

  fingers.Point(0, 20);
  const gfx::Rect before = window->GetWindowBoundsInScreen();
  fingers.Pinch(kCGGesturePhaseBegan, 0.1);
  fingers.Pinch(kCGGesturePhaseChanged, 0.1);
  fingers.Pinch(kCGGesturePhaseEnded, 0);
  const gfx::Rect after = window->GetWindowBoundsInScreen();
  EXPECT_NEAR(after.width(), before.width() * 1.21, 1);
  EXPECT_NEAR(after.height(), before.height() * 1.21, 1);
  EXPECT_NEAR(after.CenterPoint().x(), before.CenterPoint().x(), 1);
  EXPECT_NEAR(after.CenterPoint().y(), before.CenterPoint().y(), 1);

  PictureInPictureWindowManager::GetInstance()->ExitPictureInPicture();
  base::RunLoop().RunUntilIdle();
}

// A chat in the window scrolls, and coming to its end doesn't send the window
// away. Later the same fingers move the window.
IN_PROC_BROWSER_TEST_F(TangentDocumentPipTest, APageThatScrollsKeepsFingers) {
  views::Widget* window = OpenInTheMiddle();
  ASSERT_TRUE(window);
  ASSERT_TRUE(content::ExecJs(PipPage(), R"JS(
    document.body.innerHTML =
        '<div id=chat style="height:100%;overflow:auto">' +
        '<div style="height:900px">Messages</div></div>';
    new Promise(done => requestAnimationFrame(() =>
        requestAnimationFrame(done)));
  )JS"));
  const auto scrolled = [&] {
    return content::EvalJs(PipPage(),
                           "document.getElementById('chat').scrollTop")
        .ExtractDouble();
  };
  control_test::PipFingers fingers(
      window->GetNativeWindow().GetNativeNSWindow());
  fingers.Point(0, 20);
  const gfx::Rect before = window->GetWindowBoundsInScreen();
  // Which way scrolls down depends on this Mac's setting.
  const int down = IsNaturalScrollDirectionEnabled() ? -1 : 1;
  const auto flick = [&](int step, double seconds) {
    for (int i = 0; i < 8; ++i) {
      fingers.Step(i ? kCGScrollPhaseChanged : kCGScrollPhaseBegan, 0, step,
                   seconds + i / 120.0);
    }
    fingers.Step(kCGScrollPhaseEnded, 0, 0, seconds + 0.2);
  };
  // To the end and on, without a rest.
  int way = down * 120;
  flick(way, 1000);
  if (scrolled() == 0) {
    way = -way;
    flick(way, 1001);
  }
  EXPECT_GT(scrolled(), 0);
  flick(way, 1002);
  flick(way, 1003);
  EXPECT_EQ(window->GetWindowBoundsInScreen(), before);
  EXPECT_FALSE(fingers.hidden());
  EXPECT_TRUE(fingers.landings().empty());
  control_test::Frames(1200);
  flick(way / 10, 1010);
  EXPECT_NE(window->GetWindowBoundsInScreen(), before);

  PictureInPictureWindowManager::GetInstance()->ExitPictureInPicture();
  base::RunLoop().RunUntilIdle();
}

IN_PROC_BROWSER_TEST_F(TangentDocumentPipTest,
                       BackToTabReturnsToOpenerAcrossTabsAndSpaces) {
  constexpr char kMeetSpace[] = "11111111-1111-4111-8111-111111111111";
  constexpr char kOtherSpace[] = "22222222-2222-4222-8222-222222222222";

  Browser* meet_host = AddBoundSpace(kMeetSpace);
  Browser* other_host = AddBoundSpace(kOtherSpace);
  ASSERT_NE(meet_host, nullptr);
  ASSERT_NE(other_host, nullptr);

  const GURL meet_url = embedded_test_server()->GetURL("/meet");
  const std::string meet_tab = AddTab(meet_host, true, meet_url);
  content::WebContents* meet_contents =
      meet_host->tab_strip_model()->GetActiveWebContents();
  ASSERT_NE(meet_contents, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(meet_contents));

  const std::string sibling_tab =
      AddTab(meet_host, false, GURL(url::kAboutBlankURL));
  const std::string other_space_tab =
      AddTab(other_host, true, GURL(url::kAboutBlankURL));

  SelectSpace(kMeetSpace);
  SelectTab(meet_tab);
  ExpectSingle(kMeetSpace, meet_tab, meet_host);

  // Case 1: Same space, user switched to another tab and the PiP window has
  // focus (so the Tangent viewport is unfocused). Clicking Back-to-Tab must
  // close PiP, switch the viewport back to the Meet tab, and keep the hidden
  // space-host Browser hidden.
  auto* pip_frame = OpenDocPipFrom(meet_contents, 440, 320);
  ASSERT_NE(pip_frame, nullptr);
  SelectTab(sibling_tab);
  ExpectSingle(kMeetSpace, sibling_tab, meet_host);
  // Ensure the Tangent viewport is unfocused (as happens whenever the user
  // clicks a control inside the floating PiP window).
  {
    base::test::TestFuture<Status> unfocused;
    service_->ClearFocusedViewport(view_->viewport_id(),
                                   unfocused.GetCallback());
    (void)unfocused.Get();
    ASSERT_NE(Record(), nullptr);
    EXPECT_FALSE(Record()->focused);
  }

  auto* back_btn =
      views::AsViewClass<views::Button>(pip_frame->GetBackToTabButtonForTesting());
  ASSERT_NE(back_btn, nullptr);
  views::test::ButtonTestApi(back_btn).NotifyDefaultMouseClick();

  ASSERT_TRUE(base::test::RunUntil([&] {
    return !PictureInPictureWindowManager::GetInstance()->IsInPictureInPicture() &&
           service_->DisplayedTabId(view_->viewport_id()) == meet_tab;
  }));
  ExpectSingle(kMeetSpace, meet_tab, meet_host);
  EXPECT_FALSE(meet_host->GetWindow()->IsVisible());
  EXPECT_TRUE(view_->GetWidget()->IsVisible());

  // Case 2: User switched to a completely different space while PiP is open.
  // Clicking Back-to-Tab must switch the viewport back to Meet's space AND
  // select the Meet tab.
  pip_frame = OpenDocPipFrom(meet_contents, 440, 320);
  ASSERT_NE(pip_frame, nullptr);
  SelectSpace(kOtherSpace);
  ExpectSingle(kOtherSpace, other_space_tab, other_host);

  back_btn =
      views::AsViewClass<views::Button>(pip_frame->GetBackToTabButtonForTesting());
  ASSERT_NE(back_btn, nullptr);
  views::test::ButtonTestApi(back_btn).NotifyDefaultMouseClick();

  ASSERT_TRUE(base::test::RunUntil([&] {
    return !PictureInPictureWindowManager::GetInstance()->IsInPictureInPicture() &&
           service_->CommittedSpaceId(view_->viewport_id()) == kMeetSpace &&
           service_->DisplayedTabId(view_->viewport_id()) == meet_tab;
  }));
  ExpectSingle(kMeetSpace, meet_tab, meet_host);
  EXPECT_FALSE(meet_host->GetWindow()->IsVisible());
  EXPECT_TRUE(view_->GetWidget()->IsVisible());
}

}  // namespace
}  // namespace tangent::presentation_test
