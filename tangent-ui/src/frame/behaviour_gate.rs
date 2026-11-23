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
    /// A point inside the named node, as fractions of its bounds: where on
    /// a field or slider a press lands, whatever the two layouts' origins.
    Within(Role, &'static str, f32, f32),
    /// The centre of the node called `label`, inside the surface labelled
    /// by the first name: a control two surfaces both have.
    In(&'static str, Role, &'static str),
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
    /// A host fact that lands on the root frame (not the window's state),
    /// described for the log.
    Frame(&'static str, FramePush),
    /// Press on the first, move to the second, and never release: the
    /// release was missed.
    DragHeld(At, At),
    /// A host fact or command that needs the root frame and its window,
    /// described for the log.
    Root(&'static str, RootPush),
    /// The pointer rests this long, on the clock tooltips run on.
    Dwell(u64),
    /// Log the tooltip showing now (or that none is).
    Tooltip,
    /// Time passes for the root's animation clocks: real time, which they
    /// read, and the executor's, which fires their timers.
    Clock(u64),
    /// Log what the clipboard holds.
    Clipboard,
    /// Log the frame facts the root publishes: the resolved theme, the
    /// drag-zone gate, the Peek presentation report.
    Facts,
    /// A trackpad or wheel event on the sidebar: the host's scroll kind
    /// (3 moved, 5 began, 6 ended, 7 momentum) and its deltas.
    Scroll(u32, f32, f32),
    /// Log how far this control has moved from where it stood at mount.
    Moved(Role, &'static str),
}

/// A host push that goes through the root frame.
pub(super) type FramePush = fn(&mut BrowserFrame, &mut Context<BrowserFrame>);

/// A host push that needs the root frame's window too.
pub(super) type RootPush = fn(&mut BrowserFrame, &mut Window, &mut Context<BrowserFrame>);

impl Step {
    fn describe(&self) -> String {
        let at = |at: &At| match at {
            At::Named(role, label) => format!("{role:?} {label:?}"),
            At::Point(name, x, y) => format!("{name} ({x}, {y})"),
            At::Within(role, label, x, y) => format!("{role:?} {label:?} at ({x}, {y})"),
            At::In(scope, role, label) => format!("{role:?} {label:?} in {scope:?}"),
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
            Step::Frame(what, _) => format!("host: {what}"),
            Step::DragHeld(a, b) => format!("drag {} to {} and hold", at(a), at(b)),
            Step::Root(what, _) => format!("host: {what}"),
            Step::Dwell(ms) => format!("pointer rests {ms} ms"),
            Step::Tooltip => "read the tooltip".into(),
            Step::Clock(ms) => format!("clocks run {ms} ms"),
            Step::Clipboard => "read the clipboard".into(),
            Step::Facts => "read the frame facts".into(),
            Step::Scroll(kind, dx, dy) => format!("scroll kind {kind} by ({dx}, {dy})"),
            Step::Moved(role, label) => format!("read how far {role:?} {label:?} moved"),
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

    /// The centre of the node called `label` inside the surface `scope`.
    fn centre_in(&self, scope: &str, role: Role, label: &str) -> Option<(f32, f32)> {
        let scope = self.surface(scope)?;
        let node = self.walk(scope).into_iter().filter_map(|id| self.nodes.get(&id)).find(|node| node.role() == role && node.label() == Some(label))?;
        let rect = node.bounds()?;
        Some((((rect.x0 + rect.x1) / 2.0 / self.scale) as f32, ((rect.y0 + rect.y1) / 2.0 / self.scale) as f32))
    }

    /// The point `(fx, fy)` of the named node's bounds, in logical window
    /// points.
    fn within(&self, role: Role, label: &str, fx: f32, fy: f32) -> Option<(f32, f32)> {
        let rect = self.named(role, label)?.bounds()?;
        let at = |from: f64, to: f64, t: f32| ((from + (to - from) * f64::from(t)) / self.scale) as f32;
        Some((at(rect.x0, rect.x1, fx), at(rect.y0, rect.y1, fy)))
    }

    /// The words of the tooltip showing, if one is: its own label, or the
    /// first label under it.
    fn tooltip(&self) -> Option<String> {
        let tip = self.order.iter().copied().find(|id| self.nodes[id].role() == Role::Tooltip)?;
        self.walk(tip).into_iter().find_map(|id| {
            let node = self.nodes.get(&id)?;
            node.label().or_else(|| node.value()).map(str::to_string)
        })
    }

    /// Every labelled node of the surface labelled `scope` (none while it is
    /// not shown), in the order assistive technology walks it.
    ///
    /// Tooltips are left out: GPUI's show on the test executor's clock,
    /// which the gate never advances, so its side never has one, while
    /// Secant's run on the host clock. They cannot be compared until both
    /// sides share one clock (the tooltip port's job).
    pub(super) fn names(&self, scope: &str) -> Vec<String> {
        let Some(scope) = self.surface(scope) else {
            return Vec::new();
        };
        self.walk_named(scope)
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

    /// [`Self::walk`], stopping at the icon picker's results: GPUI builds
    /// every cell and Secant's virtual grid only those in view, so the grid
    /// is read by pressing its cells, never listed.
    fn walk_named(&self, from: NodeId) -> Vec<NodeId> {
        let mut out = vec![from];
        if let Some(node) = self.nodes.get(&from)
            && node.label() != Some(super::spaces::ICON_PICKER_RESULTS)
        {
            for child in node.children() {
                out.extend(self.walk_named(*child));
            }
        }
        out
    }

    /// The surface labelled `label`. A control can share a surface's name (a
    /// section's header; the rail tab that opens it): the surface is the one
    /// holding the most, the first of equals.
    fn surface(&self, label: &str) -> Option<NodeId> {
        self.order.iter().rev().copied().filter(|id| self.nodes[id].label() == Some(label)).max_by_key(|id| self.walk(*id).len())
    }

    /// The controls a drag zone may not cover: what a press acts on,
    /// labelled, with their bounds in logical window points.
    fn controls(&self) -> Vec<(String, [f32; 4])> {
        self.controls_of(&self.order)
    }

    /// The controls inside the surface labelled `scope`.
    fn controls_in(&self, scope: &str) -> Vec<(String, [f32; 4])> {
        match self.surface(scope) {
            Some(scope) => self.controls_of(&self.walk(scope)),
            None => Vec::new(),
        }
    }

    /// The labelled dialogs, with their bounds in logical window points.
    fn dialogs(&self) -> Vec<(String, [f32; 4])> {
        let s = self.scale;
        self.order
            .iter()
            .filter_map(|id| self.nodes.get(id))
            .filter(|node| node.role() == Role::Dialog)
            .filter_map(|node| {
                let (label, r) = (node.label()?, node.bounds()?);
                Some((format!("{:?} {label:?}", node.role()), [(r.x0 / s) as f32, (r.y0 / s) as f32, ((r.x1 - r.x0) / s) as f32, ((r.y1 - r.y0) / s) as f32]))
            })
            .collect()
    }

    fn controls_of(&self, ids: &[NodeId]) -> Vec<(String, [f32; 4])> {
        const CONTROLS: [Role; 13] = [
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
            Role::Splitter,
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
    /// A host fact that lands on the root frame.
    fn frame(&mut self, push: FramePush);
    /// A host push that needs the root frame's window.
    fn root(&mut self, push: RootPush);
    /// The pointer rests for `ms` on the clock tooltips run on.
    fn dwell(&mut self, ms: u64);
    /// Time passes for the root's animation clocks.
    fn clock(&mut self, ms: u64);
    /// A scroll event at a point; whether the chrome took it.
    fn scroll(&mut self, kind: u32, x: f32, y: f32, dx: f32, dy: f32) -> bool;
    fn clipboard(&mut self) -> Option<String>;
    /// The frame facts the root publishes, one per line.
    fn facts(&mut self) -> Vec<String>;
    /// The window's width, logical points.
    fn width(&mut self) -> f32;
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

    fn frame(&mut self, push: FramePush) {
        let frame = frame_of(self.cx);
        {
            let _guard = DispatchGuard::enter();
            frame.update(self.cx, |frame, cx| push(frame, cx));
        }
        self.settle();
    }

    fn root(&mut self, push: RootPush) {
        let frame = frame_of(self.cx);
        {
            let _guard = DispatchGuard::enter();
            frame.update_in(self.cx, |frame, window, cx| push(frame, window, cx));
        }
        self.settle();
    }

    fn dwell(&mut self, ms: u64) {
        self.cx.executor().advance_clock(std::time::Duration::from_millis(ms));
        self.settle();
    }

    fn clock(&mut self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        self.cx.executor().advance_clock(std::time::Duration::from_millis(ms));
        self.settle();
    }

    fn scroll(&mut self, kind: u32, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        let Some(input) = crate::platform_mouse_input(kind, x as f64, y as f64, 0, 0, 0, dx as f64, dy as f64) else {
            return false;
        };
        // The FFI's momentum side-channel, written before the dispatch.
        self.state.borrow_mut().scroll_is_momentum = kind == 7;
        let took = {
            let _guard = DispatchGuard::enter();
            self.cx.update(|window, cx| !window.dispatch_event(input, cx).propagate)
        };
        self.settle();
        took
    }

    fn clipboard(&mut self) -> Option<String> {
        self.cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
    }

    fn facts(&mut self) -> Vec<String> {
        let frame = frame_of(self.cx);
        self.cx.update(|_, cx| frame.read(cx).frame_fact_lines())
    }

    fn width(&mut self) -> f32 {
        self.state.borrow().width as f32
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
    paint: fn(&WindowState, &crate::theme::Theme, &RootFacts) -> OverlayPaint,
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
        Self::attach(cx, state, root, |_, _, _| OverlayPaint::default())
    }

    /// The product's root, showing the surfaces ported so far.
    pub(super) fn mount_product(cx: &'a mut TestAppContext, seed: fn(&mut WindowState)) -> Self {
        let (cx, state) = mount(cx, seed);
        let mut root = OverlayRoot::new(1.0);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        Self::attach(cx, state, root, OverlayPaint::capture)
    }

    /// As the overlay does when it attaches: the GPUI root's own mount
    /// reports are dropped (it is unseen), and the drag zones are cut from
    /// this root's layout from now on.
    fn attach(
        cx: &'a mut VisualTestContext,
        state: Rc<RefCell<WindowState>>,
        root: OverlayRoot,
        paint: fn(&WindowState, &crate::theme::Theme, &RootFacts) -> OverlayPaint,
    ) -> Self {
        let size = {
            let state = state.borrow();
            (state.width as f32, state.height as f32)
        };
        let root = Rc::new(RefCell::new(root));
        let frame = frame_of(cx);
        // From here no GPUI render runs: the mounted tree is gone, so a fact
        // Secant still took from one goes missing and its script fails.
        frame.update_in(cx, |frame, _, cx| {
            frame.render_nothing = true;
            cx.notify();
        });
        cx.run_until_parked();
        let cell = cx.update(|_, cx| frame.read(cx).drag_regions.clone());
        root.borrow_mut().take_over_drag_zones(cell, HostBridge::for_window(state.clone()));
        let glass = cx.update(|_, cx| frame.read(cx).overlay_glass.clone());
        root.borrow_mut().take_over_glass(glass, HostBridge::for_window(state.clone()));
        let claims = cx.update(|_, cx| frame.read(cx).surfaces_ui.clone());
        root.borrow_mut().take_over_claims(claims, HostBridge::for_window(state.clone()));
        let placed = cx.update(|_, cx| frame.read(cx).extension_popup_placed.clone());
        root.borrow_mut().take_over_popup(placed, HostBridge::for_window(state.clone()));
        let mut driver = Self { cx, state, root, size, paint, clock: f64::NEG_INFINITY, ahead: 0.0 };
        driver.settle();
        driver
    }

    /// The host clock the Secant root runs on, with what settling
    /// fast-forwarded.
    fn now(&self) -> f64 {
        super::host_now() + self.ahead
    }

    /// Host ticks until the chrome has nothing left to ask: a layout can
    /// ask the root for something (a field that took focus reports it), and
    /// the next tick runs it.
    fn settle(&mut self) {
        for _ in 0..4 {
            self.host_tick();
            if !self.root.borrow().has_requests() {
                return;
            }
        }
        panic!("the Secant chrome kept asking the root across host ticks");
    }

    /// The root's frame facts advance, then the Secant root lays out at the
    /// window's size, as a host tick runs them.
    fn host_tick(&mut self) {
        // What the chrome asked of the GPUI root.
        let requests = self.root.borrow_mut().take_requests();
        let frame = frame_of(self.cx);
        // One dispatch, as `run_overlay_requests` runs them.
        frame.update_in(self.cx, |frame, window, cx| {
            for request in requests {
                frame.run_root_request(request, window, cx);
            }
        });
        self.cx.run_until_parked();
        // No GPUI draw: what follows is the host tick with the overlay live,
        // so every log below proves Secant needs no unseen GPUI frame.
        for _ in 0..3 {
            frame.update_in(self.cx, |frame, window, cx| frame.advance_unseen(window, cx));
            self.cx.run_until_parked();
        }
        let (width, height) = self.size;
        // The theme the root resolved this frame, as the host tick reads it.
        let (facts, theme) = self.cx.update(|_, cx| {
            let frame = frame.read(cx);
            (frame.root_facts(cx), frame.theme_shared.borrow().clone())
        });
        let (fullscreen, paint) = {
            let state = self.state.borrow();
            (state.fullscreen, (self.paint)(&state, &theme, &facts))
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

    fn frame(&mut self, push: FramePush) {
        let frame = frame_of(self.cx);
        {
            let _guard = DispatchGuard::enter();
            frame.update(self.cx, |frame, cx| push(frame, cx));
        }
        self.settle();
    }

    fn root(&mut self, push: RootPush) {
        let frame = frame_of(self.cx);
        {
            let _guard = DispatchGuard::enter();
            frame.update_in(self.cx, |frame, window, cx| push(frame, window, cx));
        }
        self.settle();
    }

    fn dwell(&mut self, ms: u64) {
        self.ahead += ms as f64 / 1000.0;
        self.settle();
    }

    fn clock(&mut self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        self.cx.executor().advance_clock(std::time::Duration::from_millis(ms));
        self.settle();
    }

    fn scroll(&mut self, kind: u32, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        let took = secant_overlay::dispatch(&self.root, |root| root.handle_mouse(kind, x as f64, y as f64, 0, 0, 0, dx as f64, dy as f64));
        self.settle();
        took
    }

    fn clipboard(&mut self) -> Option<String> {
        self.cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
    }

    fn facts(&mut self) -> Vec<String> {
        let frame = frame_of(self.cx);
        self.cx.update(|_, cx| frame.read(cx).frame_fact_lines())
    }

    fn width(&mut self) -> f32 {
        self.state.borrow().width as f32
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
    /// Where the extension popup's page was last placed, waiting for this
    /// step's layout ([`Zones::popup_placed`]).
    placed: Option<([f32; 4], f32)>,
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
            if parsed["type"] == "extension_popup_placed" {
                let rect = ["x", "y", "w", "h"].map(|k| parsed[k].as_f64().unwrap_or(0.0) as f32);
                self.placed = Some((rect, parsed["radius"].as_f64().unwrap_or(0.0) as f32));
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

    /// Where the popup's page was placed: its size, top and radius exactly,
    /// and its panel's right edge as what it hangs from. A button's x is the
    /// look's (text widths), so the edge is logged as on that button, or as
    /// its inset from the window's edge (the site menu's slot).
    fn popup_placed(&mut self, a11y: &A11y, width: f32, log: &mut Vec<String>) {
        let Some(([x, y, w, h], radius)) = self.placed.take() else { return };
        let inset = super::extension_popup::PAGE_INSET;
        let right = x + w + inset;
        let button = a11y.named(Role::Button, "Translate").and_then(|node| node.bounds()).map(|r| (r.x1 / a11y.scale) as f32);
        let hangs = match button {
            Some(edge) if (edge - right).abs() <= 1.0 => "on the Translate button".to_string(),
            _ => format!("{} from the window's edge", width - right),
        };
        log.push(format!("  popup page {w}x{h} at y {y}, radius {radius}, panel's right edge {hangs}"));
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
        // A panel with no control of its own (the extension popup's glass,
        // around a page the host shows) is known by its dialog, whose
        // hairline border the glass lies just inside.
        let holds_dialog = |[x, y, w, h]: [f32; 4]| x >= gx - 1.5 && y >= gy - 1.5 && x + w <= gx + gw + 1.5 && y + h <= gy + gh + 1.5;
        if !a11y.controls().into_iter().any(|(_, rect)| holds(rect)) && !a11y.dialogs().into_iter().any(|(_, rect)| holds_dialog(rect)) {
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
    let at_mount = driver.a11y();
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
            At::Within(role, label, x, y) => a11y.within(*role, label, *x, *y),
            At::In(scope, role, label) => a11y.centre_in(scope, *role, label),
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
            Step::Drag(from, to) | Step::DragHeld(from, to) => {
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
                if matches!(step, Step::Drag(..)) {
                    took.push(format!("up {}", driver.mouse(1, to.0, to.1, 0, 0, 1)));
                }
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
            Step::Frame(_, push) => driver.frame(*push),
            Step::Root(_, push) => driver.root(*push),
            Step::Dwell(ms) => driver.dwell(*ms),
            Step::Tooltip => match driver.a11y().tooltip() {
                Some(words) => log.push(format!("  tooltip {words:?}")),
                None => log.push("  tooltip none".into()),
            },
            Step::Clock(ms) => driver.clock(*ms),
            Step::Clipboard => log.push(format!("  clipboard {:?}", driver.clipboard())),
            Step::Facts => {
                let facts = driver.facts();
                log.extend(facts.into_iter().map(|line| format!("  fact {line}")));
            }
            Step::Scroll(kind, dx, dy) => took.push(format!("scroll {}", driver.scroll(*kind, pointer.0, pointer.1, *dx, *dy))),
            Step::Moved(role, label) => match (at_mount.centre(*role, label), driver.a11y().centre(*role, label)) {
                // To two points: a fractional offset is snapped to the pixel,
                // and a wrong travel is far more.
                (Some(from), Some(to)) => {
                    let near = |v: f32| (v / 2.0).round() * 2.0 + 0.0;
                    log.push(format!("  moved {}, {}", near(to.0 - from.0), near(to.1 - from.1)));
                }
                _ => log.push("  moved: not shown".into()),
            },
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
        let width = driver.width();
        zones.popup_placed(&a11y, width, &mut log);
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
        At::Within(role, label, x, y) => driver.a11y().within(*role, label, *x, *y),
        At::In(scope, role, label) => driver.a11y().centre_in(scope, *role, label),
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
    (
        "rename_tab, rename_saved, rename_folder, rename_space",
        "the inline rename field had no accessible name",
        "sidebar.rs: the rename input is named Rename",
    ),
    (
        "profile_sheet_create, profile_sheet_error, profile_sheet_cancel, profile_sheet_rebind",
        "the Create a Profile sheet had no accessible names: not the dialog, its field, Cancel or Create Profile",
        "space_ftux.rs: the sheet is the Create a Profile dialog, its field named by its placeholder; Cancel and Create Profile \
         (Creating… while it runs) are buttons, disabled as they are",
    ),
    (
        "site_menu_tooltips",
        "a tooltip was a bare label with no accessible role, so it could not be told from the page's text",
        "components.rs: the tooltip is a Tooltip named by its words",
    ),
    (
        "icon_picker_choose, icon_picker_tabs, icon_picker_clear, icon_picker_dismiss",
        "the space icon picker had no accessible names: not the panel, its tabs, Remove Icon, the emoji groups or any result",
        "spaces.rs: the panel is the Choose an Icon dialog, its results a named list of buttons (the chosen one selected); the \
         tabs and groups are buttons, selected as they are",
    ),
    (
        "theme_picker_presets, theme_picker_appearance, theme_picker_seeds, theme_picker_field, theme_picker_depth, theme_picker_knob, theme_picker_glass",
        "the theme picker had no accessible names: not the panel, the theme's name, the appearances, the disc or its pucks, the seed controls, the wave, the presets, the knob or the slider",
        "theme_picker.rs: the panel is the Theme dialog, its name a status, its pressable controls buttons (chosen ones selected) and its three drag surfaces named groups",
    ),
    (
        "theme_picker_dismiss",
        "a right press inside the theme picker also reached whatever lay under the panel, so it could open the menu of a hidden row",
        "theme_picker.rs: the open panel stops the right button",
    ),
    (
        "icon_picker_dismiss",
        "a right press inside the icon picker also reached whatever lay under the panel, so it could open the menu of a hidden row",
        "spaces.rs: the panel closes on the right button and stops it there",
    ),
    (
        "rebind_notice",
        "the profile rebind notice had no accessible name or role, though a press on it dismisses it",
        "space_ftux.rs: the pill is a button named by its message",
    ),
    (
        "media_chip, media_chip_paused",
        "the sidebar's media chip had no accessible names: not its artwork, which goes to the playing tab, nor its controls",
        "spaces.rs: Go to <title>, Previous track, Play or Pause and Next track are buttons",
    ),
    (
        "split_pair",
        "a split pair's unsplit control had no accessible role or name",
        "sidebar/rows.rs: the control is a button named Unsplit <top tab>",
    ),
    (
        "library_remove",
        "Cmd-Backspace while a download row was armed was swallowed by the search InputState's DeleteToBeginningOfLine binding \
         instead of removing the armed download",
        "library.rs: capture DeleteToBeginningOfLine on the search field wrapper when an item is armed (selection > 0) and \
         route it to downloads_key",
    ),
    (
        "library_sections",
        "clicking a section tab on the Library rail stole focus onto the tab via chrome_control's default mouse-down focus \
         after set_library_section focused the search field, so typing immediately after clicking Media was lost; and clicking \
         Clear search called set_value without notifying downloads_search_changed, leaving the query and clear button stuck",
        "library.rs: prevent_default on the rail tab's mouse-down so search keeps focus while keyboard Tab navigation stays; \
         call downloads_search_changed(\"\") when Clear search runs",
    ),
    (
        "history_search, history_navigate, history_delete, history_dismiss",
        "the History panel, its visit rows and its delete buttons had no accessible roles or names",
        "history.rs: the panel is the History dialog, each visit row is a named button (selected when armed), and each delete \
         button is named Delete <title>",
    ),
    (
        "extension_popup_dismiss, extension_popup_right_click, extension_popup_resize_and_close, extension_popup_from_site_menu",
        "the extension popup's panel had no accessible role or name",
        "extension_popup.rs: the panel is the Extension popup dialog",
    ),
    (
        "devtools_divider_drag, devtools_divider_below, devtools_divider_menu, devtools_divider_two_panes, \
         devtools_divider_missed_release, devtools_divider_panel_closes",
        "the docked DevTools dividers had no accessible role or name",
        "devtools_divider.rs: each divider is a named splitter (Resize DevTools, or the second pane's), in a DevTools dividers \
         group named only while it holds one",
    ),
    (
        "reading_list_open, reading_list_mark, reading_list_remove, reading_list_collapse",
        "the Reading List section, its header, rows, mark-read and remove controls and its more row had no accessible role or name",
        "sections.rs: the section is the Reading list group, its header a button with its expanded state, a row a button named \
         by its title, the controls Mark <title> as read/unread and Remove <title> from Reading list, the overflow N more",
    ),
    (
        "spaces_overview_keys, spaces_overview_header_key, spaces_overview_new_space, spaces_overview_header, spaces_overview_saved, \
         spaces_overview_folder, spaces_overview_tab, spaces_overview_drag, spaces_overview_escape",
        "the Spaces overview, its columns, headers, rows and New Space had no accessible role or name",
        "library_overview.rs: the stage is the Spaces group, a column a group named by its space, its header and rows buttons by \
         name and title, and New Space a button",
    ),
    (
        "spaces_overview_keys, spaces_overview_header_key, spaces_overview_new_space, spaces_overview_escape",
        "Library · Spaces took no keys at all: opening the section blurred the window, and with no focus GPUI's key dispatch stops at \
         its tree's root, short of the frame's key listener, so the arrows, Enter and Escape did nothing",
        "library.rs: Spaces hands the keyboard to the root (SidebarEvent::FocusRoot), whose key router gives it to the overview",
    ),
    (
        "spaces_overview_escape",
        "under Reduce Motion the stage still moved on its spring's next frame loop tick, so the first frame showed its start state",
        "library_overview.rs: under Reduce Motion the reveal goes to its target at once, as AnimClock's contract has it",
    ),
    (
        "peek_close_control, peek_promote_control",
        "the Peek's two margin controls had no accessibility role, name or press: assistive technology could not close or \
         promote a Peek",
        "frame.rs: peek_margin_control is a named Button with an AT press, and takes no Tab stop, so the keyboard walk is unchanged",
    ),
    (
        "swipe_holds_the_region",
        "a long sidebar list jumped vertically as a swipe began: the scroll region took the swipe's first horizontal delta as \
         vertical travel (gpui maps a cross-axis delta onto the only scrolling axis unless told not to)",
        "sidebar.rs: the region scrolls with restrict_scroll_to_axis",
    ),
    (
        "peek_copy_link",
        "Copy link in the Peek's bar copied the window's page URL, not the Peek's",
        "top_bar.rs: copy_url copies the address of the bar it is pressed on",
    ),
    (
        "spaces_overview_tab",
        "a right or middle press on the Spaces stage fell through to the Library panel under it and moved focus to the sidebar",
        "library_overview.rs: the stage takes the press of every button",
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
    fn frame(&mut self, push: FramePush) {
        self.inner.frame(push)
    }
    fn root(&mut self, push: RootPush) {
        self.inner.root(push)
    }
    fn dwell(&mut self, ms: u64) {
        self.inner.dwell(ms)
    }
    fn clock(&mut self, ms: u64) {
        self.inner.clock(ms);
    }

    fn scroll(&mut self, kind: u32, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        self.inner.scroll(kind, x, y, dx, dy)
    }

    fn clipboard(&mut self) -> Option<String> {
        self.inner.clipboard()
    }

    fn facts(&mut self) -> Vec<String> {
        self.inner.facts()
    }

    fn width(&mut self) -> f32 {
        self.inner.width()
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
        capture_flags: 0,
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

/// The page's seed with four downloads from a minute ago (the day header
/// reads "Today" whenever the gate runs): two images, a PDF, an archive.
pub(super) fn downloads_seed(state: &mut WindowState) {
    page_seed(state);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let row = |id: u32, filename: &str, kind: &str, host: &str| crate::state::DownloadRow {
        filename: filename.into(),
        kind: kind.into(),
        host: host.into(),
        time_unix_sec: now - 60 - i64::from(id),
        id,
        icon_png: None,
        received_bytes: 0,
        total_bytes: None,
        state: crate::state::DownloadState::Complete,
        actions: crate::state::DownloadActions::default(),
    };
    state.downloads_list = vec![
        row(1, "receipt.pdf", "PDF document", "www.shop.example"),
        row(2, "photo.png", "PNG image", "beta.example"),
        row(3, "release.zip", "ZIP archive", "github.example"),
        row(4, "render.jpg", "JPEG image", "beta.example"),
    ];
}

/// Downloads in every state a control exists for, and a list the host holds
/// more of than this window has rows for.
fn download_controls_seed(state: &mut WindowState) {
    use crate::state::{DownloadActions, DownloadRow, DownloadState};
    downloads_seed(state);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let row = |id: u32, filename: &str, state: DownloadState, actions: DownloadActions| DownloadRow {
        filename: filename.into(),
        kind: "Disk image".into(),
        host: "beta.example".into(),
        time_unix_sec: now - 30 - i64::from(id),
        id,
        icon_png: None,
        received_bytes: 50,
        total_bytes: Some(100),
        state,
        actions,
    };
    let running = row(5, "movie.mp4", DownloadState::InProgress, DownloadActions { pause: true, cancel: true, ..Default::default() });
    let paused = row(6, "backup.iso", DownloadState::Paused, DownloadActions { resume: true, cancel: true, ..Default::default() });
    let failed = row(7, "broken.dmg", DownloadState::Interrupted, DownloadActions { retry: true, ..Default::default() });
    state.active_downloads = vec![running.clone(), paused.clone()];
    state.downloads_list.extend([running, paused, failed]);
    state.downloads_total = state.downloads_list.len() + 3;
}

pub(super) fn library_scripts() -> Vec<Script> {
    use Role::{Button, Tab};
    use Step::*;
    let s = |name, steps| Script { name, seed: downloads_seed, scope: super::library::LIBRARY_LABEL, steps };
    let controls = |name, steps| Script { name, seed: download_controls_seed, scope: super::library::LIBRARY_LABEL, steps };
    let typed = |text: &'static str| -> Vec<Step> { text.char_indices().map(|(i, _)| Key(&text[i..i + 1])).collect() };
    vec![
        s("library_search", [
            vec![Click(At::Named(Button, super::library::LIBRARY_BUTTON_LABEL))],
            typed("re"),
            vec![Key("down"), Key("down"), Key("up"), Key("enter")],
        ]
        .concat()),
        s("library_filter", vec![
            Command(crate::commands::Command::Downloads),
            Click(At::Named(Button, "Images")),
            Click(At::Named(Button, "photo.png")),
        ]),
        s("library_remove", vec![
            Command(crate::commands::Command::Downloads),
            Hover(At::Named(Button, "release.zip")),
            Click(At::Named(Button, "Remove release.zip")),
            Key("down"),
            Key("cmd-backspace"),
            Key("escape"),
        ]),
        s("library_sections", [
            vec![Command(crate::commands::Command::Downloads), Click(At::Named(Tab, "Media")), Key("right"), Key("down")],
            typed("ph"),
            vec![Click(At::Named(Button, super::library::LIBRARY_CLEAR_LABEL)), Key("cmd-2"), Key("cmd-1"), Click(At::Named(Button, super::library::LIBRARY_BACK_LABEL))],
        ]
        .concat()),
        controls("library_download_controls", vec![
            Command(crate::commands::Command::Downloads),
            Click(At::Named(Button, "Pause movie.mp4")),
            Click(At::Named(Button, "Cancel movie.mp4")),
            Click(At::Named(Button, "Resume backup.iso")),
            Click(At::Named(Button, "Cancel backup.iso")),
            Click(At::Named(Button, "Retry broken.dmg")),
            Hover(At::Named(Button, "broken.dmg")),
            Click(At::Named(Button, "Remove broken.dmg")),
        ]),
        controls("library_show_more", vec![
            Command(crate::commands::Command::Downloads),
            Click(At::Named(Button, "Show more · 3 not shown")),
            Click(At::Named(Tab, "Media")),
            Click(At::Named(Button, "Show more · 3 not shown")),
        ]),
    ]
}

fn history_seed(state: &mut WindowState) {
    page_seed(state);
    let midnight = 1_780_000_000;
    state.history_midnight_unix_sec = midnight;
    let entry = |url: &str, title: &str, host: &str, visit_time_unix_sec| crate::state::HistoryEntry {
        url: url.into(),
        title: title.into(),
        host: host.into(),
        visit_time_unix_sec,
    };
    state.history = vec![
        entry("https://rust-lang.example/book", "The Rust Book", "rust-lang.example", midnight + 3600),
        entry("https://docs.tangent.example/secant", "Secant Guide", "docs.tangent.example", midnight + 600),
        entry("https://news.example/story", "Daily Digest", "news.example", midnight - 7200),
    ];
}

pub(super) fn history_scripts() -> Vec<Script> {
    use Role::Button;
    use Step::*;
    let s = |name, steps| Script { name, seed: history_seed, scope: super::history::HISTORY_LABEL, steps };
    let typed = |text: &'static str| -> Vec<Step> { text.char_indices().map(|(i, _)| Key(&text[i..i + 1])).collect() };
    vec![
        s("history_search", [
            vec![Command(crate::commands::Command::History)],
            typed("sec"),
            vec![Key("enter")],
        ]
        .concat()),
        s("history_navigate", vec![
            Command(crate::commands::Command::History),
            Key("down"),
            Key("down"),
            Key("up"),
            Key("enter"),
        ]),
        s("history_delete", vec![
            Command(crate::commands::Command::History),
            Hover(At::Named(Button, "Secant Guide")),
            Click(At::Named(Button, "Delete Secant Guide")),
            Click(At::Named(Button, "Daily Digest")),
        ]),
        s("history_dismiss", vec![
            Command(crate::commands::Command::History),
            Key("escape"),
            Command(crate::commands::Command::History),
            Click(At::Point("the scrim below the panel", 700.0, 800.0)),
        ]),
    ]
}

fn popup_shows(frame: &mut BrowserFrame, cx: &mut Context<BrowserFrame>) {
    frame.set_extension_popup(Some((gpui::size(px(240.0), px(120.0))).into()), cx);
}

pub(super) fn extension_popup_scripts() -> Vec<Script> {
    use Role::{Button, Dialog};
    use Step::*;
    let label = super::extension_popup::EXTENSION_POPUP_LABEL;
    let s = |name, steps| Script { name, seed: parts_seed, scope: super::extension_popup::EXTENSION_POPUP_LABEL, steps };
    vec![
        s("extension_popup_dismiss", vec![
            Click(At::Named(Button, "Translate")),
            Frame("the popup's page shows", popup_shows),
            Click(At::Named(Dialog, label)),
            Click(At::Point("the page beside the popup", 500.0, 500.0)),
        ]),
        s("extension_popup_right_click", vec![
            Click(At::Named(Button, "Translate")),
            Frame("the popup's page shows", popup_shows),
            RightClick(At::Point("the page beside the popup", 500.0, 500.0)),
        ]),
        s("extension_popup_resize_and_close", vec![
            Click(At::Named(Button, "Translate")),
            Frame("the popup's page shows", popup_shows),
            Frame("the page grows", |frame, cx| frame.set_extension_popup(Some((gpui::size(px(320.0), px(200.0))).into()), cx)),
            Frame("the page closes itself", |frame, cx| frame.set_extension_popup(None, cx)),
        ]),
        s("extension_popup_from_site_menu", vec![
            Click(At::Named(Button, "Site settings")),
            Frame("the menu's action runs", |frame, cx| frame.run_extension_action("translate-extension".into(), None, cx)),
            Frame("the popup's page shows", popup_shows),
            Click(At::Point("the page beside the popup", 500.0, 500.0)),
        ]),
    ]
}

fn docked(state: &mut WindowState) {
    page_seed(state);
    state.page_panes.devtools = [true, false];
}

fn docked_below(state: &mut WindowState) {
    docked(state);
    state.devtools_dock.side = crate::devtools_dock::DockSide::Bottom;
}

fn docked_in_both_panes(state: &mut WindowState) {
    page_seed(state);
    state.page_panes = crate::devtools_dock::PaneFacts { split_ratio: Some(0.5), devtools: [true, true] };
}

pub(super) fn devtools_divider_scripts() -> Vec<Script> {
    use Role::Splitter;
    use Step::*;
    let label = super::devtools_divider::DIVIDERS_LABEL;
    let first = At::Named(Splitter, "Resize DevTools");
    let second = At::Named(Splitter, "Resize second pane's DevTools");
    let s = |name, seed, steps| Script { name, seed, scope: label, steps };
    vec![
        s("devtools_divider_drag", docked as fn(&mut WindowState), vec![Drag(first, At::Point("toward the page", 620.0, 450.0))]),
        s("devtools_divider_below", docked_below, vec![Drag(first, At::Point("up the page", 800.0, 380.0))]),
        s("devtools_divider_menu", docked, vec![RightClick(first)]),
        s("devtools_divider_two_panes", docked_in_both_panes, vec![Drag(second, At::Point("toward its page", 1000.0, 450.0)), RightClick(second)]),
        s("devtools_divider_missed_release", docked, vec![
            DragHeld(first, At::Point("toward the page", 620.0, 450.0)),
            Hover(At::Point("the button is up", 600.0, 450.0)),
        ]),
        s("devtools_divider_panel_closes", docked, vec![
            DragHeld(first, At::Point("toward the page", 620.0, 450.0)),
            Frame("the panel closes", |frame, _| {
                frame.state.borrow_mut().page_panes.devtools = [false, false];
                WindowState::deliver_viewport_geometry(&frame.state);
            }),
        ]),
    ]
}

/// The page's seed with eight reading-list entries, the second one read.
fn reading_seed(state: &mut WindowState) {
    page_seed(state);
    state.reading_list = (1..=8)
        .map(|n| crate::state::ReadingListEntry {
            url: format!("https://site{n}.example/article"),
            title: format!("Article {n}"),
            is_read: n == 2,
        })
        .collect();
}

pub(super) fn reading_list_scripts() -> Vec<Script> {
    use Role::Button;
    use Step::*;
    let s = |name, steps| Script { name, seed: reading_seed, scope: super::sections::READING_LIST_LABEL, steps };
    let header = At::Named(Button, super::sections::READING_LIST_LABEL);
    vec![
        s("reading_list_open", vec![Click(At::Named(Button, "Article 3"))]),
        s("reading_list_mark", vec![
            Hover(At::Named(Button, "Article 1")),
            Click(At::Named(Button, "Mark Article 1 as read")),
            Hover(At::Named(Button, "Article 2")),
            Click(At::Named(Button, "Mark Article 2 as unread")),
            Host("Chromium marks the first read", |state| state.reading_list[0].is_read = true),
        ]),
        s("reading_list_remove", vec![
            Hover(At::Named(Button, "Article 4")),
            Click(At::Named(Button, "Remove Article 4 from Reading list")),
            Host("Chromium removes it", |state| {
                state.reading_list.remove(3);
            }),
        ]),
        s("reading_list_collapse", vec![
            Click(At::Named(Button, "2 more")),
            Click(header),
            Click(header),
            Host("the list empties", |state| state.reading_list.clear()),
        ]),
    ]
}

/// The Library on Spaces (under Reduce Motion, as every script runs, its
/// stage is in at once).
fn overview_open() -> Vec<Step> {
    vec![Step::Command(crate::commands::Command::Downloads), Step::Click(At::Named(Role::Tab, super::library_overview::OVERVIEW_LABEL))]
}

pub(super) fn overview_scripts() -> Vec<Script> {
    use Role::{Button, Group};
    use Step::*;
    let s = |name, steps: Vec<Step>| Script {
        name,
        seed: page_seed,
        scope: super::library_overview::OVERVIEW_LABEL,
        steps: [overview_open(), steps].concat(),
    };
    vec![
        s("spaces_overview_keys", vec![Key("down"), Key("down"), Key("right"), Key("left"), Key("up"), Key("down"), Key("enter")]),
        s("spaces_overview_header_key", vec![Key("right"), Key("right"), Key("enter")]),
        s("spaces_overview_past_the_last", vec![Key("right"), Key("right"), Key("right"), Key("enter")]),
        s("spaces_overview_header", vec![Click(At::Named(Button, "Home"))]),
        s("spaces_overview_saved", vec![Click(At::Named(Button, "Notes"))]),
        s("spaces_overview_folder", vec![Click(At::Named(Button, "Reading"))]),
        s("spaces_overview_tab", vec![RightClick(At::Named(Button, "Beta")), Click(At::Named(Button, "Gamma"))]),
        s("spaces_overview_drag", vec![Drag(At::Named(Button, "Alpha"), At::Named(Group, "Home"))]),
        s("spaces_overview_escape", vec![Key("escape")]),
    ]
}

/// The sidebar's edge: the resize handle's drag, its limits, and the
/// auto-hidden sidebar's reveal and retract.
pub(super) fn sidebar_edge_scripts() -> Vec<Script> {
    use Step::*;
    fn autohidden(state: &mut WindowState) {
        sidebar_seed(state);
        state.sidebar_autohide = true;
    }
    fn collapsed(state: &mut WindowState) {
        sidebar_seed(state);
        state.sidebar_collapsed = true;
    }
    let edge = |x| At::Point("the sidebar's edge", x, 500.0);
    let to = |x| At::Point("the pointer's way", x, 500.0);
    let s = |name, seed: fn(&mut WindowState), steps| Script { name, seed, scope: "Sidebar", steps };
    vec![
        s("sidebar_resize", sidebar_seed, vec![Drag(edge(200.0), to(260.0)), Drag(edge(263.0), to(230.0)), Hover(to(600.0))]),
        s("sidebar_resize_limits", sidebar_seed, vec![Drag(edge(200.0), to(900.0)), Drag(edge(420.0), to(20.0))]),
        s("sidebar_resize_released_outside", sidebar_seed, vec![Drag(edge(200.0), At::Point("past the window", 1600.0, 500.0)), Hover(to(700.0))]),
        s("sidebar_resize_right_button", sidebar_seed, vec![RightClick(edge(200.0)), RightClick(edge(197.0)), Hover(to(320.0))]),
        s("sidebar_resize_collapsed", collapsed, vec![Drag(edge(8.0), to(200.0))]),
        s("sidebar_autohide", autohidden, vec![
            Hover(At::Point("the window's left edge", 4.0, 400.0)),
            Hover(At::Point("inside the peeked sidebar", 120.0, 400.0)),
            Hover(At::Point("just inside the retract line", 190.0, 400.0)),
            Hover(At::Point("near the peeked sidebar's edge", 196.0, 400.0)),
            Hover(At::Point("off the edge strip", 40.0, 400.0)),
            Hover(At::Point("the window's left edge", 2.0, 400.0)),
            Exit,
        ]),
        s("sidebar_autohide_released_outside", autohidden, vec![
            Hover(At::Point("the window's left edge", 4.0, 400.0)),
            Drag(At::Point("the peeked sidebar", 120.0, 640.0), At::Point("past the window", 1600.0, 640.0)),
        ]),
    ]
}

/// The notice, the media chip and a split pair.
pub(super) fn sidebar_part_scripts() -> Vec<Script> {
    use Role::{Button, Tab as T};
    use Step::*;
    const NOTICE: &str = "Space moved to Work";
    fn with_media(state: &mut WindowState, playing: bool, can_previous: bool, can_next: bool) {
        sidebar_seed(state);
        state.media = Some(crate::state::MediaStatus { key: key(3), title: "Song".into(), playing, can_previous, can_next, artwork_png: None });
    }
    fn playing(state: &mut WindowState) {
        with_media(state, true, true, true);
    }
    fn paused(state: &mut WindowState) {
        with_media(state, false, false, false);
    }
    fn split(state: &mut WindowState) {
        sidebar_seed(state);
        state.tabs[0].split_group = 7;
        state.tabs[1].split_group = 7;
    }
    let s = |name, seed: fn(&mut WindowState), steps| Script { name, seed, scope: "Sidebar", steps };
    vec![
        Script {
            name: "rebind_notice",
            seed: sidebar_seed,
            scope: NOTICE,
            steps: vec![
                Root("the host says a profile changed", |frame, _, cx| {
                    frame.rebind_notice = Some(NOTICE.to_string());
                    cx.notify();
                }),
                Hover(At::Named(Button, NOTICE)),
                Click(At::Named(Button, NOTICE)),
            ],
        },
        s("media_chip", playing, vec![
            Click(At::Named(Button, "Go to Song")),
            Click(At::Named(Button, "Previous track")),
            Click(At::Named(Button, "Pause")),
            Host("the session pauses", |state| {
                if let Some(media) = &mut state.media {
                    media.playing = false;
                }
            }),
            Click(At::Named(Button, "Play")),
            Click(At::Named(Button, "Next track")),
            Host("the session ends", |state| state.media = None),
        ]),
        s("media_chip_paused", paused, vec![Click(At::Named(Button, "Play")), RightClick(At::Named(Button, "Go to Song"))]),
        s("split_pair", split, vec![
            Click(At::Named(T, "Beta")),
            Hover(At::Named(T, "Alpha")),
            Click(At::Named(Button, "Unsplit Alpha")),
            Host("the pair dissolves", |state| {
                state.tabs[0].split_group = 0;
                state.tabs[1].split_group = 0;
            }),
        ]),
        s("split_pair_drag", split, vec![Drag(At::Named(T, "Alpha"), At::Named(T, "Gamma"))]),
    ]
}

/// The inline rename, for each kind of row: typing, Enter, Escape, and the
/// empty name each treats its own way.
pub(super) fn rename_scripts() -> Vec<Script> {
    use crate::state::{Rename, RenameTarget};
    use Step::*;
    fn open(state: &mut WindowState, target: RenameTarget, seed: &str) {
        state.begin_rename(Rename { target, seed: seed.to_string() });
    }
    fn tab_opens(state: &mut WindowState) {
        open(state, RenameTarget::Tab(key(2)), "Beta");
    }
    fn saved_opens(state: &mut WindowState) {
        let target = state.saved_tabs[2].target();
        open(state, RenameTarget::Saved { target, is_folder: false }, "Notes");
    }
    fn folder_opens(state: &mut WindowState) {
        let target = state.saved_tabs[3].target();
        open(state, RenameTarget::Saved { target, is_folder: true }, "Reading");
    }
    fn space_opens(state: &mut WindowState) {
        let space = state.active_space_id.expect("an active space");
        open(state, RenameTarget::Space(space), "Work");
    }
    let s = |name, steps| Script { name, seed: sidebar_seed, scope: "Sidebar", steps };
    vec![
        s("rename_tab", vec![Host("a tab's rename opens", tab_opens), Key("n"), Key("e"), Key("w"), Key("enter")]),
        s("rename_tab_cancel", vec![Host("a tab's rename opens", tab_opens), Key("n"), Key("escape")]),
        s("rename_tab_empty", vec![Host("a tab's rename opens", tab_opens), Key("backspace"), Key("enter")]),
        s("rename_saved", vec![Host("a saved row's rename opens", saved_opens), Key("n"), Key("enter")]),
        s("rename_saved_empty", vec![Host("a saved row's rename opens", saved_opens), Key("backspace"), Key("enter")]),
        s("rename_folder", vec![Host("a folder's rename opens", folder_opens), Key("n"), Key("enter")]),
        s("rename_folder_cancel", vec![Host("a folder's rename opens", folder_opens), Key("n"), Key("escape")]),
        s("rename_space", vec![Host("the space's rename opens", space_opens), Key("n"), Key("enter")]),
        s("rename_space_empty", vec![Host("the space's rename opens", space_opens), Key("backspace"), Key("enter")]),
        s("rename_reopens", vec![
            Host("a tab's rename opens", tab_opens),
            Key("n"),
            Key("escape"),
            Host("it opens again", tab_opens),
            Key("m"),
            Key("enter"),
        ]),
    ]
}

/// The Create a Profile sheet, from a draft and to rebind a space.
pub(super) fn profile_sheet_scripts() -> Vec<Script> {
    use super::space_ftux::{DRAFT_NEW_PROFILE_LABEL, PROFILE_CANCEL_LABEL, PROFILE_CREATE_LABEL, PROFILE_SHEET_TITLE, ProfileCreationTarget};
    use Role::{Button, MenuItem};
    use Step::*;
    fn finish(frame: &mut BrowserFrame, error: Option<&str>, cx: &mut Context<BrowserFrame>) {
        let generation = frame.profile_creation.borrow().generation().expect("the sheet is open");
        let (key, name) = if error.is_none() { (Some("lab".to_string()), Some("Lab".to_string())) } else { (None, None) };
        frame.finish_profile_creation(generation, key, name, error.map(str::to_string), cx);
    }
    fn rebind(frame: &mut BrowserFrame, window: &mut Window, cx: &mut Context<BrowserFrame>) {
        frame.open_profile_creation(ProfileCreationTarget::Rebind { space_id: HOME.to_string() }, window, cx);
    }
    let s = |name, steps| Script { name, seed: profiles_seed, scope: PROFILE_SHEET_TITLE, steps };
    let opened = || {
        vec![
            Command(crate::commands::Command::NewSpace),
            Click(At::Named(Button, "Profile")),
            Click(At::Named(MenuItem, DRAFT_NEW_PROFILE_LABEL)),
        ]
    };
    let create = At::Named(Button, PROFILE_CREATE_LABEL);
    let cancel = At::Named(Button, PROFILE_CANCEL_LABEL);
    vec![
        s("profile_sheet_create", [opened(), vec![
            Click(create),
            Key("l"),
            Key("a"),
            Click(create),
            Key("b"),
            Root("the profile is created", |frame, _, cx| finish(frame, None, cx)),
        ]]
        .concat()),
        s("profile_sheet_error", [opened(), vec![
            Key("l"),
            Key("enter"),
            Root("the create fails", |frame, _, cx| finish(frame, Some("That name is taken"), cx)),
            Key("a"),
            Key("enter"),
            Root("the create succeeds", |frame, _, cx| finish(frame, None, cx)),
        ]]
        .concat()),
        s("profile_sheet_cancel", [opened(), vec![Key("l"), Click(At::Point("the scrim", 1100.0, 700.0)), Click(cancel)]].concat()),
        s("profile_sheet_escape_discards_draft", [opened(), vec![Key("l"), Key("escape")]].concat()),
        s("profile_sheet_rebind", vec![
            Root("a space's rebind opens the sheet", rebind),
            Key("w"),
            Key("enter"),
            Root("the profile is created", |frame, _, cx| finish(frame, None, cx)),
        ]),
        s("profile_sheet_rebind_escape", vec![Root("a space's rebind opens the sheet", rebind), Key("w"), Key("escape")]),
    ]
}

/// The site menu's keys are named by their tooltips: each shows after the
/// pointer rests on it, follows it to the next key and goes when it leaves.
pub(super) fn site_tooltip_scripts() -> Vec<Script> {
    use Role::Button;
    use Step::*;
    vec![Script {
        name: "site_menu_tooltips",
        seed: page_seed,
        scope: "Site controls",
        steps: vec![
            Click(At::Named(Button, "Site settings")),
            Hover(At::Named(Button, "Find in Page")),
            Tooltip,
            Dwell(700),
            Tooltip,
            Hover(At::Named(Button, "Print")),
            Dwell(700),
            Tooltip,
            Hover(At::Point("the page beside the menu", 600.0, 500.0)),
            Dwell(700),
            Tooltip,
        ],
    }]
}

/// The space icon picker: search, the two tabs, the emoji groups, the three
/// kinds of target, and its dismissals.
pub(super) fn icon_picker_scripts() -> Vec<Script> {
    use super::spaces::{ICON_PICKER_CLEAR_LABEL, ICON_PICKER_TITLE};
    use crate::state::IconPickerTarget;
    use Role::Button;
    use Step::*;
    fn for_space(frame: &mut BrowserFrame, window: &mut Window, cx: &mut Context<BrowserFrame>) {
        frame.open_icon_picker(IconPickerTarget::Space(HOME), window, cx);
    }
    fn for_folder(frame: &mut BrowserFrame, window: &mut Window, cx: &mut Context<BrowserFrame>) {
        let target = frame.state.borrow().saved_tabs[3].target();
        frame.open_icon_picker(IconPickerTarget::SavedFolder(target), window, cx);
    }
    let s = |name, steps| Script { name, seed: profiles_seed, scope: ICON_PICKER_TITLE, steps };
    let open = || Root("the host opens the picker for a space", for_space);
    let typed = |text: &'static str| -> Vec<Step> { text.char_indices().map(|(i, _)| Key(&text[i..i + 1])).collect() };
    vec![
        s("icon_picker_choose", [vec![open()], typed("heart"), vec![Click(At::Named(Button, "heart"))]].concat()),
        s("icon_picker_enter", [vec![open()], typed("heart"), vec![Key("enter")]].concat()),
        s("icon_picker_no_results", [vec![open()], typed("zzzzqq"), vec![Key("enter"), Key("escape")]].concat()),
        s("icon_picker_tabs", vec![
            open(),
            Click(At::Named(Button, "Emoji")),
            Click(At::Named(Button, "Flags")),
            Key("a"),
            Click(At::Named(Button, "Food")),
            Click(At::Named(Button, "Icon")),
            Key("tab"),
            Key("tab"),
            Key("escape"),
        ]),
        s("icon_picker_emoji", [vec![open(), Click(At::Named(Button, "Emoji"))], typed("rocket"), vec![Key("enter")]].concat()),
        s("icon_picker_clear", vec![open(), Click(At::Named(Button, ICON_PICKER_CLEAR_LABEL))]),
        s("icon_picker_dismiss", vec![
            open(),
            Click(At::Point("the page beside the panel", 1000.0, 300.0)),
            Wait(300),
            open(),
            RightClick(At::Point("the page beside the panel", 1000.0, 300.0)),
            Wait(300),
            open(),
            Click(At::Within(Role::Dialog, ICON_PICKER_TITLE, 0.02, 0.5)),
            RightClick(At::Within(Role::Dialog, ICON_PICKER_TITLE, 0.02, 0.5)),
        ]),
        s("icon_picker_through_rows", vec![
            open(),
            Click(At::Named(Role::Tab, "Alpha")),
            Wait(300),
            open(),
            RightClick(At::Named(Role::Tab, "Gamma")),
            Key("escape"),
            Wait(300),
            open(),
            Click(At::Named(Button, "New Tab")),
        ]),
        s("icon_picker_folder", [vec![Root("the host opens the picker for a folder", for_folder)], typed("heart"), vec![Key("enter")]].concat()),
        s("icon_picker_draft", [
            vec![Command(crate::commands::Command::NewSpace), Click(At::Named(Button, "Choose Icon"))],
            typed("heart"),
            vec![Key("tab"), Key("tab"), Key("enter")],
        ]
        .concat()),
        s("icon_picker_draft_escape", vec![Command(crate::commands::Command::NewSpace), Click(At::Named(Button, "Choose Icon")), Key("escape")]),
    ]
}

/// The space theme picker: presets, appearance, seeds, the four drags, and
/// what a press outside it does.
pub(super) fn theme_picker_scripts() -> Vec<Script> {
    use super::theme_picker::{THEME_ADD_LABEL, THEME_COLOUR_LABEL, THEME_DEPTH_LABEL, THEME_GLASS_LABEL, THEME_LINK_LABEL, THEME_PICKER_TITLE, THEME_REMOVE_LABEL, THEME_TEXTURE_LABEL};
    use Role::{Button, Group};
    use Step::*;
    fn for_space(frame: &mut BrowserFrame, _: &mut Window, cx: &mut Context<BrowserFrame>) {
        frame.open_theme_picker_for_space(HOME, cx);
    }
    fn for_draft(frame: &mut BrowserFrame, _: &mut Window, cx: &mut Context<BrowserFrame>) {
        frame.open_theme_picker_for_draft(cx);
    }
    let s = |name, steps| Script { name, seed: profiles_seed, scope: THEME_PICKER_TITLE, steps };
    let open = || Root("the host opens the theme picker", for_space);
    let on = |label: &'static str, x: f32, y: f32| At::Within(Group, label, x, y);
    let page = At::Point("the page beside the panel", 1000.0, 300.0);
    vec![
        s("theme_picker_presets", vec![
            open(),
            Click(At::Named(Button, "Mauve")),
            Click(At::Named(Button, "Linen")),
            Click(At::Named(Button, "Midnight")),
            Click(page),
        ]),
        s("theme_picker_appearance", vec![
            open(),
            Click(At::Named(Button, "Light")),
            Click(At::Named(Button, "Light")),
            Click(At::Named(Button, "Dark")),
        ]),
        s("theme_picker_seeds", vec![
            open(),
            Click(At::Named(Button, THEME_ADD_LABEL)),
            Click(At::Named(Button, THEME_ADD_LABEL)),
            Click(At::Named(Button, THEME_LINK_LABEL)),
            Click(At::Named(Button, THEME_REMOVE_LABEL)),
            Click(At::Named(Button, THEME_REMOVE_LABEL)),
        ]),
        s("theme_picker_field", vec![
            open(),
            Drag(on(THEME_COLOUR_LABEL, 0.5, 0.5), on(THEME_COLOUR_LABEL, 0.85, 0.3)),
            Drag(on(THEME_COLOUR_LABEL, 0.2, 0.7), page),
            Click(on(THEME_COLOUR_LABEL, 0.5, 0.5)),
        ]),
        s("theme_picker_pucks", vec![
            open(),
            Click(At::Named(Button, THEME_ADD_LABEL)),
            Drag(At::Named(Button, "Colour 2"), on(THEME_COLOUR_LABEL, 0.8, 0.2)),
            Click(At::Named(Button, THEME_LINK_LABEL)),
            Drag(At::Named(Button, "Colour 1"), on(THEME_COLOUR_LABEL, 0.2, 0.3)),
        ]),
        s("theme_picker_depth", vec![
            open(),
            Drag(on(THEME_DEPTH_LABEL, 0.1, 0.5), on(THEME_DEPTH_LABEL, 0.9, 0.5)),
            Drag(on(THEME_DEPTH_LABEL, 0.5, 0.5), page),
        ]),
        s("theme_picker_knob", vec![
            open(),
            Drag(on(THEME_TEXTURE_LABEL, 0.95, 0.5), on(THEME_TEXTURE_LABEL, 0.05, 0.2)),
            Drag(on(THEME_TEXTURE_LABEL, 0.5, 0.5), on(THEME_TEXTURE_LABEL, 0.5, -1.0)),
        ]),
        s("theme_picker_glass", vec![
            open(),
            Drag(on(THEME_GLASS_LABEL, 0.1, 0.5), on(THEME_GLASS_LABEL, 0.9, 0.5)),
            Click(on(THEME_GLASS_LABEL, 0.5, 0.5)),
        ]),
        s("theme_picker_dismiss", vec![
            open(),
            RightClick(page),
            RightClick(At::Within(Role::Dialog, THEME_PICKER_TITLE, 0.02, 0.5)),
            Click(At::Within(Role::Dialog, THEME_PICKER_TITLE, 0.02, 0.5)),
            Click(page),
            Wait(300),
        ]),
        s("theme_picker_through_rows", vec![
            open(),
            Click(At::Named(Role::Tab, "Alpha")),
            Wait(300),
            open(),
            RightClick(At::Named(Role::Tab, "Gamma")),
            Key("escape"),
        ]),
        s("theme_picker_draft", vec![
            Command(crate::commands::Command::NewSpace),
            Root("the host opens the theme picker for the draft", for_draft),
            Click(At::Named(Button, "Mauve")),
            Key("escape"),
        ]),
    ]
}

/// A Peek on the page, grown from `origin`.
pub(super) fn peek_snapshot(origin: Option<crate::state::ViewportRect>) -> crate::state::PeekSnapshot {
    crate::state::PeekSnapshot {
        generation: 7,
        anchor: crate::state::TabTarget::parse(crate::state::ProfileKey::new("Default"), uuid::Uuid::from_u128(0xA2)).expect("a tab target"),
        peek_tab_id: uuid::Uuid::from_u128(0xBEEF),
        title: "Article".into(),
        url: "https://peek.example/article".into(),
        favicon_png: None,
        is_loading: false,
        is_audible: false,
        is_muted: false,
        can_go_back: true,
        can_go_forward: false,
        origin,
        is_opening: false,
        strip_color: None,
        origin_snapshot: None,
        security_level: crate::state::SecurityLevel::default(),
    }
}

/// The page, with a settled Peek attached over it.
pub(super) fn peek_seed(state: &mut WindowState) {
    page_seed(state);
    state.peek = Some(peek_snapshot(None));
    state.peek_presentation_callback = Some(peek_report_sink);
}

/// The page, with a Peek that grew from a link.
pub(super) fn peek_origin_seed(state: &mut WindowState) {
    page_seed(state);
    state.peek = Some(peek_snapshot(Some((400, 300, 120, 24, 4))));
    state.peek_presentation_callback = Some(peek_report_sink);
}

/// A host taking the Peek presentation report: the root remembers what it
/// delivered, which is what the log reads.
extern "C" fn peek_report_sink(_: *mut std::ffi::c_void, _: f32, _: u32, _: i32, _: i32, _: i32, _: i32, _: f32, _: u32) {}

/// A find surface on the attached Peek's page.
fn peek_find_surface() -> crate::surfaces::Surface {
    crate::surfaces::Surface {
        id: crate::surfaces::SurfaceId(7),
        pane: crate::surfaces::Pane::Peek,
        facts: crate::surfaces::SurfaceFacts::Find(crate::surfaces::Find {
            text: String::new(),
            text_serial: 0,
            focus_serial: 1,
            result: None,
            final_update: false,
        }),
    }
}

pub(super) fn peek_scripts() -> Vec<Script> {
    use Role::Button;
    use Step::*;
    const SCOPE: &str = "Peek navigation";
    const CLOSE: At = At::Named(Button, super::PEEK_CLOSE_LABEL);
    const PROMOTE: At = At::Named(Button, super::PEEK_PROMOTE_LABEL);
    const BACK: At = At::In(SCOPE, Button, "Back");
    const FORWARD: At = At::In(SCOPE, Button, "Forward");
    const RELOAD: At = At::In(SCOPE, Button, "Reload");
    const STOP: At = At::In(SCOPE, Button, "Stop");
    let s = |name, steps| Script { name, seed: peek_seed, scope: "Peek navigation", steps };
    let o = |name, steps| Script { name, seed: peek_origin_seed, scope: "Peek navigation", steps };
    let gone: fn(&mut WindowState) = |state| state.peek = None;
    vec![
        s("peek_navigation", vec![
            Facts,
            Click(BACK),
            Click(FORWARD),
            Click(RELOAD),
            Host("the Peek loads", |state| state.peek.as_mut().expect("a Peek").is_loading = true),
            Click(STOP),
            Host("the Peek's history moves", |state| {
                let peek = state.peek.as_mut().expect("a Peek");
                (peek.is_loading, peek.can_go_back, peek.can_go_forward) = (false, false, true);
            }),
            Click(BACK),
            Click(FORWARD),
        ]),
        s("peek_close_control", vec![Click(CLOSE), Host("the host detaches the Peek", gone), Facts]),
        s("peek_promote_control", vec![Click(PROMOTE), Host("the host adopts the Peek", gone), Facts]),
        o("peek_close_melts", vec![Facts, Click(CLOSE), Click(At::Point("outside the card again", 280.0, 400.0)), Clock(220), Facts, Host("the host detaches the Peek", gone), Clock(220), Facts]),
        o("peek_promote_skips_the_melt", vec![Click(PROMOTE), Facts]),
        s("peek_outside_press", vec![Click(At::Point("the island beside the card", 280.0, 400.0)), Host("the host detaches the Peek", gone)]),
        s("peek_inside_press", vec![Click(At::Point("the card's page", 700.0, 400.0)), Facts, ChromeKeyboard(true), Key("escape")]),
        s("peek_sidebar_press", vec![Click(At::Named(Role::Tab, "Alpha")), Facts]),
        s("peek_keys_need_the_keyboard", vec![Key("escape"), Key("cmd-w"), Key("cmd-o"), ChromeKeyboard(true), Key("cmd-w")]),
        s("peek_key_escape", vec![ChromeKeyboard(true), Key("escape"), Host("the host detaches the Peek", gone), Key("escape")]),
        s("peek_key_close", vec![ChromeKeyboard(true), Key("cmd-w")]),
        s("peek_key_promote", vec![ChromeKeyboard(true), Key("cmd-o")]),
        s("peek_keys_below_the_palette", vec![Command(crate::commands::Command::NewTab), Key("escape"), Key("escape")]),
        s("peek_copy_link", vec![Click(At::In(SCOPE, Button, "Copy link")), Clipboard, Facts, Click(CLOSE)]),
        s("peek_zoom", vec![
            Host("the Peek is zoomed", |state| (state.zoom_on_peek, state.zoom_percent) = (true, 150)),
            Click(At::In(SCOPE, Button, "Zoom 150%, reset")),
            Host("the zoom is reset", |state| state.zoom_percent = 100),
        ]),
        s("peek_find_row", vec![
            Host("find opens on the Peek", |state| state.surfaces.push(peek_find_surface())),
            Facts,
            Click(At::In(SCOPE, Button, "Close find")),
            Host("find closes", |state| state.surfaces.clear()),
            Facts,
        ]),
        s("peek_recedes_and_returns", vec![Clock(220), Facts, Host("the host detaches the Peek", gone), Clock(220), Facts]),
    ]
}

/// The sidebar's seed with Home in a theme of its own, so the frame's travel
/// between the two spaces shows in its facts.
fn swipe_seed(state: &mut WindowState) {
    sidebar_seed(state);
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        let home = browser.spaces.iter_mut().find(|space| space.id == HOME).expect("Home");
        home.theme = crate::theme::PRESETS[3].space_theme();
    });
}

/// The swipe's seed with more rows than the sidebar holds: its region
/// scrolls.
fn long_list_seed(state: &mut WindowState) {
    swipe_seed(state);
    state.tabs.extend((100..140).map(|n| tab(n, &format!("Row {n}"))));
}

/// The space swipe and its sheet: the gesture through the one machine in
/// `swipe.rs`, the columns' travel, and everything that must not swipe.
pub(super) fn swipe_scripts() -> Vec<Script> {
    use Role::Tab as T;
    use Step::*;
    const ON: At = At::Point("the sidebar", 100.0, 700.0);
    const BEGAN: Step = Scroll(5, 0.0, 0.0);
    const ENDED: Step = Scroll(6, 0.0, 0.0);
    // Everything after a gesture still works: the column is live again.
    let after = || Click(tabbed(T, "Gamma"));
    let lands: fn(&mut WindowState) = |state| {
        crate::apply_active_space_projection(state, Some(HOME));
    };
    // Named by no surface: only the live column's rows have names.
    let s = |name, steps| Script { name, seed: swipe_seed, scope: "no surface", steps };
    vec![
        s("swipe_commits", vec![
            Hover(ON), BEGAN, Scroll(3, -40.0, 0.0), Facts, Moved(T, "Beta"), Scroll(3, -100.0, 0.0), Facts, Moved(T, "Beta"), ENDED, Facts,
            Host("the host selects Home", lands), Clock(500), Facts,
        ]),
        s("swipe_springs_back", vec![Hover(ON), BEGAN, Scroll(3, -30.0, 0.0), Facts, Moved(T, "Beta"), ENDED, Clock(500), Facts, Moved(T, "Beta"), after()]),
        s("swipe_rubber_bands", vec![Hover(ON), BEGAN, Scroll(3, 60.0, 0.0), Facts, Moved(T, "Beta"), ENDED, Clock(500), Facts, after()]),
        s("swipe_ignores_momentum", vec![Hover(ON), Scroll(7, -100.0, 0.0), Facts, Moved(T, "Beta"), after()]),
        s("swipe_ignores_vertical", vec![Hover(ON), BEGAN, Scroll(3, 0.0, -60.0), Facts, ENDED, Facts, after()]),
        s("swipe_wheel", vec![Hover(ON), Scroll(3, -140.0, 2.0), Facts, Moved(T, "Beta"), Clock(200), Facts, Host("the host selects Home", lands), Clock(500), Facts]),
        Script {
            name: "swipe_inert_under_the_draft",
            seed: profiles_seed,
            scope: "no surface",
            steps: vec![Command(crate::commands::Command::NewSpace), Hover(ON), BEGAN, Scroll(3, -100.0, 0.0), Facts, ENDED, Facts],
        },
        s("swipe_inert_in_the_library", vec![
            Click(At::Named(Role::Button, super::library::LIBRARY_BUTTON_LABEL)),
            Hover(ON), BEGAN, Scroll(3, -100.0, 0.0), Facts, ENDED, Facts,
        ]),
        Script {
            name: "swipe_holds_the_region",
            seed: long_list_seed,
            scope: "no surface",
            steps: vec![Hover(ON), BEGAN, Scroll(3, -40.0, 0.0), Scroll(3, 0.0, -60.0), Moved(T, "Beta"), ENDED, Clock(500), Moved(T, "Beta"), after()],
        },
        Script {
            name: "sidebar_region_scrolls",
            seed: long_list_seed,
            scope: "no surface",
            steps: vec![
                Hover(ON), Scroll(3, 0.0, -60.0), Clock(400), Moved(T, "Beta"), Moved(T, "Docs"),
                Click(tabbed(T, "Gamma")),
                Host("the host selects Home", |state| { crate::apply_active_space_projection(state, Some(HOME)); }),
                Clock(400),
                Host("the host selects Work", |state| { crate::apply_active_space_projection(state, Some(SPACE)); }),
                Clock(400),
                Moved(T, "Beta"),
            ],
        },
        s("swipe_below_the_palette", vec![Command(crate::commands::Command::NewTab), Hover(ON), BEGAN, Scroll(3, -100.0, 0.0), Facts, ENDED, Clock(500), Facts]),
        s("space_switch_keeps_new_tab_focused", vec![
            ChromeKeyboard(true), Key("tab"), Key("tab"), Key("tab"),
            Host("the host selects Home", lands), Clock(400), Key("tab"),
        ]),
        s("space_switch_drops_a_focused_row", vec![
            ChromeKeyboard(true), Key("tab"), Key("tab"), Key("tab"), Key("tab"),
            Host("the host selects Home", lands), Clock(400), Key("tab"),
        ]),
        s("a_focused_row_closes", vec![
            ChromeKeyboard(true), Key("tab"), Key("tab"), Key("tab"), Key("tab"),
            Host("the host closes Alpha", |state| state.tabs.retain(|tab| tab.key != key(1))),
            Key("tab"),
        ]),
        s("space_slide_settles", vec![Click(tabbed(T, "Home")), Host("the host selects Home", lands), Clock(400), Facts, Moved(T, "Home")]),
    ]
}

fn all_scripts() -> Vec<Script> {
    [
        sidebar_scripts(),
        top_bar_scripts(),
        command_bar_scripts(),
        prompt_scripts(),
        space_draft_scripts(),
        library_scripts(),
        history_scripts(),
        extension_popup_scripts(),
        devtools_divider_scripts(),
        reading_list_scripts(),
        overview_scripts(),
        sidebar_edge_scripts(),
        sidebar_part_scripts(),
        rename_scripts(),
        profile_sheet_scripts(),
        site_tooltip_scripts(),
        icon_picker_scripts(),
        theme_picker_scripts(),
        peek_scripts(),
        swipe_scripts(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

// ---- tests -------------------------------------------------------------------------

/// GPUI's sidebar matches its checked-in logs: the expected behaviour the
/// Secant sidebar is held to.
#[gpui::test]
fn gpui_sidebar_matches_the_expected_logs(cx: &mut TestAppContext) {
    let bless_all = std::env::var_os("TANGENT_BEHAVIOUR_BLESS").is_some();
    // A comma list blesses only those scripts; the rest are still compared.
    let only = std::env::var("TANGENT_BEHAVIOUR_BLESS_ONLY").ok();
    let mut failures = String::new();
    for script in all_scripts() {
        let bless = bless_all && only.as_deref().is_none_or(|names| names.split(',').any(|name| name == script.name));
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
    for script in all_scripts() {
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

/// The Peek card does what its logs say.
#[gpui::test]
fn the_secant_peek_matches_gpui(cx: &mut TestAppContext) {
    let scripts = peek_scripts();
    let names: Vec<&str> = scripts.iter().map(|script| script.name).collect();
    let failures = secant_differences(cx, scripts, &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The sheet swipes as its logs say.
#[gpui::test]
fn the_secant_swipe_matches_gpui(cx: &mut TestAppContext) {
    let scripts = swipe_scripts();
    let names: Vec<&str> = scripts.iter().map(|script| script.name).collect();
    let failures = secant_differences(cx, scripts, &names);
    assert!(failures.is_empty(), "{failures}");
}

/// Mid-swipe the sheet holds both columns side by side, clipped to the
/// sidebar's full width, with the display column inert.
#[gpui::test]
fn the_secant_sheet_places_its_columns(cx: &mut TestAppContext) {
    let mut driver = SecantDriver::mount_product(cx, sidebar_seed);
    let (x, y) = (100.0, 700.0);
    driver.mouse(2, x, y, u32::MAX, 0, 0);
    driver.scroll(5, x, y, 0.0, 0.0);
    driver.scroll(3, x, y, -50.0, 0.0);
    let rect = |driver: &SecantDriver, key: &str| driver.root.borrow_mut().ui().rect_of_key(key).expect(key);
    let sheet = rect(&driver, "space-sheet");
    let (live, inert) = (rect(&driver, "space-column"), rect(&driver, "inert-column"));
    assert_eq!((sheet[0], sheet[2]), (0.0, 200.0), "the sheet clips at the sidebar's edges");
    assert_eq!((live[0], live[2]), (-50.0, 200.0), "the anchor follows the finger");
    assert_eq!((inert[0], inert[2]), (150.0, 200.0), "the neighbour rides in one width behind it");
    // A press on the display column stops there.
    assert!(driver.mouse(0, 175.0, 300.0, 0, 0, 1), "the display column's shield takes the press");
    driver.mouse(1, 175.0, 300.0, 0, 0, 1);
    assert!(take_events().iter().all(|event| !event.contains("tab_selected")), "no row under the shield acted");
    driver.scroll(6, x, y, 0.0, 0.0);
}

/// Where the sheet's columns stand, in every motion.
#[gpui::test]
fn the_sheet_model_places_columns_as_gpui_does(cx: &mut TestAppContext) {
    use super::secant_sidebar::{SheetColumn, SheetModel, SheetMotion};
    let driver = SecantDriver::mount_product(cx, swipe_seed);
    let state = driver.state.borrow();
    let space_of = |column: &SheetColumn| match column {
        SheetColumn::Space(model, _) => model.space,
        SheetColumn::Draft => None,
    };
    let at = |motion, draft| SheetModel::capture(&state, motion, draft);

    let next = at(SheetMotion::Swipe { anchor: SPACE, progress: 0.25 }, false).expect("a sheet");
    assert_eq!((space_of(&next.live), next.live_x, next.rail), (Some(SPACE), -50.0, Some((0, 0.25))));
    let (column, x) = next.inert.as_ref().expect("the next space");
    assert_eq!((space_of(column), *x), (Some(HOME), 150.0));

    let edge = at(SheetMotion::Swipe { anchor: SPACE, progress: -0.1 }, false).expect("a sheet");
    assert_eq!((edge.live_x, edge.inert.is_none()), (20.0, true), "no space before the first");

    let back = at(SheetMotion::Swipe { anchor: HOME, progress: -0.25 }, false).expect("a sheet");
    let (column, x) = back.inert.as_ref().expect("the previous space");
    assert_eq!((back.live_x, space_of(column), *x), (50.0, Some(SPACE), -150.0));

    let slide = at(SheetMotion::Slide { from: HOME, direction: -1.0, eased: 0.25 }, false).expect("a sheet");
    let (column, x) = slide.inert.as_ref().expect("the outgoing space");
    assert_eq!((space_of(&slide.live), slide.live_x, space_of(column), *x), (Some(SPACE), -150.0, Some(HOME), 50.0));

    let into = at(SheetMotion::Draft { to_draft: true, direction: 1.0, eased: 0.5 }, true).expect("a sheet");
    let (column, x) = into.inert.as_ref().expect("the outgoing space");
    assert!(matches!(into.live, SheetColumn::Draft));
    assert_eq!((into.live_x, space_of(column), *x), (100.0, Some(SPACE), -100.0));

    let out = at(SheetMotion::Draft { to_draft: false, direction: 1.0, eased: 0.5 }, true).expect("a sheet");
    let (column, x) = out.inert.as_ref().expect("the outgoing draft");
    assert!(matches!(column, SheetColumn::Draft));
    assert_eq!((space_of(&out.live), out.live_x, *x), (Some(SPACE), 100.0, -100.0));

    assert!(at(SheetMotion::Swipe { anchor: SPACE, progress: 0.25 }, true).is_none(), "the draft holds the sheet");
    assert!(at(SheetMotion::Draft { to_draft: true, direction: 1.0, eased: 0.5 }, false).is_none(), "no draft to slide to");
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

/// The Library does what its logs say.
#[gpui::test]
fn the_secant_library_matches_gpui(cx: &mut TestAppContext) {
    let names = ["library_search", "library_filter", "library_remove", "library_sections", "library_download_controls", "library_show_more"];
    let failures = secant_differences(cx, library_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The Secant History panel does what GPUI's does, for the scripts it passes.
#[gpui::test]
fn the_secant_history_matches_gpui(cx: &mut TestAppContext) {
    let names = ["history_search", "history_navigate", "history_delete", "history_dismiss"];
    let failures = secant_differences(cx, history_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The extension popup does what its logs say.
#[gpui::test]
fn the_secant_extension_popup_matches_gpui(cx: &mut TestAppContext) {
    let names = ["extension_popup_dismiss", "extension_popup_right_click", "extension_popup_resize_and_close", "extension_popup_from_site_menu"];
    let failures = secant_differences(cx, extension_popup_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The sidebar edge does what its logs say.
#[gpui::test]
fn the_secant_sidebar_edge_matches_gpui(cx: &mut TestAppContext) {
    let names = [
        "sidebar_resize",
        "sidebar_resize_limits",
        "sidebar_resize_released_outside",
        "sidebar_resize_right_button",
        "sidebar_resize_collapsed",
        "sidebar_autohide",
        "sidebar_autohide_released_outside",
    ];
    let failures = secant_differences(cx, sidebar_edge_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The rebind notice, media chip and split pair do what their logs say.
#[gpui::test]
fn the_secant_sidebar_parts_match_gpui(cx: &mut TestAppContext) {
    let names = ["rebind_notice", "media_chip", "media_chip_paused", "split_pair", "split_pair_drag"];
    let failures = secant_differences(cx, sidebar_part_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The inline rename does what its logs say.
#[gpui::test]
fn the_secant_rename_matches_gpui(cx: &mut TestAppContext) {
    let names: Vec<&str> = rename_scripts().iter().map(|script| script.name).collect();
    let failures = secant_differences(cx, rename_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The profile sheet does what its logs say.
#[gpui::test]
fn the_secant_profile_sheet_matches_gpui(cx: &mut TestAppContext) {
    let names: Vec<&str> = profile_sheet_scripts().iter().map(|script| script.name).collect();
    let failures = secant_differences(cx, profile_sheet_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The site menu's tooltips do what their logs say.
#[gpui::test]
fn the_secant_site_menu_tooltips_match_gpui(cx: &mut TestAppContext) {
    let failures = secant_differences(cx, site_tooltip_scripts(), &["site_menu_tooltips"]);
    assert!(failures.is_empty(), "{failures}");
}

/// The theme picker does what its logs say.
#[gpui::test]
fn the_secant_theme_picker_matches_gpui(cx: &mut TestAppContext) {
    let names: Vec<&str> = theme_picker_scripts().iter().map(|script| script.name).collect();
    let failures = secant_differences(cx, theme_picker_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The icon picker does what its logs say.
#[gpui::test]
fn the_secant_icon_picker_matches_gpui(cx: &mut TestAppContext) {
    let names: Vec<&str> = icon_picker_scripts().iter().map(|script| script.name).collect();
    let failures = secant_differences(cx, icon_picker_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The DevTools dividers do what their logs say.
#[gpui::test]
fn the_secant_devtools_dividers_match_gpui(cx: &mut TestAppContext) {
    let names = [
        "devtools_divider_drag",
        "devtools_divider_below",
        "devtools_divider_menu",
        "devtools_divider_two_panes",
        "devtools_divider_missed_release",
        "devtools_divider_panel_closes",
    ];
    let failures = secant_differences(cx, devtools_divider_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The Reading List does what its logs say.
#[gpui::test]
fn the_secant_reading_list_matches_gpui(cx: &mut TestAppContext) {
    let names = ["reading_list_open", "reading_list_mark", "reading_list_remove", "reading_list_collapse"];
    let failures = secant_differences(cx, reading_list_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The Spaces overview does what its logs say.
#[gpui::test]
fn the_secant_spaces_overview_matches_gpui(cx: &mut TestAppContext) {
    let names = [
        "spaces_overview_keys",
        "spaces_overview_header_key",
        "spaces_overview_past_the_last",
        "spaces_overview_header",
        "spaces_overview_saved",
        "spaces_overview_folder",
        "spaces_overview_tab",
        "spaces_overview_drag",
        "spaces_overview_escape",
    ];
    let failures = secant_differences(cx, overview_scripts(), &names);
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
    let all = all_scripts();
    let scripts: Vec<&str> = all.iter().map(|script| script.name).collect();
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

// ---- facts only the Secant chrome shows: no GPUI log to hold them to ------------------

/// Alpha captures in the background; Beta, the active tab, in the foreground;
/// Gamma plays sound as well.
fn capture_seed(state: &mut WindowState) {
    page_seed(state);
    state.tabs[0].capture_flags = 1;
    state.tabs[1].capture_flags = 2 | 4;
    state.tabs[2].capture_flags = 1;
}

/// A capturing tab says so on its row and, while active, in the bar; the
/// dot names it under the pointer, and a press on the dot is the row's.
#[gpui::test]
fn a_capturing_tab_says_so_on_its_row_and_in_the_bar(cx: &mut TestAppContext) {
    use Role::{Status, Tab as T};
    use Step::*;
    let mut driver = SecantDriver::mount_product(cx, capture_seed);
    let a11y = driver.a11y();
    let says = |name: &str| a11y.named(T, name).and_then(|node| node.description().map(str::to_string));
    assert_eq!(says("Alpha").as_deref(), Some("Using your camera"));
    assert_eq!(says("Beta").as_deref(), Some("Using your microphone, sharing your screen"));
    assert_eq!(says("Gamma").as_deref(), Some("Playing audio, Using your camera"), "what the row said stays");
    assert!(a11y.centre(Status, "Using your microphone, sharing your screen").is_some(), "the bar's pill");
    assert!(a11y.centre(Status, "Using your camera").is_none(), "the pill is the active tab's alone");
    let row = a11y.named(T, "Alpha").and_then(|node| node.bounds()).expect("Alpha's row");
    let (dx, dy) = super::capture::dot_centre(0);
    let (x, y) = ((row.x0 / a11y.scale) as f32 + dx, (row.y0 / a11y.scale) as f32 + dy);
    let script = Script {
        name: "capture_dot",
        seed: capture_seed,
        scope: "Sidebar",
        steps: vec![Hover(At::Point("Alpha's dot", x, y)), Dwell(1000), Tooltip, Click(At::Point("Alpha's dot", x, y))],
    };
    let log = run(&mut driver, &script);
    assert!(log.iter().any(|line| line.contains("tooltip") && line.contains("Using your camera")), "{log:#?}");
    assert!(
        log.iter().any(|line| line.contains(r#""type":"tab_selected""#) && line.contains("00000000-0000-0000-0000-000000000001")),
        "{log:#?}"
    );
}

/// A tab capturing nothing shows no dot and the bar no pill, and its row
/// says what it always said (the words `today_says` repeats are the kit's).
#[gpui::test]
fn no_capture_shows_nothing(cx: &mut TestAppContext) {
    let mut driver = SecantDriver::mount_product(cx, page_seed);
    let a11y = driver.a11y();
    for scope in ["Sidebar", "Navigation"] {
        let names = a11y.names(scope);
        assert!(names.iter().all(|name| !name.contains("Using your") && !name.contains("Sharing your")), "{names:#?}");
    }
    let gamma = a11y.named(Role::Tab, "Gamma").expect("Gamma's row");
    assert_eq!(gamma.description(), Some("Playing audio"));
    assert_eq!(a11y.named(Role::Tab, "Alpha").expect("Alpha's row").description(), None);
}

fn one_visit(state: &mut WindowState) {
    state.history = vec![crate::state::HistoryEntry {
        url: "https://rust-lang.example/book".into(),
        title: "The Rust Book".into(),
        host: "rust-lang.example".into(),
        visit_time_unix_sec: 1_780_000_000,
    }];
}

/// "Show more" asks for the next page of the same query, and is there only
/// while the host says it holds one.
#[gpui::test]
fn history_shows_more_only_while_the_host_holds_more(cx: &mut TestAppContext) {
    use Role::Button;
    use Step::*;
    const MORE: &str = super::history::HISTORY_SHOW_MORE;
    let script = Script {
        name: "history_show_more",
        seed: history_seed,
        scope: super::history::HISTORY_LABEL,
        steps: vec![
            Command(crate::commands::Command::History),
            Host("a page lands, with more behind it", |state| {
                one_visit(state);
                state.history_has_more = true;
            }),
            Click(At::Named(Button, MORE)),
            Host("the last page lands", |state| state.history_has_more = false),
            Click(At::Named(Button, MORE)),
        ],
    };
    let log = run(&mut SecantDriver::mount_product(cx, history_seed), &script);
    let asked: Vec<_> = log.iter().filter(|line| line.contains(r#""more":true"#)).collect();
    assert_eq!(asked, [r#"  event {"type":"history_query","text":"","generation":1,"more":true}"#], "{log:#?}");
    let last = log.iter().rposition(|line| line.starts_with("step 4")).expect("the last step ran");
    assert_eq!(log[last + 1], "  missing target", "no button once the host holds no more");
}

/// With nothing more to load, the panel has no such button.
#[gpui::test]
fn history_without_more_has_no_button(cx: &mut TestAppContext) {
    use Step::*;
    let script = Script {
        name: "history_no_more",
        seed: history_seed,
        scope: super::history::HISTORY_LABEL,
        steps: vec![Command(crate::commands::Command::History), Host("a page lands", one_visit)],
    };
    let mut driver = SecantDriver::mount_product(cx, history_seed);
    let log = run(&mut driver, &script);
    let a11y = driver.a11y();
    let row = a11y.controls_in(super::history::HISTORY_LABEL).into_iter().find(|(name, _)| name.contains("The Rust Book")).expect("the visit is shown");
    let (_, [_, panel_top, _, panel_height]) = a11y.dialogs()[0].clone();
    assert!(row.1[1] + row.1[3] <= panel_top + panel_height, "the row is inside the panel: {row:?}, {log:#?}");
    assert!(a11y.centre(Role::Button, super::history::HISTORY_SHOW_MORE).is_none());
}
