// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_KEYBOARD_PANES_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_KEYBOARD_PANES_H_

#include "base/functional/callback.h"
#include "ui/base/metadata/metadata_header_macros.h"
#include "ui/gfx/native_ui_types.h"
#include "ui/views/view.h"

namespace tangent {

// The window's keyboard regions as Chromium's views focus stops: the GPUI
// chrome and the displayed page. Chromium keeps one keyboard record per window,
// the FocusManager's focused view, and moves it between panes with pane cycling
// (IDC_FOCUS_NEXT_PANE: Cmd+Opt+Down, F6). Neither region is a views view of
// its own -- GPUI draws the chrome into an NSView and the page lives in
// NativeViewHosts that never take views focus -- so without these stops pane
// cycling could not reach either one.

// The GPUI chrome's stop, and the node through which Chromium's
// accessibility tree descends into GPUI's.
//
// While this pane is the focused view the keyboard is at the chrome; which
// control within it is GPUI's fact (its tab order, Enter and Space, Escape).
// `on_keyboard` reports the edges: true when views focus lands here, false
// when it leaves while the window is key. A window that stops being key is
// not the keyboard leaving: views stores this pane and restores it when the
// window comes back, and GPUI resumes on the same control.
//
// The converse needs a guard. Views also stores the focused view whenever
// AppKit makes something else first responder -- the page, on a click -- and
// restores it whenever the window becomes key, so this pane can be named for
// restore long after the page took the keyboard. A restore is refused unless
// the chrome held the keyboard when the window stopped being key.
//
// GetNativeViewAccessible() is the GPUI host NSView; AccessKit answers its
// children, hit test and focus from GPUI's tree. The pane paints nothing and
// takes no mouse input: GPUI's host NSView and the views-tree forwarding in
// TangentBrowserView own both.
class TangentChromePane : public views::View {
  METADATA_HEADER(TangentChromePane, views::View)

 public:
  explicit TangentChromePane(
      base::RepeatingCallback<void(bool held)> on_keyboard);
  TangentChromePane(const TangentChromePane&) = delete;
  TangentChromePane& operator=(const TangentChromePane&) = delete;
  ~TangentChromePane() override;

  // The GPUI host NSView's accessible object, known once the bridge exists.
  void SetAccessible(gfx::NativeViewAccessible accessible);
  const gfx::NativeViewAccessible& accessible() const { return accessible_; }
  // While TangentPagePane answers with the GPUI host this pane doesn't: the
  // tree has it once.
  void SetLent(bool lent) { lent_ = lent; }

  // views::View:
  void RequestFocus() override;
  bool SkipDefaultKeyEventProcessing(const ui::KeyEvent& event) override;
  gfx::NativeViewAccessible GetNativeViewAccessible() override;

 protected:
  // views::View:
  void OnFocus() override;
  void OnBlur() override;

 private:
  base::RepeatingCallback<void(bool held)> on_keyboard_;
  gfx::NativeViewAccessible accessible_;
  bool lent_ = false;
  // Whether the chrome holds the window's keyboard: set when views focus
  // lands here, cleared when it leaves while the window is key.
  bool holds_keyboard_ = false;
};

// The placeholder view the GPUI NSView tracks, which also takes views focus
// while a chrome text surface owns the keyboard. `on_focus` reports the
// edges, so the window's text-input client follows it.
class TangentGpuiKeyHost : public views::View {
  METADATA_HEADER(TangentGpuiKeyHost, views::View)

 public:
  explicit TangentGpuiKeyHost(
      base::RepeatingCallback<void(bool focused)> on_focus);
  TangentGpuiKeyHost(const TangentGpuiKeyHost&) = delete;
  TangentGpuiKeyHost& operator=(const TangentGpuiKeyHost&) = delete;
  ~TangentGpuiKeyHost() override;

  // views::View:
  bool SkipDefaultKeyEventProcessing(const ui::KeyEvent& event) override;

 protected:
  // views::View:
  void OnFocus() override;
  void OnBlur() override;

 private:
  base::RepeatingCallback<void(bool focused)> on_focus_;
};

// The displayed page's stop. Focusing it gives the page the keyboard
// (`focus_page`) inside the views focus change, so the record keeps naming
// this stop while the page has the keyboard -- the contract views::WebView
// keeps. TangentBrowserView lists it only while a page is displayed. A
// nameless pane to accessibility, focusable so Full Keyboard Access reaches
// it; the page's own tree is the web contents'.
//
// A page Tangent draws itself (Settings, Extensions) has no web contents to
// take the keyboard. This pane keeps it then and TangentBrowserView passes its
// keys to GPUI, as for TangentChromePane; accessibility finds GPUI's focused
// control through this pane too. `on_blur` reports that views focus left.
class TangentPagePane : public views::View {
  METADATA_HEADER(TangentPagePane, views::View)

 public:
  TangentPagePane(base::RepeatingClosure focus_page,
                  base::RepeatingClosure on_blur);
  TangentPagePane(const TangentPagePane&) = delete;
  TangentPagePane& operator=(const TangentPagePane&) = delete;
  ~TangentPagePane() override;

  // Whether the keyboard here is a drawn page's. Set only by
  // TangentBrowserView::SetDrawnPageKeyboard, with the GPUI host's accessible
  // object.
  bool holds_drawn_page() const { return holds_drawn_page_; }
  void SetHoldsDrawnPage(bool holds, gfx::NativeViewAccessible accessible);

  // views::View:
  bool SkipDefaultKeyEventProcessing(const ui::KeyEvent& event) override;
  gfx::NativeViewAccessible GetNativeViewAccessible() override;

 protected:
  // views::View:
  void OnFocus() override;
  void OnBlur() override;

 private:
  base::RepeatingClosure focus_page_;
  base::RepeatingClosure on_blur_;
  gfx::NativeViewAccessible accessible_;
  bool holds_drawn_page_ = false;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_KEYBOARD_PANES_H_
