// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_tab_capture.h"

#include <memory>
#include <string>

#include "base/functional/callback_helpers.h"
#include "base/memory/scoped_refptr.h"
#include "chrome/browser/media/webrtc/media_capture_devices_dispatcher.h"
#include "chrome/browser/media/webrtc/media_stream_capture_indicator.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "content/public/browser/media_stream_request.h"
#include "media/mojo/mojom/display_media_information.mojom.h"
#include "tangent_gpui.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "third_party/blink/public/common/mediastream/media_stream_request.h"
#include "third_party/blink/public/mojom/mediastream/media_stream.mojom.h"
#include "url/gurl.h"

namespace tangent::surfaces {
namespace {

using blink::mojom::MediaStreamType;
using media::mojom::DisplayCaptureSurfaceType;

media::mojom::DisplayMediaInformationPtr DisplayInfo(
    DisplayCaptureSurfaceType surface) {
  return media::mojom::DisplayMediaInformation::New(
      surface, /*logical_surface=*/true,
      media::mojom::CursorCaptureType::NEVER,
      /*capture_handle=*/nullptr, /*initial_zoom_level=*/100);
}

class TangentTabCaptureTest : public ChromeRenderViewHostTestHarness {
 protected:
  void SetUp() override {
    ChromeRenderViewHostTestHarness::SetUp();
    NavigateAndCommit(GURL("https://call.test/"));
    indicator_ = MediaCaptureDevicesDispatcher::GetInstance()
                     ->GetMediaStreamCaptureIndicator();
  }

  void TearDown() override {
    indicator_.reset();
    ChromeRenderViewHostTestHarness::TearDown();
  }

  // A started stream, through the same calls Chromium's capture path makes.
  std::unique_ptr<content::MediaStreamUI> Start(
      MediaStreamType type,
      media::mojom::DisplayMediaInformationPtr display = nullptr) {
    blink::MediaStreamDevice device(type, "fake_device", "fake_device");
    device.display_media_info = std::move(display);
    blink::mojom::StreamDevices devices;
    if (blink::IsAudioInputMediaType(type)) {
      devices.audio_device = device;
    } else {
      devices.video_device = device;
    }
    std::unique_ptr<content::MediaStreamUI> ui =
        indicator_->RegisterMediaStream(web_contents(), devices);
    ui->OnStarted(base::RepeatingClosure(),
                  content::MediaStreamUI::SourceCallback(),
                  /*label=*/std::string(), /*screen_capture_ids=*/{},
                  content::MediaStreamUI::StateChangeCallback());
    return ui;
  }

  uint8_t Flags() { return TabCaptureFlags(web_contents()); }

  scoped_refptr<MediaStreamCaptureIndicator> indicator_;
};

TEST_F(TangentTabCaptureTest, AnIdleTabCapturesNothing) {
  EXPECT_EQ(Flags(), 0);
  EXPECT_EQ(TabCaptureFlags(nullptr), 0);
}

TEST_F(TangentTabCaptureTest, CameraAndMicrophoneAreSeparateLiveFacts) {
  auto camera = Start(MediaStreamType::DEVICE_VIDEO_CAPTURE);
  EXPECT_EQ(Flags(), TANGENT_TAB_CAPTURE_CAMERA);

  auto microphone = Start(MediaStreamType::DEVICE_AUDIO_CAPTURE);
  EXPECT_EQ(Flags(), TANGENT_TAB_CAPTURE_CAMERA | TANGENT_TAB_CAPTURE_MICROPHONE);

  camera.reset();
  EXPECT_EQ(Flags(), TANGENT_TAB_CAPTURE_MICROPHONE);
  microphone.reset();
  EXPECT_EQ(Flags(), 0);
}

TEST_F(TangentTabCaptureTest, EveryDisplaySurfaceIsScreenCapture) {
  for (DisplayCaptureSurfaceType surface :
       {DisplayCaptureSurfaceType::BROWSER, DisplayCaptureSurfaceType::WINDOW,
        DisplayCaptureSurfaceType::MONITOR}) {
    auto stream = Start(MediaStreamType::GUM_DESKTOP_VIDEO_CAPTURE,
                        DisplayInfo(surface));
    EXPECT_EQ(Flags(), TANGENT_TAB_CAPTURE_SCREEN);
    stream.reset();
    EXPECT_EQ(Flags(), 0);
  }
}

TEST_F(TangentTabCaptureTest, BeingMirroredIsItsOwnFact) {
  auto mirror = Start(MediaStreamType::GUM_TAB_VIDEO_CAPTURE);
  EXPECT_EQ(Flags(), TANGENT_TAB_CAPTURE_MIRRORED);
  mirror.reset();
  EXPECT_EQ(Flags(), 0);
}

}  // namespace
}  // namespace tangent::surfaces
