// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_tab_capture.h"

#include "base/memory/scoped_refptr.h"
#include "chrome/browser/media/webrtc/media_capture_devices_dispatcher.h"
#include "chrome/browser/media/webrtc/media_stream_capture_indicator.h"
#include "tangent_gpui.h"

namespace tangent::surfaces {

uint8_t TabCaptureFlags(content::WebContents* contents) {
  if (!contents) {
    return 0;
  }
  const scoped_refptr<MediaStreamCaptureIndicator> indicator =
      MediaCaptureDevicesDispatcher::GetInstance()
          ->GetMediaStreamCaptureIndicator();
  uint8_t flags = 0;
  if (indicator->IsCapturingVideo(contents)) {
    flags |= TANGENT_TAB_CAPTURE_CAMERA;
  }
  if (indicator->IsCapturingAudio(contents)) {
    flags |= TANGENT_TAB_CAPTURE_MICROPHONE;
  }
  if (indicator->IsCapturingTab(contents) ||
      indicator->IsCapturingWindow(contents) ||
      indicator->IsCapturingDisplay(contents)) {
    flags |= TANGENT_TAB_CAPTURE_SCREEN;
  }
  if (indicator->IsBeingMirrored(contents)) {
    flags |= TANGENT_TAB_CAPTURE_MIRRORED;
  }
  return flags;
}

}  // namespace tangent::surfaces
