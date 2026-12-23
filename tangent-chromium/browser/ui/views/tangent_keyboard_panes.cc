// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_keyboard_panes.h"

#include <string>
#include <utility>

#include "ui/accessibility/ax_enums.mojom.h"
#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/events/event.h"
#include "ui/events/event_constants.h"
#include "ui/events/keycodes/keyboard_codes.h"
#include "ui/views/accessibility/view_accessibility.h"
#include "ui/views/focus/focus_manager.h"
#include "ui/views/widget/widget.h"

namespace tangent {

namespace {

// Whether GPUI answers this key while it holds the keyboard. Tab and
// Shift+Tab move between its controls. Escape closes what is open, or hands
// the keyboard back to the page. The FocusManager sees keys before any view
// on macOS: left to it, Tab would move views focus away, and while a page
// loads Escape would run Stop and the open sheet or field would stay.
bool IsChromeKey(const ui::KeyEvent& event) {
  constexpr int kChordFlags =
      ui::EF_CONTROL_DOWN | ui::EF_COMMAND_DOWN | ui::EF_ALT_DOWN;
  if (event.flags() & kChordFlags) {
    return false;
  }
  return event.key_code() == ui::VKEY_TAB ||
         (event.key_code() == ui::VKEY_ESCAPE && !event.IsShiftDown());
}

}  // namespace

TangentChromePane::TangentChromePane(
    base::RepeatingCallback<void(bool held)> on_keyboard)
    : on_keyboard_(std::move(on_keyboard)) {
  SetFocusBehavior(FocusBehavior::ALWAYS);
  SetCanProcessEventsWithinSubtree(false);
  // The default focus handling announces this view's own accessibility node
  // as focused, a node no assistive client ever sees (the tree descends
  // through GetNativeViewAccessible instead); AccessKit announces the GPUI
  // control that took focus. OnFocus keeps the half that matters.
  set_suppress_default_focus_handling();
}

TangentChromePane::~TangentChromePane() = default;

void TangentChromePane::SetAccessible(gfx::NativeViewAccessible accessible) {
  accessible_ = std::move(accessible);
}

void TangentChromePane::RequestFocus() {
  const views::FocusManager* focus_manager = GetFocusManager();
  if (focus_manager && focus_manager->is_restoring_focused_view() &&
      !holds_keyboard_) {
    return;
  }
  views::View::RequestFocus();
}

bool TangentChromePane::SkipDefaultKeyEventProcessing(
    const ui::KeyEvent& event) {
  return IsChromeKey(event);
}

gfx::NativeViewAccessible TangentChromePane::GetNativeViewAccessible() {
  return accessible_ && !lent_ ? accessible_
                               : views::View::GetNativeViewAccessible();
}

void TangentChromePane::OnFocus() {
  holds_keyboard_ = true;
  // Keys reach views only while the window's content view is first
  // responder, not the page's.
  if (views::FocusManager* focus_manager = GetFocusManager()) {
    focus_manager->ClearNativeFocus();
  }
  on_keyboard_.Run(true);
}

void TangentChromePane::OnBlur() {
  const views::Widget* widget = GetWidget();
  // Losing key status preserves the restore target, but the input method
  // must detach its client on every blur, including a native sheet opening.
  if (widget && widget->IsActive())
    holds_keyboard_ = false;
  on_keyboard_.Run(false);
}

BEGIN_METADATA(TangentChromePane)
END_METADATA

TangentGpuiKeyHost::TangentGpuiKeyHost(
    base::RepeatingCallback<void(bool focused)> on_focus)
    : on_focus_(std::move(on_focus)) {}

TangentGpuiKeyHost::~TangentGpuiKeyHost() = default;

bool TangentGpuiKeyHost::SkipDefaultKeyEventProcessing(
    const ui::KeyEvent& event) {
  return IsChromeKey(event);
}

void TangentGpuiKeyHost::OnFocus() {
  views::View::OnFocus();
  on_focus_.Run(true);
}

void TangentGpuiKeyHost::OnBlur() {
  views::View::OnBlur();
  on_focus_.Run(false);
}

BEGIN_METADATA(TangentGpuiKeyHost)
END_METADATA

TangentPagePane::TangentPagePane(base::RepeatingClosure focus_page,
                                 base::RepeatingClosure on_blur)
    : focus_page_(std::move(focus_page)), on_blur_(std::move(on_blur)) {
  SetFocusBehavior(FocusBehavior::ALWAYS);
  SetCanProcessEventsWithinSubtree(false);
  // With Full Keyboard Access on, views focuses only accessibility-focusable
  // views (RequestFocus and pane cycling both), and an ignored view is never
  // one: the page would be unreachable. A nameless pane says nothing; the
  // page's own tree is the web contents', under the transplant host.
  GetViewAccessibility().SetRole(ax::mojom::Role::kPane);
  GetViewAccessibility().SetName(
      std::u16string(), ax::mojom::NameFrom::kAttributeExplicitlyEmpty);
  // Clearing native focus would take first responder back from the page
  // this stop just gave it to.
  set_suppress_default_focus_handling();
}

TangentPagePane::~TangentPagePane() = default;

void TangentPagePane::SetHoldsDrawnPage(bool holds,
                                        gfx::NativeViewAccessible accessible) {
  holds_drawn_page_ = holds;
  accessible_ = std::move(accessible);
}

bool TangentPagePane::SkipDefaultKeyEventProcessing(const ui::KeyEvent& event) {
  return holds_drawn_page_ && IsChromeKey(event);
}

gfx::NativeViewAccessible TangentPagePane::GetNativeViewAccessible() {
  return holds_drawn_page_ && accessible_
             ? accessible_
             : views::View::GetNativeViewAccessible();
}

void TangentPagePane::OnFocus() {
  focus_page_.Run();
}

void TangentPagePane::OnBlur() {
  on_blur_.Run();
}

BEGIN_METADATA(TangentPagePane)
END_METADATA

}  // namespace tangent
