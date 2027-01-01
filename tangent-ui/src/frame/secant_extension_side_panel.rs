//! Extension side panel (`chrome.sidePanel`) chrome drawn by Secant:
//! - A 36pt header bar over the right side-panel card (top corners rounded
//!   `ISLAND_RADIUS`, matching the page card's top bar) showing the extension's
//!   Retina 2x icon, name, and close button.
//! - An 8pt draggable resize handle sitting directly inside the open native
//!   space-frame gap between the page card and the extension side panel card,
//!   matching Split Tabs.

use std::rc::Rc;

use secant::paint::BorderPlace;
use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph};

use super::secant_devtools_divider::{CardDivider, SPLIT_NUDGE, SPLIT_NUDGE_SHIFT};
use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use crate::state::{Png, TOP_BAR_HEIGHT, WindowState, island_edges};
use crate::theme::Theme;
use crate::ui_types::Hsla;

/// Header bar key: claimed from web content so hover and close clicks reach Secant.
pub(crate) const HEADER: &str = "ext-side-panel-header";
/// 8pt divider handle key inside the open space-frame gap: claimed for drag resize.
pub(crate) const DIVIDER: &str = "ext-side-panel-divider";
/// Close button key.
pub(crate) const CLOSE_BUTTON: &str = "ext-side-panel-close";

const CLOSE_GROUP: &str = "ext-side-panel-close-group";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExtensionSidePanelModel {
    pub title: String,
    pub icon: Option<Png>,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub target_width: f32,
    pub(super) divider: Option<CardDivider>,
    pub radius: f32,
    pub bg: Hsla,
    pub dark: bool,
}

impl ExtensionSidePanelModel {
    pub(crate) fn capture(state: &WindowState, theme: &Theme) -> Option<Self> {
        let panel = state.active_extension_side_panel()?;
        let (shown_w, gap, target_w) = state.extension_side_panel_metrics()?;
        if shown_w <= 0 || state.peek_recede > 0.0 || state.fullscreen_hides_chrome() {
            return None;
        }
        let sidebar_width: f32 = state.effective_sidebar_width().into();
        let (_, top, right, bottom) =
            island_edges(state.width as f32, state.height as f32, sidebar_width, 0.0);
        let width = shown_w as f32;
        let left = (right - width).max(0.0);
        Some(Self {
            title: if panel.title.is_empty() {
                "Extension".into()
            } else {
                panel.title.clone()
            },
            icon: panel.icon_png.clone(),
            left,
            top,
            width,
            target_width: target_w as f32,
            divider: (state.extension_side_panel.is_some()
                && state.extension_side_panel_anim.is_none()
                && gap > 0)
                .then(|| {
                    let rect = (
                        (left - gap as f32).max(0.0),
                        top,
                        gap as f32,
                        (bottom - top).max(0.0),
                    );
                    CardDivider::new(
                        rect,
                        false,
                        state.extension_side_panel_drag.is_some(),
                        theme,
                    )
                }),
            radius: theme.metrics.island_radius.into(),
            bg: super::underlay::default_page_fill(theme),
            dark: theme.appearance.is_dark(),
        })
    }
}

pub(crate) fn element(model: &ExtensionSidePanelModel, host: &Rc<Host>) -> El {
    let dark = model.dark;
    let r = model.radius;
    let close_host = host.clone();

    let icon_el = match model.icon.as_ref().and_then(super::secant_favicons::bitmap) {
        Some(bitmap) => image(&bitmap)
            .size(16.0, 16.0)
            .radius(4.0)
            .squircle()
            .decorative(),
        None => icon(&glyph(Glyph::Puzzle))
            .size(15.0, 15.0)
            .ink(Ink::Quiet)
            .decorative(),
    };

    let close_hover = if dark {
        Paint::white(0.10)
    } else {
        Paint::black(0.07)
    };
    let close_press = if dark {
        Paint::white(0.15)
    } else {
        Paint::black(0.11)
    };
    let close_btn = row()
        .key(CLOSE_BUTTON)
        .size(24.0, 24.0)
        .radius(6.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .group(CLOSE_GROUP)
        .fill(Paint::Clear)
        .group_hover(CLOSE_GROUP, move |s| s.fill(close_hover))
        .pressed(move |s| s.fill(close_press).scale(0.94))
        .animate_look(motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(format!("Close {}", model.title))
        .on_press(move |_| close_host.request(RootRequest::CloseExtensionSidePanel))
        .child(
            icon(&glyph(Glyph::Close))
                .size(12.0, 12.0)
                .ink(Ink::Quiet)
                .decorative(),
        );

    let header_content = row()
        .size(model.target_width, TOP_BAR_HEIGHT)
        .padding_sides([12.0, 0.0, 8.0, 0.0])
        .gap(8.0)
        .align(Align::Center)
        .child(icon_el)
        .child(
            text(model.title.clone())
                .font_size(12.5)
                .weight(550.0)
                .ink(Ink::Primary)
                .truncate()
                .grow(),
        )
        .child(close_btn);

    let header = stack()
        .key(HEADER)
        .left(model.left)
        .top(model.top)
        .size(model.width, TOP_BAR_HEIGHT)
        .radii([r, r, 0.0, 0.0])
        .squircle()
        .clip()
        .fill(paint(model.bg))
        .hairline_sides(
            [false, false, true, false],
            if dark {
                Paint::white(0.08)
            } else {
                Paint::black(0.07)
            },
        )
        .border_place(BorderPlace::Inside)
        .child(header_content);

    let mut root = stack().fill_width().fill_height();
    if let Some(divider) = &model.divider {
        let (begin, keys) = (host.clone(), host.clone());
        let handle = divider
            .handle(DIVIDER, "Resize extension side panel")
            .value(format!("{} pt", model.width))
            .on_pointer_down(move |_, p| {
                if p.button == secant::Button::Primary {
                    begin.begin_extension_side_panel_drag(p.x);
                }
            })
            .on_key(move |_, press| {
                let step = if press.modifiers.shift {
                    SPLIT_NUDGE_SHIFT
                } else {
                    SPLIT_NUDGE
                };
                match press.key {
                    Key::Left => keys.nudge_extension_side_panel(step),
                    Key::Right => keys.nudge_extension_side_panel(-step),
                    _ => return Handled::No,
                }
                Handled::Yes
            });
        root = root.child(handle);
    }
    root.child(header)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ExtensionSidePanelState;

    fn panel(width: f32) -> ExtensionSidePanelState {
        ExtensionSidePanelState {
            extension_id: "metamask".into(),
            title: "MetaMask".into(),
            icon_png: None,
            width,
        }
    }

    #[test]
    fn extension_panel_divider_tracks_the_page_and_stops_at_the_host_limits() {
        use crate::frame::behaviour_gate::{Keystroke, SecantDriver, page_seed};
        use crate::frame::test_frame::take_events;
        use secant::a11y::accesskit::Role;

        let mut cx = SecantDriver::mount_product(|state| {
            page_seed(state);
            state.set_extension_side_panel(Some(panel(360.0)));
        });
        cx.resize(1700.0, 900.0);
        let [x, y, w, h] = cx.rect_of_key(DIVIDER).expect("settled panel divider");
        let grip = cx.rect_of_key("divider-grip").expect("resting grip");
        assert_eq!(w, 8.0);
        assert_eq!(&grip[2..], &[3.0, 36.0]);
        assert!((grip[0] + grip[2] / 2.0 - (x + w / 2.0)).abs() <= 0.5);
        assert!((grip[1] + grip[3] / 2.0 - (y + h / 2.0)).abs() <= 0.5);
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        cx.mouse(2, x, y, u32::MAX, 0, 0);
        cx.mouse(0, x, y, 0, 0, 1);
        take_events();
        for (delta, width) in [(-32.2, 392), (-32.4, 392), (-980.0, 900), (360.0, 280)] {
            cx.mouse(2, x + delta, y, 0, 0, 1);
            assert_eq!(
                cx.read(WindowState::extension_side_panel_width),
                Some(width)
            );
            let (left, _, page_width, _) = cx.read(WindowState::page_rect);
            assert_eq!(
                cx.rect_of_key(DIVIDER).unwrap()[0],
                (left + page_width) as f32
            );
            assert_eq!(
                cx.rect_of_key(HEADER).unwrap()[0],
                (left + page_width + 8) as f32
            );
        }
        let emitted = take_events()
            .iter()
            .filter(|e| e.contains("extension_side_panel_resized"))
            .count();
        assert_eq!(emitted, 3, "no duplicate resize for a subpixel move");
        cx.mouse(1, x + 360.0, y, 0, 0, 1);
        assert!(cx.read(|state| state.extension_side_panel_drag.is_none()));
        cx.a11y_focus(Role::Splitter, "Resize extension side panel");
        cx.key(&Keystroke::parse("left"));
        assert!(cx.read(WindowState::extension_side_panel_width).unwrap() > 280);
        cx.host(|state| {
            state.set_extension_side_panel(None);
        });
        assert!(cx.rect_of_key(DIVIDER).is_none());
    }

    #[test]
    fn side_panel_metrics_ease_smoothly_without_frame_one_jump() {
        let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        let (_, _, full_w, _) = state.full_island_rect();

        assert!(state.set_extension_side_panel(Some(panel(360.0))));
        assert!(state.extension_side_panel_anim.is_some());
        // At progress 0.0, page fills the entire island (zero jump on frame 0).
        assert_eq!(state.extension_side_panel_metrics(), None);
        assert_eq!(state.page_rect().2, full_w);

        // Early progress: gap ramps smoothly before card emerges.
        state.extension_side_panel_progress = 0.01;
        let (shown, gap, target) = state.extension_side_panel_metrics().expect("early metrics");
        assert_eq!(target, 360);
        assert!(
            gap > 0 && gap <= 8 && shown == 0,
            "early gap ramps first: ({shown}, {gap})"
        );
        assert_eq!(state.page_rect().2, full_w - shown - gap);

        // Mid-slide: full 8pt gap + partial card width; page shrinks by exact sum.
        state.extension_side_panel_progress = 0.5;
        let (shown, gap, target) = state.extension_side_panel_metrics().expect("mid metrics");
        assert_eq!((gap, target), (8, 360));
        assert!(shown > 100 && shown < 360, "mid shown={shown}");
        assert_eq!(state.page_rect().2, full_w - shown - gap);

        // Settled open: exact target width + 8pt gap.
        state.extension_side_panel_progress = 1.0;
        state.extension_side_panel_anim = None;
        assert_eq!(state.extension_side_panel_metrics(), Some((360, 8, 360)));
        assert_eq!(state.page_rect().2, full_w - 368);

        // Closing retains metadata in `extension_side_panel_closing` while sliding out.
        assert!(state.set_extension_side_panel(None));
        assert!(state.extension_side_panel.is_none());
        assert!(state.extension_side_panel_closing.is_some());
        assert!(state.extension_side_panel_pending_close);
        assert!(state.extension_side_panel_anim.is_some());
        assert_eq!(state.extension_side_panel_metrics(), Some((360, 8, 360)));
    }
}
