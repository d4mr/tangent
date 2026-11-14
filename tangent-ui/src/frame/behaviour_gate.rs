//! The behavioural gate (P2): a ported overlay surface may look different
//! from GPUI's, but for the same input it must do the same thing.
//!
//! A [`Script`] is a seed (window state) and a list of [`Step`]s: clicks,
//! drags and keys aimed at what assistive technology names (layouts differ
//! between the overlays, names do not), window points for page/chrome
//! probes, host pushes and commands. [`run`] drives one script into a
//! [`Driver`] and logs, per step:
//!
//! * `took`: whether the overlay took each host input (the FFI's return,
//!   which decides page versus chrome),
//! * `event`: every host event, in order — the chrome's only calls into
//!   the host, commands included (`browser_command`), and the geometry it
//!   reports (window drag zones, input claims),
//! * `model`: the sidebar's facts that changed ([`SidebarModel::lines`]),
//!   the state transitions,
//! * `focus`: the control holding keyboard focus when it moved,
//! * `names`: the labelled nodes (role, name, selection) the overlay gives
//!   assistive technology, where they changed.
//!
//! [`GpuiDriver`] drives the production [`BrowserFrame`] the way the FFI
//! does (`platform_mouse_input`, `dispatch_keystroke`). [`SecantDriver`] is
//! the product under the switch: the same frame mounted and rendering
//! unseen (it still runs the clocks and the commands), with input going to
//! a Secant [`OverlayRoot`] through `secant_overlay::dispatch`. [`diff`]
//! compares two logs step by step.
//!
//! The expected logs for the sidebar scripts are GPUI's, checked in under
//! `behaviour_gate/expected/`; `TANGENT_BEHAVIOUR_BLESS=1` rewrites them.

use std::collections::HashMap;

use gpui::accesskit::{Node, NodeId, Role, TreeUpdate};
use gpui::{TestAppContext, VisualTestContext};
use uuid::Uuid;

use super::secant_overlay::{self, OverlayPaint, OverlayRoot};
use super::secant_top_bar::RootFacts;
use super::sidebar_model::SidebarModel;
use super::test_window::{self, SPACE, take_events};
use super::*;
use crate::commands::Command;
use crate::state::{BROWSER, ProfileKey, SavedTab, SavedTarget, Space, Tab, TabKey};
use crate::theme::SpaceTheme;

// ---- scripts -------------------------------------------------------------------

/// Where a pointer step acts.
#[derive(Clone, Copy, Debug)]
pub(super) enum At {
    /// The centre of the node assistive technology calls `label`, with `role`.
    Named(Role, &'static str),
    /// A window point (logical px), named for the log: a page/chrome probe.
    Point(&'static str, f32, f32),
}

#[derive(Clone, Copy)]
pub(super) enum Step {
    Click(At),
    RightClick(At),
    /// Click with Command held.
    CmdClick(At),
    Hover(At),
    /// Press on the first, move there in steps, release.
    Drag(At, At),
    /// The pointer left the chrome for the page.
    Exit,
    /// A key press in GPUI's keystroke syntax (`"cmd-t"`, `"shift-tab"`).
    Key(&'static str),
    /// The host's keyboard focus moved onto or off the chrome.
    ChromeKeyboard(bool),
    /// A command the host's menu or accelerator ran.
    Command(Command),
    /// A push from the host, described for the log.
    Host(&'static str, fn(&mut WindowState)),
    /// Real time passes (a prompt card's arming delay runs on the clock).
    Wait(u64),
}

impl Step {
    fn describe(&self) -> String {
        let at = |at: &At| match at {
            At::Named(role, label) => format!("{role:?} {label:?}"),
            At::Point(name, x, y) => format!("{name} ({x}, {y})"),
        };
        match self {
            Step::Click(a) => format!("click {}", at(a)),
            Step::RightClick(a) => format!("right-click {}", at(a)),
            Step::CmdClick(a) => format!("cmd-click {}", at(a)),
            Step::Hover(a) => format!("hover {}", at(a)),
            Step::Drag(a, b) => format!("drag {} to {}", at(a), at(b)),
            Step::Exit => "pointer exits to the page".into(),
            Step::Key(key) => format!("key {key}"),
            Step::ChromeKeyboard(held) => format!("chrome keyboard {}", if *held { "held" } else { "released" }),
            Step::Command(command) => format!("command {command:?}"),
            Step::Host(what, _) => format!("host: {what}"),
            Step::Wait(ms) => format!("wait {ms} ms"),
        }
    }
}

pub(super) struct Script {
    pub name: &'static str,
    pub seed: fn(&mut WindowState),
    /// The label of the surface whose a11y names are logged.
    pub scope: &'static str,
    pub steps: Vec<Step>,
}

// ---- what assistive technology gets ----------------------------------------------

/// One accessibility tree, from either overlay (both build AccessKit 0.24).
pub(super) struct A11y {
    nodes: HashMap<NodeId, Node>,
    order: Vec<NodeId>,
    focus: NodeId,
    /// Node bounds over this give logical window points.
    scale: f64,
}

impl A11y {
    pub(super) fn new(update: TreeUpdate, scale: f64) -> Self {
        let order = update.nodes.iter().map(|(id, _)| *id).collect();
        Self { nodes: update.nodes.into_iter().collect(), order, focus: update.focus, scale }
    }

    fn walk(&self, from: NodeId) -> Vec<NodeId> {
        let mut out = vec![from];
        if let Some(node) = self.nodes.get(&from) {
            for child in node.children() {
                out.extend(self.walk(*child));
            }
        }
        out
    }

    fn named(&self, role: Role, label: &str) -> Option<&Node> {
        self.order
            .iter()
            .filter_map(|id| self.nodes.get(id))
            .find(|node| node.role() == role && node.label() == Some(label))
    }

    /// The centre of the named node, in logical window points.
    pub(super) fn centre(&self, role: Role, label: &str) -> Option<(f32, f32)> {
        let rect = self.named(role, label)?.bounds()?;
        Some((((rect.x0 + rect.x1) / 2.0 / self.scale) as f32, ((rect.y0 + rect.y1) / 2.0 / self.scale) as f32))
    }

    /// Every labelled node of the surface labelled `scope` (none while it is
    /// not shown), in the order assistive technology walks it.
    ///
    /// Tooltips are left out: GPUI's show on the test executor's clock,
    /// which the gate never advances, so its side never has one, while
    /// Secant's run on the host clock. They cannot be compared until both
    /// sides share one clock (the tooltip port's job).
    pub(super) fn names(&self, scope: &str) -> Vec<String> {
        let Some(scope) = self.order.iter().copied().find(|id| self.nodes[id].label() == Some(scope)) else {
            return Vec::new();
        };
        self.walk(scope)
            .into_iter()
            .filter_map(|id| {
                let node = self.nodes.get(&id)?;
                if node.role() == Role::Tooltip {
                    return None;
                }
                let label = node.label()?;
                Some(format!(
                    "{:?} {label:?}{}{}{}",
                    node.role(),
                    match node.is_selected() {
                        Some(true) => " selected",
                        _ => "",
                    },
                    match node.is_expanded() {
                        Some(true) => " expanded",
                        Some(false) => " collapsed",
                        None => "",
                    },
                    // gpui-component's input reports no disabled state
                    // (GPUI_NOTES): a field's is not compared.
                    if node.is_disabled() && node.role() != Role::TextInput { " disabled" } else { "" },
                ))
            })
            .collect()
    }

    /// The controls a drag zone may not cover: what a press acts on,
    /// labelled, with their bounds in logical window points.
    fn controls(&self) -> Vec<(String, [f32; 4])> {
        self.controls_of(&self.order)
    }

    /// The controls inside the surface labelled `scope`.
    fn controls_in(&self, scope: &str) -> Vec<(String, [f32; 4])> {
        match self.order.iter().copied().find(|id| self.nodes[id].label() == Some(scope)) {
            Some(scope) => self.controls_of(&self.walk(scope)),
            None => Vec::new(),
        }
    }

    fn controls_of(&self, ids: &[NodeId]) -> Vec<(String, [f32; 4])> {
        const CONTROLS: [Role; 12] = [
            Role::Button,
            Role::Switch,
            Role::Tab,
            Role::TextInput,
            Role::MultilineTextInput,
            Role::PasswordInput,
            Role::ListItem,
            Role::CheckBox,
            Role::RadioButton,
            Role::Link,
            Role::MenuItem,
            Role::ComboBox,
        ];
        ids.iter()
            .filter_map(|id| self.nodes.get(id))
            .filter(|node| CONTROLS.contains(&node.role()))
            .filter_map(|node| {
                let label = node.label()?;
                let r = node.bounds()?;
                let s = self.scale;
                let rect = [(r.x0 / s) as f32, (r.y0 / s) as f32, ((r.x1 - r.x0) / s) as f32, ((r.y1 - r.y0) / s) as f32];
                (rect[2] > 0.0 && rect[3] > 0.0).then(|| (format!("{:?} {label:?}", node.role()), rect))
            })
            .collect()
    }

    pub(super) fn focused(&self) -> String {
        match self.nodes.get(&self.focus) {
            Some(node) => match node.label() {
                Some(label) => format!("{:?} {label:?}", node.role()),
                None => format!("{:?}", node.role()),
            },
            None => "nothing".into(),
        }
    }
}

// ---- drivers -------------------------------------------------------------------

/// One overlay, driven as the host drives it.
pub(super) trait Driver {
    /// A host mouse event (`tangent_gpui_window_handle_mouse`'s
    /// arguments); whether the overlay took it.
    fn mouse(&mut self, kind: u32, x: f32, y: f32, button: u32, bits: u32, clicks: u32) -> bool;
    /// A key press and release; whether the overlay took the press.
    fn key(&mut self, keystroke: &gpui::Keystroke) -> bool;
    fn chrome_keyboard(&mut self, held: bool);
    fn command(&mut self, command: Command);
    fn host(&mut self, push: fn(&mut WindowState));
    fn a11y(&mut self) -> A11y;
    fn model(&mut self) -> SidebarModel;
}

/// The host's modifier bits (`tangent_gpui.h`).
fn modifier_bits(modifiers: &gpui::Modifiers) -> u32 {
    u32::from(modifiers.control) | u32::from(modifiers.alt) << 1 | u32::from(modifiers.shift) << 2 | u32::from(modifiers.platform) << 3
}

/// The frame's theme for the window's active space, as the GPUI root
/// resolves it at rest (no draft, swipe or slide in a script).
fn active_theme(state: &WindowState) -> crate::theme::Theme {
    BROWSER.with(|browser| super::resolved_frame_target_theme(&browser.borrow().spaces, state.active_space_id, None))
}

fn frame_of(cx: &mut VisualTestContext) -> Entity<BrowserFrame> {
    cx.update(|window, _| window.root::<BrowserFrame>()).flatten().expect("the window's root is the frame")
}

/// Mount the production frame on `seed`, as a window is created, with a
/// screen reader connected and the mount's own host events drained.
/// Motion is reduced: what the chrome does may not depend on how far an
/// animation got, and the geometry it reports is then the settled one.
fn mount(cx: &mut TestAppContext, seed: fn(&mut WindowState)) -> (&mut VisualTestContext, Rc<RefCell<WindowState>>) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (cx, state) = test_window::mount(cx, seed);
    cx.activate_a11y();
    (cx, state)
}

/// The GPUI overlay, driven through the FFI's own mapping.
pub(super) struct GpuiDriver<'a> {
    cx: &'a mut VisualTestContext,
    state: Rc<RefCell<WindowState>>,
}

impl<'a> GpuiDriver<'a> {
    pub(super) fn mount(cx: &'a mut TestAppContext, seed: fn(&mut WindowState)) -> Self {
        let (cx, state) = mount(cx, seed);
        Self { cx, state }
    }

    fn settle(&mut self) {
        self.cx.run_until_parked();
        for _ in 0..3 {
            test_window::tick(self.cx);
        }
    }
}

impl Driver for GpuiDriver<'_> {
    fn mouse(&mut self, kind: u32, x: f32, y: f32, button: u32, bits: u32, clicks: u32) -> bool {
        if kind == 4 {
            pointer_left_chrome(&self.state);
        }
        let Some(input) = crate::platform_mouse_input(kind, x as f64, y as f64, button, bits, clicks, 0.0, 0.0) else {
            return false;
        };
        let took = {
            let _guard = DispatchGuard::enter();
            self.cx.update(|window, cx| !window.dispatch_event(input, cx).propagate)
        };
        self.settle();
        took
    }

    fn key(&mut self, keystroke: &gpui::Keystroke) -> bool {
        let took = {
            let _guard = DispatchGuard::enter();
            let keystroke = keystroke.clone();
            self.cx.update(|window, cx| window.dispatch_keystroke(keystroke, cx))
        };
        {
            let _guard = DispatchGuard::enter();
            let up = gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke: keystroke.clone() });
            self.cx.update(|window, cx| window.dispatch_event(up, cx));
        }
        self.settle();
        took
    }

    fn chrome_keyboard(&mut self, held: bool) {
        let frame = frame_of(self.cx);
        frame.update_in(self.cx, |frame, window, cx| frame.set_chrome_keyboard(held, window, cx));
        self.settle();
    }

    fn command(&mut self, command: Command) {
        let frame = frame_of(self.cx);
        frame.update_in(self.cx, |frame, window, cx| frame.run_command(command, window, cx));
        self.settle();
    }

    fn host(&mut self, push: fn(&mut WindowState)) {
        push(&mut self.state.borrow_mut());
        self.settle();
    }

    fn a11y(&mut self) -> A11y {
        self.cx.run_until_parked();
        let scale = self.cx.update(|window, _| window.scale_factor()) as f64;
        A11y::new(self.cx.a11y_tree().expect("a tree once a screen reader is connected"), scale)
    }

    fn model(&mut self) -> SidebarModel {
        let frame = frame_of(self.cx);
        let drag = self.cx.update(|_, cx| frame.read(cx).drag_ui.borrow().tab_drag.clone());
        SidebarModel::capture(&self.state.borrow(), drag.as_ref())
    }
}

/// Each script gets a window of its own and leaves none behind: a window
/// left open would still take part in what the next script does.
fn close_window(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    take_events();
}

impl Drop for GpuiDriver<'_> {
    fn drop(&mut self) {
        close_window(self.cx);
    }
}

/// The product under the switch: the frame mounted and rendering unseen,
/// input to a Secant root.
pub(super) struct SecantDriver<'a> {
    cx: &'a mut VisualTestContext,
    state: Rc<RefCell<WindowState>>,
    root: Rc<RefCell<OverlayRoot>>,
    size: (f32, f32),
    /// What the root shows, from the window's state and the GPUI root's
    /// own facts.
    paint: fn(&WindowState, &RootFacts) -> OverlayPaint,
    /// The Secant clock as of the last settle: every settle must move it,
    /// as every host frame does in the product.
    clock: f64,
    /// How far settling has fast-forwarded the host clock.
    ahead: f64,
}

impl<'a> SecantDriver<'a> {
    /// `surface` builds the Secant root's tree from the window's state and
    /// its host bridge.
    pub(super) fn mount(
        cx: &'a mut TestAppContext,
        seed: fn(&mut WindowState),
        surface: impl Fn(Rc<RefCell<WindowState>>, HostBridge) -> secant::El + 'static,
    ) -> Self {
        let (cx, state) = mount(cx, seed);
        let (tree_state, bridge) = (state.clone(), HostBridge::for_window(state.clone()));
        let root = OverlayRoot::with_tree(move || surface(tree_state.clone(), bridge.clone()));
        Self::attach(cx, state, root, |_, _| OverlayPaint::default())
    }

    /// The product's root, showing the surfaces ported so far.
    pub(super) fn mount_product(cx: &'a mut TestAppContext, seed: fn(&mut WindowState)) -> Self {
        let (cx, state) = mount(cx, seed);
        let mut root = OverlayRoot::new(1.0);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        Self::attach(cx, state, root, |state, facts| OverlayPaint::capture(state, &active_theme(state), facts))
    }

    /// As the overlay does when it attaches: the GPUI root's own mount
    /// reports are dropped (it is unseen), and the drag zones are cut from
    /// this root's layout from now on.
    fn attach(
        cx: &'a mut VisualTestContext,
        state: Rc<RefCell<WindowState>>,
        root: OverlayRoot,
        paint: fn(&WindowState, &RootFacts) -> OverlayPaint,
    ) -> Self {
        let size = {
            let state = state.borrow();
            (state.width as f32, state.height as f32)
        };
        let root = Rc::new(RefCell::new(root));
        let frame = frame_of(cx);
        let cell = cx.update(|_, cx| frame.read(cx).drag_regions.clone());
        root.borrow_mut().take_over_drag_zones(cell, HostBridge::for_window(state.clone()));
        let glass = cx.update(|_, cx| frame.read(cx).overlay_glass.clone());
        root.borrow_mut().take_over_glass(glass, HostBridge::for_window(state.clone()));
        let claims = cx.update(|_, cx| frame.read(cx).surfaces_ui.clone());
        root.borrow_mut().take_over_claims(claims, HostBridge::for_window(state.clone()));
        let mut driver = Self { cx, state, root, size, paint, clock: f64::NEG_INFINITY, ahead: 0.0 };
        driver.settle();
        driver
    }

    /// The host clock the Secant root runs on, with what settling
    /// fast-forwarded.
    fn now(&self) -> f64 {
        super::host_now() + self.ahead
    }

    /// The unseen GPUI frame ticks, then the Secant root lays out at the
    /// window's size, as a host tick runs them.
    fn settle(&mut self) {
        // What the chrome asked of the GPUI root.
        let requests = self.root.borrow_mut().take_requests();
        let frame = frame_of(self.cx);
        for request in requests {
            frame.update_in(self.cx, |frame, window, cx| frame.run_root_request(request, window, cx));
        }
        self.cx.run_until_parked();
        for _ in 0..3 {
            test_window::tick(self.cx);
        }
        let (width, height) = self.size;
        let facts = self.cx.update(|_, cx| frame.read(cx).root_facts(cx));
        let (fullscreen, paint) = {
            let state = self.state.borrow();
            (state.fullscreen, (self.paint)(&state, &facts))
        };
        let _guard = DispatchGuard::enter();
        let mut root = self.root.borrow_mut();
        root.layout(paint.clone(), width, height, self.now());
        // Settled means Secant's motion has run out (an arrival, a hover
        // fade, a twirl's tail): frames a display link apart until the tree
        // reports none running. The frames are fast-forwarded on the host
        // clock rather than waited out, so the real time the GPUI root's
        // own delays read (a prompt's arm delay) is not stretched. A motion
        // that runs as long as an input holds (a held reload's wind) is let
        // go after a second.
        let started = self.now();
        while root.ui().animating() && self.now() - started < 1.0 {
            self.ahead += 1.0 / 60.0;
            root.layout(paint.clone(), width, height, self.now());
        }
        root.push_drag_zones(fullscreen);
        // Embed-first: the host owns Secant's clock. A frame that leaves it
        // where it was freezes every spring, fade and timer in the tree.
        let clock = root.ui().now();
        assert!(
            clock > self.clock,
            "the Secant clock did not advance across frames ({} then {clock}): the host must tick it with its frame time",
            self.clock
        );
        self.clock = clock;
    }
}

impl Driver for SecantDriver<'_> {
    fn mouse(&mut self, kind: u32, x: f32, y: f32, button: u32, bits: u32, clicks: u32) -> bool {
        if kind == 4 {
            pointer_left_chrome(&self.state);
        }
        let took = secant_overlay::dispatch(&self.root, |root| {
            root.handle_mouse(kind, x as f64, y as f64, button, bits, clicks, 0.0, 0.0)
        });
        self.settle();
        took
    }

    fn key(&mut self, keystroke: &gpui::Keystroke) -> bool {
        let bits = modifier_bits(&keystroke.modifiers);
        // What the host sends as `key_char`: the text the key types. A
        // parsed keystroke carries none for a bare character ("e"), which
        // GPUI's simulated IME types from the key itself.
        // Shift types the capital, as the host's key_char carries it.
        let typed = (keystroke.key.chars().count() == 1 && !keystroke.modifiers.platform && !keystroke.modifiers.control)
            .then(|| if keystroke.modifiers.shift { keystroke.key.to_uppercase() } else { keystroke.key.clone() });
        let text = keystroke.key_char.clone().or(typed);
        let text = text.as_deref();
        let took = secant_overlay::dispatch(&self.root, |root| root.handle_key(true, &keystroke.key, text, bits));
        secant_overlay::dispatch(&self.root, |root| root.handle_key(false, &keystroke.key, text, bits));
        self.settle();
        took
    }

    fn chrome_keyboard(&mut self, held: bool) {
        // The FFI hands this to both roots (`frame::set_chrome_keyboard`).
        let frame = frame_of(self.cx);
        frame.update_in(self.cx, |frame, window, cx| frame.set_chrome_keyboard(held, window, cx));
        secant_overlay::dispatch(&self.root, |root| root.set_chrome_keyboard(held));
        self.settle();
    }

    fn command(&mut self, command: Command) {
        // Commands run in the GPUI root's executor under the switch too.
        let frame = frame_of(self.cx);
        frame.update_in(self.cx, |frame, window, cx| frame.run_command(command, window, cx));
        self.settle();
    }

    fn host(&mut self, push: fn(&mut WindowState)) {
        push(&mut self.state.borrow_mut());
        self.settle();
    }

    fn a11y(&mut self) -> A11y {
        let mut root = self.root.borrow_mut();
        A11y::new(secant::a11y::Bridge::new().full(root.ui()), 1.0)
    }

    fn model(&mut self) -> SidebarModel {
        SidebarModel::capture(&self.state.borrow(), None)
    }
}

impl Drop for SecantDriver<'_> {
    fn drop(&mut self) {
        close_window(self.cx);
    }
}

// ---- running and comparing ---------------------------------------------------------

/// The window drag zones as behaviour, not geometry: whether any are up, logged
/// when that changes; whether a press lands in one (the host would move the
/// window instead); and that none covers a control.
///
/// The panel glass and the drag haptics by the same rule: the glass as shown or
/// hidden, logged when that changes,
/// and that it lies on its panel (holds one of its labelled controls), not
/// its rect; the lift and drop haptics exactly, and the alignment taps in
/// between (their count follows the layout) once per step that has any.
///
/// The prompt cards' input claims by the same rule: how many are up,
/// logged when that changes, and that every control of the page's prompts
/// lies inside one (a press outside the claims falls through to the page).
#[derive(Default)]
struct Zones {
    rects: Vec<[f32; 4]>,
    present: bool,
    claims: Vec<[f32; 4]>,
    glass: Option<[f32; 4]>,
    /// An alignment tap is logged for this step already.
    aligned: bool,
    /// The anchor an event placed a surface by, waiting for this step's
    /// layout to say where it sits ([`Zones::anchored`]).
    anchor: Option<[f32; 4]>,
}

impl Zones {
    /// Log `events`, folding the zone pushes into presence changes.
    fn digest(&mut self, events: Vec<String>, log: &mut Vec<String>) {
        for event in events {
            let parsed: serde_json::Value = serde_json::from_str(&event).unwrap_or_default();
            if parsed["type"] == "site_menu_glass" {
                let rect = ["x", "y", "w", "h"].map(|k| parsed[k].as_f64().unwrap_or(0.0) as f32);
                let glass = (parsed["visible"] == true).then_some(rect);
                if glass.is_some() != self.glass.is_some() {
                    log.push(format!("  glass {}", if glass.is_some() { "shown" } else { "hidden" }));
                }
                self.glass = glass;
                continue;
            }
            if parsed["type"] == "input_claims" {
                let claims: Vec<[f32; 4]> = parsed["zones"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|zone| ["x", "y", "w", "h"].map(|k| zone[k].as_f64().unwrap_or(0.0) as f32))
                    .collect();
                if claims.len() != self.claims.len() {
                    log.push(format!("  claims {}", claims.len()));
                }
                self.claims = claims;
                continue;
            }
            if parsed["type"] == "haptic" && parsed["pattern"] == "alignment" {
                if !self.aligned {
                    log.push("  haptic alignment (one or more)".into());
                    self.aligned = true;
                }
                continue;
            }
            if parsed["type"] != "window_drag_zones" {
                // An anchor is the look's (its x comes from text
                // widths): what it anchors to is the behaviour, logged once the
                // step's layout is in.
                let mut parsed = parsed;
                if let Some(anchor) = parsed.as_object_mut().and_then(|event| event.remove("anchor")).filter(|anchor| anchor.is_object()) {
                    self.anchor = Some(["x", "y", "w", "h"].map(|k| anchor[k].as_f64().unwrap_or(0.0) as f32));
                    log.push(format!("  event {parsed}"));
                    continue;
                }
                log.push(format!("  event {event}"));
                continue;
            }
            self.rects = parsed["zones"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|zone| ["x", "y", "w", "h"].map(|k| zone[k].as_f64().unwrap_or(0.0) as f32))
                .collect();
            let present = !self.rects.is_empty();
            if present != self.present {
                log.push(format!("  zones {}", if present { "present" } else { "cleared" }));
                self.present = present;
            }
        }
    }

    fn contains(&self, (x, y): (f32, f32)) -> bool {
        self.rects.iter().any(|[zx, zy, zw, zh]| x >= *zx && x < zx + zw && y >= *zy && y < zy + zh)
    }

    /// Where the page-info surface's anchor sits, as relations: on the site
    /// marker, the marker inside the address group, and the group centred
    /// between the navigation and the page clusters.
    fn anchored(&mut self, a11y: &A11y, log: &mut Vec<String>) {
        let Some([ax, ay, aw, ah]) = self.anchor.take() else { return };
        let rect = |role, label| a11y.named(role, label).and_then(|node| node.bounds()).map(|r| {
            let scale = a11y.scale;
            [(r.x0 / scale) as f32, (r.y0 / scale) as f32, ((r.x1 - r.x0) / scale) as f32, ((r.y1 - r.y0) / scale) as f32]
        });
        let Some([mx, my, mw, mh]) = rect(Role::Button, "Site information") else {
            log.push("  anchor: no site marker".into());
            return;
        };
        // A point of slack: an anchor is rounded to whole points.
        let on = (ax - mx).abs() <= 1.0 && (ay - my).abs() <= 1.0 && (ax + aw - mx - mw).abs() <= 1.0 && (ay + ah - my - mh).abs() <= 1.0;
        log.push(if on { "  anchor on the site marker".to_string() } else { format!("  anchor off the site marker: anchor {:?}, marker {:?}", [ax, ay, aw, ah], [mx, my, mw, mh]) });
        // The group: the address and its copy control (the marker aside).
        let group: Vec<[f32; 4]> = [rect(Role::Button, "Copy link"), rect(Role::TextInput, "Address")].into_iter().flatten().collect();
        let (left, right) = group.iter().fold((f32::MAX, f32::MIN), |(l, r), [x, _, w, _]| (l.min(*x), r.max(x + w)));
        let inside = !group.is_empty() && mx >= left - 0.5 && mx + mw <= right + 0.5;
        log.push(format!("  marker {} the address group", if inside { "inside" } else { "outside" }));
        // Between the clusters: Reload's end and the first page control's
        // start. Centred within 4 points: a group pinned to either side is
        // hundreds out.
        let lead = rect(Role::Button, "Reload").map(|[x, _, w, _]| x + w);
        let trail = a11y
            .controls()
            .into_iter()
            .filter(|(name, _)| name.starts_with("Button \"Zoom") || name == "Button \"Site settings\"" || name == "Button \"Translate\"")
            .map(|(_, [x, ..])| x)
            .reduce(f32::min);
        let (left, right) = (left.min(mx), right.max(mx + mw));
        let centred = match (lead, trail) {
            (Some(lead), Some(trail)) => ((left + right) / 2.0 - (lead + trail) / 2.0).abs() <= 4.0,
            _ => false,
        };
        log.push(format!("  address group {}", if centred { "centred between the clusters" } else { "off centre" }));
    }

    /// A new step: its alignment taps are logged afresh.
    fn step(&mut self) {
        self.aligned = false;
    }

    /// A line when the glass shown holds none of the labelled controls:
    /// it is not on its panel. Like the zones, the glass is logged by what
    /// it does, not its rect (a panel's size is the look's).
    fn glass_on_panel(&self, a11y: &A11y, log: &mut Vec<String>) {
        let Some([gx, gy, gw, gh]) = self.glass else { return };
        let holds = |[x, y, w, h]: [f32; 4]| x >= gx - 0.5 && y >= gy - 0.5 && x + w <= gx + gw + 0.5 && y + h <= gy + gh + 0.5;
        if !a11y.controls().into_iter().any(|(_, rect)| holds(rect)) {
            log.push("  glass off its panel".to_string());
        }
    }

    /// A line per control a zone covers, and per prompt control no claim holds:
    /// none, in a passing log.
    fn overlaps(&self, a11y: &A11y, log: &mut Vec<String>) {
        self.glass_on_panel(a11y, log);
        for (control, [cx, cy, cw, ch]) in a11y.controls_in(super::surfaces::PROMPTS_LABEL) {
            // A point of slack: a card is claimed inside its hairline
            // border, which a press on falls through.
            const SLACK: f32 = 1.0;
            let held = self.claims.iter().any(|[x, y, w, h]| cx >= x - SLACK && cy >= y - SLACK && cx + cw <= x + w + SLACK && cy + ch <= y + h + SLACK);
            if !held {
                log.push(format!("  outside the claims: {control}"));
            }
        }
        for (control, [cx, cy, cw, ch]) in a11y.controls() {
            // Never in a passing log, so its geometry is only a diagnosis.
            if let Some(zone) = self.rects.iter().find(|[zx, zy, zw, zh]| cx < zx + zw && *zx < cx + cw && cy < zy + zh && *zy < cy + ch) {
                log.push(format!("  zone covers {control}: zone {zone:?}, control {:?}", [cx, cy, cw, ch]));
            }
        }
    }
}

/// Run `script` into `driver`; the log, one fact per line.
pub(super) fn run(driver: &mut dyn Driver, script: &Script) -> Vec<String> {
    let mut log = vec![format!("script {}", script.name)];
    let mut a11y = driver.a11y();
    let mut model = driver.model().lines();
    let mut names = a11y.names(script.scope);
    let mut focus = a11y.focused();
    let mut zones = Zones::default();
    log.push("mount".into());
    zones.digest(take_events(), &mut log);
    zones.overlaps(&a11y, &mut log);
    log.extend(model.iter().map(|line| format!("  model {line}")));
    log.extend(names.iter().map(|line| format!("  names {line}")));
    log.push(format!("  focus {focus}"));
    // The pointer's last position: a press starts where the pointer is.
    let mut pointer = (0.0, 0.0);
    for (index, step) in script.steps.iter().enumerate() {
        log.push(format!("step {index}: {}", step.describe()));
        zones.step();
        let mut took = Vec::new();
        let locate = |at: &At, a11y: &A11y| match at {
            At::Named(role, label) => a11y.centre(*role, label),
            At::Point(_, x, y) => Some((*x, *y)),
        };
        let press = |driver: &mut dyn Driver, took: &mut Vec<String>, zones: &Zones, at: (f32, f32), button: u32, bits: u32| {
            if zones.contains(at) {
                took.push("in a drag zone".into());
            }
            took.push(format!("down {}", driver.mouse(0, at.0, at.1, button, bits, 1)));
            took.push(format!("up {}", driver.mouse(1, at.0, at.1, button, bits, 1)));
        };
        match step {
            Step::Click(at) | Step::RightClick(at) | Step::CmdClick(at) | Step::Hover(at) => {
                let Some(point) = aim(driver, at) else {
                    log.push("  missing target".into());
                    continue;
                };
                pointer = point;
                // What aiming changed (hover can raise or clear zones) is
                // in place before the press asks whether it is in a zone.
                zones.digest(take_events(), &mut log);
                match step {
                    Step::Click(_) => press(driver, &mut took, &zones, point, 0, 0),
                    Step::RightClick(_) => press(driver, &mut took, &zones, point, 1, 0),
                    Step::CmdClick(_) => press(driver, &mut took, &zones, point, 0, 8),
                    _ => {}
                }
            }
            Step::Drag(from, to) => {
                let Some(to) = locate(to, &a11y) else {
                    log.push("  missing target".into());
                    continue;
                };
                let Some(from) = aim(driver, from) else {
                    log.push("  missing target".into());
                    continue;
                };
                zones.digest(take_events(), &mut log);
                if zones.contains(from) {
                    took.push("in a drag zone".into());
                }
                took.push(format!("down {}", driver.mouse(0, from.0, from.1, 0, 0, 1)));
                const STEPS: usize = 8;
                let mut moved = Vec::new();
                for i in 1..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
                    moved.push(driver.mouse(2, x, y, 0, 0, 1).to_string());
                }
                took.push(format!("drag {}", moved.join(" ")));
                took.push(format!("up {}", driver.mouse(1, to.0, to.1, 0, 0, 1)));
                pointer = to;
            }
            Step::Exit => took.push(format!("exit {}", driver.mouse(4, pointer.0, pointer.1, u32::MAX, 0, 0))),
            Step::Key(keys) => {
                let keystroke = gpui::Keystroke::parse(keys).expect("a script's keystroke parses");
                took.push(format!("key {}", driver.key(&keystroke)));
            }
            Step::ChromeKeyboard(held) => driver.chrome_keyboard(*held),
            Step::Command(command) => driver.command(*command),
            Step::Host(_, push) => driver.host(*push),
            Step::Wait(ms) => {
                std::thread::sleep(std::time::Duration::from_millis(*ms));
                // A frame after the wait, as the host's next tick runs one.
                driver.host(|_| {});
            }
        }
        if !took.is_empty() {
            log.push(format!("  took {}", took.join(", ")));
        }
        zones.digest(take_events(), &mut log);
        a11y = driver.a11y();
        zones.anchored(&a11y, &mut log);
        zones.overlaps(&a11y, &mut log);
        let next = driver.model().lines();
        log.extend(model.iter().filter(|line| !next.contains(line)).map(|line| format!("  model - {line}")));
        log.extend(next.iter().filter(|line| !model.contains(line)).map(|line| format!("  model + {line}")));
        model = next;
        let next = a11y.names(script.scope);
        log.extend(names.iter().filter(|line| !next.contains(line)).map(|line| format!("  names - {line}")));
        log.extend(next.iter().filter(|line| !names.contains(line)).map(|line| format!("  names + {line}")));
        names = next;
        let next = a11y.focused();
        if next != focus {
            log.push(format!("  focus {next}"));
            focus = next;
        }
    }
    log
}

/// Move the pointer onto `at` the way a person aims: to where it shows,
/// then again if hovering moved it (a row's hover controls shift what they
/// make room for), until it holds still. Where it ended up. How often it
/// moved is the layout's business, so the moves are not logged.
fn aim(driver: &mut dyn Driver, at: &At) -> Option<(f32, f32)> {
    let locate = |driver: &mut dyn Driver| match at {
        At::Named(role, label) => driver.a11y().centre(*role, label),
        At::Point(_, x, y) => Some((*x, *y)),
    };
    let mut point = locate(driver)?;
    for _ in 0..3 {
        driver.mouse(2, point.0, point.1, u32::MAX, 0, 0);
        let next = locate(driver)?;
        if next == point {
            break;
        }
        point = next;
    }
    Some(point)
}

/// Where `actual` departs from `expected`, step by step: `None` when they
/// agree on every line.
pub(super) fn diff(expected: &[String], actual: &[String]) -> Option<String> {
    fn blocks(log: &[String]) -> Vec<(&str, Vec<&str>)> {
        let mut out: Vec<(&str, Vec<&str>)> = Vec::new();
        for line in log {
            if line.starts_with("  ") {
                if let Some((_, lines)) = out.last_mut() {
                    lines.push(line.as_str());
                }
            } else {
                out.push((line.as_str(), Vec::new()));
            }
        }
        out
    }
    let (expected, actual) = (blocks(expected), blocks(actual));
    let mut report = String::new();
    for index in 0..expected.len().max(actual.len()) {
        let (head, want) = expected.get(index).map_or(("<none>", &[][..]), |(head, lines)| (*head, &lines[..]));
        let (got_head, got) = actual.get(index).map_or(("<none>", &[][..]), |(head, lines)| (*head, &lines[..]));
        let mut block = String::new();
        if head != got_head {
            block.push_str(&format!("  expected `{head}`, ran `{got_head}`\n"));
        }
        for line in want.iter().filter(|line| !got.contains(line)) {
            block.push_str(&format!("  - {}\n", line.trim_start()));
        }
        for line in got.iter().filter(|line| !want.contains(line)) {
            block.push_str(&format!("  + {}\n", line.trim_start()));
        }
        if !block.is_empty() {
            report.push_str(&format!("{head}\n{block}"));
        }
    }
    (!report.is_empty()).then_some(report)
}

fn expected_path(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/frame/behaviour_gate/expected").join(format!("{name}.txt"))
}

/// The checked-in log `script` must produce.
pub(super) fn expected(name: &str) -> Option<Vec<String>> {
    read_log(&expected_path(name))
}

fn read_log(path: &std::path::Path) -> Option<Vec<String>> {
    std::fs::read_to_string(path).ok().map(|text| text.lines().map(str::to_string).collect())
}

// ---- known differences ---------------------------------------------------------------

/// A place where GPUI is wrong and the port does the intended thing
///: the one list of them. For each, GPUI's own
/// log stays checked in as it is (`expected/<script>.txt`, what GPUI does),
/// and the log the port is held to (`expected/<script>.intended.txt`) is
/// GPUI's with `fixup` run where GPUI goes wrong. The port is compared with
/// the intended log; [`known_differences_are_still_differences`] fails
/// once GPUI stops differing, so a fixed entry cannot linger.
pub(super) struct KnownDifference {
    pub script: &'static str,
    /// What GPUI does, and why it is a bug.
    pub gpui_does: &'static str,
    /// What the port does instead.
    pub intended: &'static str,
    /// Run on the GPUI driver right after `command` runs, to make GPUI
    /// do the intended thing for the intended log.
    pub after: Command,
    pub fixup: fn(&mut dyn Driver),
}

/// Select the field's whole text, as GPUI's palette asks for on opening.
fn select_all(driver: &mut dyn Driver) {
    driver.key(&gpui::Keystroke::parse("cmd-a").expect("cmd-a parses"));
}

const PALETTE_SELECT_ALL: &str = "opening the command bar on the address (Cmd-L, OpenLocation) leaves the address unselected, so typing appends \
     to it: palette.rs dispatches SelectAll before the new focus takes effect, so the action reaches the old focus (a focus-ordering bug)";
const PALETTE_SELECTS_ALL: &str = "the address opens selected, as palette.rs intends: typing replaces it";

pub(super) const KNOWN_DIFFERENCES: &[KnownDifference] = &[
    KnownDifference {
        script: "command_bar_navigate",
        gpui_does: PALETTE_SELECT_ALL,
        intended: PALETTE_SELECTS_ALL,
        after: Command::OpenLocation,
        fixup: select_all,
    },
    KnownDifference {
        script: "command_bar_switch_tab",
        gpui_does: PALETTE_SELECT_ALL,
        intended: PALETTE_SELECTS_ALL,
        after: Command::OpenLocation,
        fixup: select_all,
    },
];

/// Where GPUI was wrong and was fixed in GPUI (secant-port), so both
/// sides now do the intended thing and the logs carry no difference: the
/// record of them, `(scripts, what GPUI did, the fix)`. Not copied by the
/// port; nothing here is checked.
pub(super) const GPUI_FIXES: &[(&str, &str, &str)] = &[
    (
        "prompt_http_auth",
        "Tab in the HTTP auth card's username field did nothing: the single-line input passes its Tab binding on and nothing took it",
        "surfaces.rs: the username field's IndentInline (Tab) focuses the password field, the password field's OutdentInline \
         (Shift-Tab) the username",
    ),
    (
        "prompt_feedback",
        "the feedback card's two text areas had no accessible name",
        "surfaces.rs: each is named by its visible label (What were you trying to do? / What did you expect to happen?)",
    ),
    (
        "prompt_find",
        "Enter in the find field sent find_next and then find with the unchanged text (the input reports a change on Enter); \
         Chromium's FindTabHelper reads a repeated find (find_match, same text, no new session) as one more find-next, so \
         Enter advanced the match twice",
        "surfaces.rs: the find field sends a query only when it differs from the one Chromium holds (FindField::changes_query)",
    ),
    (
        "command_bar_navigate, command_bar_switch_tab, command_bar_command",
        "Enter in the command bar sent palette_query with the unchanged text after palette_closed: the host restarted its \
         AutocompleteController (all providers, a search-suggest fetch) after StopPaletteAutocomplete, for a bar that is gone",
        "palette.rs: a change with the text the palette already holds is not a new query",
    ),
    (
        "site_menu",
        "the site menu's panel, its rows and its text buttons (Manage, Reset) had no accessible name",
        "menus.rs: the panel is the Site controls dialog, a row (a switch or a group) is named by its title, a text button \
         by its words",
    ),
    (
        "space_create, space_create_keys, space_create_cancel",
        "the new space's draft had no accessible names: not the sheet, the icon button, the profile picker and its menu, the \
         theme row, Create Space or Cancel",
        "space_ftux.rs: the sheet is the Create a Space dialog; Choose Icon, Profile (its value the profile, expanded with the \
         menu), About Profiles, Choose a Theme, Create Space and Cancel are buttons, disabled as they are; the menu is \
         Profiles, its rows menu items (the chosen one selected) and New Profile…",
    ),
];

/// Where the two sides differ for a reason that is neither's bug, and how
/// the gate compares instead: `(scripts, the cause, what the gate logs)`.
/// No GPUI change; the scripts must exist, as for [`GPUI_FIXES`].
pub(super) const GPUI_NOTES: &[(&str, &str, &str)] = &[(
    "space_create, space_create_keys",
    "gpui-component's input does not report a disabled state to assistive technology (its InputAccessibility carries no \
     disabled), so the draft's name field reads enabled while the space is created; Secant's reports it disabled. A fix \
     belongs in gpui-component, which this repo does not carry",
    "a text field's names are logged without the disabled state",
), (
    "top_bar_page_info",
    "GPUI small-text width (no optical size). CoreText is the reference and Secant measures as CoreText. The gate's GPUI side \
     measures with gpui's test NoopTextSystem besides (every glyph 0.6 em: \"150%\" at 10 pt is 24 wide, \"beta.example\" at \
     11 pt 79.2), so the site marker's x differs by the text before it",
    "the page-info anchor is logged by where it sits (on the site marker, the marker inside the address group, the group \
     centred between the clusters), each side by its own measurements, not by its x",
)];

fn known_difference(script: &str) -> Option<&'static KnownDifference> {
    KNOWN_DIFFERENCES.iter().find(|known| known.script == script)
}

fn intended_path(name: &str) -> std::path::PathBuf {
    expected_path(name).with_extension("intended.txt")
}

/// The log the port is held to: the intended one where GPUI is known to
/// be wrong, GPUI's own everywhere else.
pub(super) fn held_to(name: &str) -> Option<Vec<String>> {
    match known_difference(name) {
        Some(_) => read_log(&intended_path(name)),
        None => expected(name),
    }
}

/// GPUI with a known difference's fixup run where GPUI goes wrong.
struct Intended<'a> {
    inner: &'a mut dyn Driver,
    known: &'static KnownDifference,
}

impl Driver for Intended<'_> {
    fn mouse(&mut self, kind: u32, x: f32, y: f32, button: u32, bits: u32, clicks: u32) -> bool {
        self.inner.mouse(kind, x, y, button, bits, clicks)
    }
    fn key(&mut self, keystroke: &gpui::Keystroke) -> bool {
        self.inner.key(keystroke)
    }
    fn chrome_keyboard(&mut self, held: bool) {
        self.inner.chrome_keyboard(held)
    }
    fn command(&mut self, command: Command) {
        self.inner.command(command);
        if command == self.known.after {
            (self.known.fixup)(self.inner);
        }
    }
    fn host(&mut self, push: fn(&mut WindowState)) {
        self.inner.host(push)
    }
    fn a11y(&mut self) -> A11y {
        self.inner.a11y()
    }
    fn model(&mut self) -> SidebarModel {
        self.inner.model()
    }
}

// ---- the sidebar's scripts -----------------------------------------------------------

const HOME: Uuid = Uuid::from_u128(0x40e);

fn key(n: u128) -> TabKey {
    TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(n))
}

fn tab(n: u128, title: &str) -> Tab {
    Tab {
        key: key(n),
        title: title.into(),
        url: format!("https://{}.example/", title.to_lowercase()),
        favicon_png: None,
        is_loading: false,
        is_audible: false,
        is_muted: false,
        split_group: 0,
        space_id: SPACE,
    }
}

fn saved(n: u128, title: &str, depth: u8) -> SavedTab {
    SavedTab {
        target: SavedTarget::new(ProfileKey::new("Default"), SPACE, Uuid::from_u128(0x1000 + n)),
        title: title.into(),
        url: format!("https://{}.example/", title.to_lowercase()),
        favicon_png: None,
        tab_key: None,
        is_favorite: false,
        favorite_index: 0,
        icon: String::new(),
        is_folder: false,
        depth,
        has_peek: false,
        peek_is_loading: false,
        peek_favicon_png: None,
    }
}

/// Two spaces; favourites Docs (unbound) and Mail (bound to a live tab);
/// Saved: Notes (bound), folder Reading holding Paper and Essay; Today:
/// Alpha, Beta (active), Gamma (audible).
pub(super) fn sidebar_seed(state: &mut WindowState) {
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        let home = Space { id: HOME, name: "Home".into(), icon: String::new(), profile_id: "Default".into(), theme: SpaceTheme::default_dark() };
        browser.spaces.push(home);
    });
    let mut gamma = tab(3, "Gamma");
    gamma.is_audible = true;
    state.tabs = vec![tab(1, "Alpha"), tab(2, "Beta"), gamma, tab(10, "Mail"), tab(11, "Notes")];
    let mut docs = saved(1, "Docs", 0);
    docs.is_favorite = true;
    let mut mail = saved(2, "Mail", 0);
    (mail.is_favorite, mail.favorite_index, mail.tab_key) = (true, 1, Some(key(10)));
    let mut notes = saved(3, "Notes", 0);
    notes.tab_key = Some(key(11));
    let mut reading = saved(4, "Reading", 0);
    reading.is_folder = true;
    state.saved_tabs = vec![docs, mail, notes, reading, saved(5, "Paper", 1), saved(6, "Essay", 1)];
    state.active_tab_id = Some(key(2));
}

fn tabbed(role: Role, label: &'static str) -> At {
    At::Named(role, label)
}

pub(super) fn sidebar_scripts() -> Vec<Script> {
    use Role::{Button, Tab as T};
    use Step::*;
    let s = |name, steps| Script { name, seed: sidebar_seed, scope: "Sidebar", steps };
    vec![
        s("today_select_close", vec![
            Click(tabbed(T, "Gamma")),
            Host("Gamma is displayed", |state| state.active_tab_id = Some(key(3))),
            Click(tabbed(Button, "Close Alpha")),
        ]),
        s("today_mute_context", vec![Click(tabbed(Button, "Mute Gamma")), RightClick(tabbed(T, "Beta")), Key("escape")]),
        s("new_tab", vec![Click(tabbed(Button, "New Tab")), Key("escape")]),
        s("favorites", vec![Click(tabbed(T, "Docs")), CmdClick(tabbed(T, "Mail")), Click(tabbed(T, "Mail"))]),
        s("saved_rows", vec![
            Click(tabbed(T, "Notes")),
            RightClick(tabbed(T, "Notes")),
            Hover(tabbed(T, "Notes")),
            Click(tabbed(Button, "Unload Notes")),
        ]),
        s("folder", vec![
            Click(tabbed(Button, "Reading")),
            Click(tabbed(Button, "Reading")),
            RightClick(tabbed(Button, "Reading")),
        ]),
        s("today_drag_reorder", vec![Drag(tabbed(T, "Alpha"), tabbed(T, "Gamma"))]),
        s("today_drag_to_saved", vec![Drag(tabbed(T, "Gamma"), tabbed(T, "Notes"))]),
        s("spaces", vec![
            Click(tabbed(T, "Home")),
            RightClick(tabbed(T, "Work")),
            Click(tabbed(Button, "New Space")),
        ]),
        s("keyboard_walk", {
            let mut steps = vec![ChromeKeyboard(true)];
            steps.extend(std::iter::repeat_n(Key("tab"), 12));
            steps.extend([Key("enter"), Key("shift-tab"), Key("space"), Key("escape")]);
            steps
        }),
        s("commands", vec![
            Command(crate::commands::Command::NextTab),
            Command(crate::commands::Command::PreviousTab),
            Command(crate::commands::Command::SelectTab(crate::commands::Ordinal::Nth(1))),
            Command(crate::commands::Command::ToggleSidebar),
        ]),
        s("regions", vec![
            Click(At::Point("page centre", 800.0, 450.0)),
            Click(At::Point("sidebar below the rows", 120.0, 820.0)),
            Click(At::Point("top bar gap", 700.0, 20.0)),
            Exit,
        ]),
        s("peek_exit", vec![
            Host("sidebar auto-hidden and peeked", |state| {
                state.sidebar_autohide = true;
                state.sidebar_peek = true;
            }),
            Hover(At::Point("over the peeked sidebar", 100.0, 300.0)),
            Exit,
        ]),
    ]
}

/// The sidebar's seed, on a page that can go back and has a URL.
pub(super) fn page_seed(state: &mut WindowState) {
    sidebar_seed(state);
    state.url_text = "https://beta.example/docs/page".into();
    state.can_go_back = true;
    state.can_go_forward = false;
}

pub(super) fn top_bar_scripts() -> Vec<Script> {
    use Role::{Button, TextInput};
    use Step::*;
    let s = |name, steps| Script { name, seed: page_seed, scope: "Navigation", steps };
    let p = |name, steps| Script { name, seed: parts_seed, scope: "Navigation", steps };
    vec![
        s("top_bar_navigation", vec![
            Click(At::Named(Button, "Back")),
            Click(At::Named(Button, "Reload")),
            Host("the page loads", |state| state.displayed_is_loading = true),
            Host("history goes both ways", |state| state.can_go_forward = true),
            Click(At::Named(Button, "Forward")),
        ]),
        s("top_bar_address", vec![Click(At::Named(TextInput, "Address")), Key("escape"), Click(At::Named(Button, "Copy link"))]),
        s("top_bar_site_settings", vec![Click(At::Named(Button, "Site settings")), Key("escape")]),
        s("top_bar_sidebar_toggle", vec![Click(At::Named(Button, "Hide sidebar")), Exit]),
        s("top_bar_regions", vec![
            Click(At::Point("strip gap left of the address", 560.0, 26.0)),
            Click(At::Point("gutter above the strip", 800.0, 3.0)),
        ]),
        Script {
            name: "site_menu",
            seed: page_seed,
            scope: "Site controls",
            steps: vec![
                Click(At::Named(Button, "Site settings")),
                Host("Chromium pushes the page's controls", |state| {
                    state.site_controls = Some(crate::state::SiteControls {
                        generation: 1,
                        site: "beta.example".into(),
                        security_level: crate::state::SecurityLevel::Secure,
                        cookies: crate::state::SiteCookies::Blocked,
                        cookies_enforced: false,
                        cookie_sites_allowed: Some(2),
                        permissions: vec![crate::state::SitePermission {
                            kind: crate::surfaces::PermissionKind::Camera,
                            title: "Camera".into(),
                            state: "Allowed".into(),
                            on: true,
                            settable: true,
                            in_use: true,
                        }],
                    })
                }),
                Click(At::Named(Role::Switch, "Camera")),
                Click(At::Named(Button, "Zoom In")),
                Click(At::Named(Button, "Find in Page")),
                Click(At::Named(Button, "Site settings")),
                Click(At::Point("the page beside the menu", 600.0, 500.0)),
                Click(At::Named(Button, "Site settings")),
                Click(At::Named(Button, "Site Settings")),
            ],
        },
        p("top_bar_page_info", vec![Click(At::Named(Button, "Site information"))]),
        p("top_bar_zoom", vec![Click(At::Named(Button, "Zoom 150%, reset")), Host("the zoom resets", |state| state.zoom_percent = 100)]),
        p("top_bar_pinned", vec![RightClick(At::Named(Button, "Translate")), Click(At::Named(Button, "Translate"))]),
        p("top_bar_surfaces", vec![
            Host("the space empties", |state| state.empty_state = true),
            // Landing's field: Cmd+T focuses it fresh, typing fills it, and
            // Enter opens the tab and lets the keyboard go.
            Command(crate::commands::Command::NewTab),
            Key("g"),
            Key("o"),
            Key("enter"),
            Host("a page opens", |state| state.empty_state = false),
            Command(crate::commands::Command::NewSpace),
            Key("escape"),
        ]),
        p("top_bar_peek_recede", vec![
            Host("a Peek recedes the window", |state| state.peek_recede = 1.0),
            Click(At::Named(Button, "Back")),
            Host("the Peek leaves", |state| state.peek_recede = 0.0),
        ]),
        p("top_bar_notice", vec![
            Host("a profile deletion is refused", |_| {
                BROWSER.with(|browser| {
                    let mut browser = browser.borrow_mut();
                    let generation = browser.profile_deletion_refused.as_ref().map_or(1, |refused| refused.generation + 1);
                    browser.profile_deletion_refused = Some(crate::state::ProfileDeletionRefused {
                        profile_key: "gone".into(),
                        reason: crate::state::ProfileDeletionRefusal::NoProfileForSpaces,
                        generation,
                    });
                })
            }),
            Click(At::Named(Button, "Reload")),
        ]),
    ]
}

/// The page's seed with the parts a page can add to the bar: a secure
/// page's marker, a zoom, and a pinned extension action with a badge.
pub(super) fn parts_seed(state: &mut WindowState) {
    page_seed(state);
    state.security_level = crate::state::SecurityLevel::Secure;
    state.zoom_percent = 150;
    state.extension_actions = vec![crate::state::ExtensionAction {
        id: "translate-extension".into(),
        title: "Translate".into(),
        icon_png: None,
        badge: "3".into(),
        pinned: true,
    }];
}

// ---- the owned prompt cards ------------------------------------------------------

/// The page's seed with one prompt card on the leading pane.
fn prompt_seed(state: &mut WindowState, facts: crate::surfaces::SurfaceFacts) {
    page_seed(state);
    state.surfaces = vec![crate::surfaces::Surface { id: crate::surfaces::SurfaceId(7), pane: crate::surfaces::Pane::Leading, facts }];
}

fn button(key: u64, label: &str, prominent: bool) -> crate::surfaces::SurfaceButton {
    crate::surfaces::SurfaceButton { key, label: label.into(), prominent }
}

fn permission(quiet: bool) -> crate::surfaces::SurfaceFacts {
    use crate::surfaces::*;
    SurfaceFacts::Permission(PermissionPrompt {
        origin: "meet.example".into(),
        embedding_origin: None,
        requests: vec![
            PermissionRequest { kind: PermissionKind::Camera, chromium_name: String::new() },
            PermissionRequest { kind: PermissionKind::Microphone, chromium_name: String::new() },
        ],
        allow_once_available: true,
        quiet,
    })
}

fn chip(open: bool) -> crate::surfaces::SurfaceFacts {
    use crate::surfaces::*;
    SurfaceFacts::ContentChip(ContentChip {
        tooltip: "Pop-ups blocked".into(),
        bubble: open.then(|| ChipBubble {
            title: "Pop-ups blocked:".into(),
            message: None,
            entries: vec![ChipEntry { key: 3, title: "https://ads.example/offer".into() }],
            choice: Some(ChipChoice {
                allow_label: "Always allow pop-ups from beta.example".into(),
                block_label: "Continue blocking pop-ups".into(),
                allow_selected: false,
                modifiable: true,
            }),
            manage: Some("Manage".into()),
            done: Some("Done".into()),
        }),
    })
}

fn find(focus_serial: u64, result: Option<crate::surfaces::FindResult>) -> crate::surfaces::SurfaceFacts {
    crate::surfaces::SurfaceFacts::Find(crate::surfaces::Find { text: String::new(), text_serial: 1, focus_serial, result, final_update: true })
}

/// A card ignores presses for its first half second (the clickjacking
/// guard): each script presses once too soon, then waits it out.
const ARMED: u64 = 600;

pub(super) fn prompt_scripts() -> Vec<Script> {
    use Role::{Button, Link, ListItem, MultilineTextInput, RadioButton, TextInput};
    use Step::*;
    let s = |name, seed, steps| Script { name, seed, scope: super::surfaces::PROMPTS_LABEL, steps };
    vec![
        s("prompt_permission", |state| prompt_seed(state, permission(false)), vec![
            Click(At::Named(Button, "Allow")),
            Wait(ARMED),
            Click(At::Named(Button, "Allow this time")),
            Host("the host answers", |state| state.surfaces.clear()),
        ]),
        s("prompt_quiet_permission", |state| prompt_seed(state, permission(true)), vec![
            Click(At::Named(Button, "meet.example asked to use your camera")),
            Click(At::Named(Button, "Don't allow")),
            Wait(ARMED),
            Click(At::Named(Button, "Don't allow")),
            Click(At::Named(Button, "Dismiss")),
        ]),
        s("prompt_extension_install", |state| {
            prompt_seed(state, crate::surfaces::SurfaceFacts::ExtensionInstall(crate::surfaces::ExtensionInstall {
                name: "Tab Saver".into(),
                title: "Add \"Tab Saver\"?".into(),
                permissions: vec![crate::surfaces::ExtensionPermission {
                    message: "Read and change your data on all websites".into(),
                    details: vec!["beta.example".into()],
                }],
                accept_label: Some("Add extension".into()),
                abort_label: "Cancel".into(),
                icon_png: None,
            }))
        }, vec![Wait(ARMED), Click(At::Named(Button, "Add extension"))]),
        s("prompt_device_chooser", |state| {
            use crate::surfaces::*;
            prompt_seed(state, SurfaceFacts::DeviceChooser(DeviceChooser {
                title: "beta.example wants to connect".into(),
                options: vec![
                    ChooserOption { key: 11, label: "Keyboard K1".into(), connected: false, paired: true, signal: Some(3) },
                    ChooserOption { key: 12, label: "Mouse M2".into(), connected: true, paired: true, signal: None },
                ],
                empty_text: "No compatible devices found".into(),
                ok_label: "Connect".into(),
                cancel_label: "Cancel".into(),
                multiple: false,
                choosable: true,
                ok_without_choice: false,
                rescan: true,
                searching: false,
                adapter: ChooserAdapter::Ready,
            }))
        }, vec![
            Wait(ARMED),
            Click(At::Named(Button, "Connect")),
            Click(At::Named(ListItem, "Keyboard K1")),
            Click(At::Named(ListItem, "Mouse M2")),
            Click(At::Named(Button, "Search again")),
            Click(At::Named(Button, "Connect")),
        ]),
        s("prompt_http_auth", |state| {
            prompt_seed(state, crate::surfaces::SurfaceFacts::HttpAuth(crate::surfaces::HttpAuth {
                origin: "https://intranet.example".into(),
                proxy: false,
                not_private: true,
                saved: Some(crate::surfaces::SavedCredential { key: 5, username: "ada".into() }),
            }))
        }, vec![
            Wait(ARMED),
            Click(At::Named(TextInput, "Username")),
            Key("b"),
            Key("o"),
            Key("tab"),
            Key("p"),
            Key("enter"),
            Click(At::Named(Button, "Sign in as ada")),
        ]),
        s("prompt_download_warning", |state| {
            prompt_seed(state, crate::surfaces::SurfaceFacts::DownloadWarning(crate::surfaces::DownloadWarning {
                file_name: "setup.dmg".into(),
                summary: "This file may be dangerous".into(),
                detail: Some("Chrome blocked it to protect you".into()),
                actions: vec![button(1, "Delete", true), button(2, "Keep", false)],
            }))
        }, vec![Wait(ARMED), Click(At::Named(Button, "Keep"))]),
        s("prompt_infobar", |state| {
            prompt_seed(state, crate::surfaces::SurfaceFacts::InfoBar(crate::surfaces::InfoBar {
                title: None,
                message: "beta.example wants to be your default mail app".into(),
                link: Some("Learn more".into()),
                ok_label: Some("Allow".into()),
                cancel_label: Some("Block".into()),
                closeable: true,
            }))
        }, vec![Wait(ARMED), Click(At::Named(Link, "Learn more")), Click(At::Named(Button, "Block")), Click(At::Named(Button, "Dismiss"))]),
        s("prompt_find", |state| prompt_seed(state, find(1, None)), vec![
            Key("a"),
            Key("b"),
            Host("Chromium finds three", |state| {
                state.surfaces[0].facts = find(1, Some(crate::surfaces::FindResult { matches: 3, active: 1 }));
            }),
            Key("enter"),
            Click(At::Named(Button, "Next match")),
            Click(At::Named(Button, "Previous match")),
            Key("escape"),
            Click(At::Named(Button, "Close find")),
        ]),
        s("prompt_password_save", |state| {
            prompt_seed(state, crate::surfaces::SurfaceFacts::PasswordSave(crate::surfaces::PasswordSave {
                title: "Save password?".into(),
                origin: "beta.example".into(),
                username: Some("ada@beta.example".into()),
                federation: None,
                actions: vec![button(1, "Save", true), button(2, "Never", false)],
            }))
        }, vec![Wait(ARMED), Click(At::Named(Button, "Never")), Click(At::Named(Button, "Dismiss"))]),
        s("prompt_sad_tab", |state| {
            prompt_seed(state, crate::surfaces::SurfaceFacts::SadTab(crate::surfaces::SadTab {
                title: "Aw, Snap!".into(),
                message: "Something went wrong while displaying this webpage.".into(),
                advice: vec!["Close other tabs to free up memory".into()],
                error_code: "Error code: SIGKILL".into(),
                // Not the bar's "Reload": a press is aimed by name.
                button_label: "Reload this page".into(),
                link: "Learn more".into(),
            }))
        }, vec![Wait(ARMED), Click(At::Named(Button, "Learn more")), Click(At::Named(Button, "Reload this page"))]),
        s("prompt_content_chip", |state| prompt_seed(state, chip(false)), vec![
            Wait(ARMED),
            Click(At::Named(Button, "Pop-ups blocked")),
            Host("Chromium opens the bubble", |state| state.surfaces[0].facts = chip(true)),
            Click(At::Named(Link, "https://ads.example/offer")),
            Click(At::Named(RadioButton, "Always allow pop-ups from beta.example")),
            Click(At::Named(Button, "Done")),
            Click(At::Named(Button, "Pop-ups blocked")),
        ]),
        s("prompt_feedback", |state| {
            page_seed(state);
            let alert = BROWSER.with(|browser| {
                let mut browser = browser.borrow_mut();
                browser.extension_refusals = Default::default();
                let alert = browser.extension_refusals.report(crate::extension_refusals::ExtensionRefusal {
                    kind: crate::extension_refusals::RefusalKind::NewWindow,
                    extension_id: "abcdefghijklmnopabcdefghijklmnop".into(),
                    extension_name: "Tab Saver".into(),
                    extension_version: "2.4.1".into(),
                    api: "windows.create".into(),
                    arguments: "[{}]".into(),
                    tangent_version: "0.9.0".into(),
                    user_data_dir: std::path::PathBuf::from("/nonexistent"),
                });
                let alert = alert.expect("a first refusal raises an alert");
                browser.extension_refusals.open_form(alert);
                alert
            });
            state.hold_extension_alert(alert);
        }, vec![
            Click(At::Named(Button, "Cancel")),
            Wait(ARMED),
            Click(At::Named(MultilineTextInput, "What were you trying to do?")),
            Key("o"),
            Key("k"),
            Click(At::Named(MultilineTextInput, "What did you expect to happen?")),
            Key("n"),
            Click(At::Named(Button, "Cancel")),
        ]),
    ]
}

pub(super) fn command_bar_scripts() -> Vec<Script> {
    use Step::*;
    let s = |name, steps| Script { name, seed: page_seed, scope: "Command bar", steps };
    let typed = |text: &'static str| -> Vec<Step> {
        // One key per character, as the host forwards them.
        text.char_indices().map(|(i, _)| Key(&text[i..i + 1])).collect()
    };
    vec![
        s("command_bar_navigate", [vec![Command(crate::commands::Command::OpenLocation)], typed("example.org"), vec![Key("enter")]].concat()),
        s("command_bar_switch_tab", [vec![Command(crate::commands::Command::OpenLocation)], typed("gam"), vec![Key("down"), Key("enter")]].concat()),
        s("command_bar_click_row", [vec![Command(crate::commands::Command::NewTab)], typed("gam"), vec![Click(At::Named(Role::ListItem, "Gamma"))]].concat()),
        s("command_bar_command", [vec![Command(crate::commands::Command::NewTab)], typed("toggle"), vec![Key("down"), Key("up"), Key("enter")]].concat()),
        s("command_bar_dismiss", vec![
            Command(crate::commands::Command::OpenLocation),
            Key("escape"),
            Command(crate::commands::Command::NewTab),
            Click(At::Point("the scrim below the panel", 700.0, 800.0)),
        ]),
    ]
}

/// The page's seed with a profile catalog (Personal, the default, and
/// Work): what a new space's draft needs to open.
pub(super) fn profiles_seed(state: &mut WindowState) {
    page_seed(state);
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        browser.profiles = vec![
            crate::state::ProfileOption { key: "Default".into(), name: "Personal".into() },
            crate::state::ProfileOption { key: "work".into(), name: "Work".into() },
        ];
        browser.default_profile_key = "Default".into();
    });
}

pub(super) fn space_draft_scripts() -> Vec<Script> {
    use Role::{Button, MenuItem};
    use Step::*;
    let s = |name, steps| Script { name, seed: profiles_seed, scope: super::space_ftux::DRAFT_TITLE, steps };
    let typed = |text: &'static str| -> Vec<Step> { text.char_indices().map(|(i, _)| Key(&text[i..i + 1])).collect() };
    vec![
        s("space_create", [
            vec![Command(crate::commands::Command::NewSpace)],
            typed("Trip"),
            vec![Click(At::Named(Button, "Profile")), Click(At::Named(MenuItem, "Work")), Click(At::Named(Button, "Create Space"))],
        ]
        .concat()),
        s("space_create_keys", [vec![Command(crate::commands::Command::NewSpace), Key("enter")], typed("Home"), vec![Key("enter")]].concat()),
        s("space_create_cancel", vec![
            Command(crate::commands::Command::NewSpace),
            Click(At::Named(Button, "Profile")),
            Click(At::Named(Button, "Profile")),
            Click(At::Named(Button, "Cancel")),
            Command(crate::commands::Command::NewSpace),
            Key("escape"),
        ]),
    ]
}

// ---- tests -------------------------------------------------------------------------

/// GPUI's sidebar matches its checked-in logs: the expected behaviour the
/// Secant sidebar is held to.
#[gpui::test]
fn gpui_sidebar_matches_the_expected_logs(cx: &mut TestAppContext) {
    let bless = std::env::var_os("TANGENT_BEHAVIOUR_BLESS").is_some();
    let mut failures = String::new();
    for script in sidebar_scripts().into_iter().chain(top_bar_scripts()).chain(command_bar_scripts()).chain(prompt_scripts()).chain(space_draft_scripts()) {
        let log = {
            let mut driver = GpuiDriver::mount(cx, script.seed);
            run(&mut driver, &script)
        };
        let intended = known_difference(script.name).map(|known| {
            let mut driver = GpuiDriver::mount(cx, script.seed);
            run(&mut Intended { inner: &mut driver, known }, &script)
        });
        if bless {
            let path = expected_path(script.name);
            std::fs::create_dir_all(path.parent().expect("a directory")).expect("the expected directory");
            std::fs::write(&path, log.join("\n") + "\n").expect("the expected log writes");
            if let Some(intended) = &intended {
                std::fs::write(intended_path(script.name), intended.join("\n") + "\n").expect("the intended log writes");
            }
            continue;
        }
        if let Some(intended) = &intended {
            match read_log(&intended_path(script.name)) {
                None => failures.push_str(&format!("{}: no intended log (TANGENT_BEHAVIOUR_BLESS=1)\n", script.name)),
                Some(want) => {
                    if let Some(report) = diff(&want, intended) {
                        failures.push_str(&format!("{} (intended):\n{report}", script.name));
                    }
                }
            }
        }
        match expected(script.name) {
            None => failures.push_str(&format!("{}: no expected log (TANGENT_BEHAVIOUR_BLESS=1)\n", script.name)),
            Some(want) => {
                if let Some(report) = diff(&want, &log) {
                    failures.push_str(&format!("{}:\n{report}", script.name));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures}");
}

/// The gate passes what is the same: GPUI against GPUI, each script on a
/// fresh window.
#[gpui::test]
fn the_gate_passes_gpui_against_gpui(cx: &mut TestAppContext) {
    for script in sidebar_scripts().into_iter().chain(top_bar_scripts()).chain(command_bar_scripts()).chain(prompt_scripts()).chain(space_draft_scripts()) {
        let first = run(&mut GpuiDriver::mount(cx, script.seed), &script);
        let second = run(&mut GpuiDriver::mount(cx, script.seed), &script);
        assert_eq!(diff(&first, &second), None, "{}", script.name);
        // Host events, or what the digest folds them into.
        let hosted = |line: &&String| ["  event ", "  zones ", "  claims ", "  glass "].iter().any(|kind| line.starts_with(kind));
        assert!(first.iter().any(|line| hosted(&line)), "{}: the log records host events", script.name);
    }
}

/// A Secant Today list that selects the row BELOW the one pressed: plausible
/// to look at, wrong in what it tells the host.
fn wrong_today(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> secant::El {
    use secant::prelude::*;
    let model = SidebarModel::capture(&state.borrow(), None);
    let ids: Vec<_> = model.today.iter().map(|entry| entry.id.clone()).collect();
    let mut list = column().role(secant::Role::TabList).label("Tabs");
    for (index, entry) in model.today.iter().enumerate() {
        let next = ids[(index + 1) % ids.len()].clone();
        let bridge = bridge.clone();
        list = list.child(
            el().size(200.0, 30.0)
                .role(secant::Role::Tab)
                .label(entry.title.clone())
                .selected(entry.active)
                .fill(Paint::white(0.1))
                .on_press(move |_| {
                    if let super::sidebar_model::EntryId::Live(target) = &next {
                        bridge.emit(crate::host_event::HostEvent::TabSelected { target: target.clone() });
                    }
                }),
        );
    }
    column().label("Sidebar").child(list)
}

/// The gate fails what differs: a Secant surface that selects the wrong
/// tab is caught on the host event it sends.
#[gpui::test]
fn the_gate_fails_a_wrong_secant_surface(cx: &mut TestAppContext) {
    let script = Script { name: "select", seed: sidebar_seed, scope: "Sidebar", steps: vec![Step::Click(At::Named(Role::Tab, "Gamma"))] };
    let gpui = run(&mut GpuiDriver::mount(cx, script.seed), &script);
    let secant = run(&mut SecantDriver::mount(cx, script.seed, wrong_today), &script);
    let again = run(&mut SecantDriver::mount(cx, script.seed, wrong_today), &script);
    assert_eq!(diff(&secant, &again), None, "the Secant driver is deterministic");
    let report = diff(&gpui, &secant).expect("a wrong surface fails the gate");
    let gamma = key(3).uuid().to_string();
    let alpha = key(1).uuid().to_string();
    assert!(report.lines().any(|line| line.starts_with("  - event") && line.contains("tab_selected") && line.contains(&gamma)), "{report}");
    assert!(report.lines().any(|line| line.starts_with("  + event") && line.contains("tab_selected") && line.contains(&alpha)), "{report}");
}

/// Run `names` of the sidebar's scripts against their expected logs; every
/// difference, by script.
fn secant_sidebar_differences(cx: &mut TestAppContext, names: &[&str]) -> String {
    secant_differences(cx, sidebar_scripts(), names)
}

/// Run `names` of `scripts` on the product's root against their expected logs;
/// every difference, by script.
fn secant_differences(cx: &mut TestAppContext, scripts: Vec<Script>, names: &[&str]) -> String {
    let mut failures = String::new();
    for script in scripts.into_iter().filter(|script| names.contains(&script.name)) {
        let log = run(&mut SecantDriver::mount_product(cx, script.seed), &script);
        let want = held_to(script.name).expect("an expected log");
        if let Some(report) = diff(&want, &log) {
            failures.push_str(&format!("{}:\n{report}", script.name));
        }
    }
    failures
}

/// The sidebar does what its logs say.
#[gpui::test]
fn the_secant_sidebar_matches_gpui(cx: &mut TestAppContext) {
    let names = [
        "today_select_close",
        "favorites",
        "new_tab",
        "today_drag_reorder",
        "today_drag_to_saved",
        "regions",
        "commands",
        "peek_exit",
        "saved_rows",
        "folder",
        "keyboard_walk",
        "today_mute_context",
        "spaces",
    ];
    let failures = secant_sidebar_differences(cx, &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The top bar does what its logs say.
#[gpui::test]
fn the_secant_top_bar_matches_gpui(cx: &mut TestAppContext) {
    let names = [
        "top_bar_navigation",
        "top_bar_regions",
        "top_bar_sidebar_toggle",
        "top_bar_zoom",
        "top_bar_peek_recede",
        "top_bar_notice",
        "top_bar_address",
        "top_bar_pinned",
        "top_bar_site_settings",
        "site_menu",
        "top_bar_page_info",
        "top_bar_surfaces",
    ];
    let failures = secant_differences(cx, top_bar_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The prompt cards do what their logs say.
#[gpui::test]
fn the_secant_prompt_cards_match_gpui(cx: &mut TestAppContext) {
    let names = [
        "prompt_permission",
        "prompt_quiet_permission",
        "prompt_extension_install",
        "prompt_device_chooser",
        "prompt_download_warning",
        "prompt_password_save",
        "prompt_sad_tab",
        "prompt_find",
        "prompt_infobar",
        "prompt_content_chip",
        "prompt_http_auth",
        "prompt_feedback",
    ];
    let failures = secant_differences(cx, prompt_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The command bar does what its logs say.
#[gpui::test]
fn the_secant_command_bar_matches_gpui(cx: &mut TestAppContext) {
    let names = ["command_bar_navigate", "command_bar_switch_tab", "command_bar_click_row", "command_bar_command", "command_bar_dismiss"];
    let failures = secant_differences(cx, command_bar_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The space draft does what its logs say.
#[gpui::test]
fn the_secant_space_draft_matches_gpui(cx: &mut TestAppContext) {
    let names = ["space_create", "space_create_keys", "space_create_cancel"];
    let failures = secant_differences(cx, space_draft_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

thread_local! {
    /// The preset [`png_seed`] gives the Home space.
    static PNG_PRESET: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The page seed, its active space (Work) wearing [`PNG_PRESET`].
fn png_seed(state: &mut WindowState) {
    page_seed(state);
    let theme = crate::theme::PRESETS[PNG_PRESET.get()].space_theme();
    BROWSER.with(|browser| {
        if let Some(work) = browser.borrow_mut().spaces.iter_mut().find(|space| space.id == SPACE) {
            work.theme = theme;
        }
    });
}

/// The Secant overlay, headless, per theme preset, to PNG (2x): at rest,
/// with the command bar open on "gam", and with the site menu open. Over
/// the frame's resolved color (the underlay and page are not drawn here).
/// `TANGENT_SECANT_PNG_DIR` names the directory; `TANGENT_SECANT_PNG_THEMES`
/// a comma list of presets (default: all).
#[gpui::test]
#[ignore = "writes PNGs; run on demand"]
fn secant_overlay_pngs(cx: &mut TestAppContext) {
    use super::secant_sidebar::RootRequest;
    let dir = std::path::PathBuf::from(std::env::var("TANGENT_SECANT_PNG_DIR").expect("TANGENT_SECANT_PNG_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let wanted = std::env::var("TANGENT_SECANT_PNG_THEMES").ok();
    let mut headless = secant::gpu::Headless::new().expect("a GPU");
    for (index, preset) in crate::theme::PRESETS.iter().enumerate() {
        if wanted.as_deref().is_some_and(|list| !list.split(',').any(|name| name.trim().eq_ignore_ascii_case(preset.name))) {
            continue;
        }
        PNG_PRESET.set(index);
        let mut driver = SecantDriver::mount_product(cx, png_seed);
        let theme = active_theme(&driver.state.borrow());
        let (r, g, b) = crate::theme::hsl_to_rgb(theme.frame_base.h, theme.frame_base.s, theme.frame_base.l);
        let under = [r as f64, g as f64, b as f64, 1.0];
        let slug = preset.name.to_lowercase().replace(' ', "-");
        let shots: [(&str, Vec<RootRequest>); 3] = [
            ("rest", vec![]),
            ("command_bar", vec![RootRequest::OpenPalette, RootRequest::PaletteInput("gam".into())]),
            ("site_menu", vec![RootRequest::ClosePalette, RootRequest::ToggleSiteMenu]),
        ];
        for (shot, requests) in shots {
            let frame = frame_of(driver.cx);
            for request in requests {
                frame.update_in(driver.cx, |frame, window, cx| frame.run_root_request(request, window, cx));
            }
            driver.settle();
            let (width, height) = driver.size;
            let image = {
                let mut root = driver.root.borrow_mut();
                // Let the opens' motion run out on the host clock (1.5 s, as
                // the GPUI harness settles a still), a frame per refresh.
                for _ in 0..90 {
                    std::thread::sleep(std::time::Duration::from_secs_f64(1.0 / 60.0));
                    root.ui().frame_at(width, height, super::host_now());
                }
                headless.render_over(root.ui().scene(), width, height, 2.0, under).unwrap()
            };
            let path = dir.join(format!("secant_{shot}_{slug}.png"));
            image.write_png(&path).unwrap();
            println!("{}", path.display());
        }
        // Landing: the menu closes and the space empties.
        let frame = frame_of(driver.cx);
        frame.update_in(driver.cx, |frame, window, cx| frame.run_root_request(RootRequest::ToggleSiteMenu, window, cx));
        driver.state.borrow_mut().empty_state = true;
        driver.settle();
        let (width, height) = driver.size;
        let image = {
            let mut root = driver.root.borrow_mut();
            for _ in 0..30 {
                std::thread::sleep(std::time::Duration::from_secs_f64(1.0 / 60.0));
                root.ui().frame_at(width, height, super::host_now());
            }
            headless.render_over(root.ui().scene(), width, height, 2.0, under).unwrap()
        };
        let path = dir.join(format!("secant_landing_{slug}.png"));
        image.write_png(&path).unwrap();
        println!("{}", path.display());
    }
}


/// Each GPUI fix names scripts the gate runs, whose expected logs hold it.
#[test]
fn gpui_fixes_name_scripts_the_gate_runs() {
    let scripts: Vec<&str> = [sidebar_scripts(), top_bar_scripts(), prompt_scripts(), command_bar_scripts(), space_draft_scripts()]
        .iter()
        .flatten()
        .map(|script| script.name)
        .collect();
    for (names, _, _) in GPUI_FIXES.iter().chain(GPUI_NOTES) {
        for name in names.split(", ") {
            assert!(scripts.contains(&name), "GPUI_FIXES or GPUI_NOTES names {name}, which no script is");
        }
    }
}

/// Each known difference is still one: GPUI's own log and the intended
/// log differ. When GPUI is fixed this fails; drop the entry then.
#[test]
fn known_differences_are_still_differences() {
    for known in KNOWN_DIFFERENCES {
        let gpui = expected(known.script).expect("GPUI's log");
        let intended = held_to(known.script).expect("the intended log");
        assert!(gpui != intended, "{}: GPUI now does the intended thing ({}); remove its known difference", known.script, known.intended);
    }
}
