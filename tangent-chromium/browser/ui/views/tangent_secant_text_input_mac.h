// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_SECANT_TEXT_INPUT_MAC_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_SECANT_TEXT_INPUT_MAC_H_

#include <stddef.h>
#include <stdint.h>

#include <optional>
#include <string>

#include "base/i18n/rtl.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "ui/base/ime/text_input_client.h"

namespace views {
class View;
}

namespace tangent {

// The window's NSTextInputClient while its chrome is the Secant overlay and
// holds the keyboard. AppKit asks a views::Widget's focused TextInputClient
// for marked text, ranges and candidate-window placement; this answers from
// the focused Secant field through the bridge and keeps no copy of its text,
// selection or composition (the field is the authority). With no field
// focused its input type is NONE, and a password field reports PASSWORD, so
// neither ever has an input context.
class TangentSecantTextInput final : public ui::TextInputClient {
 public:
  // Whether this window's chrome takes text through this client.
  static bool SupportedFor(uintptr_t handle);

  // `anchor` is the view the GPUI NSView tracks: field rects are relative to
  // it. It outlives this client.
  TangentSecantTextInput(uintptr_t handle, views::View* anchor);
  TangentSecantTextInput(const TangentSecantTextInput&) = delete;
  TangentSecantTextInput& operator=(const TangentSecantTextInput&) = delete;
  ~TangentSecantTextInput() override;

  // ui::TextInputClient:
  base::WeakPtr<ui::TextInputClient> AsWeakPtr() override;
  void SetCompositionText(const ui::CompositionText& composition) override;
  size_t ConfirmCompositionText(bool keep_selection) override;
  void ClearCompositionText() override;
  void InsertText(const std::u16string& text,
                  InsertTextCursorBehavior cursor_behavior) override;
  void InsertChar(const ui::KeyEvent& event) override;
  ui::TextInputType GetTextInputType() const override;
  ui::TextInputMode GetTextInputMode() const override;
  base::i18n::TextDirection GetTextDirection() const override;
  int GetTextInputFlags() const override;
  bool CanComposeInline() const override;
  gfx::Rect GetCaretBounds() const override;
  gfx::Rect GetSelectionBoundingBox() const override;
  bool GetCompositionCharacterBounds(size_t index,
                                     gfx::Rect* rect) const override;
  bool HasCompositionText() const override;
  FocusReason GetFocusReason() const override;
  bool GetTextRange(gfx::Range* range) const override;
  bool GetCompositionTextRange(gfx::Range* range) const override;
  bool GetEditableSelectionRange(gfx::Range* range) const override;
  bool SetEditableSelectionRange(const gfx::Range& range) override;
  bool DeleteRange(const gfx::Range& range) override;
  bool GetTextFromRange(const gfx::Range& range,
                        std::u16string* text) const override;
  void OnInputMethodChanged() override;
  bool ChangeTextDirectionAndLayoutAlignment(
      base::i18n::TextDirection direction) override;
  void ExtendSelectionAndDelete(size_t before, size_t after) override;
  void EnsureCaretNotInRect(const gfx::Rect& rect) override;
  bool IsTextEditCommandEnabled(ui::TextEditCommand command) const override;
  void SetTextEditCommandForNextKeyEvent(ui::TextEditCommand command) override;

  // Edits the field as AppKit's key bindings or the Edit menu said, instead of
  // forwarding the key event that came with it: that has the keys of
  // views::Textfield, such as Ctrl-Shift-Backspace for Cmd-Backspace. Returns
  // whether the chrome took it, or nothing if the event is an ordinary key.
  std::optional<bool> SendScheduledCommand();

  ukm::SourceId GetClientSourceForMetrics() const override;
  bool ShouldDoLearning() override;
  void GetActiveTextInputControlLayoutBounds(
      std::optional<gfx::Rect>* control_bounds,
      std::optional<gfx::Rect>* selection_bounds) override;

 private:
  // The focused field's text rect in screen DIPs, while a field is focused.
  std::optional<gfx::Rect> FieldRectInScreen() const;
  bool Range(uint32_t which, gfx::Range* range) const;

  const uintptr_t handle_;
  const raw_ptr<views::View> anchor_;
  std::optional<ui::TextEditCommand> scheduled_command_;
  base::WeakPtrFactory<TangentSecantTextInput> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_SECANT_TEXT_INPUT_MAC_H_
