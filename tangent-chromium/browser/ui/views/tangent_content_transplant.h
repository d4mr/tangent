// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_

#include <array>
#include <cstdint>
#include <string>

#include "base/functional/callback_forward.h"
#include "base/memory/raw_ptr.h"
#include "url/gurl.h"

class Browser;
class Profile;

namespace content {
class WebContents;
}

namespace views {
class NativeViewHost;
class View;
}

namespace tangent {

class TangentBrowserView;

// Phase 1 view-transplant machinery (Architecture B). Reparents the active tab
// NSView of a hidden, foreign-profile Browser into the single visible Tangent
// window's content island, using the same ViewsHostable / NativeViewHost path
// that tab-drag-between-windows rides. See tangent_content_transplant.mm for the
// attach/detach contract.
//
// Owned by TangentBrowserView (the "host" window). Creates a NativeViewHost
// child of that view; the layout positions it at gpui_content_bounds_.
class TransplantController {
 public:
  // `host_view` must already be in a Widget (call from AddedToWidget). Adds the
  // transplant NativeViewHost as a child of `host_view`.
  explicit TransplantController(TangentBrowserView* host_view);
  TransplantController(const TransplantController&) = delete;
  TransplantController& operator=(const TransplantController&) = delete;
  ~TransplantController();

  // Ensures the profile named by `profile_key` (user-data-dir basename) has a
  // hidden Browser (loading the profile and/or creating an off-screen,
  // never-shown Browser as needed), then runs `cb` with it (or nullptr).
  void EnsureHiddenBrowser(const std::string& profile_key,
                           base::OnceCallback<void(Browser*)> cb);

  // Transplant `contents` (the active tab of hidden `home_browser`) into the
  // host window's island. `space_id` is the foreign space whose theme the host
  // window should show. Detaches any current transplant first.
  void Attach(content::WebContents* contents,
              Browser* home_browser,
              const std::array<uint8_t, 16>& space_id);

  // Restore the current transplant to its home hidden window. No-op if none.
  void Detach();

  bool has_transplant() const { return transplanted_contents_ != nullptr; }
  content::WebContents* transplanted_contents() const {
    return transplanted_contents_;
  }
  Browser* home_browser() const { return home_browser_; }
  const std::array<uint8_t, 16>& space_id() const { return space_id_; }

  // Navigate the transplanted contents (Cmd+L / palette while a foreign space is
  // shown). No-op if no transplant is active.
  void LoadInCurrent(const GURL& url);
  void OpenInNewTab(const GURL& url);

  // The NativeViewHost the layout positions at the island rect (never null).
  views::View* content_host_view() const;

 private:
  static Browser* ResolveOrCreateHiddenBrowser(Profile* profile);

  raw_ptr<TangentBrowserView> host_view_;
  raw_ptr<views::NativeViewHost> transplant_host_;  // owned by the view tree
  raw_ptr<content::WebContents> transplanted_contents_ = nullptr;
  raw_ptr<Browser> home_browser_ = nullptr;
  std::array<uint8_t, 16> space_id_{};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_CONTENT_TRANSPLANT_H_
