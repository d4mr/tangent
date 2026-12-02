#!/usr/bin/env python3
"""Style Chromium's Video Picture-in-Picture window to match Tangent's UI
patterns and enable 2-finger trackpad drag repositioning anywhere on the PiP.

1. Continuous 14pt squircle window corners + native floating shadow + luminous
   inside glass bezel rim (`video_overlay_window_native_widget_mac.{h,mm}`,
   `video_overlay_window_views.{h,cc}`).
2. Tangent obsidian glass pill buttons (`overlay_window_image_button.cc`,
   `playback_image_button.cc`, `close_image_button.cc`,
   `back_to_tab_button.cc`, `minimize_button.cc`, `constants.h`) replacing the
   default Material blue play button and cramped sharp-corner button margins.
3. Airy cinema vignette scrims + monochrome white-on-glass progress scrubber +
   frosted obsidian top-left origin pill (`chrome_color_mixer.cc`,
   `video_overlay_window_views.cc`).
4. 2-finger trackpad drag repositioning anywhere on the PiP window
   (`VideoOverlayWindowViews::OnScrollEvent`), respecting macOS scroll
   direction so the window always tracks physical finger movement, with
   inertial coasting and multi-display-aware work-area clamping.

Every replacement is exact and idempotent against the pinned Chromium tree.
"""

import pathlib
import sys


def require_marker(relative, marker, text):
    if marker not in text:
        raise RuntimeError(
            f"{relative}: marker {marker[:80]!r} is absent after the edit, "
            "so the next run would repeat it")


def replace_exact(root, relative, old, new, marker):
    path = root / relative
    text = path.read_text()
    if marker in text:
        print(f"already styled: {relative} ({marker})")
        return
    if old not in text:
        raise RuntimeError(
            f"anchor not found in {relative}: {old[:160]!r}")
    text = text.replace(old, new, 1)
    require_marker(relative, marker, text)
    path.write_text(text)
    print(f"styled: {relative} ({marker})")


def main():
    if len(sys.argv) != 2:
        print(f"usage: {pathlib.Path(__file__).name} chromium-src",
              file=sys.stderr)
        return 2
    root = pathlib.Path(sys.argv[1]).resolve()

    edits = [
        # 1. Constants: slightly airier icon padding inside circular glass
        #    buttons and balanced 50pt center play button.
        (
            "chrome/browser/ui/views/overlay/constants.h",
            "inline constexpr int kPipWindowIconPadding = 4;\n\n"
            "inline constexpr int kCenterButtonSize = 48;",
            "// TANGENT_PIP_CONSTANTS\n"
            "inline constexpr int kPipWindowIconPadding = 6;\n\n"
            "inline constexpr int kCenterButtonSize = 50;\n\n"
            "inline constexpr float kTangentPipCornerRadius = 14.0f;",
            "TANGENT_PIP_CONSTANTS",
        ),
        # 2. Color mixer: airy cinema vignette scrims + crisp translucent white
        #    track instead of heavy flat black wash and muddy Material grey.
        (
            "chrome/browser/ui/color/chrome_color_mixer.cc",
            "  mixer[kColorPipWindowForegroundInactive] = {gfx::kGoogleGrey500};\n"
            "  mixer[kColorPipWindowScrimFull] = {SkColorSetA(SK_ColorBLACK, 0x66)};\n"
            "  mixer[kColorPipWindowScrimTopGradientStart] = {\n"
            "      SkColorSetA(SK_ColorBLACK, 0xCD)};\n"
            "  mixer[kColorPipWindowScrimTopGradientEnd] = {\n"
            "      SkColorSetA(SK_ColorBLACK, 0x00)};\n"
            "  mixer[kColorPipWindowScrimBottomGradientStart] = {\n"
            "      SkColorSetA(SK_ColorBLACK, 0x00)};\n"
            "  mixer[kColorPipWindowScrimBottomGradientEnd] = {\n"
            "      SkColorSetA(SK_ColorBLACK, 0xCD)};",
            "  // TANGENT_PIP_COLORS\n"
            "  mixer[kColorPipWindowForegroundInactive] = {\n"
            "      SkColorSetA(SK_ColorWHITE, 0x42)};\n"
            "  mixer[kColorPipWindowScrimFull] = {SkColorSetA(SK_ColorBLACK, 0x26)};\n"
            "  mixer[kColorPipWindowScrimTopGradientStart] = {\n"
            "      SkColorSetA(SK_ColorBLACK, 0xA8)};\n"
            "  mixer[kColorPipWindowScrimTopGradientEnd] = {\n"
            "      SkColorSetA(SK_ColorBLACK, 0x00)};\n"
            "  mixer[kColorPipWindowScrimBottomGradientStart] = {\n"
            "      SkColorSetA(SK_ColorBLACK, 0x00)};\n"
            "  mixer[kColorPipWindowScrimBottomGradientEnd] = {\n"
            "      SkColorSetA(SK_ColorBLACK, 0xC8)};",
            "TANGENT_PIP_COLORS",
        ),
        # 3. Base overlay button: Tangent circular frosted obsidian glass pill
        #    with subtle luminous 1px vertical hairline rim.
        (
            "chrome/browser/ui/views/overlay/overlay_window_image_button.cc",
            '#include "ui/views/controls/highlight_path_generator.h"\n\n'
            "OverlayWindowImageButton::OverlayWindowImageButton(PressedCallback callback)\n"
            "    : ImageButton(std::move(callback)) {\n"
            "  SetImageHorizontalAlignment(views::ImageButton::ALIGN_CENTER);\n"
            "  SetImageVerticalAlignment(views::ImageButton::ALIGN_MIDDLE);\n\n"
            "  views::ConfigureVectorImageButton(this);\n"
            "  views::InstallCircleHighlightPathGenerator(this);\n\n"
            "  SetInstallFocusRingOnFocus(true);\n"
            "}",
            '#include "cc/paint/paint_flags.h"\n'
            '#include "cc/paint/paint_shader.h"\n'
            '#include "ui/gfx/canvas.h"\n'
            '#include "ui/gfx/geometry/skia_conversions.h"\n'
            '#include "ui/views/background.h"\n'
            '#include "ui/views/controls/highlight_path_generator.h"\n\n'
            "namespace {\n\n"
            "// TANGENT_PIP_GLASS_BUTTON\n"
            "class TangentPipGlassCircleBackground : public views::Background {\n"
            " public:\n"
            "  TangentPipGlassCircleBackground(SkColor fill,\n"
            "                                  SkColor rim_top,\n"
            "                                  SkColor rim_bottom)\n"
            "      : fill_(fill), rim_top_(rim_top), rim_bottom_(rim_bottom) {}\n"
            "  ~TangentPipGlassCircleBackground() override = default;\n\n"
            "  void Paint(gfx::Canvas* canvas, views::View* view) const override {\n"
            "    const gfx::RectF bounds(view->GetLocalBounds());\n"
            "    if (bounds.IsEmpty()) {\n"
            "      return;\n"
            "    }\n"
            "    const float radius = std::min(bounds.width(), bounds.height()) * 0.5f;\n"
            "    cc::PaintFlags fill_flags;\n"
            "    fill_flags.setAntiAlias(true);\n"
            "    fill_flags.setStyle(cc::PaintFlags::kFill_Style);\n"
            "    fill_flags.setColor(fill_);\n"
            "    canvas->DrawRoundRect(bounds, radius, fill_flags);\n\n"
            "    gfx::RectF stroke_bounds = bounds;\n"
            "    stroke_bounds.Inset(0.5f);\n"
            "    const SkPoint points[2] = {\n"
            "        SkPoint::Make(stroke_bounds.CenterPoint().x(), stroke_bounds.y()),\n"
            "        SkPoint::Make(stroke_bounds.CenterPoint().x(), stroke_bounds.bottom())};\n"
            "    const SkColor4f colors[2] = {\n"
            "        SkColor4f::FromColor(rim_top_),\n"
            "        SkColor4f::FromColor(rim_bottom_)};\n"
            "    cc::PaintFlags rim_flags;\n"
            "    rim_flags.setAntiAlias(true);\n"
            "    rim_flags.setStyle(cc::PaintFlags::kStroke_Style);\n"
            "    rim_flags.setStrokeWidth(1.0f);\n"
            "    rim_flags.setShader(cc::PaintShader::MakeLinearGradient(\n"
            "        points, colors, nullptr, 2, SkTileMode::kClamp));\n"
            "    canvas->DrawRoundRect(stroke_bounds, std::max(0.0f, radius - 0.5f),\n"
            "                          rim_flags);\n"
            "  }\n\n"
            " private:\n"
            "  const SkColor fill_;\n"
            "  const SkColor rim_top_;\n"
            "  const SkColor rim_bottom_;\n"
            "};\n\n"
            "}  // namespace\n\n"
            "OverlayWindowImageButton::OverlayWindowImageButton(PressedCallback callback)\n"
            "    : ImageButton(std::move(callback)) {\n"
            "  SetImageHorizontalAlignment(views::ImageButton::ALIGN_CENTER);\n"
            "  SetImageVerticalAlignment(views::ImageButton::ALIGN_MIDDLE);\n\n"
            "  views::ConfigureVectorImageButton(this);\n"
            "  views::InstallCircleHighlightPathGenerator(this);\n"
            "  SetBackground(std::make_unique<TangentPipGlassCircleBackground>(\n"
            "      SkColorSetARGB(0x8A, 0x10, 0x11, 0x16),\n"
            "      SkColorSetARGB(0x36, 0xFF, 0xFF, 0xFF),\n"
            "      SkColorSetARGB(0x14, 0xFF, 0xFF, 0xFF)));\n"
            "  views::InkDrop::Get(this)->SetLayerRegion(views::LayerRegion::kAbove);\n\n"
            "  SetInstallFocusRingOnFocus(true);\n"
            "}",
            "TANGENT_PIP_GLASS_BUTTON",
        ),
        # 4. Center Play/Pause/Replay button: remove Material blue circle, use
        #    Tangent obsidian glass disc with crisp luminous rim & pure white
        #    glyph in all playback states.
        (
            "chrome/browser/ui/views/overlay/playback_image_button.cc",
            '#include "ui/views/background.h"\n\n'
            "namespace {\n\n"
            "constexpr int kPlaybackButtonIconSize = 24;\n\n"
            "}  // namespace",
            '#include "cc/paint/paint_flags.h"\n'
            '#include "cc/paint/paint_shader.h"\n'
            '#include "ui/gfx/canvas.h"\n'
            '#include "ui/views/background.h"\n\n'
            "namespace {\n\n"
            "// TANGENT_PIP_PLAYBACK_BUTTON\n"
            "constexpr int kPlaybackButtonIconSize = 22;\n\n"
            "class TangentPipCenterGlassBackground : public views::Background {\n"
            " public:\n"
            "  TangentPipCenterGlassBackground(SkColor fill,\n"
            "                                  SkColor rim_top,\n"
            "                                  SkColor rim_bottom)\n"
            "      : fill_(fill), rim_top_(rim_top), rim_bottom_(rim_bottom) {}\n"
            "  ~TangentPipCenterGlassBackground() override = default;\n\n"
            "  void Paint(gfx::Canvas* canvas, views::View* view) const override {\n"
            "    const gfx::RectF bounds(view->GetLocalBounds());\n"
            "    if (bounds.IsEmpty()) {\n"
            "      return;\n"
            "    }\n"
            "    const float radius = std::min(bounds.width(), bounds.height()) * 0.5f;\n"
            "    cc::PaintFlags fill_flags;\n"
            "    fill_flags.setAntiAlias(true);\n"
            "    fill_flags.setStyle(cc::PaintFlags::kFill_Style);\n"
            "    fill_flags.setColor(fill_);\n"
            "    canvas->DrawRoundRect(bounds, radius, fill_flags);\n\n"
            "    gfx::RectF stroke_bounds = bounds;\n"
            "    stroke_bounds.Inset(0.5f);\n"
            "    const SkPoint points[2] = {\n"
            "        SkPoint::Make(stroke_bounds.CenterPoint().x(), stroke_bounds.y()),\n"
            "        SkPoint::Make(stroke_bounds.CenterPoint().x(), stroke_bounds.bottom())};\n"
            "    const SkColor4f colors[2] = {\n"
            "        SkColor4f::FromColor(rim_top_),\n"
            "        SkColor4f::FromColor(rim_bottom_)};\n"
            "    cc::PaintFlags rim_flags;\n"
            "    rim_flags.setAntiAlias(true);\n"
            "    rim_flags.setStyle(cc::PaintFlags::kStroke_Style);\n"
            "    rim_flags.setStrokeWidth(1.0f);\n"
            "    rim_flags.setShader(cc::PaintShader::MakeLinearGradient(\n"
            "        points, colors, nullptr, 2, SkTileMode::kClamp));\n"
            "    canvas->DrawRoundRect(stroke_bounds, std::max(0.0f, radius - 0.5f),\n"
            "                          rim_flags);\n"
            "  }\n\n"
            " private:\n"
            "  const SkColor fill_;\n"
            "  const SkColor rim_top_;\n"
            "  const SkColor rim_bottom_;\n"
            "};\n\n"
            "}  // namespace",
            "TANGENT_PIP_PLAYBACK_BUTTON",
        ),
        (
            "chrome/browser/ui/views/overlay/playback_image_button.cc",
            "  play_image_ = ui::ImageModel::FromVectorIcon(\n"
            "      features::IsRoundedIconsEnabled()\n"
            "          ? vector_icons::kPlayArrowFilledFlippableIcon\n"
            "          : vector_icons::kPlayArrowOldIcon,\n"
            "      ui::kColorSysOnSecondaryContainer, kPlaybackButtonIconSize);",
            "  // TANGENT_PIP_PLAY_ICON_WHITE\n"
            "  play_image_ = ui::ImageModel::FromVectorIcon(\n"
            "      features::IsRoundedIconsEnabled()\n"
            "          ? vector_icons::kPlayArrowFilledFlippableIcon\n"
            "          : vector_icons::kPlayArrowOldIcon,\n"
            "      kColorPipWindowForeground, kPlaybackButtonIconSize);",
            "TANGENT_PIP_PLAY_ICON_WHITE",
        ),
        (
            "chrome/browser/ui/views/overlay/playback_image_button.cc",
            "void PlaybackImageButton::SetPlayButtonBackground() {\n"
            "  SetBackground(views::CreatePillBackground(ui::kColorSysSecondaryContainer));\n"
            "}\n\n"
            "void PlaybackImageButton::SetPauseButtonBackground() {\n"
            "  SetBackground(\n"
            "      views::CreatePillBackground(SkColorSetARGB(0x33, 0xFF, 0xFF, 0xFF)));\n"
            "}",
            "// TANGENT_PIP_PLAY_BG_GLASS\n"
            "void PlaybackImageButton::SetPlayButtonBackground() {\n"
            "  SetBackground(std::make_unique<TangentPipCenterGlassBackground>(\n"
            "      SkColorSetARGB(0xC8, 0x14, 0x15, 0x1C),\n"
            "      SkColorSetARGB(0x52, 0xFF, 0xFF, 0xFF),\n"
            "      SkColorSetARGB(0x1E, 0xFF, 0xFF, 0xFF)));\n"
            "}\n\n"
            "void PlaybackImageButton::SetPauseButtonBackground() {\n"
            "  SetBackground(std::make_unique<TangentPipCenterGlassBackground>(\n"
            "      SkColorSetARGB(0xA6, 0x10, 0x11, 0x16),\n"
            "      SkColorSetARGB(0x42, 0xFF, 0xFF, 0xFF),\n"
            "      SkColorSetARGB(0x18, 0xFF, 0xFF, 0xFF)));\n"
            "}",
            "TANGENT_PIP_PLAY_BG_GLASS",
        ),
        # 5. Top-right buttons: 26x26 circular glass buttons inset cleanly from
        #    the 14pt continuous squircle corners.
        (
            "chrome/browser/ui/views/overlay/close_image_button.cc",
            "constexpr int kCloseButtonTopMargin = 5;\n"
            "constexpr int kCloseButtonMargin = 4;\n"
            "constexpr int kCloseButtonSize = 24;\n"
            "constexpr int kCloseButtonIconSize = 16;",
            "// TANGENT_PIP_CLOSE_METRICS\n"
            "constexpr int kCloseButtonTopMargin = 10;\n"
            "constexpr int kCloseButtonMargin = 12;\n"
            "constexpr int kCloseButtonSize = 26;\n"
            "constexpr int kCloseButtonIconSize = 14;",
            "TANGENT_PIP_CLOSE_METRICS",
        ),
        (
            "chrome/browser/ui/views/overlay/back_to_tab_button.cc",
            "constexpr int kBackToTabButtonVerticalMargin = 5;\n"
            "constexpr int kBackToTabButtonHorizontalMargin = 28;\n"
            "constexpr int kBackToTabButtonSize = 24;\n"
            "constexpr int kBackToTabButtonIconSize = 16;",
            "// TANGENT_PIP_BACK_TO_TAB_METRICS\n"
            "constexpr int kBackToTabButtonVerticalMargin = 10;\n"
            "constexpr int kBackToTabButtonHorizontalMargin = 44;\n"
            "constexpr int kBackToTabButtonSize = 26;\n"
            "constexpr int kBackToTabButtonIconSize = 14;",
            "TANGENT_PIP_BACK_TO_TAB_METRICS",
        ),
        (
            "chrome/browser/ui/views/overlay/minimize_button.cc",
            "constexpr int kMinimizeButtonVerticalMargin = 5;\n"
            "constexpr int kMinimizeButtonHorizontalMargin = 52;\n"
            "constexpr int kMinimizeButtonSize = 24;\n"
            "constexpr int kMinimizeButtonIconSize = 16;",
            "// TANGENT_PIP_MINIMIZE_METRICS\n"
            "constexpr int kMinimizeButtonVerticalMargin = 10;\n"
            "constexpr int kMinimizeButtonHorizontalMargin = 76;\n"
            "constexpr int kMinimizeButtonSize = 26;\n"
            "constexpr int kMinimizeButtonIconSize = 14;",
            "TANGENT_PIP_MINIMIZE_METRICS",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_native_widget_mac.h",
            "  // NativeWidgetMac:\n"
            "  void PopulateCreateWindowParams(\n"
            "      const views::Widget::InitParams& widget_params,\n"
            "      remote_cocoa::mojom::CreateWindowParams* params) override;\n"
            "};",
            "  // TANGENT_PIP_NATIVE_WIDGET_MAC_H\n"
            " public:\n"
            "  // Returns whether macOS natural scroll direction is enabled.\n"
            "  static bool IsNaturalScrollDirectionEnabled();\n\n"
            " protected:\n"
            "  // NativeWidgetMac:\n"
            "  void InitNativeWidget(views::Widget::InitParams params) override;\n"
            "  void OnWindowDestroying(gfx::NativeWindow window) override;\n"
            "  void PopulateCreateWindowParams(\n"
            "      const views::Widget::InitParams& widget_params,\n"
            "      remote_cocoa::mojom::CreateWindowParams* params) override;\n\n"
            " private:\n"
            "  struct ScrollDragMonitorState;\n"
            "  void InstallLocalScrollMonitor();\n"
            "  void EnsureGlobalScrollMonitor();\n"
            "  void MaybeRemoveGlobalScrollMonitor();\n"
            "  void StopScrollDrag(bool swallow_momentum);\n"
            "  void StopPinchResize();\n"
            "  void RemoveScrollMonitors();\n"
            "  bool HandleNativeEvent(void* ns_event, bool is_local);\n\n"
            "  raw_ptr<VideoOverlayWindowViews> overlay_window_ = nullptr;\n"
            "  std::unique_ptr<ScrollDragMonitorState> scroll_drag_state_;\n"
            "  base::WeakPtrFactory<VideoOverlayWindowNativeWidgetMac> weak_factory_{this};\n"
            "};",
            "TANGENT_PIP_NATIVE_WIDGET_MAC_H",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_native_widget_mac.h",
            '#include "ui/views/widget/native_widget_mac.h"',
            "// TANGENT_PIP_NATIVE_WIDGET_MAC_H_INCLUDES\n"
            "#include <memory>\n\n"
            '#include "base/memory/raw_ptr.h"\n'
            '#include "base/memory/weak_ptr.h"\n'
            '#include "ui/views/widget/native_widget_mac.h"',
            "TANGENT_PIP_NATIVE_WIDGET_MAC_H_INCLUDES",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_native_widget_mac.mm",
            '#import <Cocoa/Cocoa.h>\n\n'
            '#include "chrome/browser/ui/views/overlay/video_overlay_window_views.h"\n'
            '#include "components/remote_cocoa/common/native_widget_ns_window.mojom.h"\n\n'
            "VideoOverlayWindowNativeWidgetMac::VideoOverlayWindowNativeWidgetMac(\n"
            "    VideoOverlayWindowViews* widget)\n"
            "    : NativeWidgetMac(widget) {}\n\n"
            "VideoOverlayWindowNativeWidgetMac::~VideoOverlayWindowNativeWidgetMac() =\n"
            "    default;\n\n"
            "void VideoOverlayWindowNativeWidgetMac::PopulateCreateWindowParams(\n"
            "    const views::Widget::InitParams& widget_params,\n"
            "    remote_cocoa::mojom::CreateWindowParams* params) {\n"
            "  params->window_class = remote_cocoa::mojom::WindowClass::kFrameless;\n"
            "  params->style_mask = NSWindowStyleMaskFullSizeContentView;\n"
            "}",
            '#import <Cocoa/Cocoa.h>\n'
            '#import <QuartzCore/QuartzCore.h>\n\n'
            '#include <algorithm>\n'
            '#include <cmath>\n\n'
            '#include "chrome/browser/ui/views/overlay/constants.h"\n'
            '#include "chrome/browser/ui/views/overlay/video_overlay_window_views.h"\n'
            '#include "components/remote_cocoa/common/native_widget_ns_window.mojom.h"\n'
            '#include "ui/gfx/geometry/point.h"\n\n'
            "// TANGENT_PIP_NATIVE_WIDGET_MAC_MM\n"
            "namespace {\n\n"
            "// Pointer-grade velocity ballistics for 2-finger PiP dragging:\n"
            "// slow micro-adjustments stay sub-1:1 (~0.80x) for crisp, zero-float\n"
            "// precision; medium-to-brisk swipes smoothly accelerate up to ~3.6x\n"
            "// so one natural swipe crosses the full display.\n"
            "float TangentPipGainForSpeed(float speed_pt_per_sec) {\n"
            "  if (speed_pt_per_sec <= 90.0f) {\n"
            "    return 0.80f;\n"
            "  }\n"
            "  if (speed_pt_per_sec <= 450.0f) {\n"
            "    const float t = (speed_pt_per_sec - 90.0f) / 360.0f;\n"
            "    const float smooth = t * t * (3.0f - 2.0f * t);\n"
            "    return 0.80f + smooth * 1.00f;\n"
            "  }\n"
            "  const float t = std::min(1.0f, (speed_pt_per_sec - 450.0f) / 1350.0f);\n"
            "  const float smooth = t * t * (3.0f - 2.0f * t);\n"
            "  return 1.80f + smooth * 1.80f;\n"
            "}\n\n"
            "}  // namespace\n\n"
            "struct VideoOverlayWindowNativeWidgetMac::ScrollDragMonitorState {\n"
            "  id local_monitor = nil;\n"
            "  id global_monitor = nil;\n"
            "  bool drag_active = false;\n"
            "  bool pinch_active = false;\n"
            "  bool swallow_momentum = false;\n"
            "  double last_scroll_timestamp = 0.0;\n"
            "  float smoothed_speed = 0.0f;\n"
            "};\n\n"
            "VideoOverlayWindowNativeWidgetMac::VideoOverlayWindowNativeWidgetMac(\n"
            "    VideoOverlayWindowViews* widget)\n"
            "    : NativeWidgetMac(widget),\n"
            "      overlay_window_(widget),\n"
            "      scroll_drag_state_(std::make_unique<ScrollDragMonitorState>()) {}\n\n"
            "VideoOverlayWindowNativeWidgetMac::~VideoOverlayWindowNativeWidgetMac() {\n"
            "  RemoveScrollMonitors();\n"
            "}\n\n"
            "// static\n"
            "bool VideoOverlayWindowNativeWidgetMac::IsNaturalScrollDirectionEnabled() {\n"
            "  id value = [[NSUserDefaults standardUserDefaults]\n"
            "      objectForKey:@\"com.apple.swipescrolldirection\"];\n"
            "  return value ? [value boolValue] : true;\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::InstallLocalScrollMonitor() {\n"
            "  if (!scroll_drag_state_ || scroll_drag_state_->local_monitor) {\n"
            "    return;\n"
            "  }\n"
            "  base::WeakPtr<VideoOverlayWindowNativeWidgetMac> weak =\n"
            "      weak_factory_.GetWeakPtr();\n"
            "  const NSEventMask mask = NSEventMaskScrollWheel | NSEventMaskMagnify;\n"
            "  scroll_drag_state_->local_monitor = [NSEvent\n"
            "      addLocalMonitorForEventsMatchingMask:mask\n"
            "                                   handler:^NSEvent*(NSEvent* event) {\n"
            "                                     if (!weak) {\n"
            "                                       return event;\n"
            "                                     }\n"
            "                                     return weak->HandleNativeEvent(\n"
            "                                                (__bridge void*)event, true)\n"
            "                                                ? nil\n"
            "                                                : event;\n"
            "                                   }];\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::EnsureGlobalScrollMonitor() {\n"
            "  if (!scroll_drag_state_ || scroll_drag_state_->global_monitor) {\n"
            "    return;\n"
            "  }\n"
            "  base::WeakPtr<VideoOverlayWindowNativeWidgetMac> weak =\n"
            "      weak_factory_.GetWeakPtr();\n"
            "  const NSEventMask mask = NSEventMaskScrollWheel | NSEventMaskMagnify;\n"
            "  scroll_drag_state_->global_monitor = [NSEvent\n"
            "      addGlobalMonitorForEventsMatchingMask:mask\n"
            "                                    handler:^(NSEvent* event) {\n"
            "                                      if (weak) {\n"
            "                                        weak->HandleNativeEvent(\n"
            "                                            (__bridge void*)event, false);\n"
            "                                      }\n"
            "                                    }];\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::MaybeRemoveGlobalScrollMonitor() {\n"
            "  if (!scroll_drag_state_ || scroll_drag_state_->drag_active ||\n"
            "      scroll_drag_state_->pinch_active) {\n"
            "    return;\n"
            "  }\n"
            "  if (scroll_drag_state_->global_monitor) {\n"
            "    [NSEvent removeMonitor:scroll_drag_state_->global_monitor];\n"
            "    scroll_drag_state_->global_monitor = nil;\n"
            "  }\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::StopScrollDrag(\n"
            "    bool swallow_momentum) {\n"
            "  if (scroll_drag_state_) {\n"
            "    scroll_drag_state_->drag_active = false;\n"
            "    scroll_drag_state_->swallow_momentum = swallow_momentum;\n"
            "    scroll_drag_state_->last_scroll_timestamp = 0.0;\n"
            "    scroll_drag_state_->smoothed_speed = 0.0f;\n"
            "    MaybeRemoveGlobalScrollMonitor();\n"
            "  }\n"
            "  if (overlay_window_) {\n"
            "    overlay_window_->ResetScrollDragRemainder();\n"
            "  }\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::StopPinchResize() {\n"
            "  if (scroll_drag_state_) {\n"
            "    scroll_drag_state_->pinch_active = false;\n"
            "    MaybeRemoveGlobalScrollMonitor();\n"
            "  }\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::RemoveScrollMonitors() {\n"
            "  if (!scroll_drag_state_) {\n"
            "    return;\n"
            "  }\n"
            "  scroll_drag_state_->drag_active = false;\n"
            "  scroll_drag_state_->pinch_active = false;\n"
            "  scroll_drag_state_->swallow_momentum = false;\n"
            "  if (scroll_drag_state_->local_monitor) {\n"
            "    [NSEvent removeMonitor:scroll_drag_state_->local_monitor];\n"
            "    scroll_drag_state_->local_monitor = nil;\n"
            "  }\n"
            "  if (scroll_drag_state_->global_monitor) {\n"
            "    [NSEvent removeMonitor:scroll_drag_state_->global_monitor];\n"
            "    scroll_drag_state_->global_monitor = nil;\n"
            "  }\n"
            "}\n\n"
            "bool VideoOverlayWindowNativeWidgetMac::HandleNativeEvent(\n"
            "    void* ns_event,\n"
            "    bool is_local) {\n"
            "  if (!overlay_window_ || !scroll_drag_state_ || !ns_event) {\n"
            "    return false;\n"
            "  }\n"
            "  NSEvent* event = (__bridge NSEvent*)ns_event;\n"
            "  NSWindow* pip_window = GetNativeWindow().GetNativeNSWindow();\n"
            "  if (!pip_window || ![pip_window isVisible]) {\n"
            "    if (scroll_drag_state_->drag_active) {\n"
            "      StopScrollDrag(false);\n"
            "    }\n"
            "    if (scroll_drag_state_->pinch_active) {\n"
            "      StopPinchResize();\n"
            "    }\n"
            "    return false;\n"
            "  }\n\n"
            "  // 1. Pinch in / pinch out to shrink and expand the PiP size.\n"
            "  if ([event type] == NSEventTypeMagnify) {\n"
            "    const NSEventPhase phase = [event phase];\n"
            "    const float mag = static_cast<float>([event magnification]);\n"
            "    if (scroll_drag_state_->pinch_active) {\n"
            "      if (phase == NSEventPhaseEnded) {\n"
            "        StopPinchResize();\n"
            "        return true;\n"
            "      }\n"
            "      if (phase == NSEventPhaseCancelled) {\n"
            "        const bool departing_pip_cancel =\n"
            "            [event window] == pip_window &&\n"
            "            !NSPointInRect([NSEvent mouseLocation], [pip_window frame]);\n"
            "        if (!departing_pip_cancel) {\n"
            "          StopPinchResize();\n"
            "        }\n"
            "        return true;\n"
            "      }\n"
            "      overlay_window_->ApplyPinchResizeDelta(mag);\n"
            "      return true;\n"
            "    }\n"
            "    if (!is_local ||\n"
            "        (phase != NSEventPhaseBegan && phase != NSEventPhaseChanged)) {\n"
            "      return false;\n"
            "    }\n"
            "    const NSPoint screen_pt = [NSEvent mouseLocation];\n"
            "    const NSRect frame = [pip_window frame];\n"
            "    if (!NSPointInRect(screen_pt, frame)) {\n"
            "      return false;\n"
            "    }\n"
            "    const gfx::Point local_pt(\n"
            "        static_cast<int>(screen_pt.x - frame.origin.x),\n"
            "        static_cast<int>(frame.size.height - (screen_pt.y - frame.origin.y)));\n"
            "    if (overlay_window_->ShouldIgnoreScrollDragAtPoint(local_pt)) {\n"
            "      return false;\n"
            "    }\n"
            "    scroll_drag_state_->pinch_active = true;\n"
            "    overlay_window_->BeginPinchResize();\n"
            "    EnsureGlobalScrollMonitor();\n"
            "    overlay_window_->ApplyPinchResizeDelta(mag);\n"
            "    return true;\n"
            "  }\n\n"
            "  // 2. Pointer-ballistics relative 2-finger trackpad drag.\n"
            "  if ([event type] != NSEventTypeScrollWheel ||\n"
            "      ![event hasPreciseScrollingDeltas]) {\n"
            "    return false;\n"
            "  }\n\n"
            "  const NSEventPhase phase = [event phase];\n"
            "  const NSEventPhase momentum = [event momentumPhase];\n"
            "  float raw_dx = static_cast<float>([event scrollingDeltaX]);\n"
            "  float raw_dy = static_cast<float>([event scrollingDeltaY]);\n"
            "  if (![event isDirectionInvertedFromDevice]) {\n"
            "    raw_dx = -raw_dx;\n"
            "    raw_dy = -raw_dy;\n"
            "  }\n"
            "  auto apply_ballistic_delta = [&](double timestamp) {\n"
            "    float dt = 0.012f;\n"
            "    if (scroll_drag_state_->last_scroll_timestamp > 0.0 &&\n"
            "        timestamp > scroll_drag_state_->last_scroll_timestamp) {\n"
            "      dt = std::clamp(\n"
            "          static_cast<float>(timestamp - scroll_drag_state_->last_scroll_timestamp),\n"
            "          0.004f, 0.050f);\n"
            "    }\n"
            "    scroll_drag_state_->last_scroll_timestamp = timestamp;\n"
            "    const float dist = std::hypot(raw_dx, raw_dy);\n"
            "    const float inst_speed = dist / dt;\n"
            "    // Smooth ONLY the speed estimate used to choose gain (never smooth\n"
            "    // position), so micro-adjustments have 0ms lag and zero float.\n"
            "    const float alpha = 1.0f - std::exp(-dt / 0.030f);\n"
            "    scroll_drag_state_->smoothed_speed +=\n"
            "        alpha * (inst_speed - scroll_drag_state_->smoothed_speed);\n"
            "    const float gain =\n"
            "        TangentPipGainForSpeed(scroll_drag_state_->smoothed_speed);\n"
            "    overlay_window_->MoveByScrollDragDelta(raw_dx * gain, raw_dy * gain);\n"
            "  };\n\n"
            "  if (scroll_drag_state_->drag_active) {\n"
            "    // Once initiated over PiP, keep dragging regardless of cursor location\n"
            "    // until the user physically lifts their fingers off the trackpad.\n"
            "    if (phase == NSEventPhaseEnded) {\n"
            "      StopScrollDrag(/*swallow_momentum=*/true);\n"
            "      return true;\n"
            "    }\n"
            "    if (phase == NSEventPhaseCancelled) {\n"
            "      // Ignore synthetic Cancelled delivered to the departing PiP window\n"
            "      // after PiP slides out from under the cursor while fingers are down.\n"
            "      const bool departing_pip_cancel =\n"
            "          [event window] == pip_window &&\n"
            "          !NSPointInRect([NSEvent mouseLocation], [pip_window frame]);\n"
            "      if (!departing_pip_cancel) {\n"
            "        StopScrollDrag(/*swallow_momentum=*/true);\n"
            "      }\n"
            "      return true;\n"
            "    }\n"
            "    if (phase == NSEventPhaseNone && momentum != NSEventPhaseNone) {\n"
            "      const bool keep_swallowing =\n"
            "          momentum != NSEventPhaseEnded && momentum != NSEventPhaseCancelled;\n"
            "      StopScrollDrag(keep_swallowing);\n"
            "      return true;\n"
            "    }\n"
            "    if (phase == NSEventPhaseChanged || phase == NSEventPhaseBegan ||\n"
            "        phase == NSEventPhaseStationary || phase == NSEventPhaseMayBegin) {\n"
            "      apply_ballistic_delta([event timestamp]);\n"
            "      return true;\n"
            "    }\n"
            "    return false;\n"
            "  }\n\n"
            "  // Swallow trailing inertial momentum from a just-finished PiP drag so\n"
            "  // the window now under the cursor never accidentally flick-scrolls.\n"
            "  if (scroll_drag_state_->swallow_momentum) {\n"
            "    if (phase == NSEventPhaseBegan || phase == NSEventPhaseMayBegin) {\n"
            "      scroll_drag_state_->swallow_momentum = false;\n"
            "    } else if (momentum != NSEventPhaseNone) {\n"
            "      if (momentum == NSEventPhaseEnded ||\n"
            "          momentum == NSEventPhaseCancelled) {\n"
            "        scroll_drag_state_->swallow_momentum = false;\n"
            "      }\n"
            "      return is_local;\n"
            "    } else {\n"
            "      scroll_drag_state_->swallow_momentum = false;\n"
            "    }\n"
            "  }\n\n"
            "  if (!is_local || scroll_drag_state_->pinch_active) {\n"
            "    return false;\n"
            "  }\n"
            "  if (phase != NSEventPhaseMayBegin && phase != NSEventPhaseBegan &&\n"
            "      phase != NSEventPhaseChanged) {\n"
            "    return false;\n"
            "  }\n\n"
            "  const NSPoint screen_pt = [NSEvent mouseLocation];\n"
            "  const NSRect frame = [pip_window frame];\n"
            "  if (!NSPointInRect(screen_pt, frame)) {\n"
            "    return false;\n"
            "  }\n"
            "  const gfx::Point local_pt(\n"
            "      static_cast<int>(screen_pt.x - frame.origin.x),\n"
            "      static_cast<int>(frame.size.height - (screen_pt.y - frame.origin.y)));\n"
            "  if (overlay_window_->ShouldIgnoreScrollDragAtPoint(local_pt)) {\n"
            "    return false;\n"
            "  }\n\n"
            "  if (phase == NSEventPhaseMayBegin) {\n"
            "    scroll_drag_state_->last_scroll_timestamp = [event timestamp];\n"
            "    scroll_drag_state_->smoothed_speed = 0.0f;\n"
            "    overlay_window_->BeginScrollDrag();\n"
            "    return true;\n"
            "  }\n\n"
            "  scroll_drag_state_->drag_active = true;\n"
            "  scroll_drag_state_->swallow_momentum = false;\n"
            "  scroll_drag_state_->last_scroll_timestamp = 0.0;\n"
            "  scroll_drag_state_->smoothed_speed = 0.0f;\n"
            "  overlay_window_->BeginScrollDrag();\n"
            "  EnsureGlobalScrollMonitor();\n"
            "  apply_ballistic_delta([event timestamp]);\n"
            "  return true;\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::InitNativeWidget(\n"
            "    views::Widget::InitParams params) {\n"
            "  views::NativeWidgetMac::InitNativeWidget(std::move(params));\n"
            "  if (NSWindow* window = GetNativeWindow().GetNativeNSWindow()) {\n"
            "    [window setOpaque:NO];\n"
            "    [window setBackgroundColor:[NSColor clearColor]];\n"
            "    [window setHasShadow:YES];\n"
            "    // Use the AXSubrole (AXUnknown) + Transient all-spaces\n"
            "    // collectionBehavior so AeroSpace WM classifies PiP as .popup\n"
            "    // (MacosPopupWindowsContainer) instead of a workspace-bound dialog\n"
            "    // (AeroSpace's isWindowHeuristicOld captures AXStandardWindow,\n"
            "    // AXDialog, AND AXFloatingWindow into a workspace).\n"
            "    [window setAccessibilitySubrole:NSAccessibilityUnknownSubrole];\n"
            "    [window setAccessibilityRoleDescription:@\"floating video\"];\n"
            "    [window setHidesOnDeactivate:NO];\n"
            "    NSWindowCollectionBehavior behavior = [window collectionBehavior];\n"
            "    behavior &= ~NSWindowCollectionBehaviorManaged;\n"
            "    behavior |= NSWindowCollectionBehaviorTransient |\n"
            "                NSWindowCollectionBehaviorCanJoinAllSpaces |\n"
            "                NSWindowCollectionBehaviorFullScreenAuxiliary |\n"
            "                NSWindowCollectionBehaviorIgnoresCycle;\n"
            "    [window setCollectionBehavior:behavior];\n"
            "    if (NSView* content_view = [window contentView]) {\n"
            "      [content_view setWantsLayer:YES];\n"
            "      if (CALayer* layer = [content_view layer]) {\n"
            "        layer.cornerRadius = kTangentPipCornerRadius;\n"
            "        layer.cornerCurve = kCACornerCurveContinuous;\n"
            "        layer.masksToBounds = YES;\n"
            "      }\n"
            "    }\n"
            "  }\n"
            "  InstallLocalScrollMonitor();\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::OnWindowDestroying(\n"
            "    gfx::NativeWindow window) {\n"
            "  RemoveScrollMonitors();\n"
            "  overlay_window_ = nullptr;\n"
            "  views::NativeWidgetMac::OnWindowDestroying(window);\n"
            "}\n\n"
            "void VideoOverlayWindowNativeWidgetMac::PopulateCreateWindowParams(\n"
            "    const views::Widget::InitParams& widget_params,\n"
            "    remote_cocoa::mojom::CreateWindowParams* params) {\n"
            "  params->window_class = remote_cocoa::mojom::WindowClass::kFrameless;\n"
            "  params->style_mask = NSWindowStyleMaskFullSizeContentView;\n"
            "}",
            "TANGENT_PIP_NATIVE_WIDGET_MAC_MM",
        ),
        # 7. VideoOverlayWindowViews header: declare OnScrollEvent, drag + pinch
        #    resize helpers, border overlay pointer, and gesture state.
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.h",
            "  void OnMouseEvent(ui::MouseEvent* event) override;\n"
            "  void OnGestureEvent(ui::GestureEvent* event) override;",
            "  // TANGENT_PIP_SCROLL_EVENT_H\n"
            "  void OnMouseEvent(ui::MouseEvent* event) override;\n"
            "  void OnScrollEvent(ui::ScrollEvent* event) override;\n"
            "  void OnGestureEvent(ui::GestureEvent* event) override;\n"
            "  bool ShouldIgnoreScrollDragAtPoint(const gfx::Point& point);\n"
            "  void BeginScrollDrag();\n"
            "  void MoveByScrollDragDelta(float dx, float dy);\n"
            "  void ResetScrollDragRemainder();\n"
            "  void BeginPinchResize();\n"
            "  void ApplyPinchResizeDelta(float magnification);",
            "TANGENT_PIP_SCROLL_EVENT_H",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.h",
            "  raw_ptr<views::View> title_view_ = nullptr;",
            "  // TANGENT_PIP_MEMBERS_H\n"
            "  raw_ptr<views::View> title_view_ = nullptr;\n"
            "  raw_ptr<views::View> border_overlay_view_ = nullptr;\n"
            "  float scroll_drag_origin_x_ = 0.0f;\n"
            "  float scroll_drag_origin_y_ = 0.0f;\n"
            "  bool scroll_drag_origin_valid_ = false;\n"
            "  gfx::Rect pinch_start_bounds_;\n"
            "  float pinch_cumulative_scale_ = 1.0f;",
            "TANGENT_PIP_MEMBERS_H",
        ),
        # 8. VideoOverlayWindowViews implementation:
        #    a) Border rim overlay + origin glass capsule background helpers.
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  const SkColor4f top_color_;\n"
            "  const SkColor4f bottom_color_;\n"
            "};\n\n"
            "}  // namespace",
            "  const SkColor4f top_color_;\n"
            "  const SkColor4f bottom_color_;\n"
            "};\n\n"
            "// TANGENT_PIP_UI_HELPERS\n"
            "class TangentPipBorderOverlayView : public views::View {\n"
            " public:\n"
            "  TangentPipBorderOverlayView() {\n"
            "    SetCanProcessEventsWithinSubtree(false);\n"
            "    SetPaintToLayer(ui::LAYER_TEXTURED);\n"
            "    layer()->SetFillsBoundsOpaquely(false);\n"
            "    layer()->SetName(\"TangentPipBorderOverlayView\");\n"
            "  }\n"
            "  ~TangentPipBorderOverlayView() override = default;\n\n"
            "  void OnPaint(gfx::Canvas* canvas) override {\n"
            "    gfx::RectF rect(GetLocalBounds());\n"
            "    if (rect.IsEmpty()) {\n"
            "      return;\n"
            "    }\n"
            "    rect.Inset(0.5f);\n"
            "    const SkPoint points[2] = {\n"
            "        SkPoint::Make(rect.CenterPoint().x(), rect.y()),\n"
            "        SkPoint::Make(rect.CenterPoint().x(), rect.bottom())};\n"
            "    const SkColor4f colors[3] = {\n"
            "        SkColor4f::FromColor(SkColorSetARGB(0x3D, 0xFF, 0xFF, 0xFF)),\n"
            "        SkColor4f::FromColor(SkColorSetARGB(0x18, 0xFF, 0xFF, 0xFF)),\n"
            "        SkColor4f::FromColor(SkColorSetARGB(0x12, 0xFF, 0xFF, 0xFF))};\n"
            "    const SkScalar pos[3] = {0.0f, 0.45f, 1.0f};\n"
            "    cc::PaintFlags flags;\n"
            "    flags.setAntiAlias(true);\n"
            "    flags.setStyle(cc::PaintFlags::kStroke_Style);\n"
            "    flags.setStrokeWidth(1.0f);\n"
            "    flags.setShader(cc::PaintShader::MakeLinearGradient(\n"
            "        points, colors, pos, 3, SkTileMode::kClamp));\n"
            "    canvas->DrawRoundRect(rect, kTangentPipCornerRadius - 0.5f, flags);\n"
            "  }\n"
            "};\n\n"
            "class TangentPipOriginPillBackground : public views::Background {\n"
            " public:\n"
            "  explicit TangentPipOriginPillBackground(views::Label* origin)\n"
            "      : origin_(origin) {}\n"
            "  ~TangentPipOriginPillBackground() override = default;\n\n"
            "  void Paint(gfx::Canvas* canvas, views::View* view) const override {\n"
            "    if (!origin_) {\n"
            "      return;\n"
            "    }\n"
            "    const int max_pill_w = std::max(0, view->width() - 12);\n"
            "    if (max_pill_w <= 28) {\n"
            "      return;\n"
            "    }\n"
            "    const int text_w = origin_->GetPreferredSize().width();\n"
            "    const int pill_w = std::min(max_pill_w, 28 + text_w + 14);\n"
            "    gfx::RectF pill(12.0f, 10.0f, static_cast<float>(pill_w), 26.0f);\n"
            "    constexpr float kRadius = 13.0f;\n"
            "    cc::PaintFlags fill_flags;\n"
            "    fill_flags.setAntiAlias(true);\n"
            "    fill_flags.setStyle(cc::PaintFlags::kFill_Style);\n"
            "    fill_flags.setColor(SkColorSetARGB(0x8C, 0x10, 0x11, 0x16));\n"
            "    canvas->DrawRoundRect(pill, kRadius, fill_flags);\n\n"
            "    gfx::RectF stroke = pill;\n"
            "    stroke.Inset(0.5f);\n"
            "    cc::PaintFlags rim_flags;\n"
            "    rim_flags.setAntiAlias(true);\n"
            "    rim_flags.setStyle(cc::PaintFlags::kStroke_Style);\n"
            "    rim_flags.setStrokeWidth(1.0f);\n"
            "    rim_flags.setColor(SkColorSetARGB(0x28, 0xFF, 0xFF, 0xFF));\n"
            "    canvas->DrawRoundRect(stroke, kRadius - 0.5f, rim_flags);\n"
            "  }\n\n"
            " private:\n"
            "  raw_ptr<views::Label> origin_;\n"
            "};\n\n"
            "}  // namespace",
            "TANGENT_PIP_UI_HELPERS",
        ),
        #    b) Set 14pt rounded corners on macOS InitParams.
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "#if BUILDFLAG(IS_MAC)\n"
            "  // On Mac, we override the default native widget with our own subclass, which\n"
            "  // allows us to get the default window styling (e.g. corner radius) even\n"
            "  // though we're using `views::Widget::InitParams::remove_standard_frame`.\n"
            "  params.native_widget =\n"
            "      new VideoOverlayWindowNativeWidgetMac(overlay_window.get());\n"
            "#endif  // BUILDFLAG(IS_MAC)",
            "#if BUILDFLAG(IS_MAC)\n"
            "  // TANGENT_PIP_MAC_ROUNDED_CORNERS\n"
            "  params.native_widget =\n"
            "      new VideoOverlayWindowNativeWidgetMac(overlay_window.get());\n"
            "  params.rounded_corners = gfx::RoundedCornersF(kTangentPipCornerRadius);\n"
            "#endif  // BUILDFLAG(IS_MAC)",
            "TANGENT_PIP_MAC_ROUNDED_CORNERS",
        ),
        #    c) Implement 2-finger trackpad drag repositioning in OnScrollEvent.
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  MaybeUpdateMeetsUserInteraction(*event);\n\n"
            "  views::Widget::OnMouseEvent(event);\n"
            "}",
            "  MaybeUpdateMeetsUserInteraction(*event);\n\n"
            "  views::Widget::OnMouseEvent(event);\n"
            "}\n\n"
            "// TANGENT_PIP_SCROLL_DRAG\n"
            "bool VideoOverlayWindowViews::ShouldIgnoreScrollDragAtPoint(\n"
            "    const gfx::Point& point) {\n"
            "  return live_caption_dialog_ && live_caption_dialog_->GetVisible() &&\n"
            "         GetLiveCaptionDialogBounds().Contains(point);\n"
            "}\n\n"
            "void VideoOverlayWindowViews::BeginScrollDrag() {\n"
            "  const gfx::Rect current = GetWindowBoundsInScreen();\n"
            "  scroll_drag_origin_x_ = static_cast<float>(current.x());\n"
            "  scroll_drag_origin_y_ = static_cast<float>(current.y());\n"
            "  scroll_drag_origin_valid_ = true;\n"
            "}\n\n"
            "void VideoOverlayWindowViews::ResetScrollDragRemainder() {\n"
            "  scroll_drag_origin_valid_ = false;\n"
            "}\n\n"
            "void VideoOverlayWindowViews::BeginPinchResize() {\n"
            "  pinch_start_bounds_ = GetWindowBoundsInScreen();\n"
            "  pinch_cumulative_scale_ = 1.0f;\n"
            "  UpdateMaxSize(GetWorkAreaForWindow());\n"
            "}\n\n"
            "void VideoOverlayWindowViews::ApplyPinchResizeDelta(float magnification) {\n"
            "  if (pinch_start_bounds_.IsEmpty() || magnification == 0.0f) {\n"
            "    return;\n"
            "  }\n"
            "  const float factor = std::clamp(1.0f + magnification, 0.5f, 2.0f);\n"
            "  pinch_cumulative_scale_ *= factor;\n"
            "  const float aspect =\n"
            "      !natural_size_.IsEmpty()\n"
            "          ? static_cast<float>(natural_size_.width()) /\n"
            "                static_cast<float>(natural_size_.height())\n"
            "          : static_cast<float>(pinch_start_bounds_.width()) /\n"
            "                static_cast<float>(std::max(1, pinch_start_bounds_.height()));\n"
            "  const float start_w = static_cast<float>(pinch_start_bounds_.width());\n"
            "  const float min_w = std::max(static_cast<float>(min_size_.width()),\n"
            "                               static_cast<float>(min_size_.height()) * aspect);\n"
            "  const float max_w = std::max(\n"
            "      min_w,\n"
            "      std::min(static_cast<float>(max_size_.width()),\n"
            "               static_cast<float>(max_size_.height()) * aspect));\n"
            "  const float min_scale = min_w / std::max(1.0f, start_w);\n"
            "  const float max_scale = max_w / std::max(1.0f, start_w);\n"
            "  pinch_cumulative_scale_ =\n"
            "      std::clamp(pinch_cumulative_scale_, min_scale, max_scale);\n\n"
            "  const int new_w =\n"
            "      std::max(min_size_.width(),\n"
            "               static_cast<int>(std::round(start_w * pinch_cumulative_scale_)));\n"
            "  const int new_h =\n"
            "      std::max(min_size_.height(),\n"
            "               static_cast<int>(std::round(static_cast<float>(new_w) / aspect)));\n"
            "  const gfx::Point center = pinch_start_bounds_.CenterPoint();\n"
            "  gfx::Rect proposed(center.x() - new_w / 2, center.y() - new_h / 2,\n"
            "                     new_w, new_h);\n"
            "  const gfx::Rect work_area = GetWorkAreaForWindow();\n"
            "  if (!work_area.IsEmpty()) {\n"
            "    proposed.AdjustToFit(work_area);\n"
            "  }\n"
            "  SetBounds(proposed);\n"
            "  hide_controls_timer_.Reset();\n"
            "}\n\n"
            "void VideoOverlayWindowViews::MoveByScrollDragDelta(float dx, float dy) {\n"
            "  if (dx == 0.0f && dy == 0.0f) {\n"
            "    return;\n"
            "  }\n"
            "  const gfx::Rect current = GetWindowBoundsInScreen();\n"
            "  if (!scroll_drag_origin_valid_) {\n"
            "    scroll_drag_origin_x_ = static_cast<float>(current.x());\n"
            "    scroll_drag_origin_y_ = static_cast<float>(current.y());\n"
            "    scroll_drag_origin_valid_ = true;\n"
            "  }\n"
            "  scroll_drag_origin_x_ += dx;\n"
            "  scroll_drag_origin_y_ += dy;\n"
            "  gfx::Rect proposed(static_cast<int>(std::lround(scroll_drag_origin_x_)),\n"
            "                     static_cast<int>(std::lround(scroll_drag_origin_y_)),\n"
            "                     current.width(), current.height());\n"
            "  const auto& displays = display::Screen::Get()->GetAllDisplays();\n"
            "  const gfx::Rect work_area =\n"
            "      display::Screen::Get()\n"
            "          ->GetDisplayNearestPoint(proposed.CenterPoint())\n"
            "          .work_area();\n"
            "  if (!work_area.IsEmpty()) {\n"
            "    if (displays.size() <= 1) {\n"
            "      const int min_x = work_area.x();\n"
            "      const int max_x = std::max(min_x, work_area.right() - proposed.width());\n"
            "      const int min_y = work_area.y();\n"
            "      const int max_y = std::max(min_y, work_area.bottom() - proposed.height());\n"
            "      scroll_drag_origin_x_ = std::clamp(\n"
            "          scroll_drag_origin_x_, static_cast<float>(min_x),\n"
            "          static_cast<float>(max_x));\n"
            "      scroll_drag_origin_y_ = std::clamp(\n"
            "          scroll_drag_origin_y_, static_cast<float>(min_y),\n"
            "          static_cast<float>(max_y));\n"
            "      proposed.set_x(static_cast<int>(std::lround(scroll_drag_origin_x_)));\n"
            "      proposed.set_y(static_cast<int>(std::lround(scroll_drag_origin_y_)));\n"
            "    } else {\n"
            "      bool has_left = false;\n"
            "      bool has_right = false;\n"
            "      bool has_above = false;\n"
            "      bool has_below = false;\n"
            "      for (const auto& d : displays) {\n"
            "        const gfx::Rect wa = d.work_area();\n"
            "        if (wa.x() < work_area.x()) has_left = true;\n"
            "        if (wa.right() > work_area.right()) has_right = true;\n"
            "        if (wa.y() < work_area.y()) has_above = true;\n"
            "        if (wa.bottom() > work_area.bottom()) has_below = true;\n"
            "      }\n"
            "      if (!has_left && scroll_drag_origin_x_ < static_cast<float>(work_area.x())) {\n"
            "        scroll_drag_origin_x_ = static_cast<float>(work_area.x());\n"
            "      }\n"
            "      const float max_x = static_cast<float>(work_area.right() - proposed.width());\n"
            "      if (!has_right && scroll_drag_origin_x_ > max_x) {\n"
            "        scroll_drag_origin_x_ = max_x;\n"
            "      }\n"
            "      if (!has_above && scroll_drag_origin_y_ < static_cast<float>(work_area.y())) {\n"
            "        scroll_drag_origin_y_ = static_cast<float>(work_area.y());\n"
            "      }\n"
            "      const float max_y = static_cast<float>(work_area.bottom() - proposed.height());\n"
            "      if (!has_below && scroll_drag_origin_y_ > max_y) {\n"
            "        scroll_drag_origin_y_ = max_y;\n"
            "      }\n"
            "      proposed.set_x(static_cast<int>(std::lround(scroll_drag_origin_x_)));\n"
            "      proposed.set_y(static_cast<int>(std::lround(scroll_drag_origin_y_)));\n"
            "    }\n"
            "  }\n"
            "  if (proposed.origin() != current.origin()) {\n"
            "    SetBounds(proposed);\n"
            "  }\n"
            "  hide_controls_timer_.Reset();\n"
            "}\n\n"
            "void VideoOverlayWindowViews::OnScrollEvent(ui::ScrollEvent* event) {\n"
            "  // Let the live caption dialog handle its own scroll if open under cursor.\n"
            "  if (ShouldIgnoreScrollDragAtPoint(event->location())) {\n"
            "    views::Widget::OnScrollEvent(event);\n"
            "    return;\n"
            "  }\n\n"
            "  const ui::EventMomentumPhase phase = event->momentum_phase();\n"
            "  if (phase == ui::EventMomentumPhase::MAY_BEGIN ||\n"
            "      phase == ui::EventMomentumPhase::END) {\n"
            "    ResetScrollDragRemainder();\n"
            "    if (phase == ui::EventMomentumPhase::MAY_BEGIN) {\n"
            "      event->SetHandled();\n"
            "      event->StopPropagation();\n"
            "    }\n"
            "    return;\n"
            "  }\n\n"
            "  float dx = event->x_offset();\n"
            "  float dy = event->y_offset();\n"
            "#if BUILDFLAG(IS_MAC)\n"
            "  // Always follow the physical direction of the user's two fingers.\n"
            "  if (!VideoOverlayWindowNativeWidgetMac::IsNaturalScrollDirectionEnabled()) {\n"
            "    dx = -dx;\n"
            "    dy = -dy;\n"
            "  }\n"
            "#endif  // BUILDFLAG(IS_MAC)\n\n"
            "  MoveByScrollDragDelta(dx, dy);\n"
            "  event->SetHandled();\n"
            "  event->StopPropagation();\n"
            "}",
            "TANGENT_PIP_SCROLL_DRAG",
        ),
        #    d) Monochrome white-on-glass MediaProgressView, crisp white
        #       timestamp/origin, red LIVE pill, larger 34x34 flanking seek
        #       buttons, and Tangent border rim + origin pill.
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  origin->SetEnabledColor(ui::kColorSysOnSurface);\n"
            "  origin->SetBackgroundColor(SK_ColorTRANSPARENT);\n"
            "  origin->SetHorizontalAlignment(gfx::ALIGN_LEFT);\n"
            "  origin->SetElideBehavior(gfx::ELIDE_HEAD);",
            "  // TANGENT_PIP_ORIGIN_STYLE\n"
            "  origin->SetEnabledColor(SkColorSetA(SK_ColorWHITE, 0xEC));\n"
            "  origin->SetBackgroundColor(SK_ColorTRANSPARENT);\n"
            "  origin->SetHorizontalAlignment(gfx::ALIGN_LEFT);\n"
            "  origin->SetElideBehavior(gfx::ELIDE_HEAD);",
            "TANGENT_PIP_ORIGIN_STYLE",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  replay_10_seconds_button->SetSize(kActionButtonSize);\n\n"
            "  auto forward_10_seconds_button =\n"
            "      std::make_unique<SimpleOverlayWindowImageButton>(\n"
            "          base::BindRepeating(\n"
            "              [](VideoOverlayWindowViews* overlay) {\n"
            "                overlay->Forward10Seconds();\n"
            "              },\n"
            "              base::Unretained(this)),\n"
            "          features::IsRoundedIconsEnabled() ? vector_icons::kForward10Icon\n"
            "                                            : vector_icons::kForward10OldIcon,\n"
            "          l10n_util::GetStringUTF16(IDS_PICTURE_IN_PICTURE_FORWARD_10_TEXT));\n"
            "  forward_10_seconds_button->SetSize(kActionButtonSize);",
            "  // TANGENT_PIP_SEEK_BUTTON_SIZES\n"
            "  replay_10_seconds_button->SetSize(gfx::Size(34, 34));\n\n"
            "  auto forward_10_seconds_button =\n"
            "      std::make_unique<SimpleOverlayWindowImageButton>(\n"
            "          base::BindRepeating(\n"
            "              [](VideoOverlayWindowViews* overlay) {\n"
            "                overlay->Forward10Seconds();\n"
            "              },\n"
            "              base::Unretained(this)),\n"
            "          features::IsRoundedIconsEnabled() ? vector_icons::kForward10Icon\n"
            "                                            : vector_icons::kForward10OldIcon,\n"
            "          l10n_util::GetStringUTF16(IDS_PICTURE_IN_PICTURE_FORWARD_10_TEXT));\n"
            "  forward_10_seconds_button->SetSize(gfx::Size(34, 34));",
            "TANGENT_PIP_SEEK_BUTTON_SIZES",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  auto progress_view =\n"
            "      std::make_unique<global_media_controls::MediaProgressView>(\n"
            "          /*use_squiggly_line=*/false,\n"
            "          /*playing_foreground_color_id=*/ui::kColorSysPrimary,\n"
            "          /*playing_background_color_id=*/ui::kColorSysStateDisabled,\n"
            "          /*paused_foreground_color_id=*/ui::kColorSysStateDisabled,\n"
            "          /*paused_background_color_id=*/ui::kColorSysStateDisabled,\n"
            "          /*focus_ring_color_id=*/ui::kColorSysStateFocusRing,",
            "  // TANGENT_PIP_PROGRESS_COLORS\n"
            "  auto progress_view =\n"
            "      std::make_unique<global_media_controls::MediaProgressView>(\n"
            "          /*use_squiggly_line=*/false,\n"
            "          /*playing_foreground_color_id=*/kColorPipWindowForeground,\n"
            "          /*playing_background_color_id=*/kColorPipWindowForegroundInactive,\n"
            "          /*paused_foreground_color_id=*/kColorPipWindowForeground,\n"
            "          /*paused_background_color_id=*/kColorPipWindowForegroundInactive,\n"
            "          /*focus_ring_color_id=*/kColorPipWindowForeground,",
            "TANGENT_PIP_PROGRESS_COLORS",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  timestamp->SetEnabledColor(ui::kColorSysOnSurfaceSubtle);\n"
            "  timestamp->SetBackgroundColor(SK_ColorTRANSPARENT);\n"
            "  timestamp->SetHorizontalAlignment(gfx::ALIGN_LEFT);\n\n"
            "  auto live_status = std::make_unique<views::Label>(\n"
            "      l10n_util::GetStringUTF16(IDS_PICTURE_IN_PICTURE_LIVE_STATUS_TEXT),\n"
            "      views::style::CONTEXT_LABEL, views::style::STYLE_CAPTION_BOLD);\n"
            "  live_status->SetEnabledColor(ui::kColorSysTonalContainer);\n"
            "  live_status->SetBorder(views::CreateEmptyBorder(gfx::Insets::VH(0, 4)));\n"
            "  live_status->SetBackground(\n"
            "      views::CreateRoundedRectBackground(ui::kColorSysOnTonalContainer, 4));",
            "  // TANGENT_PIP_TIMESTAMP_AND_LIVE\n"
            "  timestamp->SetEnabledColor(SkColorSetA(SK_ColorWHITE, 0xCC));\n"
            "  timestamp->SetBackgroundColor(SK_ColorTRANSPARENT);\n"
            "  timestamp->SetHorizontalAlignment(gfx::ALIGN_LEFT);\n\n"
            "  auto live_status = std::make_unique<views::Label>(\n"
            "      l10n_util::GetStringUTF16(IDS_PICTURE_IN_PICTURE_LIVE_STATUS_TEXT),\n"
            "      views::style::CONTEXT_LABEL, views::style::STYLE_CAPTION_BOLD);\n"
            "  live_status->SetEnabledColor(SK_ColorWHITE);\n"
            "  live_status->SetBorder(views::CreateEmptyBorder(gfx::Insets::VH(0, 6)));\n"
            "  live_status->SetBackground(views::CreateRoundedRectBackground(\n"
            "      SkColorSetARGB(0xE0, 0xEF, 0x44, 0x44), 6));",
            "TANGENT_PIP_TIMESTAMP_AND_LIVE",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  // Initialize the favicon view with the default icon.\n"
            "  favicon_view_ = title_view_->AddChildView(std::move(favicon_view));\n"
            "  UpdateFavicon(gfx::ImageSkia());\n\n"
            "  origin_ = title_view_->AddChildView(std::move(origin));",
            "  // TANGENT_PIP_ORIGIN_PILL_ATTACH\n"
            "  favicon_view_ = title_view_->AddChildView(std::move(favicon_view));\n"
            "  UpdateFavicon(gfx::ImageSkia());\n\n"
            "  origin_ = title_view_->AddChildView(std::move(origin));\n"
            "  title_view_->SetBackground(\n"
            "      std::make_unique<TangentPipOriginPillBackground>(origin_));\n"
            "  border_overlay_view_ = AddChildView(\n"
            "      &view_holder_, std::make_unique<TangentPipBorderOverlayView>());",
            "TANGENT_PIP_ORIGIN_PILL_ATTACH",
        ),
        #    e) Apply 14pt rounded corners to RootView layer on macOS too.
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  GetRootView()->SetPaintToLayer(ui::LAYER_TEXTURED);\n"
            "  GetRootView()->layer()->SetName(\"VideoOverlayWindowViews:RootView\");\n"
            "  GetRootView()->layer()->SetMasksToBounds(true);",
            "  // TANGENT_PIP_ROOT_ROUNDING\n"
            "  GetRootView()->SetPaintToLayer(ui::LAYER_TEXTURED);\n"
            "  GetRootView()->layer()->SetName(\"VideoOverlayWindowViews:RootView\");\n"
            "  GetRootView()->layer()->SetMasksToBounds(true);\n"
            "#if BUILDFLAG(IS_MAC)\n"
            "  GetRootView()->layer()->SetRoundedCornerRadius(\n"
            "      gfx::RoundedCornersF(kTangentPipCornerRadius));\n"
            "  GetRootView()->layer()->SetIsFastRoundedCorner(true);\n"
            "#endif  // BUILDFLAG(IS_MAC)",
            "TANGENT_PIP_ROOT_ROUNDING",
        ),
        #    f) Keep border overlay synced to window bounds.
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  window_background_view_->SetBoundsRect(\n"
            "      gfx::Rect(gfx::Point(0, 0), GetBounds().size()));",
            "  // TANGENT_PIP_BORDER_BOUNDS\n"
            "  window_background_view_->SetBoundsRect(\n"
            "      gfx::Rect(gfx::Point(0, 0), GetBounds().size()));\n"
            "  if (border_overlay_view_) {\n"
            "    border_overlay_view_->SetBoundsRect(\n"
            "        gfx::Rect(gfx::Point(0, 0), GetBounds().size()));\n"
            "  }",
            "TANGENT_PIP_BORDER_BOUNDS",
        ),
        #    g) Clean corner-safe layout metrics for 14pt squircle PiP window.
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  constexpr int kTopControlsHeight = 34;\n"
            "  constexpr int kBottomControlsHeight = 64;\n"
            "  constexpr int kTopScrimHeight = 160;\n"
            "  constexpr int kBottomScrimHeight = 160;\n"
            "  constexpr int kFaviconLeftMargin = 8;\n"
            "  constexpr int kFaviconTopMargin = 5;\n"
            "  constexpr int kFaviconRightMargin = 4;\n"
            "  constexpr int kOriginTopMargin = 5;\n"
            "  constexpr int kOriginHeight = 24;\n"
            "  constexpr int kOriginRightMargin = 80;\n"
            "  constexpr int kProgressBarHeight = 26;\n"
            "  constexpr int kCenterControlMargin = 16;\n"
            "  constexpr int kBottomControlsHorizontalMargin = 12;\n"
            "  constexpr int kBottomControlsVerticalMargin = 4;\n"
            "  constexpr int kTimestampHorizontalMargin = 16;\n"
            "  constexpr int kTimestampVerticalMargin = 10;\n"
            "  constexpr int kTimestampHeight = 16;",
            "  // TANGENT_PIP_LAYOUT_METRICS\n"
            "  constexpr int kTopControlsHeight = 44;\n"
            "  constexpr int kBottomControlsHeight = 70;\n"
            "  constexpr int kTopScrimHeight = 76;\n"
            "  constexpr int kBottomScrimHeight = 96;\n"
            "  constexpr int kFaviconLeftMargin = 16;\n"
            "  constexpr int kFaviconTopMargin = 11;\n"
            "  constexpr int kFaviconRightMargin = 4;\n"
            "  constexpr int kOriginTopMargin = 11;\n"
            "  constexpr int kOriginHeight = 24;\n"
            "  constexpr int kOriginRightMargin = 112;\n"
            "  constexpr int kProgressBarHeight = 26;\n"
            "  constexpr int kCenterControlMargin = 18;\n"
            "  constexpr int kBottomControlsHorizontalMargin = 14;\n"
            "  constexpr int kBottomControlsVerticalMargin = 10;\n"
            "  constexpr int kTimestampHorizontalMargin = 18;\n"
            "  constexpr int kTimestampVerticalMargin = 16;\n"
            "  constexpr int kTimestampHeight = 16;",
            "TANGENT_PIP_LAYOUT_METRICS",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  const gfx::Point center_left_control_position(\n"
            "      center_control_position.x() - kCenterControlMargin -\n"
            "          kActionButtonSize.width(),\n"
            "      effective_middle_controls_bounds.CenterPoint().y() -\n"
            "          kActionButtonSize.height() / 2);\n"
            "  const gfx::Point center_right_control_position(\n"
            "      center_control_position.x() + kCenterButtonSize + kCenterControlMargin,\n"
            "      effective_middle_controls_bounds.CenterPoint().y() -\n"
            "          kActionButtonSize.height() / 2);",
            "  // TANGENT_PIP_CENTER_FLANK_POS\n"
            "  const gfx::Size flank_size = showing_vc_controls\n"
            "                                   ? kActionButtonSize\n"
            "                                   : replay_10_seconds_button_->size();\n"
            "  const gfx::Point center_left_control_position(\n"
            "      center_control_position.x() - kCenterControlMargin -\n"
            "          flank_size.width(),\n"
            "      effective_middle_controls_bounds.CenterPoint().y() -\n"
            "          flank_size.height() / 2);\n"
            "  const gfx::Point center_right_control_position(\n"
            "      center_control_position.x() + kCenterButtonSize + kCenterControlMargin,\n"
            "      effective_middle_controls_bounds.CenterPoint().y() -\n"
            "          flank_size.height() / 2);",
            "TANGENT_PIP_CENTER_FLANK_POS",
        ),
        (
            "chrome/browser/ui/views/overlay/video_overlay_window_views.cc",
            "  if (toggle_mute_button_) {\n"
            "    toggle_mute_button_->SetPosition(\n"
            "        {live_caption_button_bounds.x() - kActionButtonSize.width() - 4,\n"
            "         live_caption_button_bounds.y()});\n"
            "  }",
            "  // TANGENT_PIP_MUTE_SPACING\n"
            "  if (toggle_mute_button_) {\n"
            "    toggle_mute_button_->SetPosition(\n"
            "        {live_caption_button_bounds.x() - kActionButtonSize.width() - 6,\n"
            "         live_caption_button_bounds.y()});\n"
            "  }",
            "TANGENT_PIP_MUTE_SPACING",
        ),
    ]

    for relative, old, new, marker in edits:
        replace_exact(root, relative, old, new, marker)
    return 0


if __name__ == "__main__":
    sys.exit(main())
