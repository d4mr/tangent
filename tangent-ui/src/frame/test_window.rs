//! The production [`BrowserFrame`] mounted in a GPUI test window on one
//! space, with every host event it emits recorded, for tests that drive the
//! real chrome rather than one of its parts.

use super::*;
use crate::state::{BROWSER, ProfileKey, Space, Tab, TabKey};
use crate::theme::SpaceTheme;
use gpui::{TestAppContext, VisualTestContext};
use std::ffi::{CStr, c_char};
use uuid::Uuid;

pub(super) const SPACE: Uuid = Uuid::from_u128(0x5ace);

thread_local! {
    static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn record_event(_user_data: *mut c_void, event_json: *const c_char) {
    let json = unsafe { CStr::from_ptr(event_json) }
        .to_string_lossy()
        .into_owned();
    EVENTS.with(|events| events.borrow_mut().push(json));
}

/// Every host event emitted since the last call, as JSON, in order.
pub(super) fn take_events() -> Vec<String> {
    EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
}

pub(super) fn tab(n: usize) -> Tab {
    Tab {
        key: TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(n as u128 + 1)),
        title: format!("Tab {n}"),
        url: format!("https://site-{n}.example/"),
        favicon_png: None,
        is_loading: false,
        is_audible: false,
        is_muted: false,
        split_group: 0,
        space_id: SPACE,
        capture_flags: 0,
    }
}

/// Marks the test app as already through [`init_chrome_app`].
struct ChromeAppInitialized;
impl gpui::Global for ChromeAppInitialized {}

/// Mount a window on [`SPACE`] after `seed` fills its state, and draw it
/// once.
pub(super) fn mount(
    cx: &mut TestAppContext,
    seed: impl FnOnce(&mut WindowState),
) -> (&mut VisualTestContext, Rc<RefCell<WindowState>>) {
    take_events();
    BROWSER.with(|browser| {
        browser.borrow_mut().spaces = vec![Space {
            id: SPACE,
            name: "Work".into(),
            icon: String::new(),
            profile_id: "Default".into(),
            theme: SpaceTheme::default_dark(),
        }];
        // No profile catalog unless the seed gives one: a seed's catalog
        // must not reach the next window.
        browser.borrow_mut().profiles = Vec::new();
    });
    let (width, height) = (1400.0, 900.0);
    let state = Rc::new(RefCell::new(WindowState::new(
        width,
        height,
        std::ptr::null_mut(),
        Some(record_event),
        None,
    )));
    {
        let mut state = state.borrow_mut();
        state.active_space_id = Some(SPACE);
        seed(&mut state);
    }
    let theme = Theme::default_dark();
    let theme_shared = Rc::new(RefCell::new(theme.clone()));
    // Once per app: the product inits once in `run_embedded`, and every
    // further init appends the key bindings again, so one Enter would fire
    // each duplicate binding (a script per window in one app saw N submits).
    cx.update(|cx| {
        if !cx.has_global::<ChromeAppInitialized>() {
            cx.set_global(ChromeAppInitialized);
            init_chrome_app(cx);
        }
    });
    let frame_state = state.clone();
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::Point::default(),
                        gpui::size(px(width as f32), px(height as f32)),
                    ))),
                    ..Default::default()
                },
                move |window, cx| BrowserFrame::build(frame_state, theme_shared, theme, window, cx),
            )
        })
        .expect("the frame mounts in a test window");
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    // The host marks a key window active (`tangent_gpui_window_set_active`),
    // and GPUI delivers focus events only to an active window.
    cx.update(|window, _| window.activate_window());
    tick(cx);
    (cx, state)
}

/// One host frame tick: notify the root and draw, as `prepare_window_frame`
/// then `fire_frame` do.
pub(super) fn tick(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        if let Some(root) = window.root::<BrowserFrame>().flatten() {
            root.update(cx, |_, cx| cx.notify());
        }
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
}

/// Run `f` on the mounted frame, then tick the window until what `f`
/// started has settled: a focus change is delivered by one draw and the
/// frame derives what follows from it on the next.
pub(super) fn with_frame(
    cx: &mut VisualTestContext,
    f: impl FnOnce(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>),
) {
    cx.update(|window, cx| {
        let root = window
            .root::<BrowserFrame>()
            .flatten()
            .expect("the window's root is the frame");
        root.update(cx, |frame, cx| f(frame, window, cx));
    });
    cx.run_until_parked();
    for _ in 0..3 {
        tick(cx);
    }
}
