// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_secant_text_input_mac.h"

#include <algorithm>
#include <iterator>
#include <limits>
#include <utility>

#include "base/strings/utf_string_conversions.h"
#include "services/metrics/public/cpp/ukm_source_id.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "ui/base/ime/composition_text.h"
#include "ui/base/ime/text_edit_commands.h"
#include "ui/base/ime/text_input_flags.h"
#include "ui/base/ime/text_input_mode.h"
#include "ui/base/ime/text_input_type.h"
#include "ui/events/event.h"
#include "ui/events/event_constants.h"
#include "ui/gfx/geometry/rect.h"
#include "ui/gfx/geometry/rect_conversions.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/gfx/range/range.h"
#include "ui/views/view.h"

namespace tangent {

using gpui_bridge_internal::g_api;
using gpui_bridge_internal::GpuiBridgeReady;

namespace {

// `tangent_gpui_window_text_input_range`'s `which`.
constexpr uint32_t kSelection = 0;
constexpr uint32_t kComposition = 1;
constexpr uint32_t kWholeText = 2;
// `tangent_gpui_window_text_input_compose`: no selection.
constexpr uint32_t kNoLocation = std::numeric_limits<uint32_t>::max();

void* Window(uintptr_t handle) {
  return reinterpret_cast<void*>(handle);
}

// `tangent_gpui_window_handle_key`'s modifiers.
constexpr uint32_t kControl = 1;
constexpr uint32_t kOption = 2;
constexpr uint32_t kShift = 4;
constexpr uint32_t kCommand = 8;

// The Mac keys that make a Secant field do what a command says. Commands that
// aren't here come with an event that already has them.
struct Keystroke {
  ui::TextEditCommand command;
  const char* key;
  uint32_t modifiers;
};

using enum ui::TextEditCommand;
constexpr Keystroke kKeystrokes[] = {
    {DELETE_WORD_BACKWARD, "backspace", kOption},
    {DELETE_WORD_FORWARD, "delete", kOption},
    {DELETE_TO_BEGINNING_OF_LINE, "backspace", kCommand},
    {DELETE_TO_BEGINNING_OF_PARAGRAPH, "backspace", kCommand},
    {DELETE_TO_END_OF_LINE, "delete", kCommand},
    {DELETE_TO_END_OF_PARAGRAPH, "k", kControl},
    {YANK, "y", kControl},
    {MOVE_BACKWARD, "left", 0},
    {MOVE_BACKWARD_AND_MODIFY_SELECTION, "left", kShift},
    {MOVE_FORWARD, "right", 0},
    {MOVE_FORWARD_AND_MODIFY_SELECTION, "right", kShift},
    {MOVE_WORD_BACKWARD, "left", kOption},
    {MOVE_WORD_BACKWARD_AND_MODIFY_SELECTION, "left", kOption | kShift},
    {MOVE_WORD_FORWARD, "right", kOption},
    {MOVE_WORD_FORWARD_AND_MODIFY_SELECTION, "right", kOption | kShift},
    {MOVE_WORD_LEFT, "left", kOption},
    {MOVE_WORD_LEFT_AND_MODIFY_SELECTION, "left", kOption | kShift},
    {MOVE_WORD_RIGHT, "right", kOption},
    {MOVE_WORD_RIGHT_AND_MODIFY_SELECTION, "right", kOption | kShift},
    {MOVE_TO_BEGINNING_OF_PARAGRAPH, "left", kCommand},
    {MOVE_TO_BEGINNING_OF_PARAGRAPH_AND_MODIFY_SELECTION, "left",
     kCommand | kShift},
    {MOVE_TO_END_OF_PARAGRAPH, "right", kCommand},
    {MOVE_TO_END_OF_PARAGRAPH_AND_MODIFY_SELECTION, "right",
     kCommand | kShift},
    {MOVE_PARAGRAPH_BACKWARD_AND_MODIFY_SELECTION, "up", kOption | kShift},
    {MOVE_PARAGRAPH_FORWARD_AND_MODIFY_SELECTION, "down", kOption | kShift},
    {MOVE_TO_BEGINNING_OF_DOCUMENT_AND_MODIFY_SELECTION, "up",
     kCommand | kShift},
    {MOVE_TO_END_OF_DOCUMENT_AND_MODIFY_SELECTION, "down", kCommand | kShift},
    {UNDO, "z", kCommand},
    {REDO, "z", kCommand | kShift},
    {CUT, "x", kCommand},
    {COPY, "c", kCommand},
    {PASTE, "v", kCommand},
    {SELECT_ALL, "a", kCommand},
};

const Keystroke* KeystrokeFor(ui::TextEditCommand command) {
  const auto* found =
      std::ranges::find(kKeystrokes, command, &Keystroke::command);
  return found == std::end(kKeystrokes) ? nullptr : found;
}

}  // namespace

// static
bool TangentSecantTextInput::SupportedFor(uintptr_t handle) {
  return handle && GpuiBridgeReady() &&
         g_api.window_text_input_supported(Window(handle));
}

TangentSecantTextInput::TangentSecantTextInput(uintptr_t handle,
                                               views::View* anchor)
    : handle_(handle), anchor_(anchor) {}

TangentSecantTextInput::~TangentSecantTextInput() = default;

base::WeakPtr<ui::TextInputClient> TangentSecantTextInput::AsWeakPtr() {
  return weak_factory_.GetWeakPtr();
}

void TangentSecantTextInput::SetCompositionText(
    const ui::CompositionText& composition) {
  const std::string text = base::UTF16ToUTF8(composition.text);
  const bool has_selection = composition.selection.IsValid();
  g_api.window_text_input_compose(
      Window(handle_), text.c_str(),
      has_selection ? static_cast<uint32_t>(composition.selection.GetMin())
                    : kNoLocation,
      has_selection ? static_cast<uint32_t>(composition.selection.length())
                    : 0);
}

size_t TangentSecantTextInput::ConfirmCompositionText(bool keep_selection) {
  return g_api.window_text_input_confirm(Window(handle_));
}

void TangentSecantTextInput::ClearCompositionText() {
  g_api.window_text_input_compose(Window(handle_), "", kNoLocation, 0);
}

void TangentSecantTextInput::InsertText(
    const std::u16string& text,
    InsertTextCursorBehavior cursor_behavior) {
  if (text.empty()) {
    return;
  }
  g_api.window_text_input_commit(Window(handle_),
                                 base::UTF16ToUTF8(text).c_str());
}

void TangentSecantTextInput::InsertChar(const ui::KeyEvent& event) {
  const char16_t character = event.GetCharacter();
  if (character < 0x20 || character == 0x7F ||
      (event.flags() & (ui::EF_COMMAND_DOWN | ui::EF_CONTROL_DOWN))) {
    return;
  }
  InsertText(std::u16string(1, character),
             InsertTextCursorBehavior::kMoveCursorAfterText);
}

ui::TextInputType TangentSecantTextInput::GetTextInputType() const {
  if (!FieldRectInScreen()) {
    return ui::TEXT_INPUT_TYPE_NONE;
  }
  return g_api.window_text_input_secure(Window(handle_))
             ? ui::TEXT_INPUT_TYPE_PASSWORD
             : ui::TEXT_INPUT_TYPE_TEXT;
}

ui::TextInputMode TangentSecantTextInput::GetTextInputMode() const {
  return ui::TEXT_INPUT_MODE_DEFAULT;
}

base::i18n::TextDirection TangentSecantTextInput::GetTextDirection() const {
  return base::i18n::UNKNOWN_DIRECTION;
}

int TangentSecantTextInput::GetTextInputFlags() const {
  return ui::TEXT_INPUT_FLAG_NONE;
}

bool TangentSecantTextInput::CanComposeInline() const {
  return true;
}

gfx::Rect TangentSecantTextInput::GetCaretBounds() const {
  return FieldRectInScreen().value_or(gfx::Rect());
}

gfx::Rect TangentSecantTextInput::GetSelectionBoundingBox() const {
  return GetCaretBounds();
}

bool TangentSecantTextInput::GetCompositionCharacterBounds(
    size_t index,
    gfx::Rect* rect) const {
  // The field reports one rect for the text in progress.
  const std::optional<gfx::Rect> field = FieldRectInScreen();
  if (!field || !HasCompositionText()) {
    return false;
  }
  *rect = *field;
  return true;
}

bool TangentSecantTextInput::HasCompositionText() const {
  gfx::Range range;
  return Range(kComposition, &range);
}

ui::TextInputClient::FocusReason TangentSecantTextInput::GetFocusReason()
    const {
  return FOCUS_REASON_OTHER;
}

bool TangentSecantTextInput::GetTextRange(gfx::Range* range) const {
  return Range(kWholeText, range);
}

bool TangentSecantTextInput::GetCompositionTextRange(gfx::Range* range) const {
  return Range(kComposition, range);
}

bool TangentSecantTextInput::GetEditableSelectionRange(
    gfx::Range* range) const {
  return Range(kSelection, range);
}

bool TangentSecantTextInput::SetEditableSelectionRange(
    const gfx::Range& range) {
  return range.IsValid() &&
         g_api.window_text_input_select(
             Window(handle_), static_cast<uint32_t>(range.GetMin()),
             static_cast<uint32_t>(range.length()));
}

bool TangentSecantTextInput::DeleteRange(const gfx::Range& range) {
  // AppKit calls this just before the text that replaces the range, often
  // with an invalid or empty range meaning "the selection as it is".
  // Selecting it makes that text replace it, in one edit.
  if (!range.IsValid() || range.is_empty()) {
    return true;
  }
  return SetEditableSelectionRange(range);
}

bool TangentSecantTextInput::GetTextFromRange(const gfx::Range& range,
                                              std::u16string* text) const {
  gfx::Range whole;
  if (!range.IsValid() || !GetTextRange(&whole) ||
      range.GetMin() > whole.end()) {
    return false;
  }
  const uint32_t location = static_cast<uint32_t>(range.GetMin());
  const uint32_t length = static_cast<uint32_t>(
      std::min<size_t>(range.length(), whole.end() - range.GetMin()));
  std::u16string units(length, u'\0');
  const int32_t written = g_api.window_text_input_substring(
      Window(handle_), location, length,
      reinterpret_cast<uint16_t*>(units.data()), length);
  if (written < 0) {
    return false;
  }
  units.resize(static_cast<size_t>(written));
  *text = std::move(units);
  return true;
}

void TangentSecantTextInput::OnInputMethodChanged() {}

bool TangentSecantTextInput::ChangeTextDirectionAndLayoutAlignment(
    base::i18n::TextDirection direction) {
  return false;
}

void TangentSecantTextInput::ExtendSelectionAndDelete(size_t before,
                                                      size_t after) {}

void TangentSecantTextInput::EnsureCaretNotInRect(const gfx::Rect& rect) {}

bool TangentSecantTextInput::IsTextEditCommandEnabled(
    ui::TextEditCommand command) const {
  if (!FieldRectInScreen() || !KeystrokeFor(command)) {
    return false;
  }
  if (command != CUT && command != COPY) {
    return true;
  }
  gfx::Range selection;
  return Range(kSelection, &selection) && !selection.is_empty() &&
         !g_api.window_text_input_secure(Window(handle_));
}

void TangentSecantTextInput::SetTextEditCommandForNextKeyEvent(
    ui::TextEditCommand command) {
  scheduled_command_ = command;
}

std::optional<bool> TangentSecantTextInput::SendScheduledCommand() {
  if (!scheduled_command_) {
    return std::nullopt;
  }
  const Keystroke* keystroke =
      KeystrokeFor(*std::exchange(scheduled_command_, std::nullopt));
  return keystroke && g_api.window_handle_key(
                          Window(handle_), /*is_down=*/true, keystroke->key,
                          /*key_char=*/nullptr, keystroke->modifiers,
                          /*is_held=*/false);
}

ukm::SourceId TangentSecantTextInput::GetClientSourceForMetrics() const {
  return ukm::kInvalidSourceId;
}

bool TangentSecantTextInput::ShouldDoLearning() {
  return false;
}

void TangentSecantTextInput::GetActiveTextInputControlLayoutBounds(
    std::optional<gfx::Rect>* control_bounds,
    std::optional<gfx::Rect>* selection_bounds) {
  const std::optional<gfx::Rect> field = FieldRectInScreen();
  *control_bounds = field;
  *selection_bounds = field;
}

std::optional<gfx::Rect> TangentSecantTextInput::FieldRectInScreen() const {
  double x = 0;
  double y = 0;
  double width = 0;
  double height = 0;
  if (!g_api.window_text_input_rect(Window(handle_), &x, &y, &width, &height)) {
    return std::nullopt;
  }
  gfx::Rect rect = gfx::ToEnclosingRect(gfx::RectF(
      static_cast<float>(x), static_cast<float>(y), static_cast<float>(width),
      static_cast<float>(height)));
  views::View::ConvertRectToScreen(anchor_, &rect);
  return rect;
}

bool TangentSecantTextInput::Range(uint32_t which, gfx::Range* range) const {
  uint32_t location = 0;
  uint32_t length = 0;
  if (!g_api.window_text_input_range(Window(handle_), which, &location,
                                     &length)) {
    return false;
  }
  *range = gfx::Range(location, location + length);
  return true;
}

}  // namespace tangent
