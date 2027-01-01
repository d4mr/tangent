// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// Pictures in the Library keep their shape. A downloaded picture with a
// circle in it is opened in Library > Downloads and Library > Media, and the
// circle is measured in the pixels the window drew.

#include <algorithm>
#include <cmath>
#include <memory>
#include <string>
#include <vector>

#include "base/containers/span.h"
#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/strings/string_util.h"
#include "base/strings/sys_string_conversions.h"
#include "base/test/run_until.h"
#include "base/threading/thread_restrictions.h"
#include "chrome/browser/download/download_test_file_activity_observer.h"
#include "components/download/public/common/download_item.h"
#include "components/download/public/common/download_url_parameters.h"
#include "content/public/browser/download_manager.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "net/traffic_annotation/network_traffic_annotation_test_helper.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "third_party/skia/include/core/SkBitmap.h"
#include "third_party/skia/include/core/SkCanvas.h"
#include "third_party/skia/include/core/SkPaint.h"
#include "ui/gfx/codec/png_codec.h"

namespace tangent::presentation_test {
namespace {

using control_test::Cut;
using control_test::Find;
using control_test::Frames;

// A blue circle in the middle of an orange picture, drawn `width` by
// `height` and then stretched to `to_width` by `to_height`.
std::vector<uint8_t> Circle(int width,
                            int height,
                            int to_width,
                            int to_height) {
  SkBitmap bitmap;
  bitmap.allocN32Pixels(to_width, to_height);
  SkCanvas canvas(bitmap);
  canvas.clear(SkColorSetRGB(240, 150, 30));
  canvas.scale(float(to_width) / width, float(to_height) / height);
  SkPaint paint;
  paint.setAntiAlias(true);
  paint.setColor(SkColorSetRGB(20, 60, 230));
  canvas.drawCircle(width / 2.f, height / 2.f, std::min(width, height) * 0.36f,
                    paint);
  return gfx::PNGCodec::EncodeBGRASkBitmap(bitmap, false).value();
}

// The circle as drawn, in pixels.
struct Drawn {
  int width = 0;
  int height = 0;
  bool Round() const {
    return width > 20 && std::abs(width - height) <= 2 + width / 40;
  }
};

class TangentLibraryMediaTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    embedded_test_server()->RegisterRequestHandler(
        base::BindRepeating(&TangentLibraryMediaTest::Serve));
    ASSERT_TRUE(embedded_test_server()->Start());
  }

  // /pictures/<name>: the circle in a wide or a tall picture, or a file from
  // the folder named by TANGENT_MEDIA_SAMPLES.
  static std::unique_ptr<net::test_server::HttpResponse> Serve(
      const net::test_server::HttpRequest& request) {
    constexpr std::string_view kFolder = "/pictures/";
    if (!request.relative_url.starts_with(kFolder)) {
      return nullptr;
    }
    const std::string name = request.relative_url.substr(kFolder.size());
    auto response = std::make_unique<net::test_server::BasicHttpResponse>();
    response->AddCustomHeader("Content-Disposition", "attachment");
    if (name == "wide.png" || name == "tall.png") {
      const bool wide = name == "wide.png";
      const int width = wide ? 1600 : 500, height = wide ? 500 : 1600;
      const auto png = Circle(width, height, width, height);
      response->set_content_type("image/png");
      response->set_content(std::string(base::as_string_view(png)));
      return response;
    }
    std::string bytes;
    if (const char* folder = getenv("TANGENT_MEDIA_SAMPLES")) {
      base::ScopedAllowBlockingForTesting allow;
      base::ReadFileToString(base::FilePath(folder).AppendASCII(name), &bytes);
    }
    response->set_content_type(name.ends_with(".png") ? "image/png"
                                                      : "image/jpeg");
    response->set_content(bytes);
    return response;
  }

  content::DownloadManager* manager() {
    return view_->DisplayedProfile()->GetDownloadManager();
  }

  std::vector<download::DownloadItem*> Finished() {
    content::DownloadManager::DownloadVector all;
    manager()->GetAllDownloads(&all);
    std::vector<download::DownloadItem*> finished;
    for (download::DownloadItem* item : all) {
      if (item->GetState() == download::DownloadItem::COMPLETE) {
        finished.push_back(item);
      }
    }
    return finished;
  }

  void Open(const std::vector<std::string>& names) {
    space_ = base::Uuid::GenerateRandomV4().AsLowercaseString();
    auto* host = AddBoundSpace(space_);
    ASSERT_TRUE(host);
    const auto tab =
        AddTab(host, true, GURL("data:text/html,<title>Front</title>"));
    SelectSpace(space_);
    SelectTab(tab);
    window_ = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
    window_.level = NSFloatingWindowLevel;
    [window_ orderFront:nil];
    [window_ makeKeyWindow];

    chooser_ = std::make_unique<DownloadTestFileActivityObserver>(
        view_->DisplayedProfile());
    chooser_->EnableFileChooser(true);
    for (size_t i = 0; i < names.size(); ++i) {
      manager()->DownloadUrl(std::make_unique<download::DownloadUrlParameters>(
          embedded_test_server()->GetURL("/pictures/" + names[i]),
          TRAFFIC_ANNOTATION_FOR_TESTS));
      ASSERT_TRUE(
          base::test::RunUntil([&] { return Finished().size() == i + 1; }));
    }
    Frames(1000);
    Press(@"Downloads");
    ASSERT_TRUE(control_test::Appears(window_, @"Back to tabs"));
  }

  void TearDownOnMainThread() override {
    chooser_.reset();
    window_ = nil;
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  void Press(NSString* label) {
    id item = control_test::Await(window_, label);
    ASSERT_TRUE(item) << base::SysNSStringToUTF8(label);
    const NSRect frame = [item accessibilityFrame];
    const NSPoint at = NSMakePoint(NSMidX(frame), NSMidY(frame));
    control_test::ChromeControl control(view_, Prefix());
    control.Move(at, 300);
    control.Drag(at, at, 1, [](int) {});
    Frames(800);
  }

  // The longest blue line across and down, inside the control `name`.
  Drawn See(NSString* name, NSString* shot = nil) {
    Drawn drawn;
    id item = Find(window_, name);
    if (!item) {
      return drawn;
    }
    control_test::ChromeControl control(view_, Prefix());
    NSBitmapImageRep* part =
        Cut(control.Save(shot), window_, [item accessibilityFrame]);
    std::vector<int> down(part.pixelsWide);
    for (int y = 0; y < part.pixelsHigh; ++y) {
      int across = 0;
      for (int x = 0; x < part.pixelsWide; ++x) {
        NSColor* color = [[part colorAtX:x y:y]
            colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
        const bool blue = color.blueComponent > 0.6 &&
                          color.redComponent < 0.45 &&
                          color.greenComponent < 0.5;
        across = blue ? across + 1 : 0;
        down[x] = blue ? down[x] + 1 : 0;
        drawn.width = std::max(drawn.width, across);
        drawn.height = std::max(drawn.height, down[x]);
      }
    }
    return drawn;
  }

  // What is drawn once it is `round`, or after two seconds.
  Drawn Settled(NSString* name, bool round) {
    Drawn drawn;
    for (int i = 0; i < 40; ++i) {
      drawn = See(name);
      if (drawn.width > 0 && drawn.Round() == round) {
        break;
      }
      Frames(50);
    }
    LOG(INFO) << base::SysNSStringToUTF8(name) << ": the circle is "
              << drawn.width << " by " << drawn.height << " pixels";
    return drawn;
  }

  static NSString* Prefix() {
    return NSProcessInfo.processInfo.environment[@"TANGENT_MEDIA_SHOTS"];
  }

  std::unique_ptr<DownloadTestFileActivityObserver> chooser_;
  std::string space_;
  NSWindow* __strong window_ = nil;
};

IN_PROC_BROWSER_TEST_F(TangentLibraryMediaTest, ACircleStaysRound) {
  Open({"wide.png", "tall.png"});
  EXPECT_TRUE(Settled(@"wide.png", true).Round());
  EXPECT_TRUE(Settled(@"tall.png", true).Round());
  See(@"wide.png", @"circle-downloads");

  Press(@"Media");
  const Drawn wide = Settled(@"wide.png", true);
  const Drawn tall = Settled(@"tall.png", true);
  EXPECT_TRUE(wide.Round());
  EXPECT_TRUE(tall.Round());
  // The picture fills its tile rather than lying in it as a thin band.
  const double scale = window_.backingScaleFactor;
  EXPECT_GT(wide.width, 50 * scale);
  EXPECT_GT(tall.width, 50 * scale);
  See(@"wide.png", @"circle-media");

  // The same picture pressed into a square: the measurement must see that.
  uint32_t id = 0;
  for (download::DownloadItem* item : Finished()) {
    if (item->GetTargetFilePath().BaseName().value() == "wide.png") {
      id = item->GetId();
    }
  }
  ASSERT_NE(id, 0u);
  SetMediaPicturesGpuiMac(view_->gpui_handle(),
                          {{.id = id, .png = Circle(1600, 500, 96, 96)}});
  const Drawn pressed = Settled(@"wide.png", false);
  EXPECT_FALSE(pressed.Round());
  EXPECT_GT(pressed.height, pressed.width * 2);
}

// Pictures of the Library with the files of a folder, in a dark and a light
// Space, to look at.
IN_PROC_BROWSER_TEST_F(TangentLibraryMediaTest, MANUAL_Samples) {
  const char* folder = getenv("TANGENT_MEDIA_SAMPLES");
  if (!folder || !Prefix()) {
    GTEST_SKIP();
  }
  std::vector<std::string> names;
  {
    base::ScopedAllowBlockingForTesting allow;
    base::FileEnumerator files(base::FilePath(folder), false,
                               base::FileEnumerator::FILES);
    for (base::FilePath file = files.Next(); !file.empty();
         file = files.Next()) {
      names.push_back(file.BaseName().value());
    }
  }
  std::sort(names.begin(), names.end());
  Open(names);
  Frames(1500);
  control_test::ChromeControl control(view_, Prefix());
  for (int appearance : {0, 1}) {
    base::test::TestFuture<workspace::Status> changed;
    service_->SetSpaceTheme(space_, {"#b2bef5"}, 0, appearance, 0,
                            changed.GetCallback());
    ASSERT_EQ(changed.Get(), workspace::Status::kOk);
    NSString* look = appearance ? @"light" : @"dark";
    Press(@"Downloads");
    control.Save([look stringByAppendingString:@"-downloads"]);
    // The second row, with the pointer on it.
    id second = names.size() < 2
                    ? nil
                    : Find(window_, base::SysUTF8ToNSString(
                                        names[names.size() - 2]));
    if (second) {
      const NSRect frame = [second accessibilityFrame];
      control.Move(NSMakePoint(NSMinX(frame) + 80, NSMidY(frame)), 500);
      control.Save([look stringByAppendingString:@"-downloads-hover"]);
    }
    Press(@"Media");
    Frames(1500);
    control.Save([look stringByAppendingString:@"-media"]);
  }
}

}  // namespace
}  // namespace tangent::presentation_test
