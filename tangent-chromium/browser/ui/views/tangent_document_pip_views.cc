// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_document_pip_views.h"

#include <algorithm>
#include <utility>

#include "cc/paint/paint_flags.h"
#include "cc/paint/paint_shader.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window.h"
#include "chrome/browser/ui/views/overlay/constants.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_pip_icons.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "third_party/skia/include/core/SkColor.h"
#include "ui/base/cursor/cursor.h"
#include "ui/base/metadata/metadata_header_macros.h"
#include "ui/base/metadata/metadata_impl_macros.h"
#include "ui/base/models/image_model.h"
#include "ui/color/color_provider_key.h"
#include "ui/compositor/layer.h"
#include "ui/gfx/canvas.h"
#include "ui/gfx/font_list.h"
#include "ui/gfx/geometry/insets.h"
#include "ui/gfx/geometry/rect_f.h"
#include "ui/views/accessibility/view_accessibility.h"
#include "ui/views/animation/ink_drop.h"
#include "ui/views/background.h"
#include "ui/views/border.h"
#include "ui/views/bubble/bubble_dialog_delegate_view.h"
#include "ui/views/controls/button/md_text_button.h"
#include "ui/views/controls/highlight_path_generator.h"
#include "ui/views/controls/image_view.h"
#include "ui/views/controls/label.h"
#include "ui/views/controls/styled_label.h"
#include "ui/views/layout/box_layout.h"
#include "ui/views/layout/box_layout_view.h"
#include "ui/views/layout/flex_layout.h"
#include "ui/views/layout/flex_layout_view.h"
#include "ui/views/view.h"
#include "ui/views/view_class_properties.h"

namespace tangent {

namespace {

constexpr int kAutoPipCardWidth = 286;
constexpr int kAutoPipCardRadius = 14;
constexpr int kAutoPipCardPadding = 14;
constexpr int kAutoPipButtonHeight = 30;
constexpr int kAutoPipQuietButtonHeight = 26;
constexpr float kAutoPipButtonRadius = 9.0f;
constexpr float kAutoPipQuietButtonRadius = 8.0f;

// Vertical gradient fill + vertical 2- or 3-stop hairline stroke inside
// rounded rect bounds.
void PaintGlassRoundedRect(gfx::Canvas* canvas,
                           const gfx::RectF& bounds,
                           float radius,
                           SkColor fill_top,
                           SkColor fill_bottom,
                           SkColor rim_top,
                           SkColor rim_bottom) {
  if (bounds.IsEmpty()) {
    return;
  }

  cc::PaintFlags fill_flags;
  fill_flags.setAntiAlias(true);
  fill_flags.setStyle(cc::PaintFlags::kFill_Style);
  if (fill_top == fill_bottom) {
    fill_flags.setColor(fill_top);
  } else {
    const SkPoint pts[2] = {
        SkPoint::Make(bounds.CenterPoint().x(), bounds.y()),
        SkPoint::Make(bounds.CenterPoint().x(), bounds.bottom())};
    const SkColor4f cols[2] = {SkColor4f::FromColor(fill_top),
                               SkColor4f::FromColor(fill_bottom)};
    fill_flags.setShader(cc::PaintShader::MakeLinearGradient(
        pts, cols, nullptr, 2, SkTileMode::kClamp));
  }
  canvas->DrawRoundRect(bounds, radius, fill_flags);

  if (SkColorGetA(rim_top) == 0 && SkColorGetA(rim_bottom) == 0) {
    return;
  }

  gfx::RectF stroke = bounds;
  stroke.Inset(0.5f);
  const SkPoint pts[2] = {
      SkPoint::Make(stroke.CenterPoint().x(), stroke.y()),
      SkPoint::Make(stroke.CenterPoint().x(), stroke.bottom())};
  const SkColor4f cols[2] = {SkColor4f::FromColor(rim_top),
                             SkColor4f::FromColor(rim_bottom)};
  cc::PaintFlags rim_flags;
  rim_flags.setAntiAlias(true);
  rim_flags.setStyle(cc::PaintFlags::kStroke_Style);
  rim_flags.setStrokeWidth(1.0f);
  rim_flags.setShader(cc::PaintShader::MakeLinearGradient(
      pts, cols, nullptr, 2, SkTileMode::kClamp));
  canvas->DrawRoundRect(stroke, std::max(0.0f, radius - 0.5f), rim_flags);
}

class DocPipTopBarBackground : public views::Background {
 public:
  DocPipTopBarBackground() = default;
  ~DocPipTopBarBackground() override = default;

  void Paint(gfx::Canvas* canvas, views::View* view) const override {
    const gfx::RectF bounds(view->GetLocalBounds());
    if (bounds.IsEmpty()) {
      return;
    }
    const SkPoint pts[2] = {
        SkPoint::Make(bounds.CenterPoint().x(), bounds.y()),
        SkPoint::Make(bounds.CenterPoint().x(), bounds.bottom())};
    const SkColor4f cols[2] = {
        SkColor4f::FromColor(kTangentDocPipTopBarTopColor),
        SkColor4f::FromColor(kTangentDocPipTopBarBottomColor)};
    cc::PaintFlags fill_flags;
    fill_flags.setStyle(cc::PaintFlags::kFill_Style);
    fill_flags.setShader(cc::PaintShader::MakeLinearGradient(
        pts, cols, nullptr, 2, SkTileMode::kClamp));
    canvas->DrawRect(bounds, fill_flags);

    // Subtle hairline separating the glass header from the page content.
    cc::PaintFlags divider;
    divider.setStyle(cc::PaintFlags::kFill_Style);
    divider.setColor(SkColorSetARGB(0x16, 0xFF, 0xFF, 0xFF));
    canvas->DrawRect(gfx::RectF(bounds.x(), bounds.bottom() - 1.0f,
                                bounds.width(), 1.0f),
                     divider);
  }
};

class DocPipOriginPillBackground : public views::Background {
 public:
  DocPipOriginPillBackground() = default;
  ~DocPipOriginPillBackground() override = default;

  void Paint(gfx::Canvas* canvas, views::View* view) const override {
    const gfx::RectF bounds(view->GetLocalBounds());
    const float radius = std::min(bounds.width(), bounds.height()) * 0.5f;
    PaintGlassRoundedRect(canvas, bounds, radius,
                          SkColorSetARGB(0x96, 0x1D, 0x1F, 0x28),
                          SkColorSetARGB(0x88, 0x14, 0x15, 0x1C),
                          SkColorSetARGB(0x2E, 0xFF, 0xFF, 0xFF),
                          SkColorSetARGB(0x12, 0xFF, 0xFF, 0xFF));
  }
};

class DocPipMediaIndicatorBackground : public views::Background {
 public:
  DocPipMediaIndicatorBackground() = default;
  ~DocPipMediaIndicatorBackground() override = default;

  void Paint(gfx::Canvas* canvas, views::View* view) const override {
    const gfx::RectF bounds(view->GetLocalBounds());
    const float radius = std::min(bounds.width(), bounds.height()) * 0.5f;
    // Deep glass circle with a restrained crimson live-capture tint.
    PaintGlassRoundedRect(canvas, bounds, radius,
                          SkColorSetARGB(0xB8, 0x2C, 0x15, 0x19),
                          SkColorSetARGB(0xA6, 0x1D, 0x11, 0x16),
                          SkColorSetARGB(0x4A, 0xFF, 0x90, 0x90),
                          SkColorSetARGB(0x18, 0xFF, 0xFF, 0xFF));
  }
};

class DocPipBorderOverlayView : public views::View {
  METADATA_HEADER(DocPipBorderOverlayView, views::View)

 public:
  DocPipBorderOverlayView() {
    SetCanProcessEventsWithinSubtree(false);
    SetPaintToLayer(ui::LAYER_TEXTURED);
    layer()->SetFillsBoundsOpaquely(false);
    layer()->SetName("TangentDocPipBorderOverlayView");
  }
  ~DocPipBorderOverlayView() override = default;

  void OnPaint(gfx::Canvas* canvas) override {
    gfx::RectF rect(GetLocalBounds());
    if (rect.IsEmpty()) {
      return;
    }
    rect.Inset(0.5f);
    const SkPoint points[2] = {
        SkPoint::Make(rect.CenterPoint().x(), rect.y()),
        SkPoint::Make(rect.CenterPoint().x(), rect.bottom())};
    const SkColor4f colors[3] = {
        SkColor4f::FromColor(SkColorSetARGB(0x3D, 0xFF, 0xFF, 0xFF)),
        SkColor4f::FromColor(SkColorSetARGB(0x18, 0xFF, 0xFF, 0xFF)),
        SkColor4f::FromColor(SkColorSetARGB(0x12, 0xFF, 0xFF, 0xFF))};
    const SkScalar pos[3] = {0.0f, 0.45f, 1.0f};
    cc::PaintFlags flags;
    flags.setAntiAlias(true);
    flags.setStyle(cc::PaintFlags::kStroke_Style);
    flags.setStrokeWidth(1.0f);
    flags.setShader(cc::PaintShader::MakeLinearGradient(
        points, colors, pos, 3, SkTileMode::kClamp));
    canvas->DrawRoundRect(rect, kTangentPipCornerRadius - 0.5f, flags);
  }
};

BEGIN_METADATA(DocPipBorderOverlayView)
END_METADATA

class AutoPipCardShellBackground : public views::Background {
 public:
  AutoPipCardShellBackground() = default;
  ~AutoPipCardShellBackground() override = default;

  void Paint(gfx::Canvas* canvas, views::View* view) const override {
    const gfx::RectF bounds(view->GetLocalBounds());
    PaintGlassRoundedRect(canvas, bounds, static_cast<float>(kAutoPipCardRadius),
                          SkColorSetARGB(0xF6, 0x1A, 0x1C, 0x24),
                          SkColorSetARGB(0xF6, 0x12, 0x13, 0x19),
                          SkColorSetARGB(0x3A, 0xFF, 0xFF, 0xFF),
                          SkColorSetARGB(0x14, 0xFF, 0xFF, 0xFF));
  }
};

class TangentAutoPipCardView : public views::BoxLayoutView {
  METADATA_HEADER(TangentAutoPipCardView, views::BoxLayoutView)

 public:
  TangentAutoPipCardView() {
    SetOrientation(views::BoxLayout::Orientation::kVertical);
    SetBetweenChildSpacing(12);
    SetInsideBorderInsets(gfx::Insets(kAutoPipCardPadding));
    SetBackground(std::make_unique<AutoPipCardShellBackground>());
  }
  ~TangentAutoPipCardView() override = default;
};

BEGIN_METADATA(TangentAutoPipCardView)
END_METADATA

class AutoPipMedallionBackground : public views::Background {
 public:
  AutoPipMedallionBackground() = default;
  ~AutoPipMedallionBackground() override = default;

  void Paint(gfx::Canvas* canvas, views::View* view) const override {
    const gfx::RectF bounds(view->GetLocalBounds());
    PaintGlassRoundedRect(canvas, bounds, 8.0f,
                          SkColorSetARGB(0x22, 0xFF, 0xFF, 0xFF),
                          SkColorSetARGB(0x14, 0xFF, 0xFF, 0xFF),
                          SkColorSetARGB(0x28, 0xFF, 0xFF, 0xFF),
                          SkColorSetARGB(0x10, 0xFF, 0xFF, 0xFF));
  }
};

class AutoPipWellBackground : public views::Background {
 public:
  AutoPipWellBackground() = default;
  ~AutoPipWellBackground() override = default;

  void Paint(gfx::Canvas* canvas, views::View* view) const override {
    const gfx::RectF bounds(view->GetLocalBounds());
    PaintGlassRoundedRect(canvas, bounds, 10.0f,
                          SkColorSetARGB(0x46, 0x06, 0x07, 0x0B),
                          SkColorSetARGB(0x36, 0x08, 0x09, 0x0E),
                          SkColorSetARGB(0x14, 0xFF, 0xFF, 0xFF),
                          SkColorSetARGB(0x1C, 0xFF, 0xFF, 0xFF));
  }
};

// Matches Secant's three card button faces (Filled, Ghost, Quiet) while
// inheriting MdTextButton so AutoPipSettingView's existing button contracts,
// accessibility, keyboard focus, and hit-testing remain intact.
class TangentAutoPipButton : public views::MdTextButton {
  METADATA_HEADER(TangentAutoPipButton, views::MdTextButton)

 public:
  enum class Look { kFilled, kGhost, kQuiet };

  TangentAutoPipButton(PressedCallback callback,
                       const std::u16string& text,
                       Look look)
      : views::MdTextButton(std::move(callback), text), look_(look) {
    SetHorizontalAlignment(gfx::ALIGN_CENTER);
    const int height =
        look_ == Look::kQuiet ? kAutoPipQuietButtonHeight : kAutoPipButtonHeight;
    const float radius =
        look_ == Look::kQuiet ? kAutoPipQuietButtonRadius : kAutoPipButtonRadius;
    SetMinSize(gfx::Size(0, height));
    SetCornerRadius(radius);
    SetCustomPadding(gfx::Insets::VH(0, 12));
    SetStyle(ui::ButtonStyle::kText);
    SetHasInkDropActionOnClick(false);
    views::InstallRoundRectHighlightPathGenerator(this, gfx::Insets(), radius);

    // Match Secant's crisp 12.5px / 12px card button typography.
    const gfx::FontList base_font;
    const int size_delta = (look_ == Look::kQuiet ? 12 : 13) -
                           base_font.GetFontSize();
    const gfx::Font::Weight weight = look_ == Look::kFilled
                                         ? gfx::Font::Weight::SEMIBOLD
                                         : gfx::Font::Weight::MEDIUM;
    label()->SetFontList(base_font.Derive(size_delta, gfx::Font::NORMAL, weight));
    label()->SetAutoColorReadabilityEnabled(false);

    ApplyTextColors();
  }

  ~TangentAutoPipButton() override = default;

  ui::Cursor GetCursor(const ui::MouseEvent& event) override {
    return GetEnabled() ? ui::mojom::CursorType::kHand
                        : views::MdTextButton::GetCursor(event);
  }

  void OnThemeChanged() override {
    views::MdTextButton::OnThemeChanged();
    ApplyTextColors();
    SchedulePaint();
  }

  void StateChanged(ButtonState old_state) override {
    views::MdTextButton::StateChanged(old_state);
    SchedulePaint();
  }

  void PaintButtonContents(gfx::Canvas* canvas) override {
    const gfx::RectF bounds(GetLocalBounds());
    const float radius =
        look_ == Look::kQuiet ? kAutoPipQuietButtonRadius : kAutoPipButtonRadius;
    const ButtonState state = GetState();
    const bool hovered = state == STATE_HOVERED;
    const bool pressed = state == STATE_PRESSED;

    switch (look_) {
      case Look::kFilled: {
        // Lit from above: rich indigo-blue gradient matching Secant's dark
        // primary accent fill, shifting brighter on hover and deeper on press.
        const SkColor top = pressed   ? SkColorSetRGB(0x3B, 0x62, 0xD4)
                            : hovered ? SkColorSetRGB(0x5B, 0x89, 0xFF)
                                      : SkColorSetRGB(0x4E, 0x7D, 0xFA);
        const SkColor bot = pressed   ? SkColorSetRGB(0x2D, 0x50, 0xB8)
                            : hovered ? SkColorSetRGB(0x44, 0x6F, 0xE6)
                                      : SkColorSetRGB(0x39, 0x64, 0xDC);
        PaintGlassRoundedRect(canvas, bounds, radius, top, bot,
                              SkColorSetARGB(0x60, 0xFF, 0xFF, 0xFF),
                              SkColorSetARGB(0x36, 0x00, 0x00, 0x00));
        break;
      }
      case Look::kGhost: {
        const SkColor fill = pressed   ? SkColorSetARGB(0x24, 0xFF, 0xFF, 0xFF)
                             : hovered ? SkColorSetARGB(0x1C, 0xFF, 0xFF, 0xFF)
                                       : SkColorSetARGB(0x12, 0xFF, 0xFF, 0xFF);
        PaintGlassRoundedRect(canvas, bounds, radius, fill, fill,
                              SkColorSetARGB(0x28, 0xFF, 0xFF, 0xFF),
                              SkColorSetARGB(0x14, 0xFF, 0xFF, 0xFF));
        break;
      }
      case Look::kQuiet: {
        if (hovered || pressed) {
          const SkColor fill = pressed ? SkColorSetARGB(0x1E, 0xFF, 0xFF, 0xFF)
                                       : SkColorSetARGB(0x12, 0xFF, 0xFF, 0xFF);
          PaintGlassRoundedRect(canvas, bounds, radius, fill, fill,
                                SK_ColorTRANSPARENT, SK_ColorTRANSPARENT);
        }
        break;
      }
    }
    views::MdTextButton::PaintButtonContents(canvas);
  }

  void UpdateBackgroundColor() override {
    // Custom PaintButtonContents owns the glass fill and specular rim.
    SetBackground(nullptr);
  }

 private:
  void ApplyTextColors() {
    switch (look_) {
      case Look::kFilled:
        SetEnabledTextColors(SkColorSetARGB(0xF8, 0xFF, 0xFF, 0xFF));
        SetTextColor(STATE_HOVERED, SkColorSetARGB(0xFF, 0xFF, 0xFF, 0xFF));
        SetTextColor(STATE_PRESSED, SkColorSetARGB(0xF0, 0xFF, 0xFF, 0xFF));
        break;
      case Look::kGhost:
        SetEnabledTextColors(SkColorSetARGB(0xEB, 0xFF, 0xFF, 0xFF));
        SetTextColor(STATE_HOVERED, SkColorSetARGB(0xFF, 0xFF, 0xFF, 0xFF));
        SetTextColor(STATE_PRESSED, SkColorSetARGB(0xDC, 0xFF, 0xFF, 0xFF));
        break;
      case Look::kQuiet:
        SetEnabledTextColors(SkColorSetARGB(0xA6, 0xFF, 0xFF, 0xFF));
        SetTextColor(STATE_HOVERED, SkColorSetARGB(0xF0, 0xFF, 0xFF, 0xFF));
        SetTextColor(STATE_PRESSED, SkColorSetARGB(0xD8, 0xFF, 0xFF, 0xFF));
        break;
    }
  }

  const Look look_;
};

BEGIN_METADATA(TangentAutoPipButton)
END_METADATA

}  // namespace

std::unique_ptr<views::Background> CreateTangentDocPipTopBarBackground() {
  return std::make_unique<DocPipTopBarBackground>();
}

std::unique_ptr<views::Background> CreateTangentDocPipOriginPillBackground() {
  return std::make_unique<DocPipOriginPillBackground>();
}

std::unique_ptr<views::Background>
CreateTangentDocPipMediaIndicatorBackground() {
  return std::make_unique<DocPipMediaIndicatorBackground>();
}

std::unique_ptr<views::View> CreateTangentDocPipBorderOverlay() {
  return std::make_unique<DocPipBorderOverlayView>();
}

void ConfigureTangentAutoPipBubble(views::BubbleDialogDelegate* bubble) {
  bubble->set_fixed_width(kAutoPipCardWidth);
  bubble->set_use_custom_frame(true);
  bubble->set_frame_margins({.contents = gfx::Insets(), .title = gfx::Insets()});
  bubble->set_shadow_config(
      {.shadow_type = views::BubbleBorder::STANDARD_SHADOW, .elevation = 3});
  bubble->set_border_style({.draw_border_stroke = false});
  bubble->set_corner_radius(kAutoPipCardRadius);
  bubble->SetBackgroundColor(SkColorSetRGB(0x14, 0x15, 0x1C));
}

TangentAutoPipCardParts BuildTangentAutoPipCardContent(
    const std::u16string& origin_text,
    views::Button::PressedCallback on_allow_every_visit,
    views::Button::PressedCallback on_allow_once,
    views::Button::PressedCallback on_block,
    int allow_every_visit_id,
    int allow_once_id,
    int block_id) {
  TangentAutoPipCardParts parts;

  auto root = std::make_unique<TangentAutoPipCardView>();

  // 1. Header: 28x28 glass medallion + "<origin> wants to" two-tone title.
  auto* header = root->AddChildView(std::make_unique<views::FlexLayoutView>());
  header->SetOrientation(views::LayoutOrientation::kHorizontal);
  header->SetCrossAxisAlignment(views::LayoutAlignment::kCenter);

  auto* medallion =
      header->AddChildView(std::make_unique<views::BoxLayoutView>());
  medallion->SetPreferredSize(gfx::Size(28, 28));
  medallion->SetMainAxisAlignment(views::BoxLayout::MainAxisAlignment::kCenter);
  medallion->SetCrossAxisAlignment(
      views::BoxLayout::CrossAxisAlignment::kCenter);
  medallion->SetBackground(std::make_unique<AutoPipMedallionBackground>());
  medallion->SetProperty(views::kMarginsKey, gfx::Insets::TLBR(0, 0, 0, 10));

  auto* medal_icon =
      medallion->AddChildView(std::make_unique<views::ImageView>());
  medal_icon->SetImage(ui::ImageModel::FromVectorIcon(
      tangent::pip_icons::kBackToTab, SkColorSetARGB(0xEE, 0xFF, 0xFF, 0xFF),
      15));

  const std::u16string wants = u" wants to";
  const std::u16string full_title = origin_text + wants;
  auto* title = header->AddChildView(std::make_unique<views::StyledLabel>());
  title->SetText(full_title);
  title->SetHorizontalAlignment(gfx::ALIGN_LEFT);
  title->SetAutoColorReadabilityEnabled(false);
  title->SetProperty(
      views::kFlexBehaviorKey,
      views::FlexSpecification(views::LayoutOrientation::kHorizontal,
                               views::MinimumFlexSizeRule::kScaleToZero,
                               views::MaximumFlexSizeRule::kUnbounded));

  const gfx::FontList base_font;
  views::StyledLabel::RangeStyleInfo origin_style;
  origin_style.custom_font =
      base_font.Derive(13 - base_font.GetFontSize(), gfx::Font::NORMAL,
                       gfx::Font::Weight::SEMIBOLD);
  origin_style.override_color = SkColorSetARGB(0xF5, 0xFF, 0xFF, 0xFF);
  title->AddStyleRange(gfx::Range(0, origin_text.size()), origin_style);

  views::StyledLabel::RangeStyleInfo wants_style;
  wants_style.custom_font =
      base_font.Derive(13 - base_font.GetFontSize(), gfx::Font::NORMAL,
                       gfx::Font::Weight::NORMAL);
  wants_style.override_color = SkColorSetARGB(0x9E, 0xFF, 0xFF, 0xFF);
  title->AddStyleRange(gfx::Range(origin_text.size(), full_title.size()),
                       wants_style);

  // 2. Recessed permission well (mirrors Secant's well_rows).
  auto* well = root->AddChildView(std::make_unique<views::FlexLayoutView>());
  well->SetOrientation(views::LayoutOrientation::kHorizontal);
  well->SetCrossAxisAlignment(views::LayoutAlignment::kCenter);
  well->SetInteriorMargin(gfx::Insets::VH(9, 11));
  well->SetBackground(std::make_unique<AutoPipWellBackground>());

  auto* well_icon = well->AddChildView(std::make_unique<views::ImageView>());
  well_icon->SetImage(ui::ImageModel::FromVectorIcon(
      tangent::pip_icons::kBackToTab, SkColorSetARGB(0x9E, 0xFF, 0xFF, 0xFF),
      14));
  well_icon->SetProperty(views::kMarginsKey, gfx::Insets::TLBR(0, 0, 0, 9));

  auto* desc = well->AddChildView(std::make_unique<views::Label>(
      u"Open picture-in-picture automatically"));
  desc->SetFontList(base_font.Derive(12 - base_font.GetFontSize(),
                                     gfx::Font::NORMAL,
                                     gfx::Font::Weight::MEDIUM));
  desc->SetEnabledColor(SkColorSetARGB(0xEB, 0xFF, 0xFF, 0xFF));
  desc->SetBackgroundColor(SK_ColorTRANSPARENT);
  desc->SetAutoColorReadabilityEnabled(false);
  desc->SetMultiLine(true);
  desc->SetHorizontalAlignment(gfx::ALIGN_LEFT);
  desc->SetProperty(
      views::kFlexBehaviorKey,
      views::FlexSpecification(views::LayoutOrientation::kHorizontal,
                               views::MinimumFlexSizeRule::kScaleToZero,
                               views::MaximumFlexSizeRule::kUnbounded));

  // 3. Action stack: Don't allow (Ghost) + Allow (Filled) side by side, with
  //    Allow this time (Quiet) tight underneath — exact Secant card cadence.
  auto* actions = root->AddChildView(std::make_unique<views::BoxLayoutView>());
  actions->SetOrientation(views::BoxLayout::Orientation::kVertical);
  actions->SetBetweenChildSpacing(6);

  auto* pair = actions->AddChildView(std::make_unique<views::BoxLayoutView>());
  pair->SetOrientation(views::BoxLayout::Orientation::kHorizontal);
  pair->SetBetweenChildSpacing(8);

  auto* block = pair->AddChildView(std::make_unique<TangentAutoPipButton>(
      std::move(on_block), u"Don\u2019t allow",
      TangentAutoPipButton::Look::kGhost));
  block->SetID(block_id);
  pair->SetFlexForView(block, 1);

  auto* allow = pair->AddChildView(std::make_unique<TangentAutoPipButton>(
      std::move(on_allow_every_visit), u"Allow",
      TangentAutoPipButton::Look::kFilled));
  allow->SetID(allow_every_visit_id);
  pair->SetFlexForView(allow, 1);

  auto* allow_once =
      actions->AddChildView(std::make_unique<TangentAutoPipButton>(
          std::move(on_allow_once), u"Allow this time",
          TangentAutoPipButton::Look::kQuiet));
  allow_once->SetID(allow_once_id);

  parts.root = std::move(root);
  parts.allow_every_visit_button = allow;
  parts.allow_once_button = allow_once;
  parts.block_button = block;
  return parts;
}

namespace {

void ActivateViewportWindow(Browser* viewport) {
  if (!viewport || !viewport->GetWindow()) {
    return;
  }
  viewport->GetWindow()->Show();
  viewport->GetWindow()->Activate();
}

void ActivateViewportById(const std::string& viewport_id) {
  Browser* viewport =
      DisplayContextRegistry::GetInstance()->ViewportBrowserById(viewport_id);
  ActivateViewportWindow(viewport);
}

void SelectTabAndActivateViewport(const std::string& viewport_id,
                                  workspace::TabTarget target) {
  TangentWorkspaceService::GetInstance()->SelectTab(
      viewport_id, std::move(target),
      base::BindOnce(
          [](std::string viewport_id, workspace::TabSelectionOutcome outcome) {
            if (outcome == workspace::TabSelectionOutcome::kSelected) {
              ActivateViewportById(viewport_id);
            }
          },
          viewport_id));
}

struct OpenerViewportPlan {
  std::string viewport_id;
  // Non-empty when the chosen viewport must switch spaces before selecting the
  // tab.
  std::string target_space_id;
  workspace::TabTarget target;
  bool already_displayed = false;
  bool already_active_displayed = false;
};

std::optional<OpenerViewportPlan> ResolveOpenerViewportPlan(
    content::WebContents* opener) {
  if (!opener || opener->IsBeingDestroyed()) {
    return std::nullopt;
  }

  DisplayContextRegistry* contexts = DisplayContextRegistry::GetInstance();
  TangentWorkspaceService* service = TangentWorkspaceService::GetInstance();
  const workspace::TabTarget target =
      browser_view_internal::TabTargetForContents(opener);

  // 1. Opener is already displayed in a live Tangent viewport (single tab or
  //    either pane of a split).
  const DisplayContext shown = contexts->ForContents(opener);
  if (shown.viewport_browser && shown.viewport_browser->GetWindow() &&
      !shown.viewport_id.empty()) {
    OpenerViewportPlan plan;
    plan.viewport_id = shown.viewport_id;
    plan.target = target;
    plan.already_displayed = true;
    plan.already_active_displayed =
        service->DisplayedContents(shown.viewport_id) == opener;
    return plan;
  }

  // 2. Opener lives in a space host, favorites host, or ephemeral viewport.
  const TangentWorkspaceService::ResolvedTabTarget resolved =
      service->Resolve(target);
  if (!resolved) {
    return std::nullopt;
  }

  // Ephemeral (Incognito) viewport owns its own tab strip directly.
  if (IsEphemeralViewportBrowser(resolved.host)) {
    const DisplayContext ephemeral = contexts->ForOwner(resolved.host);
    if (!ephemeral.viewport_browser || ephemeral.viewport_id.empty()) {
      return std::nullopt;
    }
    OpenerViewportPlan plan;
    plan.viewport_id = ephemeral.viewport_id;
    plan.target = target;
    return plan;
  }

  const std::vector<DisplayContext> viewports = contexts->AllByFocusRecency();
  auto find_first_regular_viewport = [&]() -> const DisplayContext* {
    for (const DisplayContext& ctx : viewports) {
      if (ctx.viewport_browser && !ctx.viewport_id.empty() &&
          !IsEphemeralViewportBrowser(ctx.viewport_browser)) {
        return &ctx;
      }
    }
    return nullptr;
  };

  if (resolved.is_favorite) {
    // Prefer a viewport whose committed space already belongs to the favorite's
    // profile so we don't switch spaces unnecessarily.
    for (const DisplayContext& ctx : viewports) {
      if (!ctx.viewport_browser || ctx.viewport_id.empty() ||
          IsEphemeralViewportBrowser(ctx.viewport_browser)) {
        continue;
      }
      const std::string committed_id =
          service->CommittedSpaceId(ctx.viewport_id);
      const std::optional<workspace::SpaceRecord> space =
          service->FindSpace(committed_id);
      if (space && space->profile_key == target.profile_key) {
        OpenerViewportPlan plan;
        plan.viewport_id = ctx.viewport_id;
        plan.target = target;
        return plan;
      }
    }

    const DisplayContext* fallback_viewport = find_first_regular_viewport();
    if (!fallback_viewport) {
      return std::nullopt;
    }
    std::string target_space_id;
    for (const workspace::SpaceRecord& space :
         service->CatalogSnapshot().spaces) {
      if (space.profile_key == target.profile_key) {
        target_space_id = space.id.value();
        break;
      }
    }
    if (target_space_id.empty()) {
      return std::nullopt;
    }
    OpenerViewportPlan plan;
    plan.viewport_id = fallback_viewport->viewport_id;
    plan.target_space_id = std::move(target_space_id);
    plan.target = target;
    return plan;
  }

  if (!resolved.space_id || resolved.space_id->value().empty()) {
    return std::nullopt;
  }
  const std::string target_space_id = resolved.space_id->value();

  // Prefer the most recently focused viewport already showing this space.
  for (const DisplayContext& ctx : viewports) {
    if (!ctx.viewport_browser || ctx.viewport_id.empty() ||
        IsEphemeralViewportBrowser(ctx.viewport_browser)) {
      continue;
    }
    if (service->CommittedSpaceId(ctx.viewport_id) == target_space_id) {
      OpenerViewportPlan plan;
      plan.viewport_id = ctx.viewport_id;
      plan.target = target;
      return plan;
    }
  }

  const DisplayContext* fallback_viewport = find_first_regular_viewport();
  if (!fallback_viewport) {
    return std::nullopt;
  }
  OpenerViewportPlan plan;
  plan.viewport_id = fallback_viewport->viewport_id;
  plan.target_space_id = target_space_id;
  plan.target = target;
  return plan;
}

}  // namespace

bool HasTangentWorkspaceTab(content::WebContents* opener) {
  return ResolveOpenerViewportPlan(opener).has_value();
}

bool FocusPictureInPictureOpener(content::WebContents* opener) {
  std::optional<OpenerViewportPlan> plan = ResolveOpenerViewportPlan(opener);
  if (!plan) {
    return false;
  }

  if (plan->already_displayed) {
    if (plan->already_active_displayed) {
      ActivateViewportById(plan->viewport_id);
    } else {
      SelectTabAndActivateViewport(plan->viewport_id, std::move(plan->target));
    }
    return true;
  }

  if (plan->target_space_id.empty()) {
    SelectTabAndActivateViewport(plan->viewport_id, std::move(plan->target));
    return true;
  }

  TangentWorkspaceService::GetInstance()->SelectSpace(
      plan->viewport_id, plan->target_space_id,
      base::BindOnce(
          [](std::string viewport_id, workspace::TabTarget target,
             workspace::SelectionOutcome outcome) {
            if (outcome == workspace::SelectionOutcome::kCommitted) {
              SelectTabAndActivateViewport(viewport_id, std::move(target));
            }
          },
          plan->viewport_id, std::move(plan->target)));
  return true;
}

}  // namespace tangent
