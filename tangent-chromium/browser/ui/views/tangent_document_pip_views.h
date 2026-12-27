// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DOCUMENT_PIP_VIEWS_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DOCUMENT_PIP_VIEWS_H_

#include <memory>
#include <string>

#include "base/functional/callback_forward.h"
#include "base/memory/raw_ptr.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/views/controls/button/button.h"

namespace content {
class WebContents;
}  // namespace content

namespace views {
class Background;
class BubbleDialogDelegate;
class MdTextButton;
class View;
}  // namespace views

namespace tangent {

// Document PiP top bar metrics, aligned with Tangent's Video PiP controls.
inline constexpr int kTangentDocPipTopBarHeight = 44;
inline constexpr int kTangentDocPipActionSize = 28;
inline constexpr int kTangentDocPipActionSpacing = 6;
inline constexpr int kTangentDocPipHorizontalInset = 12;
inline constexpr int kTangentDocPipVerticalInset =
    (kTangentDocPipTopBarHeight - kTangentDocPipActionSize) / 2;
inline constexpr int kTangentDocPipIconSize = 18;
inline constexpr int kTangentDocPipMediaIconSize = 15;
inline constexpr int kTangentDocPipLocationIconSize = 14;

inline constexpr SkColor kTangentDocPipTopBarTopColor =
    SkColorSetRGB(0x14, 0x15, 0x1C);
inline constexpr SkColor kTangentDocPipTopBarBottomColor =
    SkColorSetRGB(0x0E, 0x0F, 0x15);
inline constexpr SkColor kTangentDocPipForegroundActive =
    SkColorSetA(SK_ColorWHITE, 0xEE);
inline constexpr SkColor kTangentDocPipForegroundInactive =
    SkColorSetA(SK_ColorWHITE, 0x7A);

// Top bar backdrop: deep obsidian vertical gradient with a crisp bottom
// hairline so the Document PiP chrome matches Tangent's dark PiP glass.
std::unique_ptr<views::Background> CreateTangentDocPipTopBarBackground();

// Capsule glass pill behind the origin and site-info icon, matching Video
// PiP's frosted origin pill.
std::unique_ptr<views::Background> CreateTangentDocPipOriginPillBackground();

// Circular frosted glass badge for active media (camera/mic) indicator in the
// Document PiP header so it harmonizes with the glass Back-to-Tab and Close
// buttons.
std::unique_ptr<views::Background>
CreateTangentDocPipMediaIndicatorBackground();

// Event-transparent full-window overlay that paints the 1px top-to-bottom
// specular glass rim around the 14pt rounded Document PiP window, identical to
// Tangent's Video PiP border overlay.
std::unique_ptr<views::View> CreateTangentDocPipBorderOverlay();

// Outputs created by BuildTangentAutoPipCardContent so AutoPipSettingView
// retains direct references for WantsEvent(), testing, and lifecycle.
struct TangentAutoPipCardParts {
  std::unique_ptr<views::View> root;
  raw_ptr<views::MdTextButton> allow_once_button = nullptr;
  raw_ptr<views::MdTextButton> allow_every_visit_button = nullptr;
  raw_ptr<views::MdTextButton> block_button = nullptr;
};

// Configures AutoPipSettingView's BubbleDialogDelegate to render as a dark
// floating Tangent glass card with rounded corners and no stock Chrome title
// chrome.
void ConfigureTangentAutoPipBubble(views::BubbleDialogDelegate* bubble);

// Builds Tangent's floating-glass Auto-PiP permission card contents (medallion
// header, recessed description well, side-by-side Don't allow / Allow pair, and
// quiet Allow this time action beneath).
TangentAutoPipCardParts BuildTangentAutoPipCardContent(
    const std::u16string& origin_text,
    views::Button::PressedCallback on_allow_every_visit,
    views::Button::PressedCallback on_allow_once,
    views::Button::PressedCallback on_block,
    int allow_every_visit_id,
    int allow_once_id,
    int block_id);

// True when `opener` belongs to a Tangent workspace tab with a live Tangent
// viewport that can present it (including regular space tabs, favorites, and
// ephemeral incognito tabs).
bool HasTangentWorkspaceTab(content::WebContents* opener);

// Routes PiP "Back to tab" through Tangent's workspace authority: selects the
// opener's space (if needed) and tab in the appropriate live Tangent viewport
// window and activates that viewport rather than the hidden space-host Browser.
// Returns false when `opener` is not owned by a Tangent workspace viewport.
bool FocusPictureInPictureOpener(content::WebContents* opener);

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_DOCUMENT_PIP_VIEWS_H_
