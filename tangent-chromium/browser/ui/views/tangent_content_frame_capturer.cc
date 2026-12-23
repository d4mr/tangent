// Copyright 2026 The Tangent Authors

#include "tangent/browser/ui/views/tangent_content_frame_capturer.h"

#include <utility>

#include "base/logging.h"
#include "base/time/time.h"
#include "content/public/browser/render_widget_host_view.h"
#include "content/public/browser/web_contents.h"
#include "media/base/video_types.h"
#include "media/capture/mojom/video_capture_buffer.mojom.h"
#include "media/capture/mojom/video_capture_types.mojom.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/geometry/size_conversions.h"

namespace tangent {

namespace {

// Two frames stay retained: the newest (GPUI displays it) and its
// predecessor, which already-submitted GPU work may still be sampling.
// Returning a buffer to viz's pool while a command buffer reads it would let
// the next capture scribble over the read mid-frame.
constexpr size_t kMaxInFlightFrames = 2;

}  // namespace

TangentContentFrameCapturer::InFlightFrame::InFlightFrame() = default;
TangentContentFrameCapturer::InFlightFrame::InFlightFrame(InFlightFrame&&) =
    default;
TangentContentFrameCapturer::InFlightFrame&
TangentContentFrameCapturer::InFlightFrame::operator=(InFlightFrame&&) =
    default;
TangentContentFrameCapturer::InFlightFrame::~InFlightFrame() = default;

TangentContentFrameCapturer::TangentContentFrameCapturer(
    FrameCallback frame_callback)
    : frame_callback_(std::move(frame_callback)) {}

TangentContentFrameCapturer::~TangentContentFrameCapturer() {
  Stop();
}

void TangentContentFrameCapturer::Start(content::WebContents* contents) {
  Stop();
  if (!contents) {
    return;
  }
  content::RenderWidgetHostView* view = contents->GetRenderWidgetHostView();
  if (!view) {
    return;
  }
  // Pixels must map 1:1 under the GPUI overlay: capture at the view's size in
  // physical pixels, hold that resolution constant, and disable both
  // auto-throttling and resize damping. An unsized view (a page attached
  // before its first layout) starts nothing; the next post-layout sync
  // starts it.
  const gfx::Size size_in_pixels = gfx::ScaleToCeiledSize(
      view->GetViewBounds().size(), view->GetDeviceScaleFactor());
  if (size_in_pixels.IsEmpty()) {
    return;
  }
  capturer_ = view->CreateVideoCapturer();
  if (!capturer_) {
    return;
  }
  capture_size_ = size_in_pixels;
  capturer_->SetResolutionConstraints(size_in_pixels, size_in_pixels,
                                      /*use_fixed_aspect_ratio=*/false);
  capturer_->SetAutoThrottlingEnabled(false);
  capturer_->SetMinSizeChangePeriod(base::TimeDelta());
  // The glass blurs every picture, so it needs fewer of them than the page
  // draws, and each one costs a copy and a frame of the chrome.
  capturer_->SetMinCapturePeriod(base::Hertz(30));
  // ARGB + mappable-shared-image delivers BGRA IOSurface-backed frames —
  // single plane, no YUV conversion, zero-copy into GPUI's Metal device.
  capturer_->SetFormat(media::PIXEL_FORMAT_ARGB);

  target_ = contents->GetWeakPtr();
  capture_handle_ = contents->IncrementCapturerCount(
      gfx::Size(), /*stay_hidden=*/false, /*stay_awake=*/true,
      /*is_activity=*/false);

  capturer_->Start(this,
                   viz::mojom::BufferFormatPreference::kPreferMappableSharedImage);
  VLOG(1) << "Tangent content-frame capture started at "
          << size_in_pixels.ToString();
}

void TangentContentFrameCapturer::UpdateCaptureSize() {
  content::WebContents* contents = target();
  if (!contents) {
    return;
  }
  content::RenderWidgetHostView* view = contents->GetRenderWidgetHostView();
  if (!view) {
    return;
  }
  const gfx::Size size_in_pixels = gfx::ScaleToCeiledSize(
      view->GetViewBounds().size(), view->GetDeviceScaleFactor());
  if (size_in_pixels.IsEmpty() || size_in_pixels == capture_size_) {
    return;
  }
  // Re-pin the LIVE capturer: Stop()/Start() would drop the current frame and
  // flicker the overlay, while a buffer pinned only at Start() would letterbox
  // every frame after a resize.
  capture_size_ = size_in_pixels;
  capturer_->SetResolutionConstraints(size_in_pixels, size_in_pixels,
                                      /*use_fixed_aspect_ratio=*/false);
}

void TangentContentFrameCapturer::Stop() {
  const bool was_capturing = capturer_ != nullptr;
  if (capturer_) {
    capturer_->StopAndResetConsumer();
    capturer_.reset();
  }
  ReleaseInFlightFrames();
  capture_handle_.RunAndReset();
  target_ = nullptr;
  if (was_capturing) {
    frame_callback_.Run(nullptr, gfx::RectF(), gfx::Rect());
    VLOG(1) << "Tangent content-frame capture stopped";
  }
}

void TangentContentFrameCapturer::OnFrameCaptured(
    media::mojom::VideoBufferHandlePtr data,
    media::mojom::VideoFrameInfoPtr info,
    const gfx::Rect& content_rect,
    mojo::PendingRemote<viz::mojom::FrameSinkVideoConsumerFrameCallbacks>
        callbacks) {
  mojo::Remote<viz::mojom::FrameSinkVideoConsumerFrameCallbacks>
      callbacks_remote(std::move(callbacks));
  if (!data->is_gpu_memory_buffer_handle()) {
    // Software-compositing fallback delivers shared memory; there is no
    // zero-copy path to hand GPUI. Drop the frame (the overlay simply shows
    // its tint without blur).
    callbacks_remote->Done();
    return;
  }
  gfx::GpuMemoryBufferHandle handle =
      std::move(data->get_gpu_memory_buffer_handle());
  gfx::ScopedIOSurface io_surface = std::move(handle).io_surface();
  if (!io_surface) {
    callbacks_remote->Done();
    return;
  }
  // The frame is sized by its own facts, from when it was captured: the
  // page's size then (source_size), and the part of the buffer viz drew it
  // into (content_rect, letterboxed while the page and the pinned buffer
  // disagree, as on every step of a DevTools divider drag). Only its place
  // comes from the view now: viz does not know where the view sits, which
  // docked DevTools or a split make other than the island. A view gone
  // mid-delivery leaves nowhere to place it.
  content::WebContents* contents = target();
  content::RenderWidgetHostView* view =
      contents ? contents->GetRenderWidgetHostView() : nullptr;
  const auto& source_size = info->metadata.capture.source_size;
  if (!view || !source_size || source_size->IsEmpty() || content_rect.IsEmpty()) {
    callbacks_remote->Done();
    return;
  }
  const gfx::RectF page_in_screen(
      gfx::PointF(view->GetViewBounds().origin()),
      gfx::ScaleSize(gfx::SizeF(*source_size),
                     1.0f / view->GetDeviceScaleFactor()));
  frame_callback_.Run(io_surface.get(), page_in_screen, content_rect);

  InFlightFrame frame;
  frame.io_surface = std::move(io_surface);
  frame.callbacks = std::move(callbacks_remote);
  in_flight_.push_back(std::move(frame));
  while (in_flight_.size() > kMaxInFlightFrames) {
    in_flight_.front().callbacks->Done();
    in_flight_.pop_front();
  }
}

void TangentContentFrameCapturer::OnNewCaptureVersion(
    const media::CaptureVersion& capture_version) {}

void TangentContentFrameCapturer::OnFrameWithEmptyRegionCapture() {}

void TangentContentFrameCapturer::OnStopped() {
  // viz ended the stream (e.g. the target's frame sink went away mid-menu).
  ReleaseInFlightFrames();
  frame_callback_.Run(nullptr, gfx::RectF(), gfx::Rect());
}

void TangentContentFrameCapturer::OnLog(const std::string& message) {
  VLOG(1) << "Tangent content-frame capturer: " << message;
}

void TangentContentFrameCapturer::ReleaseInFlightFrames() {
  for (InFlightFrame& frame : in_flight_) {
    if (frame.callbacks) {
      frame.callbacks->Done();
    }
  }
  in_flight_.clear();
}

}  // namespace tangent
