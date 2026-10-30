// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_FRAME_CAPTURER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_FRAME_CAPTURER_H_

#include <memory>

#include "base/containers/circular_deque.h"
#include "base/functional/callback.h"
#include "base/functional/callback_helpers.h"
#include "base/memory/weak_ptr.h"
#include "components/viz/host/client_frame_sink_video_capturer.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "services/viz/privileged/mojom/compositing/frame_sink_video_capture.mojom.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/mac/io_surface.h"

namespace content {
class WebContents;
}

namespace tangent {

// Streams the active tab's composited frames as IOSurfaces while a GPUI glass
// overlay needs live page pixels to blur. Wraps viz's FrameSinkVideoCapturer —
// the tab-sharing pipeline — configured for BGRA GPU-memory-buffer frames, so
// delivery is zero-copy end to end: viz composites into an IOSurface, GPUI
// samples the same IOSurface as a Metal texture.
class TangentContentFrameCapturer : public viz::mojom::FrameSinkVideoConsumer {
 public:
  // Invoked on the UI thread with each captured frame's IOSurface (borrowed
  // for the duration of the call), where its page belongs in screen DIPs at
  // the size it was captured at, and the part of the buffer that holds the
  // page (buffer pixels). Invoked with null and empty rects when capture
  // stops.
  using FrameCallback = base::RepeatingCallback<
      void(IOSurfaceRef, const gfx::RectF&, const gfx::Rect&)>;

  explicit TangentContentFrameCapturer(FrameCallback frame_callback);
  TangentContentFrameCapturer(const TangentContentFrameCapturer&) = delete;
  TangentContentFrameCapturer& operator=(const TangentContentFrameCapturer&) =
      delete;
  ~TangentContentFrameCapturer() override;

  // Starts (or retargets) capture of `contents`. Stops any previous capture
  // first; safe to call with the new active tab while already capturing.
  void Start(content::WebContents* contents);
  void Stop();
  bool IsCapturing() const { return capturer_ != nullptr; }
  // The contents the live capture streams; null while not capturing.
  content::WebContents* target() const {
    return capturer_ ? target_.get() : nullptr;
  }
  // Re-pin the live capturer's resolution to the view's current size. Called
  // post-layout: a buffer pinned only at Start() is a stale second copy of
  // the view's size, and viz letterboxes every frame after a resize while an
  // overlay is open. Never stops/restarts (that drops the frame and flickers
  // the overlay). No-op while not capturing or when the size is unchanged.
  void UpdateCaptureSize();

  // viz::mojom::FrameSinkVideoConsumer:
  void OnFrameCaptured(
      media::mojom::VideoBufferHandlePtr data,
      media::mojom::VideoFrameInfoPtr info,
      const gfx::Rect& content_rect,
      mojo::PendingRemote<viz::mojom::FrameSinkVideoConsumerFrameCallbacks>
          callbacks) override;
  void OnNewCaptureVersion(const media::CaptureVersion& capture_version) override;
  void OnFrameWithEmptyRegionCapture() override;
  void OnStopped() override;
  void OnLog(const std::string& message) override;

 private:
  struct InFlightFrame {
    InFlightFrame();
    InFlightFrame(InFlightFrame&&);
    InFlightFrame& operator=(InFlightFrame&&);
    ~InFlightFrame();

    gfx::ScopedIOSurface io_surface;
    mojo::Remote<viz::mojom::FrameSinkVideoConsumerFrameCallbacks> callbacks;
  };

  // Returns every retained buffer to viz's pool.
  void ReleaseInFlightFrames();

  FrameCallback frame_callback_;
  std::unique_ptr<viz::ClientFrameSinkVideoCapturer> capturer_;
  base::WeakPtr<content::WebContents> target_;
  // The pixel size the live capturer is pinned to; UpdateCaptureSize re-pins
  // only on change.
  gfx::Size capture_size_;
  // Keeps the tab compositing while captured (and at full size if occluded).
  base::ScopedClosureRunner capture_handle_;
  // Newest frame last. See kMaxInFlightFrames in the .cc for why more than
  // one frame stays retained.
  base::circular_deque<InFlightFrame> in_flight_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_FRAME_CAPTURER_H_
