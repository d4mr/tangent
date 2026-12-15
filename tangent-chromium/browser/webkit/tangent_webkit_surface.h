// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_SURFACE_H_
#define TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_SURFACE_H_

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/apple/scoped_cftyperef.h"
#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/mac/io_surface.h"
#include "ui/gfx/native_ui_types.h"
#include "url/gurl.h"

#ifdef __OBJC__
@class NSView;
#endif

class Profile;

namespace tangent::webkit {

// One WKWebView and the layer-backed view that carries it into a pane's
// NativeViewHost: rounded corners, the island recede, and a topmost Peek
// scrim. It owns no tab fact. Everything WebKit reports is read here and handed
// to its delegate (TangentContentEngine), which projects it onto the tab.
class TangentWebKitSurface {
 public:
  // What the page currently is, as WebKit reports it.
  struct PageFacts {
    GURL url;
    std::u16string title;
    bool loading = false;
    bool can_go_back = false;
    bool can_go_forward = false;
    bool secure = false;
    bool fullscreen = false;
    bool playing = false;
    bool muted = false;
    std::optional<SkColor> strip_color;
  };

  class Delegate {
   public:
    // The first navigation committed: the page is safe to show.
    virtual void OnSurfaceCommitted() = 0;
    // The surface cannot show a page (no store, failed first load, or the web
    // process died).
    virtual void OnSurfaceFailed(const std::string& reason) = 0;
    virtual void OnSurfaceFactsChanged() = 0;
    // The page asked for a new window; it opens as a normal Tangent tab.
    virtual void OnSurfaceOpenUrl(const GURL& url) = 0;
    // window.close() from the page.
    virtual void OnSurfaceCloseRequested() = 0;
    // The user clicked or focused this WebKit surface (never on hover/scroll).
    virtual void OnSurfaceFocused() = 0;

   protected:
    virtual ~Delegate() = default;
  };

  TangentWebKitSurface(Profile* profile, Delegate* delegate);
  TangentWebKitSurface(const TangentWebKitSurface&) = delete;
  TangentWebKitSurface& operator=(const TangentWebKitSurface&) = delete;
  ~TangentWebKitSurface();

  void set_delegate(Delegate* delegate) { delegate_ = delegate; }

  // Best-effort snapshot of same-origin web storage transferred across an
  // engine switch (Chromium <-> WebKit).
  struct StorageHandoff {
    StorageHandoff();
    StorageHandoff(const StorageHandoff&);
    StorageHandoff(StorageHandoff&&);
    StorageHandoff& operator=(const StorageHandoff&);
    StorageHandoff& operator=(StorageHandoff&&);
    ~StorageHandoff();

    bool empty() const {
      return local_storage.empty() && session_storage.empty();
    }

    std::string origin;
    std::vector<std::pair<std::string, std::string>> local_storage;
    std::vector<std::pair<std::string, std::string>> session_storage;
  };

  // Acquires the profile's data store, builds the web view, seeds cookies (and
  // optional storage) from Chromium, and loads `url`.
  // Reports through OnSurfaceCommitted or OnSurfaceFailed.
  void Start(const GURL& url,
             std::optional<StorageHandoff> handoff_storage = std::nullopt);

  // Best-effort export of registrable-domain cookies and same-origin storage
  // back to Chromium before tearing down the WebKit surface. Always invokes
  // `callback` promptly (bounded by a short safety timeout).
  using ExportSessionCallback =
      base::OnceCallback<void(std::optional<StorageHandoff>)>;
  void ExportSessionToChromium(const GURL& target_url,
                               ExportSessionCallback callback);

  // Shared helpers for extracting/injecting StorageHandoff JSON safely.
  static std::string BuildStorageExtractScript();
  static std::optional<StorageHandoff> ParseStorageHandoffJson(
      std::string_view json);
  static std::string BuildStorageInjectScript(const StorageHandoff& handoff);

  // The container a pane hosts. Exists from construction.
  gfx::NativeView native_view() const;
  const PageFacts& facts() const { return facts_; }

  void Load(const GURL& url);
  void Reload(bool from_origin);
  void Stop();
  void GoBack();
  void GoForward();
  // +1, -1, or 0 to reset.
  void Zoom(int direction);
  void Print();

  // Mute through WebKit's page SPI, guarded: false (and no change) when this
  // OS has no such selector, so a missing SPI is an honest failure.
  bool SetMuted(bool muted);

  void Focus();
  bool HasFocus() const;

  // Captures a snapshot of the live WebKit page into an IOSurface-backed
  // BGRA pixel buffer for frosted glass backdrop blur. Apple's WKWebView
  // automatically blanks FairPlay/DRM protected video surfaces.
  using SnapshotCallback =
      base::OnceCallback<void(base::apple::ScopedCFTypeRef<IOSurfaceRef>,
                              const gfx::Rect&)>;
  void CaptureSnapshot(SnapshotCallback callback);

  void SetCorners(float radius,
                  bool bottom_left,
                  bool bottom_right,
                  bool top_left = false,
                  bool top_right = false);
  void SetScrimColor(SkColor color);

  // Pauses playback and leaves any fullscreen or picture-in-picture.
  void StopMedia();
  // Asks WebKit to leave element fullscreen; `facts().fullscreen` follows.
  void RequestExitFullscreen();

  void OnWebViewFactsChanged();
  void OnFirstCommit();
  void OnLoadFailed(const std::string& reason);
  void OnFinishedLoad();
  void OnWebProcessTerminated();
  void OnOpenUrl(const GURL& url);
  void OnCloseRequested();
  void OnViewFocused();
  void ScheduleMediaStateRead();

  // Refuses detach animation of the page while WebKit owns fullscreen.
  bool ShouldDeferRemoval() const { return facts_.fullscreen; }

  static void SetAlertsSuppressedForTesting(bool suppressed);
  static bool AlertsSuppressed();
  // Test servers present a self-signed certificate. Only 127.0.0.1 is trusted,
  // only while this is on, and setting it outside a test is a CHECK failure.
  static void SetTrustLoopbackCertsForTesting(bool trust);

 private:
  void BuildWebView(const GURL& url, void* store);
  void SyncCookiesFromChromiumAndLoad(const GURL& url);
  void ReadMediaState();

  raw_ptr<Profile> profile_;
  raw_ptr<Delegate> delegate_;
  PageFacts facts_;
  std::optional<StorageHandoff> pending_handoff_storage_;
  bool committed_ = false;
  bool media_read_scheduled_ = false;
  bool media_read_running_ = false;
  // Web process deaths since the last finished load; bounds the auto-reload.
  int process_deaths_ = 0;
  double zoom_ = 1.0;
  struct ObjCStorage;
  const std::unique_ptr<ObjCStorage> objc_;
  base::WeakPtrFactory<TangentWebKitSurface> weak_factory_{this};
};

// A plain sheet on the window the surface is in, or the key window.
void ShowWebKitAlert(gfx::NativeView near_view,
                     const std::string& title,
                     const std::string& message);

#ifdef __OBJC__
// Applies the island recede to every WebKit surface among `content_view`'s
// subviews, in the caller's CATransaction: the same affine (window-space
// x' = sx*x + tx, y' = sy*y + ty) the views compositor superview gets.
void SetWebKitSurfacesRecede(NSView* content_view,
                             double sx,
                             double sy,
                             double tx,
                             double ty,
                             bool identity);
// Read-back of the same. Appends the first disagreement to `mismatch`.
bool VerifyWebKitSurfacesRecede(NSView* content_view,
                                double sx,
                                double sy,
                                double tx,
                                double ty,
                                bool identity,
                                std::string* mismatch);
#endif

}  // namespace tangent::webkit

#endif  // TANGENT_BROWSER_WEBKIT_TANGENT_WEBKIT_SURFACE_H_
