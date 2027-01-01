//! The behavioural gate: for the same input, the chrome must do what its
//! checked-in log says.
//!
//! A [`Script`] is a seed (window state) and a list of [`Step`]s: clicks,
//! drags and keys aimed at what assistive technology names, window points
//! for page/chrome probes, host pushes and commands. [`run`] drives one
//! script into a [`SecantDriver`] and logs, per step:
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
//! [`SecantDriver`] is the product: the production [`BrowserFrame`] and a
//! Secant [`OverlayRoot`], driven as the host's FFI and frame tick drive them.
//! The logs under `behaviour_gate/expected/` are written by hand from
//! [`probe_every_script`]'s output: no passing test rewrites them. [`diff`]
//! holds a run to them.

use std::collections::HashMap;

use secant::a11y::accesskit::{Node, NodeId, Role, TreeUpdate};
use uuid::Uuid;

use super::secant_overlay::{self, OverlayPaint, OverlayRoot};
use super::secant_top_bar::RootFacts;
use super::sidebar_model::SidebarModel;
use super::test_frame::{self, SPACE, take_events};
use super::*;
use crate::commands::Command;
use crate::state::{BROWSER, ProfileKey, SavedTab, SavedTarget, Space, Tab, TabKey};
use crate::theme::SpaceTheme;
use crate::ui_types::size;

mod frame_work;
mod parked_peek;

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
    /// A key press (`"cmd-t"`, `"shift-tab"`).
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
    /// The pointer rests this long, on the clock tooltips run on.
    Dwell(u64),
    /// Log the tooltip showing now (or that none is).
    Tooltip,
    /// Time passes for the root's animation clocks: real time, which they
    /// read.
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
pub(super) type FramePush = fn(&mut BrowserFrame);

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
            Step::ChromeKeyboard(held) => format!(
                "chrome keyboard {}",
                if *held { "held" } else { "released" }
            ),
            Step::Command(command) => format!("command {command:?}"),
            Step::Host(what, _) => format!("host: {what}"),
            Step::Wait(ms) => format!("wait {ms} ms"),
            Step::Frame(what, _) => format!("host: {what}"),
            Step::DragHeld(a, b) => format!("drag {} to {} and hold", at(a), at(b)),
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

/// One accessibility tree, as the overlay builds it for AccessKit.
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
        Self {
            nodes: update.nodes.into_iter().collect(),
            order,
            focus: update.focus,
            scale,
        }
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
        Some((
            ((rect.x0 + rect.x1) / 2.0 / self.scale) as f32,
            ((rect.y0 + rect.y1) / 2.0 / self.scale) as f32,
        ))
    }

    /// The centre of the node called `label` inside the surface `scope`.
    fn centre_in(&self, scope: &str, role: Role, label: &str) -> Option<(f32, f32)> {
        let scope = self.surface(scope)?;
        let node = self
            .walk(scope)
            .into_iter()
            .filter_map(|id| self.nodes.get(&id))
            .find(|node| node.role() == role && node.label() == Some(label))?;
        let rect = node.bounds()?;
        Some((
            ((rect.x0 + rect.x1) / 2.0 / self.scale) as f32,
            ((rect.y0 + rect.y1) / 2.0 / self.scale) as f32,
        ))
    }

    /// The point `(fx, fy)` of the named node's bounds, in logical window
    /// points.
    fn within(&self, role: Role, label: &str, fx: f32, fy: f32) -> Option<(f32, f32)> {
        let rect = self.named(role, label)?.bounds()?;
        let at =
            |from: f64, to: f64, t: f32| ((from + (to - from) * f64::from(t)) / self.scale) as f32;
        Some((at(rect.x0, rect.x1, fx), at(rect.y0, rect.y1, fy)))
    }

    /// The words of the tooltip showing, if one is: its own label, or the
    /// first label under it.
    fn tooltip(&self) -> Option<String> {
        let tip = self
            .order
            .iter()
            .copied()
            .find(|id| self.nodes[id].role() == Role::Tooltip)?;
        self.walk(tip).into_iter().find_map(|id| {
            let node = self.nodes.get(&id)?;
            node.label().or_else(|| node.value()).map(str::to_string)
        })
    }

    /// Every labelled node of the surface labelled `scope` (none while it is
    /// not shown), in the order assistive technology walks it.
    ///
    /// Tooltips are left out: a tooltip has its own step ([`Step::Tooltip`]).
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
                    // The expected logs carry no disabled state for a text
                    // field.
                    if node.is_disabled() && node.role() != Role::TextInput {
                        " disabled"
                    } else {
                        ""
                    },
                ))
            })
            .collect()
    }

    /// [`Self::walk`], stopping at the icon picker's results: the virtual
    /// grid holds only the cells in view, so the grid is read by pressing
    /// its cells, never listed.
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
        self.order
            .iter()
            .rev()
            .copied()
            .filter(|id| self.nodes[id].label() == Some(label))
            .max_by_key(|id| self.walk(*id).len())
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
                Some((
                    format!("{:?} {label:?}", node.role()),
                    [
                        (r.x0 / s) as f32,
                        (r.y0 / s) as f32,
                        ((r.x1 - r.x0) / s) as f32,
                        ((r.y1 - r.y0) / s) as f32,
                    ],
                ))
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
                let rect = [
                    (r.x0 / s) as f32,
                    (r.y0 / s) as f32,
                    ((r.x1 - r.x0) / s) as f32,
                    ((r.y1 - r.y0) / s) as f32,
                ];
                (rect[2] > 0.0 && rect[3] > 0.0)
                    .then(|| (format!("{:?} {label:?}", node.role()), rect))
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

// ---- the driver ----------------------------------------------------------------

/// A key press in the scripts' syntax: modifiers, then the key.
pub(super) struct Keystroke {
    key: String,
    control: bool,
    alt: bool,
    shift: bool,
    platform: bool,
}

impl Keystroke {
    pub(super) fn parse(source: &str) -> Self {
        let mut stroke = Self {
            key: String::new(),
            control: false,
            alt: false,
            shift: false,
            platform: false,
        };
        for part in source.split('-') {
            match part {
                "ctrl" => stroke.control = true,
                "alt" => stroke.alt = true,
                "shift" => stroke.shift = true,
                "cmd" => stroke.platform = true,
                key => stroke.key = key.to_string(),
            }
        }
        assert!(
            !stroke.key.is_empty(),
            "the keystroke {source:?} names no key"
        );
        stroke
    }

    /// The host's modifier bits (`tangent_gpui.h`).
    fn bits(&self) -> u32 {
        u32::from(self.control)
            | u32::from(self.alt) << 1
            | u32::from(self.shift) << 2
            | u32::from(self.platform) << 3
    }
}

/// The frame's theme for the window's active space, as the root resolves it
/// at rest (no draft, swipe or slide in a script).
fn active_theme(state: &WindowState) -> crate::theme::Theme {
    BROWSER.with(|browser| {
        super::resolved_frame_target_theme(&browser.borrow().spaces, state.active_space_id, None)
    })
}

/// The production frame and a Secant root, driven as the host drives them.
/// Motion is reduced: what the chrome does may not depend on how far an
/// animation got, and the geometry it reports is then the settled one.
pub(super) struct SecantDriver {
    frame: BrowserFrame,
    state: Rc<RefCell<WindowState>>,
    root: Rc<RefCell<OverlayRoot>>,
    size: (f32, f32),
    /// What the root shows, from the window's state and the frame's facts.
    paint: fn(&WindowState, &crate::theme::Theme, &RootFacts) -> OverlayPaint,
    /// The Secant clock as of the last settle: every settle must move it,
    /// as every host frame does in the product.
    clock: f64,
    /// How far settling has fast-forwarded the host clock.
    ahead: f64,
}

impl SecantDriver {
    /// `surface` builds the Secant root's tree from the window's state and
    /// its host bridge.
    pub(super) fn mount(
        seed: fn(&mut WindowState),
        surface: impl Fn(Rc<RefCell<WindowState>>, HostBridge) -> secant::El + 'static,
    ) -> Self {
        anim::set_reduce_motion(true);
        let (frame, state) = test_frame::mount(seed);
        let (tree_state, bridge) = (state.clone(), HostBridge::for_window(state.clone()));
        let root = OverlayRoot::with_tree(move || surface(tree_state.clone(), bridge.clone()));
        Self::attach(frame, state, root, |_, _, _| OverlayPaint::default())
    }

    /// The product's root.
    pub(super) fn mount_product(seed: fn(&mut WindowState)) -> Self {
        anim::set_reduce_motion(true);
        let (frame, state) = test_frame::mount(seed);
        let mut root = OverlayRoot::new(1.0);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        Self::attach(frame, state, root, OverlayPaint::capture)
    }

    /// As the overlay does when it attaches: it takes the frame's shared
    /// cells, and the drag zones are cut from this root's layout from now on.
    fn attach(
        frame: BrowserFrame,
        state: Rc<RefCell<WindowState>>,
        root: OverlayRoot,
        paint: fn(&WindowState, &crate::theme::Theme, &RootFacts) -> OverlayPaint,
    ) -> Self {
        let size = {
            let state = state.borrow();
            (state.width as f32, state.height as f32)
        };
        let root = Rc::new(RefCell::new(root));
        {
            let mut root = root.borrow_mut();
            root.take_over_drag_zones(
                frame.drag_regions.clone(),
                HostBridge::for_window(state.clone()),
            );
            root.take_over_glass(
                frame.overlay_glass.clone(),
                HostBridge::for_window(state.clone()),
            );
            root.take_over_claims(
                frame.surfaces_ui.clone(),
                HostBridge::for_window(state.clone()),
            );
            root.take_over_popup(
                frame.extension_popup_placed.clone(),
                HostBridge::for_window(state.clone()),
            );
        }
        let mut driver = Self {
            frame,
            state,
            root,
            size,
            paint,
            clock: f64::NEG_INFINITY,
            ahead: 0.0,
        };
        anim::hold_frames(true);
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
        self.flush_ticks(true);
    }

    fn flush_ticks(&mut self, advance_motion: bool) {
        for _ in 0..4 {
            self.host_tick(advance_motion);
            if !self.root.borrow().has_requests() {
                return;
            }
        }
        panic!("the Secant chrome kept asking the root across host ticks");
    }

    /// The root's frame facts advance, then the Secant root lays out at the
    /// window's size, as a host tick runs them.
    fn host_tick(&mut self, advance_motion: bool) {
        // What the chrome asked of the root: one dispatch, as
        // `run_overlay_requests` runs them.
        let requests = self.root.borrow_mut().take_requests();
        self.frame.run_root_requests(requests);
        for _ in 0..3 {
            self.frame.advance_unseen();
        }
        let (width, height) = self.size;
        // The theme the root resolved this frame, as the host tick reads it.
        let facts = self.frame.root_facts();
        let theme = self.frame.theme_shared.borrow().clone();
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
        // clock rather than waited out, so the real time the root's own
        // delays read (a prompt's arm delay) is not stretched. Continuous
        // motion is capped at one second.
        let started = self.now();
        while advance_motion && root.ui().animating() && self.now() - started < 1.0 {
            self.ahead += 1.0 / 60.0;
            root.layout(paint.clone(), width, height, self.now());
        }
        // A loading top bar schedules a delayed wake (`Cx::rebuild_at`) for its
        // Reload -> Stop transition instead of running frames while waiting:
        // honour that scheduled wake so the settled state shows Stop.
        if advance_motion
            && paint.top_bar.as_ref().is_some_and(|bar| bar.loading)
            && let Some(wait) = root.ui().wake_in()
            && wait > 0.0
            && self.now() + wait as f64 - started < 1.0
        {
            self.ahead += wait as f64 + 1e-4;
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

    /// A host mouse event (`tangent_gpui_window_handle_mouse`'s arguments);
    /// whether the overlay took it.
    pub(super) fn mouse(
        &mut self,
        kind: u32,
        x: f32,
        y: f32,
        button: u32,
        bits: u32,
        clicks: u32,
    ) -> bool {
        if kind == 4 {
            pointer_left_chrome(&self.state);
        }
        let took = secant_overlay::dispatch(&self.root, |root| {
            root.handle_mouse(kind, x as f64, y as f64, button, bits, clicks, 0.0, 0.0)
        });
        // A click must not turn into a long press because an unrelated
        // loading animation advanced the clock between down and up.
        // A deliberate hold advances time through dwell().
        self.flush_ticks(kind != 0);
        took
    }

    /// A key press and release; whether the overlay took the press.
    pub(super) fn key(&mut self, keystroke: &Keystroke) -> bool {
        let bits = keystroke.bits();
        // What the host sends as `key_char`: the text the key types, the
        // capital under Shift.
        let typed = (keystroke.key.chars().count() == 1
            && !keystroke.platform
            && !keystroke.control)
            .then(|| {
                if keystroke.shift {
                    keystroke.key.to_uppercase()
                } else {
                    keystroke.key.clone()
                }
            });
        let text = typed.as_deref();
        let took = secant_overlay::dispatch(&self.root, |root| {
            root.handle_key(true, &keystroke.key, text, bits)
        });
        secant_overlay::dispatch(&self.root, |root| {
            root.handle_key(false, &keystroke.key, text, bits)
        });
        self.settle();
        took
    }

    pub(super) fn chrome_keyboard(&mut self, held: bool) {
        secant_overlay::dispatch(&self.root, |root| root.set_chrome_keyboard(held));
        self.settle();
    }

    pub(super) fn page_keyboard(&mut self, held: bool) {
        secant_overlay::dispatch(&self.root, |root| root.set_page_keyboard(held));
        self.settle();
    }

    pub(super) fn command(&mut self, command: Command) {
        self.frame.run_command(command);
        self.settle();
    }

    /// Advance one frame on the presentation clock, without settling a spring
    /// or a timed transition before a test can observe it.
    pub(super) fn motion_frame(
        &mut self,
        dt: f64,
        update: impl FnOnce(&mut WindowState, &mut secant::Ui),
    ) {
        let mut root = self.root.borrow_mut();
        root.ui().set_reduced_motion(false);
        update(&mut self.state.borrow_mut(), root.ui());
        let theme = self.frame.theme_shared.borrow().clone();
        let paint = (self.paint)(&self.state.borrow(), &theme, &self.frame.root_facts());
        let now = root.ui().now() + dt;
        let _guard = DispatchGuard::enter();
        root.layout(paint, self.size.0, self.size.1, now);
    }

    pub(super) fn host(&mut self, push: fn(&mut WindowState)) {
        push(&mut self.state.borrow_mut());
        self.settle();
    }

    /// A host fact that lands on the root frame.
    pub(super) fn push_frame(&mut self, push: FramePush) {
        {
            let _guard = DispatchGuard::enter();
            push(&mut self.frame);
        }
        self.settle();
    }

    /// The pointer rests for `ms` on the clock tooltips run on.
    pub(super) fn dwell(&mut self, ms: u64) {
        self.ahead += ms as f64 / 1000.0;
        self.settle();
    }

    /// Time passes for the root's animation clocks.
    fn clock(&mut self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        anim::hold_frames(false);
        self.settle();
        anim::hold_frames(true);
    }

    /// A scroll event at a point; whether the chrome took it.
    pub(super) fn scroll(&mut self, kind: u32, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        let took = secant_overlay::dispatch(&self.root, |root| {
            root.handle_mouse(kind, x as f64, y as f64, 0, 0, 0, dx as f64, dy as f64)
        });
        self.settle();
        took
    }

    fn clipboard(&mut self) -> Option<String> {
        super::pasteboard::read()
    }

    /// The frame facts the root publishes, one per line.
    fn facts(&mut self) -> Vec<String> {
        self.frame.frame_fact_lines()
    }

    /// The window's width, logical points.
    fn width(&mut self) -> f32 {
        self.state.borrow().width as f32
    }

    /// Where the element keyed `key` was last laid out.
    /// What the Secant root has built and kept so far.
    pub(super) fn stats(&mut self) -> secant::Stats {
        self.root.borrow_mut().ui().stats()
    }

    /// Everything on the screen, to tell two states apart.
    pub(super) fn drawn(&mut self) -> String {
        format!("{:?}", self.root.borrow_mut().ui().scene().prims)
    }

    pub(super) fn rect_of_key(&mut self, key: &str) -> Option<[f32; 4]> {
        self.root.borrow_mut().ui().rect_of_key(key)
    }

    /// The key of the control that has the keyboard.
    pub(super) fn focused_key(&mut self) -> String {
        self.root
            .borrow_mut()
            .ui()
            .focused_key()
            .unwrap_or_default()
            .to_string()
    }

    pub(super) fn focus_key(&mut self, key: &str) -> bool {
        let found = self.root.borrow_mut().ui().focus_key(key);
        self.settle();
        found
    }

    /// The window takes a new size.
    pub(super) fn resize(&mut self, width: f32, height: f32) {
        self.size = (width, height);
        {
            let mut state = self.state.borrow_mut();
            state.width = width.into();
            state.height = height.into();
        }
        self.settle();
    }

    /// Whether the Secant tree is following Reduce Motion.
    pub(super) fn tree_reduces_motion(&mut self) -> bool {
        self.root.borrow_mut().ui().reduced_motion()
    }

    /// The whole accessibility tree, as the platform adapter gets it.
    pub(super) fn tree(&mut self) -> TreeUpdate {
        let mut root = self.root.borrow_mut();
        secant::a11y::Bridge::new().full(root.ui())
    }

    /// A screen reader's click on the node `role` and `label` name.
    pub(super) fn a11y_click(&mut self, role: Role, label: &str) {
        self.a11y_act(role, label, secant::a11y::accesskit::Action::Click);
    }

    /// A screen reader moving focus to the node `role` and `label` name.
    pub(super) fn a11y_focus(&mut self, role: Role, label: &str) {
        self.a11y_act(role, label, secant::a11y::accesskit::Action::Focus);
    }

    /// What the window's state says now.
    pub(super) fn read<T>(&self, read: impl FnOnce(&WindowState) -> T) -> T {
        read(&self.state.borrow())
    }

    fn a11y_act(&mut self, role: Role, label: &str, action: secant::a11y::accesskit::Action) {
        let handled = secant_overlay::dispatch(&self.root, |root| {
            let mut bridge = secant::a11y::Bridge::new();
            let tree = bridge.full(root.ui());
            let target_node = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == role && node.label() == Some(label))
                .unwrap_or_else(|| panic!("no {role:?} {label:?} to press"))
                .0;
            let request = secant::a11y::accesskit::ActionRequest {
                action,
                target_tree: secant::a11y::accesskit::TreeId::ROOT,
                target_node,
                data: None,
            };
            bridge.act(root.ui(), &request).yes()
        });
        assert!(handled, "{role:?} {label:?} did not take the {action:?}");
        self.settle();
    }

    pub(super) fn a11y(&mut self) -> A11y {
        let mut root = self.root.borrow_mut();
        A11y::new(secant::a11y::Bridge::new().full(root.ui()), 1.0)
    }

    fn model(&mut self) -> SidebarModel {
        SidebarModel::capture(&self.state.borrow())
    }
}

/// Each script leaves nothing behind for the next: its events, and the
/// thread's motion setting.
impl Drop for SecantDriver {
    fn drop(&mut self) {
        take_events();
        anim::hold_frames(false);
        anim::set_reduce_motion(false);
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
    transient_open: bool,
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
            match parsed["type"].as_str() {
                Some("transient_ui_opened") => self.transient_open = true,
                Some("transient_ui_closed") => self.transient_open = false,
                _ => {}
            }
            if parsed["type"] == "theme_backdrop" {
                continue;
            }
            if parsed["type"] == "site_menu_glass" {
                let rect = ["x", "y", "w", "h"].map(|k| parsed[k].as_f64().unwrap_or(0.0) as f32);
                let glass = (parsed["visible"] == true).then_some(rect);
                if glass.is_some() != self.glass.is_some() {
                    log.push(format!(
                        "  glass {}",
                        if glass.is_some() { "shown" } else { "hidden" }
                    ));
                }
                self.glass = glass;
                continue;
            }
            if parsed["type"] == "input_claims" {
                let claims: Vec<[f32; 4]> = parsed["zones"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|zone| {
                        ["x", "y", "w", "h"].map(|k| zone[k].as_f64().unwrap_or(0.0) as f32)
                    })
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
                if let Some(anchor) = parsed
                    .as_object_mut()
                    .and_then(|event| event.remove("anchor"))
                    .filter(|anchor| anchor.is_object())
                {
                    self.anchor = Some(
                        ["x", "y", "w", "h"].map(|k| anchor[k].as_f64().unwrap_or(0.0) as f32),
                    );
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
                log.push(format!(
                    "  zones {}",
                    if present { "present" } else { "cleared" }
                ));
                self.present = present;
            }
        }
        // Check the host-visible facts after each batch, independent of
        // which popup produced them or what its expected log says.
        assert!(
            !(self.transient_open && self.present),
            "transient UI left drag zones active: {log:#?}"
        );
    }

    fn contains(&self, (x, y): (f32, f32)) -> bool {
        self.rects
            .iter()
            .any(|[zx, zy, zw, zh]| x >= *zx && x < zx + zw && y >= *zy && y < zy + zh)
    }

    /// Where the page-info surface's anchor sits, as relations: on the site
    /// marker, the marker inside the address group, and the group centred
    /// between the navigation and the page clusters.
    fn anchored(&mut self, a11y: &A11y, log: &mut Vec<String>) {
        let Some([ax, ay, aw, ah]) = self.anchor.take() else {
            return;
        };
        let rect = |role, label| {
            a11y.named(role, label)
                .and_then(|node| node.bounds())
                .map(|r| {
                    let scale = a11y.scale;
                    [
                        (r.x0 / scale) as f32,
                        (r.y0 / scale) as f32,
                        ((r.x1 - r.x0) / scale) as f32,
                        ((r.y1 - r.y0) / scale) as f32,
                    ]
                })
        };
        let Some([mx, my, mw, mh]) = rect(Role::Button, "Site information") else {
            log.push("  anchor: no site marker".into());
            return;
        };
        // A point of slack: an anchor is rounded to whole points.
        let on = (ax - mx).abs() <= 1.0
            && (ay - my).abs() <= 1.0
            && (ax + aw - mx - mw).abs() <= 1.0
            && (ay + ah - my - mh).abs() <= 1.0;
        log.push(if on {
            "  anchor on the site marker".to_string()
        } else {
            format!(
                "  anchor off the site marker: anchor {:?}, marker {:?}",
                [ax, ay, aw, ah],
                [mx, my, mw, mh]
            )
        });
        // The group: the address and its copy control (the marker aside).
        let group: Vec<[f32; 4]> = [
            rect(Role::Button, "Copy link"),
            rect(Role::TextInput, "Address"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let (left, right) = group
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, r), [x, _, w, _]| {
                (l.min(*x), r.max(x + w))
            });
        let inside = !group.is_empty() && mx >= left - 0.5 && mx + mw <= right + 0.5;
        log.push(format!(
            "  marker {} the address group",
            if inside { "inside" } else { "outside" }
        ));
        // Centred on the Navigation toolbar strip (within 4 points): the URL
        // pill sits optically dead-center regardless of unequal left/right
        // button counts.
        let strip_center = rect(Role::Toolbar, "Navigation").map(|[x, _, w, _]| x + w / 2.0);
        let (left, right) = (left.min(mx), right.max(mx + mw));
        let centred = match strip_center {
            Some(mid) => ((left + right) / 2.0 - mid).abs() <= 4.0,
            None => false,
        };
        log.push(format!(
            "  address group {}",
            if centred {
                "centred between the clusters"
            } else {
                "off centre"
            }
        ));
    }

    /// Where the popup's page was placed: its size, top and radius exactly,
    /// and its panel's right edge as what it hangs from. A button's x is the
    /// look's (text widths), so the edge is logged as on that button, or as
    /// its inset from the window's edge (the site menu's slot).
    fn popup_placed(&mut self, a11y: &A11y, width: f32, log: &mut Vec<String>) {
        let Some(([x, y, w, h], radius)) = self.placed.take() else {
            return;
        };
        let inset = super::extension_popup::PAGE_INSET;
        let right = x + w + inset;
        let button = a11y
            .named(Role::Button, "Translate")
            .and_then(|node| node.bounds())
            .map(|r| (r.x1 / a11y.scale) as f32);
        let hangs = match button {
            Some(edge) if (edge - right).abs() <= 1.0 => "on the Translate button".to_string(),
            _ => format!("{} from the window's edge", width - right),
        };
        log.push(format!(
            "  popup page {w}x{h} at y {y}, radius {radius}, panel's right edge {hangs}"
        ));
    }

    /// A new step: its alignment taps are logged afresh.
    fn step(&mut self) {
        self.aligned = false;
    }

    /// A line when the glass shown holds none of the labelled controls:
    /// it is not on its panel. Like the zones, the glass is logged by what
    /// it does, not its rect (a panel's size is the look's).
    fn glass_on_panel(&self, a11y: &A11y, log: &mut Vec<String>) {
        let Some([gx, gy, gw, gh]) = self.glass else {
            return;
        };
        let holds = |[x, y, w, h]: [f32; 4]| {
            x >= gx - 0.5 && y >= gy - 0.5 && x + w <= gx + gw + 0.5 && y + h <= gy + gh + 0.5
        };
        // A panel with no control of its own (the extension popup's glass,
        // around a page the host shows) is known by its dialog, whose
        // hairline border the glass lies just inside.
        let holds_dialog = |[x, y, w, h]: [f32; 4]| {
            x >= gx - 1.5 && y >= gy - 1.5 && x + w <= gx + gw + 1.5 && y + h <= gy + gh + 1.5
        };
        if !a11y.controls().into_iter().any(|(_, rect)| holds(rect))
            && !a11y
                .dialogs()
                .into_iter()
                .any(|(_, rect)| holds_dialog(rect))
        {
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
            let held = self.claims.iter().any(|[x, y, w, h]| {
                cx >= x - SLACK
                    && cy >= y - SLACK
                    && cx + cw <= x + w + SLACK
                    && cy + ch <= y + h + SLACK
            });
            if !held {
                log.push(format!("  outside the claims: {control}"));
            }
        }
        for (control, [cx, cy, cw, ch]) in a11y.controls() {
            // Never in a passing log, so its geometry is only a diagnosis.
            if let Some(zone) = self.rects.iter().find(|[zx, zy, zw, zh]| {
                cx < zx + zw && *zx < cx + cw && cy < zy + zh && *zy < cy + ch
            }) {
                log.push(format!(
                    "  zone covers {control}: zone {zone:?}, control {:?}",
                    [cx, cy, cw, ch]
                ));
            }
        }
    }
}

/// Run `script` into `driver`; the log, one fact per line.
pub(super) fn run(driver: &mut SecantDriver, script: &Script) -> Vec<String> {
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
        let press = |driver: &mut SecantDriver,
                     took: &mut Vec<String>,
                     zones: &Zones,
                     at: (f32, f32),
                     button: u32,
                     bits: u32| {
            if zones.contains(at) {
                took.push("in a drag zone".into());
            }
            took.push(format!(
                "down {}",
                driver.mouse(0, at.0, at.1, button, bits, 1)
            ));
            took.push(format!(
                "up {}",
                driver.mouse(1, at.0, at.1, button, bits, 1)
            ));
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
            Step::Exit => took.push(format!(
                "exit {}",
                driver.mouse(4, pointer.0, pointer.1, u32::MAX, 0, 0)
            )),
            Step::Key(keys) => {
                let keystroke = Keystroke::parse(keys);
                took.push(format!("key {}", driver.key(&keystroke)));
            }
            Step::ChromeKeyboard(held) => driver.chrome_keyboard(*held),
            Step::Command(command) => driver.command(*command),
            Step::Host(_, push) => driver.host(*push),
            Step::Frame(_, push) => driver.push_frame(*push),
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
            Step::Scroll(kind, dx, dy) => took.push(format!(
                "scroll {}",
                driver.scroll(*kind, pointer.0, pointer.1, *dx, *dy)
            )),
            Step::Moved(role, label) => match (
                at_mount.centre(*role, label),
                driver.a11y().centre(*role, label),
            ) {
                // To two points: a fractional offset is snapped to the pixel,
                // and a wrong travel is far more.
                (Some(from), Some(to)) => {
                    let near = |v: f32| (v / 2.0).round() * 2.0 + 0.0;
                    log.push(format!(
                        "  moved {}, {}",
                        near(to.0 - from.0),
                        near(to.1 - from.1)
                    ));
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
        log.extend(
            model
                .iter()
                .filter(|line| !next.contains(line))
                .map(|line| format!("  model - {line}")),
        );
        log.extend(
            next.iter()
                .filter(|line| !model.contains(line))
                .map(|line| format!("  model + {line}")),
        );
        model = next;
        let next = a11y.names(script.scope);
        log.extend(
            names
                .iter()
                .filter(|line| !next.contains(line))
                .map(|line| format!("  names - {line}")),
        );
        log.extend(
            next.iter()
                .filter(|line| !names.contains(line))
                .map(|line| format!("  names + {line}")),
        );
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
fn aim(driver: &mut SecantDriver, at: &At) -> Option<(f32, f32)> {
    let locate = |driver: &mut SecantDriver| match at {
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
/// agree. Within a step:
///
/// * the same lines, each as many times;
/// * events, model changes, focus and every other line in the same order;
/// * the window geometry reports (`zones`, `claims`, `glass`) each in their
///   own order, but free to sit anywhere among the rest: when one is pushed
///   relative to an event depends on when the chrome paints;
/// * `names` free to come in any order: it is the accessibility walk, whose
///   order depends on how the tree is built.
pub(super) fn diff(expected: &[String], actual: &[String]) -> Option<String> {
    const GEOMETRY: [&str; 3] = ["zones", "claims", "glass"];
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
    fn kind(line: &str) -> &str {
        line.trim_start().split(' ').next().unwrap_or("")
    }
    /// The lines of `from` that `other` does not have, counting repeats.
    fn unmatched<'a>(from: &[&'a str], other: &[&str]) -> Vec<&'a str> {
        let mut left = other.to_vec();
        from.iter()
            .copied()
            .filter(
                |line| match left.iter().position(|candidate| candidate == line) {
                    Some(at) => {
                        left.swap_remove(at);
                        false
                    }
                    None => true,
                },
            )
            .collect()
    }
    let of_kind = |lines: &[&'_ str], wanted: &str| -> Vec<String> {
        lines
            .iter()
            .filter(|line| kind(line) == wanted)
            .map(|line| line.to_string())
            .collect()
    };
    let ordered = |lines: &[&'_ str]| -> Vec<String> {
        lines
            .iter()
            .filter(|line| kind(line) != "names" && !GEOMETRY.contains(&kind(line)))
            .map(|line| line.to_string())
            .collect()
    };
    let (expected, actual) = (blocks(expected), blocks(actual));
    let mut report = String::new();
    for index in 0..expected.len().max(actual.len()) {
        let (head, want) = expected
            .get(index)
            .map_or(("<none>", &[][..]), |(head, lines)| (*head, &lines[..]));
        let (got_head, got) = actual
            .get(index)
            .map_or(("<none>", &[][..]), |(head, lines)| (*head, &lines[..]));
        let mut block = String::new();
        if head != got_head {
            block.push_str(&format!("  expected `{head}`, ran `{got_head}`\n"));
        }
        let (missing, extra) = (unmatched(want, got), unmatched(got, want));
        for line in &missing {
            block.push_str(&format!("  - {}\n", line.trim_start()));
        }
        for line in &extra {
            block.push_str(&format!("  + {}\n", line.trim_start()));
        }
        if missing.is_empty() && extra.is_empty() {
            if ordered(want) != ordered(got) {
                block.push_str(&format!(
                    "  out of order:\n    expected {:#?}\n    ran {:#?}\n",
                    ordered(want),
                    ordered(got)
                ));
            }
            for geometry in GEOMETRY {
                if of_kind(want, geometry) != of_kind(got, geometry) {
                    block.push_str(&format!("  {geometry} out of order\n"));
                }
            }
        }
        if !block.is_empty() {
            report.push_str(&format!("{head}\n{block}"));
        }
    }
    (!report.is_empty()).then_some(report)
}

fn expected_path(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/frame/behaviour_gate/expected")
        .join(format!("{name}.txt"))
}

/// The checked-in log `script` must produce.
pub(super) fn expected(name: &str) -> Option<Vec<String>> {
    read_log(&expected_path(name))
}

fn read_log(path: &std::path::Path) -> Option<Vec<String>> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.lines().map(str::to_string).collect())
}

/// The log `name` is held to in this build.
pub(super) fn held_to(name: &str) -> Option<Vec<String>> {
    let mut want = expected(name)?;
    // The fixtures record a build without a configured sync service.
    // Check the additional row at its exact position in enabled builds.
    if name.starts_with("command_bar_") && crate::commands::ServicePage::Account.url().is_some() {
        let add = want
            .iter()
            .position(|line| line == r#"  names + ListItem "Send Feedback""#)?;
        want.insert(add, r#"  names + ListItem "Tangent Account""#.into());
        let remove = want
            .iter()
            .position(|line| line == r#"  names - ListItem "Send Feedback""#)?;
        want.insert(remove, r#"  names - ListItem "Tangent Account""#.into());
    }
    Some(want)
}

// ---- the sidebar's scripts -----------------------------------------------------------

#[test]
fn history_menu_takes_the_sidebar_drag_strip_until_dismissed() {
    let mut cx = SecantDriver::mount_product(|state| {
        let mut active = tab(1, "Example");
        active.can_go_back = true;
        active.can_go_forward = true;
        state.can_go_back = true;
        state.can_go_forward = true;
        state.url_text = active.url.clone();
        state.tabs = vec![active];
        state.active_tab_id = Some(key(1));
        state.sidebar_url_bar = true;
        state.sidebar_width = 324.0.into();
    });
    let zones = |cx: &SecantDriver| cx.frame.drag_regions.borrow().last_sent.clone().unwrap();
    let before = zones(&cx);
    let strip = before
        .iter()
        .find(|z| z.y == 0.0 && z.x < 324.0)
        .expect("sidebar drag strip");
    let (px, py) = (strip.x + strip.w / 2.0, strip.y + strip.h / 2.0);
    for button in ["sidebar-back", "sidebar-forward"] {
        let [x, y, w, h] = cx.rect_of_key(button).unwrap();
        for kind in [0, 1] {
            cx.mouse(kind, x + w / 2.0, y + h / 2.0, 1, 0, 1);
        }
        assert!(zones(&cx).is_empty(), "even while waiting for Chromium");
        cx.host(|state| {
            let history = &mut state.back_history;
            let request = history.menu.as_ref().unwrap().request;
            assert!(history.receive(request, r#"[{"id":50,"title":"Earlier"}]"#));
        });
        assert!(cx.rect_of_key("back-history-menu").is_some());
        assert!(zones(&cx).is_empty());
        take_events();
        for kind in [0, 1] {
            cx.mouse(kind, px, py, 0, 0, 1);
        }
        assert!(cx.rect_of_key("back-history-menu").is_none());
        assert_eq!(zones(&cx), before);
        let events = take_events();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.contains("transient_ui_closed"))
                .count(),
            1
        );
        assert!(!events.iter().any(|e| e.contains("nav_")));
    }
}

#[test]
fn site_menu_stays_open_when_right_clicking_an_extension() {
    for sidebar_url_bar in [false, true] {
        let mut cx = SecantDriver::mount_product(|state| {
            let active = tab(1, "Example");
            state.url_text = active.url.clone();
            state.tabs = vec![active];
            state.active_tab_id = Some(key(1));
            state.sidebar_width = 324.0.into();
            state.extension_actions = vec![crate::state::ExtensionAction {
                id: "ublock".into(),
                title: "uBlock Origin".into(),
                badge: "5".into(),
                icon_png: None,
                pinned: false,
            }];
        });
        cx.state.borrow_mut().sidebar_url_bar = sidebar_url_bar;
        cx.settle();
        let zones = |cx: &SecantDriver| cx.frame.drag_regions.borrow().last_sent.clone().unwrap();
        let before = zones(&cx);

        cx.frame
            .run_root_requests(vec![super::secant_sidebar::RootRequest::ToggleSiteMenu]);
        cx.settle();
        assert!(cx.rect_of_key("site-menu").is_some());
        assert!(zones(&cx).is_empty());
        take_events();

        // Right-clicking an extension tile requests its native context menu
        // while keeping the site menu mounted and open.
        let [x, y, w, h] = cx.rect_of_key("site-ext-ublock").expect("extension tile");
        cx.mouse(0, x + w / 2.0, y + h / 2.0, 1, 0, 1);
        let events = take_events();
        assert!(
            events
                .iter()
                .any(|e| e == r#"{"type":"extension_context_requested","id":"ublock"}"#),
            "sidebar_url_bar={sidebar_url_bar}: {events:?}"
        );
        assert!(
            !events.iter().any(|e| e.contains("transient_ui_closed")),
            "sidebar_url_bar={sidebar_url_bar}: {events:?}"
        );
        assert!(cx.rect_of_key("site-menu").is_some());
        assert!(zones(&cx).is_empty());

        // Pinning from the native context menu updates in place and leaves the menu open.
        cx.host(|state| state.extension_actions[0].pinned = true);
        assert!(cx.rect_of_key("site-menu").is_some());
        assert!(cx.frame.site_menu_projection().unwrap().extensions[0].1);

        // Dismissing the native context menu (offscreen release + exit) keeps the site menu open.
        cx.mouse(1, -1.0, -1.0, 0, 0, 1);
        cx.mouse(3, -1.0, -1.0, u32::MAX, 0, 0);
        assert!(cx.rect_of_key("site-menu").is_some());
        assert!(zones(&cx).is_empty());

        // Clicking outside dismisses the site menu cleanly afterwards.
        take_events();
        cx.mouse(0, 700.0, 500.0, 0, 0, 1);
        cx.mouse(1, 700.0, 500.0, 0, 0, 1);
        assert!(cx.rect_of_key("site-menu").is_none());
        let after_pin = zones(&cx);
        assert!(!after_pin.is_empty());
        if sidebar_url_bar {
            assert_eq!(after_pin, before);
        }
        assert!(
            take_events()
                .iter()
                .any(|e| e.contains("transient_ui_closed"))
        );

        // Reopen, right-click again, and verify that ending the host's site controls
        // session (Options / Manage / Remove) closes the site menu.
        cx.frame
            .run_root_requests(vec![super::secant_sidebar::RootRequest::ToggleSiteMenu]);
        cx.settle();
        take_events();
        let [x, y, w, h] = cx.rect_of_key("site-ext-ublock").expect("extension tile");
        cx.mouse(0, x + w / 2.0, y + h / 2.0, 1, 0, 1);
        assert!(cx.rect_of_key("site-menu").is_some());
        take_events();
        cx.host(|state| state.site_controls_ended += 1);
        assert!(cx.rect_of_key("site-menu").is_none());
        assert_eq!(zones(&cx), after_pin);
        assert!(
            take_events()
                .iter()
                .any(|e| e.contains("transient_ui_closed"))
        );
    }
}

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
        can_go_back: false,
        can_go_forward: false,
        security_level: Default::default(),
        url_bar_color: None,
        split_stacked: false,
        in_other_window: false,
        split_group: 0,
        space_id: SPACE,
    }
}

fn saved(n: u128, title: &str, depth: u8) -> SavedTab {
    SavedTab {
        target: SavedTarget::new(
            ProfileKey::new("Default"),
            SPACE,
            Uuid::from_u128(0x1000 + n),
        ),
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
        split_layout: None,
        folder_open: false,
    }
}

/// Two spaces; favourites Docs (unbound) and Mail (bound to a live tab);
/// Saved: Notes (bound), folder Reading holding Paper and Essay; Today:
/// Alpha, Beta (active), Gamma (audible).
pub(super) fn sidebar_seed(state: &mut WindowState) {
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        let home = Space {
            host_bound: true,
            id: HOME,
            name: "Home".into(),
            icon: String::new(),
            profile_id: "Default".into(),
            theme: SpaceTheme::default_dark(),
        };
        browser.spaces.push(home);
    });
    let mut gamma = tab(3, "Gamma");
    gamma.is_audible = true;
    state.tabs = vec![
        tab(1, "Alpha"),
        tab(2, "Beta"),
        gamma,
        tab(10, "Mail"),
        tab(11, "Notes"),
    ];
    let mut docs = saved(1, "Docs", 0);
    docs.is_favorite = true;
    let mut mail = saved(2, "Mail", 0);
    (mail.is_favorite, mail.favorite_index, mail.tab_key) = (true, 1, Some(key(10)));
    let mut notes = saved(3, "Notes", 0);
    notes.tab_key = Some(key(11));
    let mut reading = saved(4, "Reading", 0);
    reading.is_folder = true;
    reading.folder_open = true;
    state.saved_tabs = vec![
        docs,
        mail,
        notes,
        reading,
        saved(5, "Paper", 1),
        saved(6, "Essay", 1),
    ];
    state.active_tab_id = Some(key(2));
}

fn selection_events() -> Vec<serde_json::Value> {
    take_events()
        .iter()
        .map(|event| serde_json::from_str(event).unwrap())
        .collect()
}

fn selection_click(driver: &mut SecantDriver, name: &'static str, button: u32, bits: u32) {
    let (x, y) = aim(driver, &At::Named(Role::Tab, name)).expect("visible tab row");
    driver.mouse(0, x, y, button, bits, 1);
    driver.mouse(1, x, y, button, bits, 1);
}

fn selected_rows(driver: &mut SecantDriver) -> Vec<String> {
    let model = driver.model();
    model
        .favorites
        .iter()
        .chain(model.saved.iter().map(|row| &row.entry))
        .chain(&model.today)
        .filter(|entry| entry.multi_selected)
        .map(|entry| entry.title.clone())
        .collect()
}

#[test]
fn sidebar_command_click_toggles_without_activating_and_plain_click_clears() {
    let mut driver = SecantDriver::mount_product(sidebar_seed);
    selection_events();
    selection_click(&mut driver, "Alpha", 0, 8);
    assert_eq!(selected_rows(&mut driver), ["Alpha", "Beta"]);
    selection_click(&mut driver, "Gamma", 0, 8);
    assert_eq!(selected_rows(&mut driver), ["Alpha", "Beta", "Gamma"]);
    selection_click(&mut driver, "Beta", 0, 8);
    assert_eq!(selected_rows(&mut driver), ["Alpha", "Gamma"]);
    assert!(
        !selection_events()
            .iter()
            .any(|event| event["type"] == "tab_selected")
    );

    selection_click(&mut driver, "Gamma", 0, 0);
    assert!(selected_rows(&mut driver).is_empty());
    assert!(
        selection_events()
            .iter()
            .any(|event| event["type"] == "tab_selected"
                && event["target"]["tab_id"] == key(3).uuid().to_string())
    );
}

#[test]
fn sidebar_option_and_shift_click_select_ranges_and_escape_clears() {
    let mut driver = SecantDriver::mount_product(sidebar_seed);
    selection_click(&mut driver, "Alpha", 0, 4);
    assert_eq!(selected_rows(&mut driver), ["Alpha", "Beta"]);
    selection_click(&mut driver, "Gamma", 0, 2);
    assert_eq!(selected_rows(&mut driver), ["Beta", "Gamma"]);

    selection_click(&mut driver, "Notes", 0, 8);
    selection_click(&mut driver, "Essay", 0, 2);
    assert_eq!(selected_rows(&mut driver), ["Notes", "Paper", "Essay"]);
    selection_click(&mut driver, "Paper", 0, 4);
    assert_eq!(selected_rows(&mut driver), ["Notes", "Paper"]);
    assert!(driver.key(&Keystroke::parse("escape")));
    assert!(selected_rows(&mut driver).is_empty());

    selection_click(&mut driver, "Essay", 0, 2);
    driver.chrome_keyboard(false);
    assert!(secant_overlay::dispatch(&driver.root, |root| {
        root.handle_key(true, "tab-selection-escape", None, 0)
    }));
    driver.settle();
    assert!(selected_rows(&mut driver).is_empty());
}

#[test]
fn sidebar_selection_context_uses_visible_order_and_clears_outside() {
    let mut driver = SecantDriver::mount_product(sidebar_seed);
    selection_click(&mut driver, "Alpha", 0, 8);
    selection_click(&mut driver, "Essay", 0, 8);
    selection_events();
    selection_click(&mut driver, "Alpha", 1, 0);
    let event = selection_events()
        .into_iter()
        .find(|event| event["type"] == "multi_tab_context_requested")
        .unwrap();
    assert_eq!(event["space_id"], SPACE.to_string());
    assert_eq!(event["targets"][0]["kind"], "saved");
    assert_eq!(
        event["targets"][0]["target"]["saved_id"],
        Uuid::from_u128(0x1006).to_string()
    );
    assert_eq!(
        event["targets"][1]["target"]["tab_id"],
        key(1).uuid().to_string()
    );
    assert_eq!(
        event["targets"][2]["target"]["tab_id"],
        key(2).uuid().to_string()
    );
    assert_eq!(
        event["below"][0]["target"]["tab_id"],
        key(3).uuid().to_string()
    );
    assert_eq!(selected_rows(&mut driver), ["Essay", "Alpha", "Beta"]);

    selection_click(&mut driver, "Gamma", 1, 0);
    assert!(selected_rows(&mut driver).is_empty());
    assert!(
        selection_events()
            .iter()
            .any(|event| event["type"] == "tab_context_requested")
    );

    selection_click(&mut driver, "Notes", 0, 8);
    selection_click(&mut driver, "Paper", 0, 8);
    selection_click(&mut driver, "Essay", 1, 0);
    assert!(selected_rows(&mut driver).is_empty());
    assert!(
        selection_events()
            .iter()
            .any(|event| event["type"] == "saved_tab_context_requested")
    );
}

#[test]
fn sidebar_favorite_selection_uses_grid_order_and_stays_out_of_saved_ranges() {
    let mut driver = SecantDriver::mount_product(sidebar_seed);
    selection_events();
    selection_click(&mut driver, "Mail", 0, 2);
    selection_click(&mut driver, "Docs", 0, 8);
    assert_eq!(selected_rows(&mut driver), ["Docs", "Mail"]);
    assert!(selection_events().is_empty());
    selection_click(&mut driver, "Mail", 1, 0);
    let events = selection_events();
    let menu = events
        .iter()
        .find(|event| event["type"] == "multi_tab_context_requested")
        .unwrap();
    assert_eq!(menu["targets"].as_array().unwrap().len(), 2);
    for (index, target) in menu["targets"].as_array().unwrap().iter().enumerate() {
        assert_eq!(target["kind"], "saved");
        assert_eq!(
            target["target"]["saved_id"],
            Uuid::from_u128(0x1001 + index as u128).to_string()
        );
    }
    selection_click(&mut driver, "Paper", 0, 2);
    assert_eq!(selected_rows(&mut driver), ["Paper"]);
    selection_click(&mut driver, "Docs", 0, 2);
    selection_click(&mut driver, "Mail", 0, 8);
    assert_eq!(selected_rows(&mut driver), ["Docs", "Mail"]);
    assert!(
        !selection_events()
            .iter()
            .any(|event| event["type"] == "favorite_demoted")
    );
    assert!(driver.key(&Keystroke::parse("escape")));
    assert!(selected_rows(&mut driver).is_empty());
}

#[test]
fn sidebar_selection_prunes_closed_rows_and_clears_on_space_change() {
    let mut driver = SecantDriver::mount_product(sidebar_seed);
    selection_click(&mut driver, "Alpha", 0, 8);
    driver.host(|state| {
        state.tabs.retain(|tab| tab.key != key(1));
        state.prune_tab_selection();
    });
    assert_eq!(selected_rows(&mut driver), ["Beta"]);
    driver.host(|state| {
        crate::apply_active_space_projection(state, Some(HOME));
        crate::apply_active_space_projection(state, Some(SPACE));
    });
    assert!(selected_rows(&mut driver).is_empty());
}

fn tabbed(role: Role, label: &'static str) -> At {
    At::Named(role, label)
}

pub(super) fn sidebar_scripts() -> Vec<Script> {
    use Role::{Button, Tab as T};
    use Step::*;
    let s = |name, steps| Script {
        name,
        seed: sidebar_seed,
        scope: "Sidebar",
        steps,
    };
    vec![
        s(
            "today_select_close",
            vec![
                Click(tabbed(T, "Gamma")),
                Host("Gamma is displayed", |state| {
                    state.active_tab_id = Some(key(3))
                }),
                Click(tabbed(Button, "Close Alpha")),
            ],
        ),
        s(
            "today_mute_context",
            vec![
                Click(tabbed(Button, "Mute Gamma")),
                RightClick(tabbed(T, "Beta")),
                Key("escape"),
            ],
        ),
        s(
            "new_tab",
            vec![Click(tabbed(Button, "New Tab")), Key("escape")],
        ),
        s(
            "favorites",
            vec![
                Click(tabbed(T, "Docs")),
                CmdClick(tabbed(T, "Mail")),
                Click(tabbed(T, "Mail")),
            ],
        ),
        s(
            "saved_rows",
            vec![
                Click(tabbed(T, "Notes")),
                RightClick(tabbed(T, "Notes")),
                Hover(tabbed(T, "Notes")),
                Click(tabbed(Button, "Unload Notes")),
            ],
        ),
        s(
            "folder",
            vec![
                Click(tabbed(Button, "Reading")),
                Click(tabbed(Button, "Reading")),
                RightClick(tabbed(Button, "Reading")),
            ],
        ),
        // At Gamma's top edge: its middle band, held, is a split
        // (`today_drag_split`).
        s(
            "today_drag_reorder",
            vec![Drag(tabbed(T, "Alpha"), At::Within(T, "Gamma", 0.5, 0.15))],
        ),
        s(
            "today_drag_split",
            vec![Drag(tabbed(T, "Alpha"), tabbed(T, "Gamma"))],
        ),
        s(
            "today_drag_to_saved",
            vec![Drag(tabbed(T, "Gamma"), tabbed(T, "Notes"))],
        ),
        s(
            "spaces",
            vec![
                Click(tabbed(T, "Home")),
                RightClick(tabbed(T, "Work")),
                Click(tabbed(Button, "New Space")),
            ],
        ),
        s("keyboard_walk", {
            let mut steps = vec![ChromeKeyboard(true)];
            steps.extend(std::iter::repeat_n(Key("tab"), 15));
            steps.extend([Key("enter"), Key("shift-tab"), Key("space"), Key("escape")]);
            steps
        }),
        s(
            "commands",
            vec![
                Command(crate::commands::Command::NextTab),
                Command(crate::commands::Command::PreviousTab),
                Command(crate::commands::Command::SelectTab(
                    crate::commands::Ordinal::Nth(1),
                )),
                Command(crate::commands::Command::ToggleSidebar),
            ],
        ),
        s(
            "regions",
            vec![
                Click(At::Point("page centre", 800.0, 450.0)),
                Click(At::Point("sidebar below the rows", 120.0, 820.0)),
                Click(At::Point("top bar gap", 700.0, 20.0)),
                Exit,
            ],
        ),
        s(
            "peek_exit",
            vec![
                Host("sidebar auto-hidden and peeked", |state| {
                    state.sidebar_autohide = true;
                    state.sidebar_peek = true;
                }),
                Hover(At::Point("over the peeked sidebar", 100.0, 300.0)),
                Exit,
            ],
        ),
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
    let s = |name, steps| Script {
        name,
        seed: page_seed,
        scope: "Navigation",
        steps,
    };
    let p = |name, steps| Script {
        name,
        seed: parts_seed,
        scope: "Navigation",
        steps,
    };
    vec![
        s(
            "top_bar_navigation",
            vec![
                Click(At::Named(Button, "Back")),
                Click(At::Named(Button, "Reload")),
                Host("the page loads", |state| state.displayed_is_loading = true),
                Host("history goes both ways", |state| {
                    state.can_go_forward = true
                }),
                Click(At::Named(Button, "Forward")),
            ],
        ),
        s(
            "top_bar_address",
            vec![
                Click(At::Named(TextInput, "Address")),
                Key("escape"),
                Click(At::Named(Button, "Copy link")),
            ],
        ),
        s(
            "top_bar_site_settings",
            vec![Click(At::Named(Button, "Site settings")), Key("escape")],
        ),
        s(
            "top_bar_sidebar_toggle",
            vec![Click(At::Named(Button, "Hide sidebar")), Exit],
        ),
        s(
            "top_bar_regions",
            vec![
                Click(At::Point("strip gap left of the address", 560.0, 26.0)),
                Click(At::Point("gutter above the strip", 800.0, 3.0)),
            ],
        ),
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
                        engine_remembered: false,
                        engine_switchable: false,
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
        p(
            "top_bar_page_info",
            vec![Click(At::Named(Button, "Site information"))],
        ),
        p(
            "top_bar_zoom",
            vec![
                Click(At::Named(Button, "Zoom 150%, reset")),
                Host("the zoom resets", |state| state.zoom_percent = 100),
            ],
        ),
        p(
            "top_bar_pinned",
            vec![
                RightClick(At::Named(Button, "Translate")),
                Click(At::Named(Button, "Translate")),
            ],
        ),
        p(
            "top_bar_surfaces",
            vec![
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
            ],
        ),
        p(
            "top_bar_peek_recede",
            vec![
                Host("a Peek recedes the window", |state| state.peek_recede = 1.0),
                Click(At::Named(Button, "Back")),
                Host("the Peek leaves", |state| state.peek_recede = 0.0),
            ],
        ),
        p(
            "top_bar_notice",
            vec![
                Host("a profile deletion is refused", |_| {
                    BROWSER.with(|browser| {
                        let mut browser = browser.borrow_mut();
                        let generation = browser
                            .profile_deletion_refused
                            .as_ref()
                            .map_or(1, |refused| refused.generation + 1);
                        browser.profile_deletion_refused =
                            Some(crate::state::ProfileDeletionRefused {
                                profile_key: "gone".into(),
                                reason: crate::state::ProfileDeletionRefusal::NoProfileForSpaces,
                                generation,
                            });
                    })
                }),
                Click(At::Named(Button, "Reload")),
            ],
        ),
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

#[test]
fn reload_holds_through_the_host_echo_in_both_bar_placements() {
    for sidebar in [false, true] {
        let mut driver = SecantDriver::mount_product(page_seed);
        if sidebar {
            driver.host(|state| state.sidebar_url_bar = true);
        }
        let (x, y) = aim(&mut driver, &At::Named(Role::Button, "Reload")).expect("reload button");
        anim::set_reduce_motion(false);
        driver.root.borrow_mut().ui().set_reduced_motion(false);
        take_events();
        driver.mouse(0, x, y, 0, 0, 1);
        assert_eq!(events_of("nav_reload").len(), 1);
        driver.host(|state| {
            state.displayed_is_loading = true;
            state.displayed_reload_generation += 1;
        });
        driver.dwell(600);
        let tree = driver.root.borrow_mut().ui().tree_json();
        let path = if sidebar {
            "/sidebar-reload/glyph"
        } else {
            "/reload/glyph"
        };
        let glyph = tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["path"].as_str().is_some_and(|p| p.ends_with(path)))
            .expect(path);
        let transform = &glyph["transform"];
        assert!(
            transform[0].as_f64().is_some_and(|v| v.abs() < 0.01)
                && transform[1].as_f64().is_some_and(|v| v > 0.9),
            "{path} held clockwise: {transform}"
        );
        assert!(driver.a11y().centre(Role::Button, "Stop").is_none());
        driver.mouse(1, x, y, 0, 0, 1);
        driver.dwell(350);
        assert!(driver.a11y().centre(Role::Button, "Stop").is_some());
        assert!(
            events_of("nav_reload").is_empty(),
            "release only unwinds the glyph"
        );
    }
}

#[test]
fn sidebar_pins_reveal_anywhere_in_the_sidebar_and_hide_on_exit() {
    let mut driver = SecantDriver::mount_product(|state| {
        parts_seed(state);
        state.sidebar_url_bar = true;
    });
    // The button stays in the accessibility tree even when it is transparent.
    let opacity = |driver: &SecantDriver| {
        let tree = driver.root.borrow_mut().ui().tree_json();
        let pin = tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["label"] == "Translate")
            .unwrap();
        pin["opacity"].as_f64().unwrap_or(1.0)
    };
    assert_eq!(opacity(&driver), 0.0);
    for target in [
        At::Named(Role::Tab, "Alpha"),
        At::Named(Role::Button, "Hide sidebar"),
        At::Named(Role::Button, "Downloads"),
    ] {
        let (x, y) = aim(&mut driver, &target).expect("sidebar control");
        assert_eq!(opacity(&driver), 1.0, "{target:?}");
        driver.mouse(4, x, y, u32::MAX, 0, 0);
        assert_eq!(opacity(&driver), 0.0);
    }
    driver.host(|state| state.sidebar_url_bar = false);
    assert_eq!(
        opacity(&driver),
        1.0,
        "top bar pins stay visible without hover"
    );
}

#[test]
fn a_sidebar_pin_runs_the_displayed_tabs_extension_action() {
    let mut driver = SecantDriver::mount_product(|state| {
        parts_seed(state);
        state.sidebar_url_bar = true;
    });
    let (x, y) = aim(&mut driver, &At::Named(Role::Button, "Translate"))
        .expect("the pin in the sidebar URL bar");
    assert!(x < 200.0 && y < super::secant_sidebar::SIDEBAR_URL_BAR_BOTTOM);
    take_events();
    driver.mouse(0, x, y, 0, 0, 1);
    driver.mouse(1, x, y, 0, 0, 1);
    let actions = events_of("extension_action_clicked");
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["id"], "translate-extension");
    driver.host(|state| state.extension_actions[0].pinned = false);
    assert!(driver.a11y().centre(Role::Button, "Translate").is_none());
}

// ---- the owned prompt cards ------------------------------------------------------

/// The page's seed with one prompt card on the leading pane.
fn prompt_seed(state: &mut WindowState, facts: crate::surfaces::SurfaceFacts) {
    page_seed(state);
    state.surfaces = vec![crate::surfaces::Surface {
        id: crate::surfaces::SurfaceId(7),
        pane: crate::surfaces::Pane::Leading,
        facts,
    }];
}

fn button(key: u64, label: &str, prominent: bool) -> crate::surfaces::SurfaceButton {
    crate::surfaces::SurfaceButton {
        key,
        label: label.into(),
        prominent,
    }
}

fn permission(quiet: bool) -> crate::surfaces::SurfaceFacts {
    use crate::surfaces::*;
    SurfaceFacts::Permission(PermissionPrompt {
        origin: "meet.example".into(),
        embedding_origin: None,
        requests: vec![
            PermissionRequest {
                kind: PermissionKind::Camera,
                chromium_name: String::new(),
            },
            PermissionRequest {
                kind: PermissionKind::Microphone,
                chromium_name: String::new(),
            },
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
            entries: vec![ChipEntry {
                key: 3,
                title: "https://ads.example/offer".into(),
            }],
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

fn find(
    focus_serial: u64,
    result: Option<crate::surfaces::FindResult>,
) -> crate::surfaces::SurfaceFacts {
    crate::surfaces::SurfaceFacts::Find(crate::surfaces::Find {
        text: String::new(),
        text_serial: 1,
        focus_serial,
        result,
        final_update: true,
    })
}

/// A card ignores presses for its first half second (the clickjacking
/// guard): each script presses once too soon, then waits it out.
const ARMED: u64 = 600;

pub(super) fn prompt_scripts() -> Vec<Script> {
    use Role::{Button, Link, ListItem, MultilineTextInput, RadioButton, TextInput};
    use Step::*;
    let s = |name, seed, steps| Script {
        name,
        seed,
        scope: super::surfaces::PROMPTS_LABEL,
        steps,
    };
    vec![
        s(
            "prompt_permission",
            |state| prompt_seed(state, permission(false)),
            vec![
                Click(At::Named(Button, "Allow")),
                Wait(ARMED),
                Click(At::Named(Button, "Allow this time")),
                Host("the host answers", |state| state.surfaces.clear()),
            ],
        ),
        s(
            "prompt_quiet_permission",
            |state| prompt_seed(state, permission(true)),
            vec![
                Click(At::Named(Button, "meet.example asked to use your camera")),
                Click(At::Named(Button, "Don't allow")),
                Wait(ARMED),
                Click(At::Named(Button, "Don't allow")),
                Click(At::Named(Button, "Dismiss")),
            ],
        ),
        s(
            "prompt_extension_install",
            |state| {
                prompt_seed(
                    state,
                    crate::surfaces::SurfaceFacts::ExtensionInstall(
                        crate::surfaces::ExtensionInstall {
                            phase: crate::surfaces::InstallPhase::Prompt,
                            name: "Tab Saver".into(),
                            title: "Add \"Tab Saver\"?".into(),
                            permissions: vec![crate::surfaces::ExtensionPermission {
                                message: "Read and change your data on all websites".into(),
                                details: vec!["beta.example".into()],
                            }],
                            accept_label: Some("Add extension".into()),
                            abort_label: "Cancel".into(),
                            icon_png: None,
                        },
                    ),
                )
            },
            vec![Wait(ARMED), Click(At::Named(Button, "Add extension"))],
        ),
        s(
            "prompt_device_chooser",
            |state| {
                use crate::surfaces::*;
                prompt_seed(
                    state,
                    SurfaceFacts::DeviceChooser(DeviceChooser {
                        title: "beta.example wants to connect".into(),
                        options: vec![
                            ChooserOption {
                                key: 11,
                                label: "Keyboard K1".into(),
                                connected: false,
                                paired: true,
                                signal: Some(3),
                            },
                            ChooserOption {
                                key: 12,
                                label: "Mouse M2".into(),
                                connected: true,
                                paired: true,
                                signal: None,
                            },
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
                    }),
                )
            },
            vec![
                Wait(ARMED),
                Click(At::Named(Button, "Connect")),
                Click(At::Named(ListItem, "Keyboard K1")),
                Click(At::Named(ListItem, "Mouse M2")),
                Click(At::Named(Button, "Search again")),
                Click(At::Named(Button, "Connect")),
            ],
        ),
        s(
            "prompt_http_auth",
            |state| {
                prompt_seed(
                    state,
                    crate::surfaces::SurfaceFacts::HttpAuth(crate::surfaces::HttpAuth {
                        origin: "https://intranet.example".into(),
                        proxy: false,
                        not_private: true,
                        saved: Some(crate::surfaces::SavedCredential {
                            key: 5,
                            username: "ada".into(),
                        }),
                    }),
                )
            },
            vec![
                Wait(ARMED),
                Click(At::Named(TextInput, "Username")),
                Key("b"),
                Key("o"),
                Key("tab"),
                Key("p"),
                Key("enter"),
                Click(At::Named(Button, "Sign in as ada")),
            ],
        ),
        s(
            "prompt_download_warning",
            |state| {
                prompt_seed(
                    state,
                    crate::surfaces::SurfaceFacts::DownloadWarning(
                        crate::surfaces::DownloadWarning {
                            file_name: "setup.dmg".into(),
                            summary: "This file may be dangerous".into(),
                            detail: Some("Chrome blocked it to protect you".into()),
                            actions: vec![button(1, "Delete", true), button(2, "Keep", false)],
                        },
                    ),
                )
            },
            vec![Wait(ARMED), Click(At::Named(Button, "Keep"))],
        ),
        s(
            "prompt_infobar",
            |state| {
                prompt_seed(
                    state,
                    crate::surfaces::SurfaceFacts::InfoBar(crate::surfaces::InfoBar {
                        title: None,
                        message: "beta.example wants to be your default mail app".into(),
                        link: Some("Learn more".into()),
                        ok_label: Some("Allow".into()),
                        cancel_label: Some("Block".into()),
                        closeable: true,
                    }),
                )
            },
            vec![
                Wait(ARMED),
                Click(At::Named(Link, "Learn more")),
                Click(At::Named(Button, "Block")),
                Click(At::Named(Button, "Dismiss")),
            ],
        ),
        s(
            "prompt_find",
            |state| prompt_seed(state, find(1, None)),
            vec![
                Key("a"),
                Key("b"),
                Host("Chromium finds three", |state| {
                    state.surfaces[0].facts = find(
                        1,
                        Some(crate::surfaces::FindResult {
                            matches: 3,
                            active: 1,
                        }),
                    );
                }),
                Key("enter"),
                Click(At::Named(Button, "Next match")),
                Click(At::Named(Button, "Previous match")),
                Key("escape"),
                Click(At::Named(Button, "Close find")),
            ],
        ),
        s(
            "prompt_password_save",
            |state| {
                prompt_seed(
                    state,
                    crate::surfaces::SurfaceFacts::PasswordSave(crate::surfaces::PasswordSave {
                        title: "Save password?".into(),
                        origin: "beta.example".into(),
                        username: Some("ada@beta.example".into()),
                        federation: None,
                        actions: vec![button(1, "Save", true), button(2, "Never", false)],
                    }),
                )
            },
            vec![
                Wait(ARMED),
                Click(At::Named(Button, "Never")),
                Click(At::Named(Button, "Dismiss")),
            ],
        ),
        s(
            "prompt_sad_tab",
            |state| {
                prompt_seed(
                    state,
                    crate::surfaces::SurfaceFacts::SadTab(crate::surfaces::SadTab {
                        title: "Aw, Snap!".into(),
                        message: "Something went wrong while displaying this webpage.".into(),
                        advice: vec!["Close other tabs to free up memory".into()],
                        error_code: "Error code: SIGKILL".into(),
                        // Not the bar's "Reload": a press is aimed by name.
                        button_label: "Reload this page".into(),
                        link: "Learn more".into(),
                    }),
                )
            },
            vec![
                Wait(ARMED),
                Click(At::Named(Button, "Learn more")),
                Click(At::Named(Button, "Reload this page")),
            ],
        ),
        s(
            "prompt_content_chip",
            |state| prompt_seed(state, chip(false)),
            vec![
                Wait(ARMED),
                Click(At::Named(Button, "Pop-ups blocked")),
                Host("Chromium opens the bubble", |state| {
                    state.surfaces[0].facts = chip(true)
                }),
                Click(At::Named(Link, "https://ads.example/offer")),
                Click(At::Named(
                    RadioButton,
                    "Always allow pop-ups from beta.example",
                )),
                Click(At::Named(Button, "Done")),
                Click(At::Named(Button, "Pop-ups blocked")),
            ],
        ),
        s(
            "prompt_feedback",
            |state| {
                page_seed(state);
                let alert = BROWSER.with(|browser| {
                    let mut browser = browser.borrow_mut();
                    browser.extension_refusals = Default::default();
                    let alert = browser.extension_refusals.report(
                        crate::extension_refusals::ExtensionRefusal {
                            kind: crate::extension_refusals::RefusalKind::NewWindow,
                            extension_id: "abcdefghijklmnopabcdefghijklmnop".into(),
                            extension_name: "Tab Saver".into(),
                            extension_version: "2.4.1".into(),
                            api: "windows.create".into(),
                            arguments: "[{}]".into(),
                            tangent_version: "0.9.0".into(),
                            user_data_dir: std::path::PathBuf::from("/nonexistent"),
                        },
                    );
                    let alert = alert.expect("a first refusal raises an alert");
                    browser.extension_refusals.open_form(alert);
                    alert
                });
                state.hold_extension_alert(alert);
            },
            vec![
                Click(At::Named(Button, "Cancel")),
                Wait(ARMED),
                Click(At::Named(MultilineTextInput, "What were you trying to do?")),
                Key("o"),
                Key("k"),
                Click(At::Named(
                    MultilineTextInput,
                    "What did you expect to happen?",
                )),
                Key("n"),
                Click(At::Named(Button, "Cancel")),
            ],
        ),
    ]
}

pub(super) fn command_bar_scripts() -> Vec<Script> {
    use Step::*;
    let s = |name, steps| Script {
        name,
        seed: page_seed,
        scope: "Command bar",
        steps,
    };
    let typed = |text: &'static str| -> Vec<Step> {
        // One key per character, as the host forwards them.
        text.char_indices()
            .map(|(i, _)| Key(&text[i..i + 1]))
            .collect()
    };
    vec![
        s(
            "command_bar_navigate",
            [
                vec![Command(crate::commands::Command::OpenLocation)],
                typed("example.org"),
                vec![Key("enter")],
            ]
            .concat(),
        ),
        s(
            "command_bar_switch_tab",
            [
                vec![Command(crate::commands::Command::OpenLocation)],
                typed("gam"),
                vec![Key("down"), Key("enter")],
            ]
            .concat(),
        ),
        s(
            "command_bar_click_row",
            [
                vec![Command(crate::commands::Command::NewTab)],
                typed("gam"),
                vec![Click(At::Named(Role::ListItem, "Gamma"))],
            ]
            .concat(),
        ),
        s(
            "command_bar_command",
            [
                vec![Command(crate::commands::Command::NewTab)],
                typed("toggle"),
                vec![Key("down"), Key("enter")],
            ]
            .concat(),
        ),
        s(
            "command_bar_dismiss",
            vec![
                Command(crate::commands::Command::OpenLocation),
                Key("escape"),
                Command(crate::commands::Command::NewTab),
                Click(At::Point("the scrim below the panel", 700.0, 800.0)),
            ],
        ),
    ]
}

/// The page's seed with a profile catalog (Personal, the default, and
/// Work): what a new space's draft needs to open.
pub(super) fn profiles_seed(state: &mut WindowState) {
    page_seed(state);
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        browser.profiles = vec![
            crate::state::ProfileOption {
                key: "Default".into(),
                name: "Personal".into(),
            },
            crate::state::ProfileOption {
                key: "work".into(),
                name: "Work".into(),
            },
        ];
        browser.default_profile_key = "Default".into();
    });
}

pub(super) fn space_draft_scripts() -> Vec<Script> {
    use Role::{Button, MenuItem};
    use Step::*;
    let s = |name, steps| Script {
        name,
        seed: profiles_seed,
        scope: super::space_ftux::DRAFT_TITLE,
        steps,
    };
    let typed = |text: &'static str| -> Vec<Step> {
        text.char_indices()
            .map(|(i, _)| Key(&text[i..i + 1]))
            .collect()
    };
    vec![
        s(
            "space_create",
            [
                vec![Command(crate::commands::Command::NewSpace)],
                typed("Trip"),
                vec![
                    Click(At::Named(Button, "Profile")),
                    Click(At::Named(MenuItem, "Work")),
                    Click(At::Named(Button, "Create Space")),
                ],
            ]
            .concat(),
        ),
        s(
            "space_create_keys",
            [
                vec![Command(crate::commands::Command::NewSpace), Key("enter")],
                typed("Home"),
                vec![Key("enter")],
            ]
            .concat(),
        ),
        s(
            "space_create_cancel",
            vec![
                Command(crate::commands::Command::NewSpace),
                Click(At::Named(Button, "Profile")),
                Click(At::Named(Button, "Profile")),
                Click(At::Named(Button, "Cancel")),
                Command(crate::commands::Command::NewSpace),
                Key("escape"),
            ],
        ),
    ]
}

/// The page's seed with four downloads from a minute ago (the day header
/// reads "Today" whenever the gate runs): two images, a PDF, an archive.
pub(super) fn downloads_seed(state: &mut WindowState) {
    page_seed(state);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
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
        reason: String::new(),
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
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let row =
        |id: u32, filename: &str, state: DownloadState, actions: DownloadActions| DownloadRow {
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
            reason: String::new(),
        };
    let running = row(
        5,
        "movie.mp4",
        DownloadState::InProgress,
        DownloadActions {
            pause: true,
            cancel: true,
            ..Default::default()
        },
    );
    let paused = row(
        6,
        "backup.iso",
        DownloadState::Paused,
        DownloadActions {
            resume: true,
            cancel: true,
            ..Default::default()
        },
    );
    let failed = row(
        7,
        "broken.dmg",
        DownloadState::Interrupted,
        DownloadActions {
            retry: true,
            ..Default::default()
        },
    );
    state.active_downloads = vec![running.clone(), paused.clone()];
    state.downloads_list.extend([running, paused, failed]);
    state.downloads_total = state.downloads_list.len() + 3;
}

pub(super) fn library_scripts() -> Vec<Script> {
    use Role::{Button, Tab};
    use Step::*;
    let s = |name, steps| Script {
        name,
        seed: downloads_seed,
        scope: super::library::LIBRARY_LABEL,
        steps,
    };
    let controls = |name, steps| Script {
        name,
        seed: download_controls_seed,
        scope: super::library::LIBRARY_LABEL,
        steps,
    };
    let typed = |text: &'static str| -> Vec<Step> {
        text.char_indices()
            .map(|(i, _)| Key(&text[i..i + 1]))
            .collect()
    };
    vec![
        s(
            "library_search",
            [
                vec![Click(At::Named(
                    Button,
                    super::library::LIBRARY_BUTTON_LABEL,
                ))],
                typed("re"),
                vec![Key("down"), Key("down"), Key("up"), Key("enter")],
            ]
            .concat(),
        ),
        s(
            "library_filter",
            vec![
                Command(crate::commands::Command::Downloads),
                Click(At::Named(Button, "Images")),
                Click(At::Named(Button, "photo.png")),
            ],
        ),
        s(
            "library_remove",
            vec![
                Command(crate::commands::Command::Downloads),
                Hover(At::Named(Button, "release.zip")),
                Click(At::Named(Button, "Remove release.zip")),
                Key("down"),
                Key("cmd-backspace"),
                Key("escape"),
            ],
        ),
        s(
            "library_sections",
            [
                vec![
                    Command(crate::commands::Command::Downloads),
                    Click(At::Named(Tab, "Media")),
                    Key("right"),
                    Key("down"),
                ],
                typed("ph"),
                vec![
                    Click(At::Named(Button, super::library::LIBRARY_CLEAR_LABEL)),
                    Key("cmd-2"),
                    Key("cmd-1"),
                    Click(At::Named(Button, super::library::LIBRARY_BACK_LABEL)),
                ],
            ]
            .concat(),
        ),
        controls(
            "library_download_controls",
            vec![
                Command(crate::commands::Command::Downloads),
                Click(At::Named(Button, "Pause movie.mp4")),
                Click(At::Named(Button, "Cancel movie.mp4")),
                Click(At::Named(Button, "Resume backup.iso")),
                Click(At::Named(Button, "Cancel backup.iso")),
                Click(At::Named(Button, "Retry broken.dmg")),
                Hover(At::Named(Button, "broken.dmg")),
                Click(At::Named(Button, "Remove broken.dmg")),
            ],
        ),
        controls(
            "library_show_more",
            vec![
                Command(crate::commands::Command::Downloads),
                Click(At::Named(Button, "Show more · 3 not shown")),
                Click(At::Named(Tab, "Media")),
                Click(At::Named(Button, "Show more · 3 not shown")),
            ],
        ),
    ]
}

fn history_seed(state: &mut WindowState) {
    page_seed(state);
}

/// What the host does with a new tab for `url`: it shows.
fn show_tab(state: &mut WindowState, n: u128, url: &str) {
    if !state.tabs.iter().any(|tab| tab.key == key(n)) {
        let mut tab = tab(n, "History");
        tab.url = url.into();
        state.tabs.push(tab);
    }
    state.active_tab_id = Some(key(n));
    state.url_text = url.into();
}

fn history_tab(state: &mut WindowState) {
    show_tab(state, 20, "tangent://history");
}

/// The window with History open in a tab, its first query sent.
fn with_history(command: crate::commands::Command) -> SecantDriver {
    let mut driver = SecantDriver::mount_product(history_seed);
    driver.command(command);
    driver.host(history_tab);
    driver
}

fn history_results(state: &mut WindowState) {
    state.history_loading = false;
    let midnight = 1_780_000_000;
    state.history_midnight_unix_sec = midnight;
    let entry =
        |url: &str, title: &str, host: &str, visit_time_unix_sec| crate::state::HistoryEntry {
            url: url.into(),
            title: title.into(),
            host: host.into(),
            visit_time_unix_sec,
            archived: None,
        };
    state.history = vec![
        entry(
            "https://rust-lang.example/book",
            "The Rust Book",
            "rust-lang.example",
            midnight + 3600,
        ),
        entry(
            "https://docs.tangent.example/secant",
            "Secant Guide",
            "docs.tangent.example",
            midnight + 600,
        ),
        entry(
            "https://news.example/story",
            "Daily Digest",
            "news.example",
            midnight - 7200,
        ),
    ];
}

pub(super) fn history_scripts() -> Vec<Script> {
    use Role::Button;
    use Step::*;
    let s = |name, steps| Script {
        name,
        seed: history_seed,
        scope: super::history::HISTORY_PAGE_LABEL,
        steps,
    };
    let typed = |text: &'static str| -> Vec<Step> {
        text.char_indices()
            .map(|(i, _)| Key(&text[i..i + 1]))
            .collect()
    };
    vec![
        s(
            "history_search",
            [
                vec![
                    Command(crate::commands::Command::History),
                    Host("its tab opens", history_tab),
                ],
                typed("sec"),
                vec![
                    Host("matching visits arrive", |state| {
                        history_results(state);
                        state.history.retain(|visit| visit.title.contains("Secant"));
                    }),
                    Key("enter"),
                ],
            ]
            .concat(),
        ),
        s(
            "history_navigate",
            vec![
                Command(crate::commands::Command::History),
                Host("its tab opens", history_tab),
                Host("visits arrive", history_results),
                Key("down"),
                Key("down"),
                Key("up"),
                Key("enter"),
            ],
        ),
        s(
            "history_delete",
            vec![
                Command(crate::commands::Command::History),
                Host("its tab opens", history_tab),
                Host("visits arrive", history_results),
                Hover(At::Named(Button, "Secant Guide")),
                Click(At::Named(Button, "Delete Secant Guide")),
                Click(At::Named(Button, "Remove")),
                Host("deletion arrives", |state| {
                    state.history.retain(|visit| visit.title != "Secant Guide")
                }),
                Click(At::Named(Button, "Daily Digest")),
            ],
        ),
        s(
            "history_leave",
            vec![
                Command(crate::commands::Command::History),
                Host("its tab opens", history_tab),
                Host("visits arrive", history_results),
                Key("s"),
                Host("matching visits arrive", |state| {
                    history_results(state);
                    state.history.truncate(1);
                }),
                Key("escape"),
                Key("escape"),
                Host("another tab shows", |state| {
                    state.active_tab_id = Some(key(1))
                }),
                Command(crate::commands::Command::History),
                Host("its tab shows", history_tab),
                Host("its tab closes", |state| {
                    state.tabs.retain(|tab| tab.key != key(20));
                    state.active_tab_id = Some(key(1));
                }),
            ],
        ),
    ]
}

fn popup_shows(frame: &mut BrowserFrame) {
    frame.set_extension_popup(Some(size(px(240.0), px(120.0))));
}

pub(super) fn extension_popup_scripts() -> Vec<Script> {
    use Role::{Button, Dialog};
    use Step::*;
    let label = super::extension_popup::EXTENSION_POPUP_LABEL;
    let s = |name, steps| Script {
        name,
        seed: parts_seed,
        scope: super::extension_popup::EXTENSION_POPUP_LABEL,
        steps,
    };
    vec![
        s(
            "extension_popup_dismiss",
            vec![
                Click(At::Named(Button, "Translate")),
                Frame("the popup's page shows", popup_shows),
                Click(At::Named(Dialog, label)),
                Click(At::Point("the page beside the popup", 500.0, 500.0)),
            ],
        ),
        s(
            "extension_popup_right_click",
            vec![
                Click(At::Named(Button, "Translate")),
                Frame("the popup's page shows", popup_shows),
                RightClick(At::Point("the page beside the popup", 500.0, 500.0)),
            ],
        ),
        s(
            "extension_popup_resize_and_close",
            vec![
                Click(At::Named(Button, "Translate")),
                Frame("the popup's page shows", popup_shows),
                Frame("the page grows", |frame| {
                    frame.set_extension_popup(Some(size(px(320.0), px(200.0))))
                }),
                Frame("the page closes itself", |frame| {
                    frame.set_extension_popup(None)
                }),
            ],
        ),
        s(
            "extension_popup_from_site_menu",
            vec![
                Click(At::Named(Button, "Site settings")),
                Frame("the menu's action runs", |frame| {
                    frame.run_extension_action("translate-extension".into(), None)
                }),
                Frame("the popup's page shows", popup_shows),
                Click(At::Point("the page beside the popup", 500.0, 500.0)),
            ],
        ),
    ]
}

fn docked(state: &mut WindowState) {
    page_seed(state);
    state.page_panes.devtools = [true, false, false, false];
}

fn docked_below(state: &mut WindowState) {
    docked(state);
    state.devtools_dock.side = crate::devtools_dock::DockSide::Bottom;
}

fn docked_in_both_panes(state: &mut WindowState) {
    page_seed(state);
    state.page_panes = crate::devtools_dock::PaneFacts {
        split_ratio: Some(0.5),
        pane_count: 2,
        devtools: [true, true, false, false],
        stacked: false,
    };
}

pub(super) fn devtools_divider_scripts() -> Vec<Script> {
    use Role::Splitter;
    use Step::*;
    let label = super::devtools_divider::DIVIDERS_LABEL;
    let first = At::Named(Splitter, "Resize DevTools");
    let second = At::Named(Splitter, "Resize second pane's DevTools");
    let s = |name, seed, steps| Script {
        name,
        seed,
        scope: label,
        steps,
    };
    vec![
        s(
            "devtools_divider_drag",
            docked as fn(&mut WindowState),
            vec![Drag(first, At::Point("toward the page", 620.0, 450.0))],
        ),
        s(
            "devtools_divider_below",
            docked_below,
            vec![Drag(first, At::Point("up the page", 800.0, 380.0))],
        ),
        s("devtools_divider_menu", docked, vec![RightClick(first)]),
        s(
            "devtools_divider_two_panes",
            docked_in_both_panes,
            vec![
                Drag(second, At::Point("toward its page", 1000.0, 450.0)),
                RightClick(second),
            ],
        ),
        s(
            "devtools_divider_missed_release",
            docked,
            vec![
                DragHeld(first, At::Point("toward the page", 620.0, 450.0)),
                Hover(At::Point("the button is up", 600.0, 450.0)),
            ],
        ),
        s(
            "devtools_divider_panel_closes",
            docked,
            vec![
                DragHeld(first, At::Point("toward the page", 620.0, 450.0)),
                Frame("the panel closes", |frame| {
                    frame.state.borrow_mut().page_panes.devtools = [false, false, false, false];
                    WindowState::deliver_viewport_geometry(&frame.state);
                }),
            ],
        ),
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
    let s = |name, steps| Script {
        name,
        seed: reading_seed,
        scope: super::sections::READING_LIST_LABEL,
        steps,
    };
    let header = At::Named(Button, super::sections::READING_LIST_LABEL);
    vec![
        s(
            "reading_list_open",
            vec![Click(At::Named(Button, "Article 3"))],
        ),
        s(
            "reading_list_mark",
            vec![
                Hover(At::Named(Button, "Article 1")),
                Click(At::Named(Button, "Mark Article 1 as read")),
                Hover(At::Named(Button, "Article 2")),
                Click(At::Named(Button, "Mark Article 2 as unread")),
                Host("Chromium marks the first read", |state| {
                    state.reading_list[0].is_read = true
                }),
            ],
        ),
        s(
            "reading_list_remove",
            vec![
                Hover(At::Named(Button, "Article 4")),
                Click(At::Named(Button, "Remove Article 4 from Reading list")),
                Host("Chromium removes it", |state| {
                    state.reading_list.remove(3);
                }),
            ],
        ),
        s(
            "reading_list_collapse",
            vec![
                Click(At::Named(Button, "2 more")),
                Click(header),
                Click(header),
                Host("the list empties", |state| state.reading_list.clear()),
            ],
        ),
    ]
}

/// The Library on Spaces (under Reduce Motion, as every script runs, its
/// stage is in at once).
fn overview_open() -> Vec<Step> {
    vec![
        Step::Command(crate::commands::Command::Downloads),
        Step::Click(At::Named(
            Role::Tab,
            super::library_overview::OVERVIEW_LABEL,
        )),
    ]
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
        s(
            "spaces_overview_keys",
            vec![
                Key("down"),
                Key("down"),
                Key("right"),
                Key("left"),
                Key("up"),
                Key("down"),
                Key("enter"),
            ],
        ),
        s(
            "spaces_overview_header_key",
            vec![Key("right"), Key("right"), Key("enter")],
        ),
        s(
            "spaces_overview_past_the_last",
            vec![Key("right"), Key("right"), Key("right"), Key("enter")],
        ),
        s(
            "spaces_overview_header",
            vec![Click(At::Named(Button, "Home"))],
        ),
        s(
            "spaces_overview_saved",
            vec![Click(At::Named(Button, "Notes"))],
        ),
        s(
            "spaces_overview_folder",
            vec![Click(At::Named(Button, "Reading"))],
        ),
        s(
            "spaces_overview_tab",
            vec![
                RightClick(At::Named(Button, "Beta")),
                Click(At::Named(Button, "Gamma")),
            ],
        ),
        s(
            "spaces_overview_drag",
            vec![Drag(At::Named(Button, "Alpha"), At::Named(Group, "Home"))],
        ),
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
    let s = |name, seed: fn(&mut WindowState), steps| Script {
        name,
        seed,
        scope: "Sidebar",
        steps,
    };
    vec![
        s(
            "sidebar_resize",
            sidebar_seed,
            vec![
                Drag(edge(200.0), to(260.0)),
                Drag(edge(263.0), to(230.0)),
                Hover(to(600.0)),
            ],
        ),
        s(
            "sidebar_resize_limits",
            sidebar_seed,
            vec![Drag(edge(200.0), to(900.0)), Drag(edge(420.0), to(20.0))],
        ),
        s(
            "sidebar_resize_released_outside",
            sidebar_seed,
            vec![
                Drag(edge(200.0), At::Point("past the window", 1600.0, 500.0)),
                Hover(to(700.0)),
            ],
        ),
        s(
            "sidebar_resize_right_button",
            sidebar_seed,
            vec![
                RightClick(edge(200.0)),
                RightClick(edge(197.0)),
                Hover(to(320.0)),
            ],
        ),
        s(
            "sidebar_resize_collapsed",
            collapsed,
            vec![Drag(edge(8.0), to(200.0))],
        ),
        s(
            "sidebar_autohide",
            autohidden,
            vec![
                Hover(At::Point("the window's left edge", 4.0, 400.0)),
                Hover(At::Point("inside the peeked sidebar", 120.0, 400.0)),
                Hover(At::Point("just inside the retract line", 190.0, 400.0)),
                Hover(At::Point("near the peeked sidebar's edge", 196.0, 400.0)),
                Hover(At::Point("off the edge strip", 40.0, 400.0)),
                Hover(At::Point("the window's left edge", 2.0, 400.0)),
                Exit,
            ],
        ),
        s(
            "sidebar_autohide_released_outside",
            autohidden,
            vec![
                Hover(At::Point("the window's left edge", 4.0, 400.0)),
                Drag(
                    At::Point("the peeked sidebar", 120.0, 640.0),
                    At::Point("past the window", 1600.0, 640.0),
                ),
            ],
        ),
    ]
}

/// The notice, the media chip and a split pair.
pub(super) fn sidebar_part_scripts() -> Vec<Script> {
    use Role::{Button, Tab as T};
    use Step::*;
    const NOTICE: &str = "Space moved to Work";
    fn with_media(state: &mut WindowState, playing: bool, can_previous: bool, can_next: bool) {
        sidebar_seed(state);
        state.media = Some(crate::state::MediaStatus {
            key: key(3),
            player_muted: Some(false),
            title: "Song".into(),
            playing,
            can_previous,
            can_next,
            artwork_png: None,
            duration_ms: 0,
            position_ms: 0,
            playback_rate: if playing { 1.0 } else { 0.0 },
            position_updated_at: None,
        });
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
    let s = |name, seed: fn(&mut WindowState), steps| Script {
        name,
        seed,
        scope: "Sidebar",
        steps,
    };
    vec![
        Script {
            name: "rebind_notice",
            seed: sidebar_seed,
            scope: NOTICE,
            steps: vec![
                Frame("the host says a profile changed", |frame| {
                    frame.rebind_notice = Some(NOTICE.to_string());
                }),
                Hover(At::Named(Button, NOTICE)),
                Click(At::Named(Button, NOTICE)),
            ],
        },
        s(
            "media_chip",
            playing,
            vec![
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
            ],
        ),
        s(
            "media_chip_paused",
            paused,
            vec![
                Click(At::Named(Button, "Play")),
                RightClick(At::Named(Button, "Go to Song")),
            ],
        ),
        s(
            "split_pair",
            split,
            vec![
                Click(At::Named(T, "Beta")),
                Hover(At::Named(T, "Alpha")),
                Click(At::Named(Button, "Unsplit Alpha")),
                Host("the pair dissolves", |state| {
                    state.tabs[0].split_group = 0;
                    state.tabs[1].split_group = 0;
                }),
            ],
        ),
        s(
            "split_pair_drag",
            split,
            vec![Drag(At::Named(T, "Alpha"), At::Named(T, "Gamma"))],
        ),
        // A tile's halves only reorder: a split is never a split target.
        s(
            "split_pair_drag_onto",
            split,
            vec![Drag(At::Named(T, "Gamma"), At::Named(T, "Beta"))],
        ),
        // The indicator's right button separates the split too.
        s(
            "split_pair_menu",
            split,
            vec![RightClick(At::Named(Button, "Unsplit Alpha"))],
        ),
    ]
}

/// The inline rename, for each kind of row: typing, Enter, Escape, and the
/// empty name each treats its own way.
pub(super) fn rename_scripts() -> Vec<Script> {
    use crate::state::{Rename, RenameTarget};
    use Step::*;
    fn open(state: &mut WindowState, target: RenameTarget, seed: &str) {
        state.begin_rename(Rename {
            target,
            seed: seed.to_string(),
        });
    }
    fn tab_opens(state: &mut WindowState) {
        open(state, RenameTarget::Tab(key(2)), "Beta");
    }
    fn saved_opens(state: &mut WindowState) {
        let target = state.saved_tabs[2].target();
        open(
            state,
            RenameTarget::Saved {
                target,
                is_folder: false,
            },
            "Notes",
        );
    }
    fn folder_opens(state: &mut WindowState) {
        let target = state.saved_tabs[3].target();
        open(
            state,
            RenameTarget::Saved {
                target,
                is_folder: true,
            },
            "Reading",
        );
    }
    fn space_opens(state: &mut WindowState) {
        let space = state.active_space_id.expect("an active space");
        open(state, RenameTarget::Space(space), "Work");
    }
    let s = |name, steps| Script {
        name,
        seed: sidebar_seed,
        scope: "Sidebar",
        steps,
    };
    vec![
        s(
            "rename_tab",
            vec![
                Host("a tab's rename opens", tab_opens),
                Key("n"),
                Key("e"),
                Key("w"),
                Key("enter"),
            ],
        ),
        s(
            "rename_tab_cancel",
            vec![
                Host("a tab's rename opens", tab_opens),
                Key("n"),
                Key("escape"),
            ],
        ),
        s(
            "rename_tab_empty",
            vec![
                Host("a tab's rename opens", tab_opens),
                Key("backspace"),
                Key("enter"),
            ],
        ),
        s(
            "rename_saved",
            vec![
                Host("a saved row's rename opens", saved_opens),
                Key("n"),
                Key("enter"),
            ],
        ),
        s(
            "rename_saved_empty",
            vec![
                Host("a saved row's rename opens", saved_opens),
                Key("backspace"),
                Key("enter"),
            ],
        ),
        s(
            "rename_folder",
            vec![
                Host("a folder's rename opens", folder_opens),
                Key("n"),
                Key("enter"),
            ],
        ),
        s(
            "rename_folder_cancel",
            vec![
                Host("a folder's rename opens", folder_opens),
                Key("n"),
                Key("escape"),
            ],
        ),
        s(
            "rename_space",
            vec![
                Host("the space's rename opens", space_opens),
                Key("n"),
                Key("enter"),
            ],
        ),
        s(
            "rename_space_empty",
            vec![
                Host("the space's rename opens", space_opens),
                Key("backspace"),
                Key("enter"),
            ],
        ),
        s(
            "rename_reopens",
            vec![
                Host("a tab's rename opens", tab_opens),
                Key("n"),
                Key("escape"),
                Host("it opens again", tab_opens),
                Key("m"),
                Key("enter"),
            ],
        ),
    ]
}

/// The Create a Profile sheet, from a draft and to rebind a space.
pub(super) fn profile_sheet_scripts() -> Vec<Script> {
    use super::space_ftux::{
        DRAFT_NEW_PROFILE_LABEL, PROFILE_CANCEL_LABEL, PROFILE_CREATE_LABEL, PROFILE_SHEET_TITLE,
        ProfileCreationTarget,
    };
    use Role::{Button, MenuItem};
    use Step::*;
    fn finish(frame: &mut BrowserFrame, error: Option<&str>) {
        let generation = frame
            .profile_creation
            .borrow()
            .generation()
            .expect("the sheet is open");
        let (key, name) = if error.is_none() {
            (Some("lab".to_string()), Some("Lab".to_string()))
        } else {
            (None, None)
        };
        frame.finish_profile_creation(generation, key, name, error.map(str::to_string));
    }
    fn rebind(frame: &mut BrowserFrame) {
        frame.open_profile_creation(ProfileCreationTarget::Rebind {
            space_id: HOME.to_string(),
        });
    }
    let s = |name, steps| Script {
        name,
        seed: profiles_seed,
        scope: PROFILE_SHEET_TITLE,
        steps,
    };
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
        s(
            "profile_sheet_create",
            [
                opened(),
                vec![
                    Click(create),
                    Key("l"),
                    Key("a"),
                    Click(create),
                    Key("b"),
                    Frame("the profile is created", |frame| finish(frame, None)),
                ],
            ]
            .concat(),
        ),
        s(
            "profile_sheet_error",
            [
                opened(),
                vec![
                    Key("l"),
                    Key("enter"),
                    Frame("the create fails", |frame| {
                        finish(frame, Some("That name is taken"))
                    }),
                    Key("a"),
                    Key("enter"),
                    Frame("the create succeeds", |frame| finish(frame, None)),
                ],
            ]
            .concat(),
        ),
        s(
            "profile_sheet_cancel",
            [
                opened(),
                vec![
                    Key("l"),
                    Click(At::Point("the scrim", 1100.0, 700.0)),
                    Click(cancel),
                ],
            ]
            .concat(),
        ),
        s(
            "profile_sheet_escape_discards_draft",
            [opened(), vec![Key("l"), Key("escape")]].concat(),
        ),
        s(
            "profile_sheet_rebind",
            vec![
                Frame("a space's rebind opens the sheet", rebind),
                Key("w"),
                Key("enter"),
                Frame("the profile is created", |frame| finish(frame, None)),
            ],
        ),
        s(
            "profile_sheet_rebind_escape",
            vec![
                Frame("a space's rebind opens the sheet", rebind),
                Key("w"),
                Key("escape"),
            ],
        ),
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
    fn for_space(frame: &mut BrowserFrame) {
        frame.open_icon_picker(IconPickerTarget::Space(HOME));
    }
    fn for_folder(frame: &mut BrowserFrame) {
        let target = frame.state.borrow().saved_tabs[3].target();
        frame.open_icon_picker(IconPickerTarget::SavedFolder(target));
    }
    let s = |name, steps| Script {
        name,
        seed: profiles_seed,
        scope: ICON_PICKER_TITLE,
        steps,
    };
    let open = || Frame("the host opens the picker for a space", for_space);
    let typed = |text: &'static str| -> Vec<Step> {
        text.char_indices()
            .map(|(i, _)| Key(&text[i..i + 1]))
            .collect()
    };
    vec![
        s(
            "icon_picker_choose",
            [
                vec![open()],
                typed("heart"),
                vec![Click(At::Named(Button, "heart"))],
            ]
            .concat(),
        ),
        s(
            "icon_picker_enter",
            [vec![open()], typed("heart"), vec![Key("enter")]].concat(),
        ),
        s(
            "icon_picker_no_results",
            [
                vec![open()],
                typed("zzzzqq"),
                vec![Key("enter"), Key("escape")],
            ]
            .concat(),
        ),
        s(
            "icon_picker_tabs",
            vec![
                open(),
                Click(At::Named(Button, "Emoji")),
                Click(At::Named(Button, "Flags")),
                Key("a"),
                Click(At::Named(Button, "Food")),
                Click(At::Named(Button, "Icon")),
                Key("tab"),
                Key("tab"),
                Key("escape"),
            ],
        ),
        s(
            "icon_picker_emoji",
            [
                vec![open(), Click(At::Named(Button, "Emoji"))],
                typed("rocket"),
                vec![Key("enter")],
            ]
            .concat(),
        ),
        s(
            "icon_picker_clear",
            vec![open(), Click(At::Named(Button, ICON_PICKER_CLEAR_LABEL))],
        ),
        s(
            "icon_picker_dismiss",
            vec![
                open(),
                Click(At::Point("the page beside the panel", 1000.0, 300.0)),
                Wait(300),
                open(),
                RightClick(At::Point("the page beside the panel", 1000.0, 300.0)),
                Wait(300),
                open(),
                Click(At::Within(Role::Dialog, ICON_PICKER_TITLE, 0.02, 0.5)),
                RightClick(At::Within(Role::Dialog, ICON_PICKER_TITLE, 0.02, 0.5)),
            ],
        ),
        s(
            "icon_picker_through_rows",
            vec![
                open(),
                Click(At::Named(Role::Tab, "Alpha")),
                Wait(300),
                open(),
                RightClick(At::Named(Role::Tab, "Gamma")),
                Key("escape"),
                Wait(300),
                open(),
                Click(At::Named(Button, "New Tab")),
            ],
        ),
        s(
            "icon_picker_folder",
            [
                vec![Frame("the host opens the picker for a folder", for_folder)],
                typed("heart"),
                vec![Key("enter")],
            ]
            .concat(),
        ),
        s(
            "icon_picker_draft",
            [
                vec![
                    Command(crate::commands::Command::NewSpace),
                    Click(At::Named(Button, "Choose Icon")),
                ],
                typed("heart"),
                vec![Key("tab"), Key("tab"), Key("enter")],
            ]
            .concat(),
        ),
        s(
            "icon_picker_draft_escape",
            vec![
                Command(crate::commands::Command::NewSpace),
                Click(At::Named(Button, "Choose Icon")),
                Key("escape"),
            ],
        ),
    ]
}

/// The space theme picker: presets, appearance, seeds, the four drags, and
/// what a press outside it does.
pub(super) fn theme_picker_scripts() -> Vec<Script> {
    use super::theme_picker::{
        THEME_ADD_LABEL, THEME_COLOUR_LABEL, THEME_DEPTH_LABEL, THEME_GLASS_LABEL,
        THEME_LINK_LABEL, THEME_PICKER_TITLE, THEME_REMOVE_LABEL, THEME_TEXTURE_LABEL,
    };
    use Role::{Button, Group};
    use Step::*;
    fn for_space(frame: &mut BrowserFrame) {
        frame.open_theme_picker_for_space(HOME);
    }
    fn for_draft(frame: &mut BrowserFrame) {
        frame.open_theme_picker_for_draft();
    }
    let s = |name, steps| Script {
        name,
        seed: profiles_seed,
        scope: THEME_PICKER_TITLE,
        steps,
    };
    let open = || Frame("the host opens the theme picker", for_space);
    let on = |label: &'static str, x: f32, y: f32| At::Within(Group, label, x, y);
    let page = At::Point("the page beside the panel", 1000.0, 300.0);
    vec![
        s(
            "theme_picker_presets",
            vec![
                open(),
                Click(At::Named(Button, "Mauve")),
                Click(At::Named(Button, "Linen")),
                Click(At::Named(Button, "Midnight")),
                Click(page),
            ],
        ),
        s(
            "theme_picker_appearance",
            vec![
                open(),
                Click(At::Named(Button, "Light")),
                Click(At::Named(Button, "Light")),
                Click(At::Named(Button, "Dark")),
            ],
        ),
        s(
            "theme_picker_seeds",
            vec![
                open(),
                Click(At::Named(Button, THEME_ADD_LABEL)),
                Click(At::Named(Button, THEME_ADD_LABEL)),
                Click(At::Named(Button, THEME_LINK_LABEL)),
                Click(At::Named(Button, THEME_REMOVE_LABEL)),
                Click(At::Named(Button, THEME_REMOVE_LABEL)),
            ],
        ),
        s(
            "theme_picker_field",
            vec![
                open(),
                Drag(
                    on(THEME_COLOUR_LABEL, 0.5, 0.5),
                    on(THEME_COLOUR_LABEL, 0.85, 0.3),
                ),
                Drag(on(THEME_COLOUR_LABEL, 0.2, 0.7), page),
                Click(on(THEME_COLOUR_LABEL, 0.5, 0.5)),
            ],
        ),
        s(
            "theme_picker_pucks",
            vec![
                open(),
                Click(At::Named(Button, THEME_ADD_LABEL)),
                Drag(
                    At::Named(Button, "Colour 2"),
                    on(THEME_COLOUR_LABEL, 0.8, 0.2),
                ),
                Click(At::Named(Button, THEME_LINK_LABEL)),
                Drag(
                    At::Named(Button, "Colour 1"),
                    on(THEME_COLOUR_LABEL, 0.2, 0.3),
                ),
            ],
        ),
        s(
            "theme_picker_depth",
            vec![
                open(),
                Drag(
                    on(THEME_DEPTH_LABEL, 0.1, 0.5),
                    on(THEME_DEPTH_LABEL, 0.9, 0.5),
                ),
                Drag(on(THEME_DEPTH_LABEL, 0.5, 0.5), page),
            ],
        ),
        s(
            "theme_picker_knob",
            vec![
                open(),
                Drag(
                    on(THEME_TEXTURE_LABEL, 0.95, 0.5),
                    on(THEME_TEXTURE_LABEL, 0.05, 0.2),
                ),
                Drag(
                    on(THEME_TEXTURE_LABEL, 0.5, 0.5),
                    on(THEME_TEXTURE_LABEL, 0.5, -1.0),
                ),
            ],
        ),
        s(
            "theme_picker_glass",
            vec![
                open(),
                Drag(
                    on(THEME_GLASS_LABEL, 0.1, 0.5),
                    on(THEME_GLASS_LABEL, 0.9, 0.5),
                ),
                Click(on(THEME_GLASS_LABEL, 0.5, 0.5)),
            ],
        ),
        s(
            "theme_picker_dismiss",
            vec![
                open(),
                RightClick(page),
                RightClick(At::Within(Role::Dialog, THEME_PICKER_TITLE, 0.02, 0.5)),
                Click(At::Within(Role::Dialog, THEME_PICKER_TITLE, 0.02, 0.5)),
                Click(page),
                Wait(300),
            ],
        ),
        s(
            "theme_picker_through_rows",
            vec![
                open(),
                Click(At::Named(Role::Tab, "Alpha")),
                Wait(300),
                open(),
                RightClick(At::Named(Role::Tab, "Gamma")),
                Key("escape"),
            ],
        ),
        s(
            "theme_picker_draft",
            vec![
                Command(crate::commands::Command::NewSpace),
                Frame("the host opens the theme picker for the draft", for_draft),
                Click(At::Named(Button, "Mauve")),
                Key("escape"),
            ],
        ),
    ]
}

/// A Peek on the page, grown from `origin`.
pub(super) fn peek_snapshot(
    origin: Option<crate::state::ViewportRect>,
) -> crate::state::PeekSnapshot {
    crate::state::PeekSnapshot {
        generation: 7,
        anchor: crate::state::TabTarget::parse(
            crate::state::ProfileKey::new("Default"),
            uuid::Uuid::from_u128(0xA2),
        )
        .expect("a tab target"),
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

/// Opens a Peek as the host does: Opening on the click, then Live.
fn open_peek(state: &mut WindowState, origin: Option<crate::state::ViewportRect>) {
    let live = peek_snapshot(origin);
    state.set_peek(Some(crate::state::PeekSnapshot {
        is_opening: true,
        ..live.clone()
    }));
    state.set_peek(Some(live));
}

/// The page, with a settled Peek attached over it.
pub(super) fn peek_seed(state: &mut WindowState) {
    page_seed(state);
    open_peek(state, None);
    state.peek_presentation_callback = Some(peek_report_sink);
}

/// The page, with a Peek that grew from a link.
pub(super) fn peek_origin_seed(state: &mut WindowState) {
    page_seed(state);
    open_peek(state, Some((400, 300, 120, 24, 4)));
    state.peek_presentation_callback = Some(peek_report_sink);
}

/// A host taking the Peek presentation report: the root remembers what it
/// delivered, which is what the log reads.
extern "C" fn peek_report_sink(
    _: *mut std::ffi::c_void,
    _: f32,
    _: u32,
    _: i32,
    _: i32,
    _: i32,
    _: i32,
    _: f32,
    _: u32,
) {
}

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
    const SPLIT: At = At::Named(Button, super::PEEK_SPLIT_LABEL);
    const BACK: At = At::In(SCOPE, Button, "Back");
    const FORWARD: At = At::In(SCOPE, Button, "Forward");
    const RELOAD: At = At::In(SCOPE, Button, "Reload");
    const STOP: At = At::In(SCOPE, Button, "Stop");
    let s = |name, steps| Script {
        name,
        seed: peek_seed,
        scope: "Peek navigation",
        steps,
    };
    let o = |name, steps| Script {
        name,
        seed: peek_origin_seed,
        scope: "Peek navigation",
        steps,
    };
    let gone: fn(&mut WindowState) = |state| state.peek = None;
    vec![
        s(
            "peek_navigation",
            vec![
                Facts,
                Click(BACK),
                Click(FORWARD),
                Click(RELOAD),
                Host("the Peek loads", |state| {
                    state.peek.as_mut().expect("a Peek").is_loading = true
                }),
                Click(STOP),
                Host("the Peek's history moves", |state| {
                    let peek = state.peek.as_mut().expect("a Peek");
                    (peek.is_loading, peek.can_go_back, peek.can_go_forward) = (false, false, true);
                }),
                Click(BACK),
                Click(FORWARD),
            ],
        ),
        s(
            "peek_close_control",
            vec![
                Click(CLOSE),
                Host("the host detaches the Peek", gone),
                Facts,
            ],
        ),
        s(
            "peek_promote_control",
            vec![
                Click(PROMOTE),
                Host("the host adopts the Peek", gone),
                Facts,
            ],
        ),
        // The peeked page becomes the trailing pane beside its page.
        s(
            "peek_split_control",
            vec![
                Click(SPLIT),
                Host("the host shows the Peek beside its page", gone),
                Facts,
            ],
        ),
        o(
            "peek_close_melts",
            vec![
                Facts,
                Click(CLOSE),
                Click(At::Point("outside the card again", 280.0, 400.0)),
                Clock(220),
                Facts,
                Host("the host detaches the Peek", gone),
                Clock(220),
                Facts,
            ],
        ),
        o("peek_promote_skips_the_melt", vec![Click(PROMOTE), Facts]),
        s(
            "peek_outside_press",
            vec![
                Click(At::Point("the island beside the card", 280.0, 400.0)),
                Host("the host detaches the Peek", gone),
            ],
        ),
        s(
            "peek_inside_press",
            vec![
                Click(At::Point("the card's page", 700.0, 400.0)),
                Facts,
                ChromeKeyboard(true),
                Key("escape"),
            ],
        ),
        s(
            "peek_sidebar_press",
            vec![Click(At::Named(Role::Tab, "Alpha")), Facts],
        ),
        s(
            "peek_keys_need_the_keyboard",
            vec![
                Key("escape"),
                Key("cmd-w"),
                Key("cmd-o"),
                ChromeKeyboard(true),
                Key("cmd-w"),
            ],
        ),
        s(
            "peek_key_escape",
            vec![
                ChromeKeyboard(true),
                Key("escape"),
                Host("the host detaches the Peek", gone),
                Key("escape"),
            ],
        ),
        s("peek_key_close", vec![ChromeKeyboard(true), Key("cmd-w")]),
        s("peek_key_promote", vec![ChromeKeyboard(true), Key("cmd-o")]),
        s(
            "peek_keys_below_the_palette",
            vec![
                Command(crate::commands::Command::NewTab),
                Key("escape"),
                Key("escape"),
            ],
        ),
        s(
            "peek_copy_link",
            vec![
                Command(crate::commands::Command::CopyCurrentUrl),
                Clipboard,
                Click(At::In(SCOPE, Button, "Copy link")),
                Clipboard,
                Facts,
                Click(CLOSE),
            ],
        ),
        s(
            "peek_zoom",
            vec![
                Host("the Peek is zoomed", |state| {
                    (state.zoom_on_peek, state.zoom_percent) = (true, 150)
                }),
                Click(At::In(SCOPE, Button, "Zoom 150%, reset")),
                Host("the zoom is reset", |state| state.zoom_percent = 100),
            ],
        ),
        s(
            "peek_find_row",
            vec![
                Host("find opens on the Peek", |state| {
                    state.surfaces.push(peek_find_surface())
                }),
                Facts,
                Click(At::In(SCOPE, Button, "Close find")),
                Host("find closes", |state| state.surfaces.clear()),
                Facts,
            ],
        ),
        s(
            "peek_recedes_and_returns",
            vec![
                Clock(220),
                Facts,
                Host("the host detaches the Peek", gone),
                Clock(220),
                Facts,
            ],
        ),
    ]
}

/// The sidebar's seed with Home in a theme of its own, so the frame's travel
/// between the two spaces shows in its facts.
fn swipe_seed(state: &mut WindowState) {
    sidebar_seed(state);
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        let home = browser
            .spaces
            .iter_mut()
            .find(|space| space.id == HOME)
            .expect("Home");
        home.theme = crate::theme::PRESETS[3].space_theme();
    });
}

/// The swipe's seed with more rows than the sidebar holds: its region
/// scrolls.
fn long_list_seed(state: &mut WindowState) {
    swipe_seed(state);
    state
        .tabs
        .extend((100..140).map(|n| tab(n, &format!("Row {n}"))));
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
    let s = |name, steps| Script {
        name,
        seed: swipe_seed,
        scope: "no surface",
        steps,
    };
    vec![
        s(
            "swipe_commits",
            vec![
                Hover(ON),
                BEGAN,
                Scroll(3, -40.0, 0.0),
                Facts,
                Moved(T, "Beta"),
                Scroll(3, -100.0, 0.0),
                Facts,
                Moved(T, "Beta"),
                ENDED,
                Facts,
                Host("the host selects Home", lands),
                Clock(500),
                Facts,
            ],
        ),
        s(
            "swipe_springs_back",
            vec![
                Hover(ON),
                BEGAN,
                Scroll(3, -30.0, 0.0),
                Facts,
                Moved(T, "Beta"),
                ENDED,
                Clock(500),
                Facts,
                Moved(T, "Beta"),
                after(),
            ],
        ),
        s(
            "swipe_rubber_bands",
            vec![
                Hover(ON),
                BEGAN,
                Scroll(3, 60.0, 0.0),
                Facts,
                Moved(T, "Beta"),
                ENDED,
                Clock(500),
                Facts,
                after(),
            ],
        ),
        s(
            "swipe_ignores_momentum",
            vec![
                Hover(ON),
                Scroll(7, -100.0, 0.0),
                Facts,
                Moved(T, "Beta"),
                after(),
            ],
        ),
        s(
            "swipe_ignores_vertical",
            vec![
                Hover(ON),
                BEGAN,
                Scroll(3, 0.0, -60.0),
                Facts,
                ENDED,
                Facts,
                after(),
            ],
        ),
        s(
            "swipe_wheel",
            vec![
                Hover(ON),
                Scroll(3, -140.0, 2.0),
                Facts,
                Moved(T, "Beta"),
                Clock(200),
                Facts,
                Host("the host selects Home", lands),
                Clock(500),
                Facts,
            ],
        ),
        Script {
            name: "swipe_inert_under_the_draft",
            seed: profiles_seed,
            scope: "no surface",
            steps: vec![
                Command(crate::commands::Command::NewSpace),
                Hover(ON),
                BEGAN,
                Scroll(3, -100.0, 0.0),
                Facts,
                ENDED,
                Facts,
            ],
        },
        s(
            "swipe_inert_in_the_library",
            vec![
                Click(At::Named(
                    Role::Button,
                    super::library::LIBRARY_BUTTON_LABEL,
                )),
                Hover(ON),
                BEGAN,
                Scroll(3, -100.0, 0.0),
                Facts,
                ENDED,
                Facts,
            ],
        ),
        Script {
            name: "swipe_holds_the_region",
            seed: long_list_seed,
            scope: "no surface",
            steps: vec![
                Hover(ON),
                BEGAN,
                Scroll(3, -40.0, 0.0),
                Scroll(3, 0.0, -60.0),
                Moved(T, "Beta"),
                ENDED,
                Clock(500),
                Moved(T, "Beta"),
                after(),
            ],
        },
        Script {
            name: "sidebar_region_scrolls",
            seed: long_list_seed,
            scope: "no surface",
            steps: vec![
                Hover(ON),
                Scroll(3, 0.0, -60.0),
                Clock(400),
                Moved(T, "Beta"),
                Moved(T, "Docs"),
                Click(tabbed(T, "Gamma")),
                Host("the host selects Home", |state| {
                    crate::apply_active_space_projection(state, Some(HOME));
                }),
                Clock(400),
                Host("the host selects Work", |state| {
                    crate::apply_active_space_projection(state, Some(SPACE));
                }),
                Clock(400),
                Moved(T, "Beta"),
            ],
        },
        s(
            "swipe_below_the_palette",
            vec![
                Command(crate::commands::Command::NewTab),
                Hover(ON),
                BEGAN,
                Scroll(3, -100.0, 0.0),
                Facts,
                ENDED,
                Clock(500),
                Facts,
            ],
        ),
        // Tab: Address, Site settings, the Reading folder, New Tab, Alpha.
        s(
            "space_switch_keeps_new_tab_focused",
            vec![
                ChromeKeyboard(true),
                Key("tab"),
                Key("tab"),
                Key("tab"),
                Key("tab"),
                Host("the host selects Home", lands),
                Clock(400),
                Key("tab"),
            ],
        ),
        s(
            "space_switch_drops_a_focused_row",
            vec![
                ChromeKeyboard(true),
                Key("tab"),
                Key("tab"),
                Key("tab"),
                Key("tab"),
                Key("tab"),
                Host("the host selects Home", lands),
                Clock(400),
                Key("tab"),
            ],
        ),
        s(
            "a_focused_row_closes",
            vec![
                ChromeKeyboard(true),
                Key("tab"),
                Key("tab"),
                Key("tab"),
                Key("tab"),
                Key("tab"),
                Host("the host closes Alpha", |state| {
                    state.tabs.retain(|tab| tab.key != key(1))
                }),
                Key("tab"),
            ],
        ),
        s(
            "space_slide_settles",
            vec![
                Click(tabbed(T, "Home")),
                Host("the host selects Home", lands),
                Clock(400),
                Facts,
                Moved(T, "Home"),
            ],
        ),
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

#[test]
#[should_panic(expected = "transient UI left drag zones active")]
fn a_new_popup_cannot_inherit_old_window_drag_zones() {
    let mut zones = Zones::default();
    let mut log = Vec::new();
    zones.digest(
        vec![r#"{"type":"window_drag_zones","zones":[{"x":0,"y":0,"w":120,"h":30}]}"#.into()],
        &mut log,
    );
    zones.digest(vec![r#"{"type":"transient_ui_opened"}"#.into()], &mut log);
}

/// Every script does what its expected log says: the whole chrome, against all
/// of the logs, on the one comparator.
#[test]
fn every_script_matches_its_expected_log() {
    let mut failures = String::new();
    let mut compared = 0;
    for script in all_scripts() {
        let log = run(&mut SecantDriver::mount_product(script.seed), &script);
        match held_to(script.name) {
            None => failures.push_str(&format!("{}: no expected log\n", script.name)),
            Some(want) => {
                compared += 1;
                if let Some(report) = diff(&want, &log) {
                    failures.push_str(&format!("{}:\n{report}", script.name));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures}");
    assert_eq!(compared, 165, "every script ran");
}

/// Every expected log belongs to a script, so none can quietly stop running.
#[test]
fn every_expected_log_has_a_script() {
    let all = all_scripts();
    let scripts: Vec<&str> = all.iter().map(|script| script.name).collect();
    let directory = expected_path("any")
        .parent()
        .expect("a directory")
        .to_path_buf();
    let mut logs = 0;
    for file in std::fs::read_dir(directory).expect("the expected logs") {
        let name = file
            .expect("a log")
            .file_name()
            .into_string()
            .expect("a UTF-8 name");
        let script = name.strip_suffix(".txt").expect("only logs");
        assert!(scripts.contains(&script), "{name} has no script");
        logs += 1;
    }
    assert_eq!(logs, scripts.len(), "one log per script");
}

/// The comparator is strict where it says it is: a reordered event, a line
/// gone, and a repeat each fail it, while what it allows to move passes.
#[test]
fn the_comparator_holds_order_and_counts() {
    let log =
        |lines: &[&str]| -> Vec<String> { lines.iter().map(|line| line.to_string()).collect() };
    let base = log(&[
        "step 0: x",
        "  event a",
        "  zones present",
        "  event b",
        "  names Tab \"A\"",
        "  names Tab \"B\"",
    ]);
    assert_eq!(diff(&base, &base), None);
    let geometry_moved = log(&[
        "step 0: x",
        "  event a",
        "  event b",
        "  zones present",
        "  names Tab \"B\"",
        "  names Tab \"A\"",
    ]);
    assert_eq!(
        diff(&base, &geometry_moved),
        None,
        "geometry and names may move"
    );
    let reordered = log(&[
        "step 0: x",
        "  event b",
        "  zones present",
        "  event a",
        "  names Tab \"A\"",
        "  names Tab \"B\"",
    ]);
    assert!(diff(&base, &reordered).is_some(), "events keep their order");
    let repeated = log(&[
        "step 0: x",
        "  event a",
        "  event a",
        "  zones present",
        "  event b",
        "  names Tab \"A\"",
        "  names Tab \"B\"",
    ]);
    assert!(
        diff(&base, &repeated).is_some(),
        "a repeated event is a different log"
    );
    let lost = log(&[
        "step 0: x",
        "  event a",
        "  zones present",
        "  names Tab \"A\"",
        "  names Tab \"B\"",
    ]);
    assert!(
        diff(&base, &lost).is_some(),
        "a lost event is a different log"
    );
    let renamed = log(&[
        "step 1: x",
        "  event a",
        "  zones present",
        "  event b",
        "  names Tab \"A\"",
        "  names Tab \"B\"",
    ]);
    assert!(
        diff(&base, &renamed).is_some(),
        "the steps themselves are compared"
    );
}

/// The gate is deterministic: the same script on a fresh frame logs the same.
#[test]
fn the_gate_is_deterministic() {
    for script in all_scripts() {
        let first = run(&mut SecantDriver::mount_product(script.seed), &script);
        let second = run(&mut SecantDriver::mount_product(script.seed), &script);
        assert_eq!(diff(&first, &second), None, "{}", script.name);
        // Host events, or what the digest folds them into.
        let hosted = |line: &&String| {
            ["  event ", "  zones ", "  claims ", "  glass "]
                .iter()
                .any(|kind| line.starts_with(kind))
        };
        assert!(
            first.iter().any(|line| hosted(&line)),
            "{}: the log records host events",
            script.name
        );
    }
}

/// A Secant Today list that selects the row BELOW the one pressed: plausible
/// to look at, wrong in what it tells the host.
fn wrong_today(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> secant::El {
    use secant::prelude::*;
    let model = SidebarModel::capture(&state.borrow());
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
                        bridge.emit(crate::host_event::HostEvent::TabSelected {
                            target: target.clone(),
                        });
                    }
                }),
        );
    }
    column().label("Sidebar").child(list)
}

/// The gate fails what differs: a Secant surface that selects the wrong
/// tab is caught on the host event it sends.
#[test]
fn the_gate_fails_a_wrong_secant_surface() {
    let script = Script {
        name: "select",
        seed: sidebar_seed,
        scope: "Sidebar",
        steps: vec![Step::Click(At::Named(Role::Tab, "Gamma"))],
    };
    let right = run(&mut SecantDriver::mount_product(script.seed), &script);
    let wrong = run(&mut SecantDriver::mount(script.seed, wrong_today), &script);
    let again = run(&mut SecantDriver::mount(script.seed, wrong_today), &script);
    assert_eq!(
        diff(&wrong, &again),
        None,
        "the Secant driver is deterministic"
    );
    let report = diff(&right, &wrong).expect("a wrong surface fails the gate");
    let gamma = key(3).uuid().to_string();
    let alpha = key(1).uuid().to_string();
    assert!(
        report.lines().any(|line| line.starts_with("  - event")
            && line.contains("tab_selected")
            && line.contains(&gamma)),
        "{report}"
    );
    assert!(
        report.lines().any(|line| line.starts_with("  + event")
            && line.contains("tab_selected")
            && line.contains(&alpha)),
        "{report}"
    );
}

/// Run `names` of the sidebar's scripts against their expected logs; every
/// difference, by script.
fn secant_sidebar_differences(names: &[&str]) -> String {
    secant_differences(sidebar_scripts(), names)
}

/// Run `names` of `scripts` on the product's root against their expected logs;
/// every difference, by script.
fn secant_differences(scripts: Vec<Script>, names: &[&str]) -> String {
    let mut failures = String::new();
    for script in scripts
        .into_iter()
        .filter(|script| names.contains(&script.name))
    {
        let log = run(&mut SecantDriver::mount_product(script.seed), &script);
        let want = held_to(script.name).expect("an expected log");
        if let Some(report) = diff(&want, &log) {
            failures.push_str(&format!("{}:\n{report}", script.name));
        }
    }
    failures
}

/// The sidebar does what its logs say.
#[test]
fn the_secant_sidebar_matches_its_logs() {
    let names = [
        "today_select_close",
        "favorites",
        "new_tab",
        "today_drag_reorder",
        "today_drag_split",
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
    let failures = secant_sidebar_differences(&names);
    assert!(failures.is_empty(), "{failures}");
}

/// The Peek card does what its logs say.
#[test]
fn the_secant_peek_matches_its_logs() {
    let scripts = peek_scripts();
    let names: Vec<&str> = scripts.iter().map(|script| script.name).collect();
    let failures = secant_differences(scripts, &names);
    assert!(failures.is_empty(), "{failures}");
}

#[test]
fn sidebar_vertical_scroll_rejects_sideways_drift_until_a_new_swipe() {
    let mut driver = SecantDriver::mount_product(long_list_seed);
    for (kind, dx, dy) in [
        (5, 0., 0.),
        (3, 1., -45.),
        (3, -170., 0.),
        (6, 0., 0.),
        (7, -200., 0.),
    ] {
        driver.scroll(kind, 100., 700., dx, dy);
        assert!(driver.frame.swipe_ui.borrow().is_none());
    }
    driver.scroll(5, 100., 700., 0., 0.);
    driver.scroll(3, 100., 700., -140., 1.);
    assert!(driver.frame.swipe_ui.borrow().is_some());
    driver.scroll(6, 100., 700., 0., 0.);
}

/// The sheet swipes as its logs say.
#[test]
fn the_secant_swipe_matches_its_logs() {
    let scripts = swipe_scripts();
    let names: Vec<&str> = scripts.iter().map(|script| script.name).collect();
    let failures = secant_differences(scripts, &names);
    assert!(failures.is_empty(), "{failures}");
}

/// Mid-swipe the sheet holds both columns side by side, clipped to the
/// sidebar's full width, with the display column inert.
#[test]
fn the_secant_sheet_places_its_columns() {
    let mut driver = SecantDriver::mount_product(sidebar_seed);
    let (x, y) = (100.0, 700.0);
    driver.mouse(2, x, y, u32::MAX, 0, 0);
    driver.scroll(5, x, y, 0.0, 0.0);
    driver.scroll(3, x, y, -50.0, 0.0);
    let rect = |driver: &SecantDriver, key: &str| {
        driver.root.borrow_mut().ui().rect_of_key(key).expect(key)
    };
    let sheet = rect(&driver, "space-sheet");
    let (live, inert) = (rect(&driver, "space-column"), rect(&driver, "inert-column"));
    assert_eq!(
        (sheet[0], sheet[2]),
        (0.0, 200.0),
        "the sheet clips at the sidebar's edges"
    );
    assert_eq!(
        (live[0], live[2]),
        (-50.0, 200.0),
        "the anchor follows the finger"
    );
    assert_eq!(
        (inert[0], inert[2]),
        (150.0, 200.0),
        "the neighbour rides in one width behind it"
    );
    // A press on the display column stops there.
    assert!(
        driver.mouse(0, 175.0, 300.0, 0, 0, 1),
        "the display column's shield takes the press"
    );
    driver.mouse(1, 175.0, 300.0, 0, 0, 1);
    assert!(
        take_events()
            .iter()
            .all(|event| !event.contains("tab_selected")),
        "no row under the shield acted"
    );
    driver.scroll(6, x, y, 0.0, 0.0);
}

/// Where the sheet's columns stand, in every motion.
#[test]
fn the_sheet_model_places_its_columns() {
    use super::secant_sidebar::{SheetColumn, SheetModel, SheetMotion};
    let driver = SecantDriver::mount_product(swipe_seed);
    let state = driver.state.borrow();
    let space_of = |column: &SheetColumn| match column {
        SheetColumn::Space(model, _) => model.space,
        SheetColumn::Draft => None,
    };
    let at = |motion, draft| SheetModel::capture(&state, motion, draft);

    let next = at(
        SheetMotion::Swipe {
            anchor: SPACE,
            progress: 0.25,
        },
        false,
    )
    .expect("a sheet");
    assert_eq!(
        (space_of(&next.live), next.live_x, next.rail),
        (Some(SPACE), -50.0, Some((0, 0.25)))
    );
    let (column, x) = next.inert.as_ref().expect("the next space");
    assert_eq!((space_of(column), *x), (Some(HOME), 150.0));

    let edge = at(
        SheetMotion::Swipe {
            anchor: SPACE,
            progress: -0.1,
        },
        false,
    )
    .expect("a sheet");
    assert_eq!(
        (edge.live_x, edge.inert.is_none()),
        (20.0, true),
        "no space before the first"
    );

    let back = at(
        SheetMotion::Swipe {
            anchor: HOME,
            progress: -0.25,
        },
        false,
    )
    .expect("a sheet");
    let (column, x) = back.inert.as_ref().expect("the previous space");
    assert_eq!(
        (back.live_x, space_of(column), *x),
        (50.0, Some(SPACE), -150.0)
    );

    let slide = at(
        SheetMotion::Slide {
            from: HOME,
            direction: -1.0,
            eased: 0.25,
        },
        false,
    )
    .expect("a sheet");
    let (column, x) = slide.inert.as_ref().expect("the outgoing space");
    assert_eq!(
        (space_of(&slide.live), slide.live_x, space_of(column), *x),
        (Some(SPACE), -150.0, Some(HOME), 50.0)
    );

    let into = at(
        SheetMotion::Draft {
            to_draft: true,
            direction: 1.0,
            eased: 0.5,
        },
        true,
    )
    .expect("a sheet");
    let (column, x) = into.inert.as_ref().expect("the outgoing space");
    assert!(matches!(into.live, SheetColumn::Draft));
    assert_eq!(
        (into.live_x, space_of(column), *x),
        (100.0, Some(SPACE), -100.0)
    );

    let out = at(
        SheetMotion::Draft {
            to_draft: false,
            direction: 1.0,
            eased: 0.5,
        },
        true,
    )
    .expect("a sheet");
    let (column, x) = out.inert.as_ref().expect("the outgoing draft");
    assert!(matches!(column, SheetColumn::Draft));
    assert_eq!(
        (space_of(&out.live), out.live_x, *x),
        (Some(SPACE), 100.0, -100.0)
    );

    assert!(
        at(
            SheetMotion::Swipe {
                anchor: SPACE,
                progress: 0.25
            },
            true
        )
        .is_none(),
        "the draft holds the sheet"
    );
    assert!(
        at(
            SheetMotion::Draft {
                to_draft: true,
                direction: 1.0,
                eased: 0.5
            },
            false
        )
        .is_none(),
        "no draft to slide to"
    );
}

/// The top bar does what its logs say.
#[test]
fn the_secant_top_bar_matches_its_logs() {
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
    let failures = secant_differences(top_bar_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The prompt cards do what their logs say.
#[test]
fn the_secant_prompt_cards_match_their_logs() {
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
    let failures = secant_differences(prompt_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The command bar does what its logs say.
#[test]
fn the_secant_command_bar_matches_its_logs() {
    let names = [
        "command_bar_navigate",
        "command_bar_switch_tab",
        "command_bar_click_row",
        "command_bar_command",
        "command_bar_dismiss",
    ];
    let failures = secant_differences(command_bar_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The space draft does what its logs say.
#[test]
fn the_secant_space_draft_matches_its_logs() {
    let names = ["space_create", "space_create_keys", "space_create_cancel"];
    let failures = secant_differences(space_draft_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The Library does what its logs say.
#[test]
fn the_secant_library_matches_its_logs() {
    let names = [
        "library_search",
        "library_filter",
        "library_remove",
        "library_sections",
        "library_download_controls",
        "library_show_more",
    ];
    let failures = secant_differences(library_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The History page in its tab routes real result rows through the host
/// contract.
#[test]
fn the_secant_history_matches_its_logs() {
    let names = [
        "history_search",
        "history_navigate",
        "history_delete",
        "history_leave",
    ];
    let failures = secant_differences(history_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The extension popup does what its logs say.
#[test]
fn the_secant_extension_popup_matches_its_logs() {
    let names = [
        "extension_popup_dismiss",
        "extension_popup_right_click",
        "extension_popup_resize_and_close",
        "extension_popup_from_site_menu",
    ];
    let failures = secant_differences(extension_popup_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The sidebar edge does what its logs say.
#[test]
fn the_secant_sidebar_edge_matches_its_logs() {
    let names = [
        "sidebar_resize",
        "sidebar_resize_limits",
        "sidebar_resize_released_outside",
        "sidebar_resize_right_button",
        "sidebar_resize_collapsed",
        "sidebar_autohide",
        "sidebar_autohide_released_outside",
    ];
    let failures = secant_differences(sidebar_edge_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The rebind notice, media chip and split pair do what their logs say.
#[test]
fn the_secant_sidebar_parts_match_their_logs() {
    let names = [
        "rebind_notice",
        "media_chip",
        "media_chip_paused",
        "split_pair",
        "split_pair_drag",
        "split_pair_drag_onto",
        "split_pair_menu",
    ];
    let failures = secant_differences(sidebar_part_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The inline rename does what its logs say.
#[test]
fn the_secant_rename_matches_its_logs() {
    let names: Vec<&str> = rename_scripts().iter().map(|script| script.name).collect();
    let failures = secant_differences(rename_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The profile sheet does what its logs say.
#[test]
fn the_secant_profile_sheet_matches_its_logs() {
    let names: Vec<&str> = profile_sheet_scripts()
        .iter()
        .map(|script| script.name)
        .collect();
    let failures = secant_differences(profile_sheet_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The site menu's tooltips do what their logs say.
#[test]
fn the_secant_site_menu_tooltips_match_their_logs() {
    let failures = secant_differences(site_tooltip_scripts(), &["site_menu_tooltips"]);
    assert!(failures.is_empty(), "{failures}");
}

/// The theme picker does what its logs say.
#[test]
fn the_secant_theme_picker_matches_its_logs() {
    let names: Vec<&str> = theme_picker_scripts()
        .iter()
        .map(|script| script.name)
        .collect();
    let failures = secant_differences(theme_picker_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

#[test]
fn icon_picker_points_to_the_edited_space_and_keeps_search_focus() {
    let mut driver = SecantDriver::mount_product(profiles_seed);
    driver.push_frame(|frame| frame.open_icon_picker(crate::state::IconPickerTarget::Space(HOME)));
    for tab in ["Icon", "Emoji"] {
        if tab == "Emoji" {
            let (x, y) = aim(&mut driver, &At::Named(Role::Button, "Emoji")).unwrap();
            driver.mouse(0, x, y, 0, 0, 1);
            driver.mouse(1, x, y, 0, 0, 1);
        }
        let mut root = driver.root.borrow_mut();
        let ui = root.ui();
        assert_eq!(ui.focused_key(), Some(super::secant_icon_picker::FIELD));
        let [x, _, w, _] = ui
            .rect_of_key_in(super::drag_regions::probe_keys::SIDEBAR_FOOTER, "space-1")
            .unwrap();
        let [bx, _, bw, _] = ui.rect_of_key_in("beak", "pointer").unwrap();
        let [_, by, _, _] = ui.rect_of_key("beak").unwrap();
        let [_, y, _, h] = ui.rect_of_key(super::secant_icon_picker::PANEL).unwrap();
        assert!((bx + bw / 2.0 - x - w / 2.0).abs() < 0.5);
        assert!((by - y - h).abs() < 0.5);
    }
}

/// The icon picker does what its logs say.
#[test]
fn the_secant_icon_picker_matches_its_logs() {
    let names: Vec<&str> = icon_picker_scripts()
        .iter()
        .map(|script| script.name)
        .collect();
    let failures = secant_differences(icon_picker_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The DevTools dividers do what their logs say.
#[test]
fn the_secant_devtools_dividers_match_their_logs() {
    let names = [
        "devtools_divider_drag",
        "devtools_divider_below",
        "devtools_divider_menu",
        "devtools_divider_two_panes",
        "devtools_divider_missed_release",
        "devtools_divider_panel_closes",
    ];
    let failures = secant_differences(devtools_divider_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The Reading List does what its logs say.
#[test]
fn the_secant_reading_list_matches_its_logs() {
    let names = [
        "reading_list_open",
        "reading_list_mark",
        "reading_list_remove",
        "reading_list_collapse",
    ];
    let failures = secant_differences(reading_list_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// The Spaces overview does what its logs say.
#[test]
fn the_secant_spaces_overview_matches_its_logs() {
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
    let failures = secant_differences(overview_scripts(), &names);
    assert!(failures.is_empty(), "{failures}");
}

/// One pass over every script, for the record of how close a run is to its
/// log: writes each run and a summary to `TANGENT_GATE_PROBE_DIR`.
#[test]
#[ignore = "writes logs; run on demand"]
fn probe_every_script() {
    let dir = std::path::PathBuf::from(
        std::env::var("TANGENT_GATE_PROBE_DIR").expect("TANGENT_GATE_PROBE_DIR"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let mut summary = String::new();
    let (mut total, mut exact, mut clean) = (0, 0, 0);
    for script in all_scripts() {
        total += 1;
        let log = run(&mut SecantDriver::mount_product(script.seed), &script);
        let want = held_to(script.name).unwrap_or_default();
        let same = log == want;
        let report = diff(&want, &log);
        exact += usize::from(same);
        clean += usize::from(report.is_none());
        summary.push_str(&format!(
            "{} exact={same} diff_clean={}\n",
            script.name,
            report.is_none()
        ));
        std::fs::write(
            dir.join(format!("{}.got.txt", script.name)),
            log.join("\n") + "\n",
        )
        .unwrap();
        if let Some(report) = report {
            std::fs::write(dir.join(format!("{}.diff.txt", script.name)), report).unwrap();
        }
    }
    summary.push_str(&format!("TOTAL {total} exact {exact} diff_clean {clean}\n"));
    std::fs::write(dir.join("SUMMARY.txt"), summary).unwrap();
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
        if let Some(work) = browser
            .borrow_mut()
            .spaces
            .iter_mut()
            .find(|space| space.id == SPACE)
        {
            work.theme = theme;
        }
    });
}

/// Drive the real warning and footer through a transfer. The download rows
/// stand in for Chromium pushes. Only the overlay is rendered here.
#[test]
#[ignore = "writes PNGs; run on demand with TANGENT_SECANT_PNG_DIR"]
fn download_feedback_pngs() {
    use crate::state::{DownloadRow, DownloadState};
    use secant::Input;
    const NAME: &str = "Tangent-Nightly-202612191424.dmg";
    const KEEP: &str = "Download unverified file";
    let dir = std::path::PathBuf::from(std::env::var("TANGENT_SECANT_PNG_DIR").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let mut gpu = secant::gpu::Headless::new().unwrap();
    let driver = SecantDriver::mount_product(|state| {
        prompt_seed(
            state,
            crate::surfaces::SurfaceFacts::DownloadWarning(crate::surfaces::DownloadWarning {
                file_name: NAME.into(),
                summary: "This file type isn't commonly downloaded and it may be dangerous".into(),
                detail: None,
                actions: vec![
                    button(1, "Delete from history", true),
                    button(2, KEEP, false),
                ],
            }),
        );
        state.width = 820.;
        state.height = 580.;
        state.sidebar_width = 300.0.into();
        state.url_text = "https://tangent.place/download".into();
        state.tabs[1].title = "Download Tangent Nightly".into();
    });
    let (width, height) = driver.size;
    let theme = crate::theme::Theme::default_dark();
    let mut root = driver.root.borrow_mut();
    root.ui().set_reduced_motion(false);
    let [r, g, b] = secant_overlay::backdrop_under_color(&theme);
    let start = driver.now() + 1.;
    let mut tick = 0;
    let mut render = |root: &mut OverlayRoot, until: u32, name: &str| {
        let paint =
            OverlayPaint::capture(&driver.state.borrow(), &theme, &driver.frame.root_facts());
        while tick < until {
            tick += 1;
            root.layout(paint.clone(), width, height, start + tick as f64 / 60.);
        }
        if !name.is_empty() {
            gpu.render_over(
                root.ui().scene(),
                width,
                height,
                2.,
                [r as f64, g as f64, b as f64, 1.],
            )
            .unwrap()
            .write_png(dir.join(format!("download-{name}.png")))
            .unwrap();
        }
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut file = DownloadRow {
        filename: NAME.into(),
        kind: "Installer".into(),
        host: "tangent.place".into(),
        time_unix_sec: now,
        id: 22,
        icon_png: None,
        received_bytes: 0,
        total_bytes: Some(145_900_000),
        state: DownloadState::Held,
        actions: Default::default(),
        reason: String::new(),
    };
    let old = DownloadRow {
        id: 20,
        filename: "Getting started.pdf".into(),
        kind: "PDF".into(),
        time_unix_sec: now - 300,
        state: DownloadState::Complete,
        received_bytes: 184_000,
        total_bytes: Some(184_000),
        ..file.clone()
    };
    driver
        .state
        .borrow_mut()
        .set_recent_downloads(vec![old.clone()], 0, start);
    driver
        .state
        .borrow_mut()
        .set_active_downloads(vec![file.clone()], start);
    render(&mut root, 40, "warning");
    let (x, y) = root.ui().find_label(KEEP).unwrap();
    root.ui().input(Input::PointerMove { x, y });
    render(&mut root, 50, "over");
    root.ui().input(Input::PointerDown { x, y });
    render(&mut root, 60, "pressed");
    assert!(root.take_requests().is_empty());
    root.ui().input(Input::PointerUp { x, y });
    render(&mut root, 61, "");
    assert!(
        matches!(root.take_requests().as_slice(), [super::secant_sidebar::RootRequest::AnswerSurface { choices, .. }] if choices == &[2])
    );
    driver.state.borrow_mut().surfaces.clear();
    file.state = DownloadState::InProgress;
    file.received_bytes = 4_377_000;
    driver
        .state
        .borrow_mut()
        .set_active_downloads(vec![file.clone()], start + 61. / 60.);
    render(&mut root, 66, "release");
    assert!(root.ui().rect_of_key("download-notice").is_some());
    render(&mut root, 79, "flight");
    assert!(root.ui().rect_of_key("download-arrival").is_some());
    file.received_bytes = 61_278_000;
    driver
        .state
        .borrow_mut()
        .set_active_downloads(vec![file.clone()], start + 1.4);
    render(&mut root, 113, "running");
    assert!(root.ui().rect_of_key("download-arrival").is_none());
    let paused = DownloadRow {
        id: 21,
        filename: "Travel photos.zip".into(),
        kind: "Archive".into(),
        state: DownloadState::Paused,
        received_bytes: 80_000_000,
        total_bytes: Some(100_000_000),
        ..file.clone()
    };
    driver
        .state
        .borrow_mut()
        .set_active_downloads(vec![file.clone(), paused], start + 1.9);
    let [x, y, w, h] = root
        .ui()
        .rect_of_key_in(super::drag_regions::probe_keys::SIDEBAR_FOOTER, "downloads")
        .unwrap();
    root.ui().input(Input::PointerMove {
        x: x + w / 2.,
        y: y + h / 2.,
    });
    render(&mut root, 153, "hover");
    for key in ["recent-20", "recent-21", "recent-22"] {
        assert!(root.ui().rect_of_key(key).is_some());
    }
    root.ui().input(Input::PointerMove { x: 600., y: 300. });
    render(&mut root, 180, "");
    assert!(root.ui().rect_of_key("download-notice").is_none());
    file.state = DownloadState::Complete;
    file.received_bytes = file.total_bytes.unwrap();
    driver
        .state
        .borrow_mut()
        .set_recent_downloads(vec![file, old], 22, start + 3.);
    driver
        .state
        .borrow_mut()
        .set_active_downloads(vec![], start + 3.);
    render(&mut root, 240, "complete");
    assert!(root.ui().rect_of_key("download-status").is_some());
    render(&mut root, 361, "idle");
    assert!(root.ui().rect_of_key("download-status").is_none());
}

fn held_download() -> crate::state::DownloadRow {
    crate::state::DownloadRow {
        filename: "Nebula-arm64.dmg".into(),
        kind: "Installer".into(),
        host: "nebula.gg".into(),
        time_unix_sec: 0,
        id: 22,
        icon_png: None,
        received_bytes: 90,
        total_bytes: Some(100),
        state: crate::state::DownloadState::Held,
        actions: crate::state::DownloadActions {
            keep: true,
            discard: true,
            ..Default::default()
        },
        reason: "This file type isn't commonly downloaded and it may be dangerous".into(),
    }
}

/// A held download's row at rest, open and with each answer pointed at, in
/// the sidebar, the recent downloads and the Library, light and dark, at the
/// usual and the narrowest sidebar.
#[test]
#[ignore = "writes PNGs; run on demand with TANGENT_SECANT_PNG_DIR"]
fn held_download_pngs() {
    use crate::state::{DownloadRow, DownloadState};
    use secant::Input;
    let dir = std::path::PathBuf::from(std::env::var("TANGENT_SECANT_PNG_DIR").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let mut gpu = secant::gpu::Headless::new().unwrap();
    for look in ["Midnight", "Linen"] {
        let preset = crate::theme::PRESETS
            .iter()
            .position(|preset| preset.name == look)
            .unwrap();
        PNG_PRESET.set(preset);
        for side in [300., 200.] {
            for library in [false, true] {
                let driver = SecantDriver::mount_product(png_seed);
                let theme = active_theme(&driver.state.borrow());
                {
                    let mut state = driver.state.borrow_mut();
                    state.width = 820.;
                    state.height = 580.;
                    state.sidebar_width = side.into();
                    let held = held_download();
                    let old = |id: u32| DownloadRow {
                        id,
                        filename: format!("Report {id}.pdf"),
                        kind: "PDF".into(),
                        state: DownloadState::Complete,
                        actions: Default::default(),
                        reason: String::new(),
                        ..held.clone()
                    };
                    state.set_recent_downloads(vec![old(20)], 0, 0.);
                    state.downloads_list = (1..=20).map(old).collect();
                    state.downloads_total = 20;
                    state.set_active_downloads(vec![held], 0.);
                }
                let (width, height) = (820., 580.);
                let mut driver = driver;
                if library {
                    driver.command(crate::commands::Command::Downloads);
                }
                let mut root = driver.root.borrow_mut();
                root.ui().set_reduced_motion(false);
                let (r, g, b) = crate::theme::hsl_to_rgb(
                    theme.frame_base.h,
                    theme.frame_base.s,
                    theme.frame_base.l,
                );
                let start = driver.now() + 1.;
                let mut tick = 0;
                let place = if library { "library" } else { "sidebar" };
                let mut render = |root: &mut OverlayRoot, frames: u32, name: &str| {
                    let paint = OverlayPaint::capture(
                        &driver.state.borrow(),
                        &theme,
                        &driver.frame.root_facts(),
                    );
                    for _ in 0..frames {
                        tick += 1;
                        root.layout(paint.clone(), width, height, start + tick as f64 / 60.);
                    }
                    gpu.render_over(
                        root.ui().scene(),
                        width,
                        height,
                        2.,
                        [r as f64, g as f64, b as f64, 1.],
                    )
                    .unwrap()
                    .write_png(dir.join(format!("held-{look}-{side}-{place}-{name}.png")))
                    .unwrap();
                };
                render(&mut root, 60, "rest");
                if library {
                    let [x, y, w, h] = root.ui().rect_of_key("library-list").unwrap();
                    root.ui().input(Input::PointerMove {
                        x: x + w / 2.,
                        y: y + h / 2.,
                    });
                    root.ui().input(Input::Scroll {
                        x: x + w / 2.,
                        y: y + h / 2.,
                        dx: 0.,
                        dy: -40.,
                        precise: false,
                        phase: secant::ScrollPhase::Wheel,
                    });
                    render(&mut root, 8, "scrolled");
                    continue;
                }
                let [x, y, w, h] = root.ui().rect_of_key("download-status").unwrap();
                root.ui().input(Input::PointerMove {
                    x: x + w / 2.,
                    y: y + h / 2.,
                });
                render(&mut root, 20, "opening");
                render(&mut root, 40, "open");
                for answer in ["Keep", "Delete"] {
                    let (x, y) = root
                        .ui()
                        .find_label(&format!("{answer} Nebula-arm64.dmg"))
                        .unwrap();
                    root.ui().input(Input::PointerMove { x, y });
                    render(&mut root, 20, &answer.to_lowercase());
                }
                let [x, y, w, h] = root
                    .ui()
                    .rect_of_key_in(super::drag_regions::probe_keys::SIDEBAR_FOOTER, "downloads")
                    .unwrap();
                root.ui().input(Input::PointerMove {
                    x: x + w / 2.,
                    y: y + h / 2.,
                });
                render(&mut root, 60, "recent");
                let [x, y, w, h] = root.ui().rect_of_key("recent-22").unwrap();
                root.ui().input(Input::PointerMove {
                    x: x + w / 2.,
                    y: y + h / 2.,
                });
                render(&mut root, 60, "recent-open");
            }
        }
    }
}

/// The Secant overlay, headless, per theme preset, to PNG (2x): at rest,
/// with the command bar open on "gam", and with the site menu open. Over
/// the frame's resolved color (the underlay and page are not drawn here).
/// `TANGENT_SECANT_PNG_DIR` names the directory; `TANGENT_SECANT_PNG_THEMES`
/// a comma list of presets (default: all).
#[test]
#[ignore = "writes PNGs; run on demand"]
fn secant_overlay_pngs() {
    use super::secant_sidebar::RootRequest;
    let dir = std::path::PathBuf::from(
        std::env::var("TANGENT_SECANT_PNG_DIR").expect("TANGENT_SECANT_PNG_DIR"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let wanted = std::env::var("TANGENT_SECANT_PNG_THEMES").ok();
    let mut headless = secant::gpu::Headless::new().expect("a GPU");
    for (index, preset) in crate::theme::PRESETS.iter().enumerate() {
        if wanted.as_deref().is_some_and(|list| {
            !list
                .split(',')
                .any(|name| name.trim().eq_ignore_ascii_case(preset.name))
        }) {
            continue;
        }
        PNG_PRESET.set(index);
        let mut driver = SecantDriver::mount_product(png_seed);
        let theme = active_theme(&driver.state.borrow());
        let (r, g, b) =
            crate::theme::hsl_to_rgb(theme.frame_base.h, theme.frame_base.s, theme.frame_base.l);
        let under = [r as f64, g as f64, b as f64, 1.0];
        let slug = preset.name.to_lowercase().replace(' ', "-");
        let shots: [(&str, Vec<RootRequest>); 3] = [
            ("rest", vec![]),
            (
                "command_bar",
                vec![
                    RootRequest::OpenPalette,
                    RootRequest::PaletteInput("gam".into()),
                ],
            ),
            (
                "site_menu",
                vec![RootRequest::ClosePalette, RootRequest::ToggleSiteMenu],
            ),
        ];
        for (shot, requests) in shots {
            driver.frame.run_root_requests(requests);
            driver.settle();
            let (width, height) = driver.size;
            let image = {
                let mut root = driver.root.borrow_mut();
                // Let the opens' motion run out on the host clock (1.5 s), a frame per refresh.
                for _ in 0..90 {
                    std::thread::sleep(std::time::Duration::from_secs_f64(1.0 / 60.0));
                    root.ui().frame_at(width, height, super::host_now());
                }
                headless
                    .render_over(root.ui().scene(), width, height, 2.0, under)
                    .unwrap()
            };
            let path = dir.join(format!("secant_{shot}_{slug}.png"));
            image.write_png(&path).unwrap();
            println!("{}", path.display());
        }
        // Landing: the menu closes and the space empties.
        driver
            .frame
            .run_root_requests(vec![RootRequest::ToggleSiteMenu]);
        driver.state.borrow_mut().empty_state = true;
        driver.settle();
        let (width, height) = driver.size;
        let image = {
            let mut root = driver.root.borrow_mut();
            for _ in 0..30 {
                std::thread::sleep(std::time::Duration::from_secs_f64(1.0 / 60.0));
                root.ui().frame_at(width, height, super::host_now());
            }
            headless
                .render_over(root.ui().scene(), width, height, 2.0, under)
                .unwrap()
        };
        let path = dir.join(format!("secant_landing_{slug}.png"));
        image.write_png(&path).unwrap();
        println!("{}", path.display());
    }
}

/// The host's answer to Landing's "ga": searches, a visited page and an
/// address, as its autocomplete pushes them.
fn landing_png_suggestions(state: &mut WindowState) {
    use crate::state::{PaletteSuggestion, PaletteSuggestionKind::*};
    let row = |title: &str, url: &str, kind| PaletteSuggestion {
        title: title.into(),
        url: url.into(),
        kind,
    };
    state.palette_suggestions = vec![
        row("ga", "https://www.google.com/search?q=ga", Search),
        row("games", "https://www.google.com/search?q=games", Search),
        row(
            "garden planner",
            "https://www.google.com/search?q=garden+planner",
            Search,
        ),
        row(
            "Gamma function",
            "https://en.wikipedia.org/wiki/Gamma_function",
            History,
        ),
        row(
            "game night ideas",
            "https://www.google.com/search?q=game+night+ideas",
            Search,
        ),
        row("Gatsby", "https://www.gatsbyjs.com/", Url),
    ];
}

/// Landing, headless, per theme preset, to PNG (2x): at rest, with a
/// place under the pointer, in a narrow window, with its field holding the
/// keyboard, with "ga" typed and the host's completions under it, and with ↓
/// pressed twice. `TANGENT_SECANT_PNG_DIR` names the
/// directory; `TANGENT_SECANT_PNG_THEMES` a comma list of presets (default:
/// all); `TANGENT_SECANT_PNG_TRANSLUCENCY` the space's translucency (0..1).
#[test]
#[ignore = "writes PNGs; run on demand"]
fn secant_landing_pngs() {
    let dir = std::path::PathBuf::from(
        std::env::var("TANGENT_SECANT_PNG_DIR").expect("TANGENT_SECANT_PNG_DIR"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let wanted = std::env::var("TANGENT_SECANT_PNG_THEMES").ok();
    let translucency: f32 = std::env::var("TANGENT_SECANT_PNG_TRANSLUCENCY")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.0);
    let mut headless = secant::gpu::Headless::new().expect("a GPU");
    for (index, preset) in crate::theme::PRESETS.iter().enumerate() {
        if wanted.as_deref().is_some_and(|list| {
            !list
                .split(',')
                .any(|name| name.trim().eq_ignore_ascii_case(preset.name))
        }) {
            continue;
        }
        PNG_PRESET.set(index);
        let mut driver = SecantDriver::mount_product(png_seed);
        BROWSER.with(|browser| {
            if let Some(work) = browser
                .borrow_mut()
                .spaces
                .iter_mut()
                .find(|space| space.id == SPACE)
            {
                work.theme.translucency = translucency;
            }
        });
        driver.host(|state| {
            state.empty_state = true;
            state.local_hour = 9;
        });
        let theme = active_theme(&driver.state.borrow());
        let (r, g, b) =
            crate::theme::hsl_to_rgb(theme.frame_base.h, theme.frame_base.s, theme.frame_base.l);
        let under = [r as f64, g as f64, b as f64, 1.0];
        let slug = preset.name.to_lowercase().replace(' ', "-");
        let mut shoot = |driver: &mut SecantDriver, shot: &str| {
            driver.settle();
            let (width, height) = driver.size;
            let image = {
                let mut root = driver.root.borrow_mut();
                for _ in 0..60 {
                    std::thread::sleep(std::time::Duration::from_secs_f64(1.0 / 60.0));
                    root.ui().frame_at(width, height, super::host_now());
                }
                headless
                    .render_over(root.ui().scene(), width, height, 2.0, under)
                    .unwrap()
            };
            let path = dir.join(format!("landing_{shot}_{slug}.png"));
            image.write_png(&path).unwrap();
            println!("{}", path.display());
        };
        shoot(&mut driver, "rest");
        let place =
            aim(&mut driver, &At::Named(Role::Button, "History")).expect("History under the field");
        driver.mouse(2, place.0, place.1, u32::MAX, 0, 0);
        shoot(&mut driver, "hover");
        driver.mouse(2, 1.0, 1.0, u32::MAX, 0, 0);
        let size = driver.size;
        driver.resize(760.0, size.1);
        shoot(&mut driver, "narrow");
        driver.resize(size.0, size.1);
        driver.command(crate::commands::Command::NewTab);
        shoot(&mut driver, "focused");
        for key in ["g", "a"] {
            driver.key(&Keystroke::parse(key));
        }
        driver.host(landing_png_suggestions);
        shoot(&mut driver, "typed");
        for _ in 0..2 {
            driver.key(&Keystroke::parse("down"));
        }
        shoot(&mut driver, "armed");
    }
}

/// The host events of `kind` since the last read, as JSON.
fn events_of(kind: &str) -> Vec<serde_json::Value> {
    take_events()
        .iter()
        .filter_map(|json| serde_json::from_str::<serde_json::Value>(json).ok())
        .filter(|event| event["type"] == kind)
        .collect()
}

/// Support is available even in a build without accounts. Both entry points
/// must open the chosen public form without touching the account or active tab.
#[test]
fn support_commands_open_the_private_forms() {
    for landing in [false, true] {
        for (name, kind) in [
            ("send feedback", "feedback"),
            ("report a bug", "bug"),
            ("request a feature", "feature"),
        ] {
            let mut driver = SecantDriver::mount_product(page_seed);
            if landing {
                driver.host(|state| state.empty_state = true);
            }
            driver.command(Command::NewTab);
            for key in name.chars() {
                driver.key(&Keystroke::parse(&key.to_string()));
            }
            driver.host(landing_png_suggestions);
            take_events();
            assert!(driver.key(&Keystroke::parse("enter")));
            let events = selection_events();
            let actions: Vec<_> = events
                .iter()
                .filter(|e| {
                    matches!(
                        e["type"].as_str(),
                        Some(
                            "navigate"
                                | "browser_setting_action"
                                | "tab_selected"
                                | "palette_suggestion_chosen"
                        )
                    )
                })
                .collect();
            assert_eq!(actions.len(), 1, "{name} on landing={landing}: {events:?}");
            assert_eq!(actions[0]["type"], "navigate");
            assert_eq!(actions[0]["target"], "new_tab");
            assert_eq!(
                actions[0]["input"],
                format!("https://tangent.place/support/#{kind}"),
                "{name}, landing={landing}"
            );
        }
    }
}

/// Landing's field on the mounted chrome: each typed key asks the host to
/// autocomplete, its answer shows as rows hanging from a field that has not
/// moved (nor has the line under it), ↓ arms and Enter opens the armed row
/// at its exact URL, and the rows go when the keyboard does.
#[test]
fn landing_field_completes_in_place() {
    let mut driver = SecantDriver::mount_product(page_seed);
    driver.host(|state| state.empty_state = true);
    let rest = driver
        .rect_of_key(secant_landing::GLASS)
        .expect("Landing's field");
    let line = driver
        .rect_of_key("landing-actions")
        .expect("the line under it");
    driver.command(Command::NewTab);
    take_events();
    for key in ["g", "a"] {
        assert!(driver.key(&Keystroke::parse(key)));
    }
    let queries: Vec<String> = events_of("palette_query")
        .iter()
        .map(|event| event["input"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(queries, ["g", "ga"]);
    driver.host(landing_png_suggestions);
    let open = driver
        .rect_of_key(secant_landing::GLASS)
        .expect("the field with its rows");
    assert_eq!(open[..3], rest[..3], "the field stays where it was");
    assert!(
        open[3] > rest[3] + 200.0,
        "its rows hang under it: {open:?}"
    );
    assert_eq!(
        driver.rect_of_key("landing-actions"),
        Some(line),
        "the line under it stays where it was"
    );
    for row in ["Gamma", "ga", "games", "Gamma function", "Gatsby"] {
        assert!(
            driver.a11y().centre(Role::ListItem, row).is_some(),
            "no row {row:?}"
        );
    }
    // Gamma (the open tab) is armed first; two ↓ arm "games" (the keys
    // stay the host's too, as the command bar's do).
    for _ in 0..2 {
        driver.key(&Keystroke::parse("down"));
    }
    take_events();
    assert!(driver.key(&Keystroke::parse("enter")));
    let events = take_events();
    let of = |kind: &str| {
        events
            .iter()
            .filter_map(|json| serde_json::from_str::<serde_json::Value>(json).ok())
            .find(|event| event["type"] == kind)
    };
    let chosen = of("palette_suggestion_chosen").expect("the armed row opens");
    assert_eq!(
        (chosen["url"].as_str(), chosen["target"].as_str()),
        (
            Some("https://www.google.com/search?q=games"),
            Some("new_tab")
        )
    );
    assert!(
        of("palette_closed").is_some(),
        "the host's autocomplete stops"
    );
    assert_eq!(
        of("keyboard_claim_changed").map(|event| event["claimed"].clone()),
        Some(false.into())
    );
    assert!(driver.a11y().centre(Role::ListItem, "games").is_none());
    assert_eq!(driver.rect_of_key(secant_landing::GLASS), Some(rest));
}

/// Right at the end of the query puts the highlighted row's words in the
/// field to edit, in the command bar and on the start page, and one Cmd+Z
/// takes them back.
#[test]
fn right_takes_over_the_highlighted_row() {
    let keys = |driver: &mut SecantDriver, keys: &[&str]| {
        take_events();
        for key in keys {
            driver.key(&Keystroke::parse(key));
        }
        // What the field holds now, as the host is told.
        events_of("palette_query")
            .last()
            .map(|event| event["input"].as_str().unwrap().to_owned())
    };
    for landing in [false, true] {
        let mut driver = SecantDriver::mount_product(page_seed);
        if landing {
            driver.host(|state| state.empty_state = true);
        }
        driver.command(Command::NewTab);
        assert_eq!(keys(&mut driver, &["g", "a"]).as_deref(), Some("ga"));
        driver.host(landing_png_suggestions);
        // Inside the words the key moves the caret, as it always did.
        assert_eq!(keys(&mut driver, &["down", "down", "left", "right"]), None);
        assert_eq!(keys(&mut driver, &["right"]).as_deref(), Some("games"));
        assert!(
            driver.a11y().centre(Role::ListItem, "Gamma").is_none(),
            "the rows are the new words'"
        );
        assert_eq!(keys(&mut driver, &["!"]).as_deref(), Some("games!"));
        assert_eq!(keys(&mut driver, &["cmd-z"]).as_deref(), Some("games"));
        assert_eq!(keys(&mut driver, &["cmd-z"]).as_deref(), Some("ga"));
        assert_eq!(
            keys(&mut driver, &["cmd-shift-z"]).as_deref(),
            Some("games")
        );
        assert_eq!(keys(&mut driver, &["cmd-z"]).as_deref(), Some("ga"));
        // A page gives its address, an open tab too.
        driver.host(landing_png_suggestions);
        let page = ["down", "down", "down", "down", "right"];
        assert_eq!(
            keys(&mut driver, &page).as_deref(),
            Some("https://en.wikipedia.org/wiki/Gamma_function")
        );
        assert_eq!(keys(&mut driver, &["cmd-z"]).as_deref(), Some("ga"));
        let tab = keys(&mut driver, &["right"]).expect("the open tab's address");
        assert!(tab.contains("://"), "{tab}");
    }

    // The bar opens with the page's whole address selected: Right deselects
    // it, until a row is picked.
    let mut driver = SecantDriver::mount_product(page_seed);
    driver.command(Command::OpenLocation);
    driver.host(landing_png_suggestions);
    assert_eq!(keys(&mut driver, &["right"]), None);
    driver.key(&Keystroke::parse("escape"));
    driver.command(Command::OpenLocation);
    driver.host(landing_png_suggestions);
    assert!(keys(&mut driver, &["down", "right"]).is_some());

    // A command has no words to take over.
    let mut driver = SecantDriver::mount_product(page_seed);
    driver.command(Command::NewTab);
    let typed = ["t", "o", "g", "g", "l", "e"];
    assert_eq!(keys(&mut driver, &typed).as_deref(), Some("toggle"));
    assert_eq!(keys(&mut driver, &["down", "right"]), None);
}

/// A pressed row opens that row, whichever is armed; Escape lets the
/// keyboard go and takes the rows with it.
#[test]
fn landing_rows_take_a_press_and_leave_on_escape() {
    let mut driver = SecantDriver::mount_product(page_seed);
    driver.host(|state| state.empty_state = true);
    let rest = driver
        .rect_of_key(secant_landing::GLASS)
        .expect("Landing's field");
    let type_ga = |driver: &mut SecantDriver| {
        driver.command(Command::NewTab);
        for key in ["g", "a"] {
            driver.key(&Keystroke::parse(key));
        }
        driver.host(landing_png_suggestions);
    };
    type_ga(&mut driver);
    let row = aim(&mut driver, &At::Named(Role::ListItem, "garden planner")).expect("the row");
    take_events();
    driver.mouse(0, row.0, row.1, 0, 0, 1);
    driver.mouse(1, row.0, row.1, 0, 0, 1);
    let chosen = events_of("palette_suggestion_chosen");
    assert_eq!(chosen.len(), 1);
    assert_eq!(
        chosen[0]["url"],
        "https://www.google.com/search?q=garden+planner"
    );
    assert_eq!(driver.rect_of_key(secant_landing::GLASS), Some(rest));

    type_ga(&mut driver);
    assert!(driver.a11y().centre(Role::ListItem, "games").is_some());
    take_events();
    driver.key(&Keystroke::parse("escape"));
    let events = take_events();
    assert!(
        events.iter().any(|json| json.contains("palette_closed")),
        "{events:?}"
    );
    assert!(
        events.iter().any(|json| json.contains("\"claimed\":false")),
        "{events:?}"
    );
    assert!(driver.a11y().centre(Role::ListItem, "games").is_none());
    assert_eq!(driver.rect_of_key(secant_landing::GLASS), Some(rest));
}

/// About opened from Landing's field, by a press or by Enter, holds the
/// keyboard: the first Escape closes it.
#[test]
fn escape_closes_about_opened_from_landing() {
    for by_press in [true, false] {
        let mut driver = SecantDriver::mount_product(page_seed);
        driver.host(|state| state.empty_state = true);
        driver.command(Command::NewTab);
        for key in ["a", "b", "o", "u", "t"] {
            driver.key(&Keystroke::parse(key));
        }
        take_events();
        if by_press {
            let row =
                aim(&mut driver, &At::Named(Role::ListItem, "About Tangent")).expect("the row");
            driver.mouse(0, row.0, row.1, 0, 0, 1);
            driver.mouse(1, row.0, row.1, 0, 0, 1);
        } else {
            driver.key(&Keystroke::parse("enter"));
        }
        driver.settle();
        assert!(driver.state.borrow().about_open, "by_press={by_press}");
        let claims: Vec<bool> = events_of("keyboard_claim_changed")
            .iter()
            .map(|event| event["claimed"].as_bool().unwrap())
            .collect();
        assert_ne!(
            claims.last(),
            Some(&false),
            "About lets the keyboard go, by_press={by_press}: {claims:?}"
        );
        driver.key(&Keystroke::parse("escape"));
        assert!(!driver.state.borrow().about_open, "by_press={by_press}");
        assert_eq!(
            events_of("keyboard_claim_changed")
                .last()
                .map(|event| event["claimed"].clone()),
            Some(false.into())
        );
    }
}

/// Tab goes round About's own controls, never to what is behind the sheet,
/// and Escape closes it from any of them.
#[test]
fn tab_stays_on_about() {
    for empty in [false, true] {
        let mut stops: Vec<String> = Vec::new();
        for tabs in 1..=5 {
            let mut driver = SecantDriver::mount_product(page_seed);
            driver.state.borrow_mut().empty_state = empty;
            driver.command(Command::About);
            for _ in 0..tabs {
                driver.key(&Keystroke::parse("tab"));
            }
            let at = driver
                .root
                .borrow_mut()
                .ui()
                .focused_path()
                .expect("a control")
                .to_string();
            assert!(
                at.contains(super::secant_about::PANEL),
                "Tab {tabs} left the sheet for {at}"
            );
            stops.push(at);
            driver.key(&Keystroke::parse("escape"));
            assert!(
                !driver.state.borrow().about_open,
                "Escape after {tabs} Tabs"
            );
        }
        // Version, Settings, Copy Diagnostics, Close, and round again.
        assert_eq!(
            stops[..4]
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            4,
            "{stops:?}"
        );
        assert_eq!(stops[4], stops[0], "empty={empty}");
        // The last one closes the sheet on Return and on Space.
        for key in ["enter", "space"] {
            let mut driver = SecantDriver::mount_product(page_seed);
            driver.state.borrow_mut().empty_state = empty;
            driver.command(Command::About);
            driver.key(&Keystroke::parse("shift-tab"));
            driver.key(&Keystroke::parse(key));
            assert!(!driver.state.borrow().about_open, "{key} on Close");
        }
    }
}

/// The line under Landing's field runs its commands: a press on History
/// opens History in a tab.
#[test]
fn landing_line_runs_its_commands() {
    let mut driver = SecantDriver::mount_product(page_seed);
    driver.host(|state| state.empty_state = true);
    let history =
        aim(&mut driver, &At::Named(Role::Button, "History")).expect("History on the line");
    driver.mouse(0, history.0, history.1, 0, 0, 1);
    take_events();
    driver.mouse(1, history.0, history.1, 0, 0, 1);
    assert!(take_events().contains(
        &r#"{"type":"navigate","target":"new_tab","input":"tangent://history"}"#.to_string()
    ));
}

/// The places under Landing's field share its edges, and hold what they show
/// at every width a window can have: the keys, which end where the field's
/// own do, go first, then the glyphs.
#[test]
fn landing_places_fit_under_the_field() {
    let mut driver = SecantDriver::mount_product(page_seed);
    driver.host(|state| state.empty_state = true);
    // The sidebar here is 200 points wide. Each window's width, and what a
    // place shows beside its name in it.
    for (width, keys, glyph) in [
        (1400.0, true, true),
        (817.0, true, true),
        (815.0, false, true),
        (617.0, false, true),
        (615.0, false, false),
    ] {
        driver.resize(width, 600.0);
        let [x, _, w, _] = driver
            .rect_of_key(secant_landing::GLASS)
            .expect("Landing's field");
        let tree = driver.root.borrow_mut().ui().tree_json();
        let inside = |name: &str| -> Vec<(String, f32, f32)> {
            let key = format!("landing-place-{name}");
            tree["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|node| {
                    let (_, below) = node["path"].as_str()?.split_once(&key)?;
                    let [left, wide] = [0, 2].map(|i| node["rect"][i].as_f64().unwrap() as f32);
                    Some((below.to_owned(), left, left + wide))
                })
                .collect()
        };
        let places = ["History", "Downloads", "Settings"].map(inside);
        let [from, to] = [places[0][0].1, places[2][0].2];
        assert!(
            (from - x - 3.0).abs() < 1.0 && (to - x - w).abs() < 1.0,
            "at {width}: {from} to {to} under {x} and {w} wide"
        );
        for parts in &places {
            let (_, left, right) = parts[0];
            assert!(
                parts
                    .iter()
                    .skip(1)
                    .all(|&(_, a, b)| a >= left + 15.5 && b <= right - 15.5),
                "at {width}: wider than its place: {parts:?}"
            );
            // The glyph, the name and the row of keys.
            assert_eq!(
                parts
                    .iter()
                    .filter(|(below, ..)| below.matches('/').count() == 1)
                    .count(),
                1 + usize::from(keys) + usize::from(glyph),
                "at {width}: {parts:?}"
            );
        }
        let apart = [0, 1].map(|i| places[i + 1][0].1 - places[i][0].2);
        assert!(
            apart[0] >= 0.0 && (apart[0] - apart[1]).abs() < 1.5,
            "at {width}: the places are {apart:?} apart"
        );
    }
}

// ---- facts checked directly, without a log --------------------------------------------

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
#[test]
fn a_capturing_tab_says_so_on_its_row_and_in_the_bar() {
    use Role::{Status, Tab as T};
    use Step::*;
    let mut driver = SecantDriver::mount_product(capture_seed);
    let a11y = driver.a11y();
    let says = |name: &str| {
        a11y.named(T, name)
            .and_then(|node| node.description().map(str::to_string))
    };
    assert_eq!(says("Alpha").as_deref(), Some("Using your camera"));
    assert_eq!(
        says("Beta").as_deref(),
        Some("Using your microphone, sharing your screen")
    );
    assert_eq!(
        says("Gamma").as_deref(),
        Some("Playing audio, Using your camera"),
        "what the row said stays"
    );
    assert!(
        a11y.centre(Status, "Using your microphone, sharing your screen")
            .is_some(),
        "the bar's pill"
    );
    assert!(
        a11y.centre(Status, "Using your camera").is_none(),
        "the pill is the active tab's alone"
    );
    let row = a11y
        .named(T, "Alpha")
        .and_then(|node| node.bounds())
        .expect("Alpha's row");
    let (dx, dy) = super::capture::dot_centre(0);
    let (x, y) = (
        (row.x0 / a11y.scale) as f32 + dx,
        (row.y0 / a11y.scale) as f32 + dy,
    );
    let script = Script {
        name: "capture_dot",
        seed: capture_seed,
        scope: "Sidebar",
        steps: vec![
            Hover(At::Point("Alpha's dot", x, y)),
            Dwell(1000),
            Tooltip,
            Click(At::Point("Alpha's dot", x, y)),
        ],
    };
    let log = run(&mut driver, &script);
    assert!(
        log.iter()
            .any(|line| line.contains("tooltip") && line.contains("Using your camera")),
        "{log:#?}"
    );
    assert!(
        log.iter()
            .any(|line| line.contains(r#""type":"tab_selected""#)
                && line.contains("00000000-0000-0000-0000-000000000001")),
        "{log:#?}"
    );
}

/// A tab capturing nothing shows no dot and the bar no pill, and its row
/// says what it always said (the words `today_says` repeats are the kit's).
#[test]
fn no_capture_shows_nothing() {
    let mut driver = SecantDriver::mount_product(page_seed);
    let a11y = driver.a11y();
    for scope in ["Sidebar", "Navigation"] {
        let names = a11y.names(scope);
        assert!(
            names
                .iter()
                .all(|name| !name.contains("Using your") && !name.contains("Sharing your")),
            "{names:#?}"
        );
    }
    let gamma = a11y.named(Role::Tab, "Gamma").expect("Gamma's row");
    assert_eq!(gamma.description(), Some("Playing audio"));
    assert_eq!(
        a11y.named(Role::Tab, "Alpha")
            .expect("Alpha's row")
            .description(),
        None
    );
}

fn one_visit(state: &mut WindowState) {
    state.history_loading = false;
    state.history = vec![crate::state::HistoryEntry {
        url: "https://rust-lang.example/book".into(),
        title: "The Rust Book".into(),
        host: "rust-lang.example".into(),
        visit_time_unix_sec: 1_780_000_000,
        archived: None,
    }];
}

/// "Show more" asks for the next page of the same query, and is there only
/// while the host says it holds one.
#[test]
fn history_shows_more_only_while_the_host_holds_more() {
    use Role::Button;
    use Step::*;
    const MORE: &str = super::history::HISTORY_SHOW_MORE;
    let script = Script {
        name: "history_show_more",
        seed: history_seed,
        scope: super::history::HISTORY_PAGE_LABEL,
        steps: vec![
            Command(crate::commands::Command::History),
            Host("its tab opens", history_tab),
            Host("a page lands, with more behind it", |state| {
                one_visit(state);
                state.history_has_more = true;
            }),
            Click(At::Named(Button, MORE)),
            Host("the last page lands", |state| {
                state.history_has_more = false;
                state.history_loading = false;
            }),
            Click(At::Named(Button, MORE)),
        ],
    };
    let log = run(&mut SecantDriver::mount_product(history_seed), &script);
    let asked: Vec<_> = log
        .iter()
        .filter(|line| line.contains(r#""more":true"#))
        .collect();
    assert_eq!(
        asked,
        [
            r#"  event {"type":"history_query","target":{"profile_key":"Default","tab_id":"00000000-0000-0000-0000-000000000014"},"text":"","generation":1,"more":true}"#
        ],
        "{log:#?}"
    );
    let last = log
        .iter()
        .rposition(|line| line.starts_with("step 5"))
        .expect("the last step ran");
    assert_eq!(
        log[last + 1],
        "  missing target",
        "no button once the host holds no more"
    );
}

/// With nothing more to load, the page has no such button.
#[test]
fn history_without_more_has_no_button() {
    use Step::*;
    let script = Script {
        name: "history_no_more",
        seed: history_seed,
        scope: super::history::HISTORY_PAGE_LABEL,
        steps: vec![
            Command(crate::commands::Command::History),
            Host("its tab opens", history_tab),
            Host("a page lands", one_visit),
        ],
    };
    let mut driver = SecantDriver::mount_product(history_seed);
    let log = run(&mut driver, &script);
    let a11y = driver.a11y();
    let row = a11y
        .controls_in(super::history::HISTORY_PAGE_LABEL)
        .into_iter()
        .find(|(name, _)| name.contains("The Rust Book"))
        .expect("the visit is shown");
    let [_, top, _, height] = driver.rect_of_key(super::secant_history::PANEL).unwrap();
    assert!(
        row.1[1] + row.1[3] <= top + height,
        "the row is inside the page: {row:?}, {log:#?}"
    );
    assert!(
        a11y.centre(Role::Button, super::history::HISTORY_SHOW_MORE)
            .is_none()
    );
}

#[test]
fn translation_survives_page_input_and_dismissal_until_cancel_or_confirmation() {
    use super::translation::{Reply, Stage};
    use std::ffi::{c_char, c_void};
    extern "C" fn reply(_: *mut c_void, _: *const c_char) {}
    let mut driver = SecantDriver::mount_product(png_seed);
    let respond = |driver: &mut SecantDriver, json: &str| {
        driver
            .state
            .borrow_mut()
            .translation_panel
            .as_mut()
            .unwrap()
            .fixture_response(json);
        driver.settle();
    };
    let click = |driver: &mut SecantDriver, key: &str| {
        let [x, y, w, h] = driver
            .rect_of_key(key)
            .unwrap_or_else(|| panic!("missing {key}"));
        let (x, y) = (x + w / 2., y + h / 2.);
        driver.mouse(2, x, y, u32::MAX, 0, 0);
        driver.mouse(0, x, y, 0, 0, 1);
        driver.mouse(1, x, y, 0, 0, 1);
    };
    for cancel in [true, false] {
        let snapshot = r#"{"document":"one","strings":["Hello"]}"#;
        driver.frame.open_translation(
            0,
            std::ptr::null_mut(),
            snapshot.into(),
            Reply::new(std::ptr::null_mut(), reply),
        );
        respond(
            &mut driver,
            r#"{"status":"ready","pair":{"source":"en","target":"nl"},"languages":[{"id":"en","name":"English"},{"id":"nl","name":"Dutch"}]}"#,
        );
        driver.settle();
        click(&mut driver, "translation-primary");
        assert!(driver.rect_of_key("translation-busy").is_some());
        click(&mut driver, "translation-target");
        assert!(driver.rect_of_key("translation-languages").is_none());
        assert!(!driver.scroll(3, 640., 460., 0., -12.));
        assert!(!driver.mouse(0, 640., 460., 0, 0, 1));
        driver.mouse(1, 640., 460., 0, 0, 1);
        assert!(driver.rect_of_key("translation-panel").is_some());
        click(&mut driver, "translation-close");
        assert!(driver.rect_of_key("translation-panel").is_none());
        assert!(driver.rect_of_key("translation-busy").is_some());
        respond(&mut driver, r#"{"status":"progress","completed":1}"#);
        if cancel {
            click(&mut driver, "page-translation");
            assert!(driver.rect_of_key("translation-panel").is_some());
            click(&mut driver, "translation-primary");
            assert!(driver.state.borrow().translation_panel.is_none());
            assert!(driver.rect_of_key("page-translation").is_none());
        }
    }
    respond(&mut driver, r#"{"status":"result","values":["Hallo"]}"#);
    assert_eq!(
        driver
            .state
            .borrow()
            .translation_panel
            .as_ref()
            .unwrap()
            .model
            .stage,
        Stage::Applying
    );
    assert!(driver.rect_of_key("translation-busy").is_some());
    assert!(driver.rect_of_key("translation-check").is_none());
    driver
        .frame
        .project_translation("one".into(), "receipt".into(), false);
    // Match the driver's fast-forwarded frame clock.
    driver.state.borrow_mut().translation_completed_at = Some(driver.now());
    driver.settle();
    assert!(driver.rect_of_key("translation-panel").is_none());
    assert!(driver.rect_of_key("translation-check").is_some());
    driver.dwell(1500);
    assert!(driver.rect_of_key("translation-check").is_none());
    assert!(driver.rect_of_key("page-translation").is_some());
    driver
        .frame
        .project_translation("other".into(), String::new(), false);
    driver.settle();
    assert!(driver.rect_of_key("page-translation").is_none());
}

#[test]
fn translation_panel_tracks_the_icon_and_waits_for_the_renderer() {
    use super::translation::{Reply, Stage};
    use std::ffi::{c_char, c_void};
    extern "C" fn reply(_: *mut c_void, _: *const c_char) {}
    let mut driver = SecantDriver::mount_product(png_seed);
    let respond = |driver: &mut SecantDriver, json: &str| {
        driver
            .state
            .borrow_mut()
            .translation_panel
            .as_mut()
            .unwrap()
            .fixture_response(json);
        driver.settle();
    };
    let click = |driver: &mut SecantDriver, key: &str| {
        let [x, y, w, h] = driver
            .rect_of_key(key)
            .unwrap_or_else(|| panic!("missing {key}"));
        let (x, y) = (x + w / 2., y + h / 2.);
        driver.mouse(2, x, y, u32::MAX, 0, 0);
        driver.mouse(0, x, y, 0, 0, 1);
        driver.mouse(1, x, y, 0, 0, 1);
    };
    let snapshot = r#"{"document":"one","strings":["Москва","Россия"]}"#;
    driver.frame.open_translation(
        0,
        std::ptr::null_mut(),
        snapshot.into(),
        Reply::new(std::ptr::null_mut(), reply),
    );
    let ready = r#"{"status":"ready","pair":{"source":"ru","target":"en"},"languages":[{"id":"en","name":"English"},{"id":"fr","name":"French"},{"id":"ru","name":"Russian"}]}"#;
    respond(&mut driver, ready);
    driver.settle();
    let check_tip = |driver: &mut SecantDriver| {
        let [x, y, w, h] = driver.rect_of_key("page-translation").unwrap();
        let [ax, ay, aw, _] = driver.rect_of_key("translation-arrow").unwrap();
        assert!(
            (ax + aw / 2. - x - w / 2.).abs() <= 0.5,
            "button {x} {w}, tip {ax} {aw}"
        );
        assert!((ay - y - h).abs() <= 2.);
    };
    check_tip(&mut driver);
    click(&mut driver, "translation-target");
    assert!(driver.rect_of_key("language-fr").is_some());
    assert!(driver.key(&Keystroke::parse("escape")));
    click(&mut driver, "translation-primary");
    respond(&mut driver, r#"{"status":"progress","completed":1}"#);
    assert!(driver.rect_of_key("translation-loader").is_some());
    respond(
        &mut driver,
        r#"{"status":"result","values":["Moscow","Russia"]}"#,
    );
    assert_eq!(
        driver
            .state
            .borrow()
            .translation_panel
            .as_ref()
            .unwrap()
            .model
            .stage,
        Stage::Applying
    );
    assert!(driver.rect_of_key("translation-done").is_none());
    driver
        .frame
        .project_translation("one".into(), "new".into(), false);
    driver.settle();
    check_tip(&mut driver);
    assert!(driver.rect_of_key("translation-done").is_some());
    assert!(driver.rect_of_key("translation-loader").is_none());
    click(&mut driver, "translation-target");
    click(&mut driver, "language-fr");
    assert_eq!(
        driver
            .state
            .borrow()
            .translation_panel
            .as_ref()
            .unwrap()
            .model
            .pair
            .target,
        "fr"
    );
    respond(
        &mut driver,
        &ready.replace(r#""target":"en""#, r#""target":"fr""#),
    );
    super::test_frame::take_events();
    click(&mut driver, "translation-restore");
    let events = super::test_frame::take_events();
    assert!(
        events
            .iter()
            .any(|e| e.contains("translate_page") && e.contains(r#""refresh":true"#))
    );
    let fresh = r#"{"document":"one","refresh":true,"pair":{"source":"ru","target":"en"},"strings":["Москва","Россия"]}"#;
    driver.frame.open_translation(
        0,
        std::ptr::null_mut(),
        fresh.into(),
        Reply::new(std::ptr::null_mut(), reply),
    );
    assert_eq!(
        driver
            .state
            .borrow()
            .translation_panel
            .as_ref()
            .unwrap()
            .model
            .stage,
        Stage::Restoring
    );
    driver
        .frame
        .project_translation("one".into(), String::new(), false);
    driver.settle();
    assert!(driver.rect_of_key("translation-panel").is_none());
    driver.state.borrow_mut().sidebar_url_bar = true;
    driver.frame.open_translation(
        0,
        std::ptr::null_mut(),
        snapshot.into(),
        Reply::new(std::ptr::null_mut(), reply),
    );
    respond(&mut driver, ready);
    driver.settle();
    check_tip(&mut driver);
    driver
        .frame
        .project_translation("other".into(), String::new(), false);
    driver.settle();
    assert!(driver.rect_of_key("translation-panel").is_none());
    assert!(driver.rect_of_key("page-translation").is_none());
}

#[test]
#[ignore = "Set TANGENT_SECANT_PNG_DIR to inspect History"]
fn history_page_pngs() {
    let dir = std::path::PathBuf::from(std::env::var("TANGENT_SECANT_PNG_DIR").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let mut headless = secant::gpu::Headless::new().unwrap();
    for (index, w, height, half) in [
        (0, 1220., 820., false),
        (7, 900., 620., false),
        (0, 900., 620., true),
        (7, 620., 620., false),
        (1, 560., 620., true),
    ] {
        PNG_PRESET.set(index);
        let mut driver = SecantDriver::mount_product(png_seed);
        driver.resize(w, height);
        driver.command(crate::commands::Command::History);
        driver.host(history_tab);
        if half {
            driver.host(|state| {
                for tab in state
                    .tabs
                    .iter_mut()
                    .filter(|tab| tab.key == key(1) || tab.key == key(20))
                {
                    tab.split_group = 7;
                }
                state.page_panes = crate::devtools_dock::PaneFacts {
                    split_ratio: Some(0.5),
                    pane_count: 2,
                    devtools: [false; 4],
                    stacked: false,
                };
            });
        }
        driver.host(|state| {
            history_results(state);
            let yesterday = state.history.pop().unwrap();
            for (i, (host, title)) in [
                ("github.com", "Issues · Workspace"),
                ("music.example", "Music for late nights"),
                ("www.youtube.com", "Making the most of your browser · A really long title that should never push the time or delete button off the page"),
                ("news.example", "Daily Digest"),
            ].into_iter().enumerate() {
                state.history.push(crate::state::HistoryEntry {
                    url: format!("https://{host}/home"), host: host.into(), title: title.into(),
                    visit_time_unix_sec: state.history_midnight_unix_sec + 550 - i as i64 * 100,
                    archived: None,
                });
            }
            state.history.push(yesterday);
        });
        let mut shoot = |driver: &mut SecantDriver, name: &str| {
            driver.clock(250);
            let mut root = driver.root.borrow_mut();
            let image = headless.render(root.ui().scene(), w, height, 1.).unwrap();
            let pane = if half { "-half" } else { "" };
            image
                .write_png(dir.join(format!("{name}-{w}{pane}.png")))
                .unwrap();
        };
        shoot(&mut driver, "history");
        driver.host(|state| {
            state.history[1].archived =
                archived("tab-1", state.history[1].visit_time_unix_sec + 3600);
            state.history[3].archived =
                archived("tab-2", state.history[3].visit_time_unix_sec + 86_400);
        });
        shoot(&mut driver, "history-marked");
        let press = |driver: &mut SecantDriver, press| {
            driver.frame.history_panel.history_from_chrome(press);
            driver.settle();
        };
        use super::history::HistoryPress;
        press(&mut driver, HistoryPress::Select);
        press(&mut driver, HistoryPress::ToggleAll);
        shoot(&mut driver, "history-picking");
        press(&mut driver, HistoryPress::RemoveSelected);
        shoot(&mut driver, "history-asking");
        press(&mut driver, HistoryPress::Escape);
        press(&mut driver, HistoryPress::Escape);
        driver.command(crate::commands::Command::ArchivedHistory);
        driver.host(|state| {
            history_results(state);
            for entry in &mut state.history {
                entry.archived = archived(&entry.url, entry.visit_time_unix_sec);
            }
            state.history[1].title = "Secant Guide + The Rust Book".into();
        });
        shoot(&mut driver, "history-archived");
        driver.host(|state| state.history.clear());
        shoot(&mut driver, "history-archived-empty");
    }
}

#[test]
fn history_removes_distinct_addresses_only_after_confirmation() {
    use Role::Button;
    use Step::*;
    let script = Script {
        name: "history_batch",
        seed: history_seed,
        scope: super::history::HISTORY_PAGE_LABEL,
        steps: vec![
            Command(crate::commands::Command::History),
            Host("its tab opens", history_tab),
            Host("visits arrive", |state| {
                history_results(state);
                let mut repeated = state.history[0].clone();
                repeated.visit_time_unix_sec -= 86400;
                state.history.push(repeated);
            }),
            Click(At::Named(Button, "Select")),
            Click(At::Named(Button, "Select all shown")),
            Click(At::Named(Button, "Secant Guide")),
            Click(At::Named(Button, "Remove (2)")),
            Key("escape"),
            Click(At::Named(Button, "Remove (2)")),
            Click(At::Named(Button, "Remove")),
        ],
    };
    let log = run(&mut SecantDriver::mount_product(history_seed), &script);
    assert!(
        !log.iter()
            .any(|line| line.contains("missing target") || line.contains("history_open")),
        "{log:#?}"
    );
    let deletes: Vec<_> = log
        .iter()
        .filter(|line| line.contains("history_delete"))
        .collect();
    assert_eq!(deletes.len(), 1, "{log:#?}");
    assert!(
        deletes[0]
            .contains(r#""urls":["https://news.example/story","https://rust-lang.example/book"]"#)
    );
}

fn archived(id: &str, unix_sec: i64) -> Option<crate::state::ArchivedMark> {
    Some(crate::state::ArchivedMark {
        id: id.into(),
        unix_sec,
    })
}

/// A marked visit brings its tab back; the same page on another day is only a
/// page. The mark is part of what assistive technology hears.
#[test]
fn a_history_row_brings_back_the_tab_that_was_archived_from_it() {
    let mut driver = with_history(crate::commands::Command::History);
    driver.host(|state| {
        history_results(state);
        state.history.truncate(2);
        let mut earlier = state.history[0].clone();
        earlier.visit_time_unix_sec -= 86_400;
        // That day, and the day after the other visit.
        earlier.archived = archived("tab-1", earlier.visit_time_unix_sec + 60);
        state.history[1].archived =
            archived("tab-2", state.history[1].visit_time_unix_sec + 86_400);
        state.history.push(earlier);
    });
    let a11y = driver.a11y();
    let guide = a11y
        .named(Role::Button, "Secant Guide")
        .unwrap()
        .description()
        .unwrap()
        .to_string();
    assert!(
        guide.starts_with("Archived ") && guide.contains(", "),
        "with its date: {guide}"
    );
    super::test_frame::take_events();
    for (arm, wanted) in [
        (
            3,
            r#"{"type":"history_open","url":"https://rust-lang.example/book","archived":"tab-1"}"#,
        ),
        (
            1,
            r#"{"type":"history_open","url":"https://rust-lang.example/book"}"#,
        ),
    ] {
        let [x, y, _, h] = history_row(&mut driver, arm);
        driver.mouse(0, x + 60., y + h / 2., 0, 0, 1);
        driver.mouse(1, x + 60., y + h / 2., 0, 0, 1);
        let events = super::test_frame::take_events();
        assert!(events.iter().any(|event| event == wanted), "{events:?}");
        driver.host(|state| {
            history_results(state);
            state.history.truncate(1);
        });
    }
}

/// The filter asks the archive, keeps the search, and removes tabs by what
/// they are and not by address: a page of Tangent's own has no visits.
#[test]
fn the_archived_filter_searches_opens_and_removes() {
    use Role::{Button, RadioButton};
    use Step::*;
    fn tabs(state: &mut WindowState) {
        history_results(state);
        for (i, entry) in state.history.iter_mut().enumerate() {
            entry.archived = archived(&format!("tab-{i}"), entry.visit_time_unix_sec);
        }
        // Archived twice from the same page.
        state.history[1].url = state.history[0].url.clone();
    }
    let script = Script {
        name: "history_archived",
        seed: history_seed,
        scope: super::history::HISTORY_PAGE_LABEL,
        steps: vec![
            Command(crate::commands::Command::History),
            Host("its tab opens", history_tab),
            Host("visits arrive", history_results),
            Key("r"),
            Click(At::Named(RadioButton, "Archived")),
            Host("tabs arrive", tabs),
            Click(At::Named(Button, "Delete The Rust Book")),
            Click(At::Named(Button, "Cancel")),
            Click(At::Named(Button, "Select")),
            Click(At::Named(Button, "Select all shown")),
            Click(At::Named(Button, "The Rust Book")),
            Click(At::Named(Button, "Remove (2)")),
            Host("another window takes one", |state| {
                state.history.remove(1);
            }),
            Click(At::Named(Button, "Remove")),
            Click(At::Named(Button, "Daily Digest")),
        ],
    };
    let log = run(&mut SecantDriver::mount_product(history_seed), &script);
    assert!(
        !log.iter().any(|line| line.contains("missing target")),
        "{log:#?}"
    );
    let events: Vec<_> = log
        .iter()
        .filter(|line| line.contains("history_") && line.contains("event"))
        .map(|line| line.trim())
        .collect();
    assert_eq!(
        events,
        [
            r#"event {"type":"history_query","target":{"profile_key":"Default","tab_id":"00000000-0000-0000-0000-000000000014"},"text":"","generation":1}"#,
            r#"event {"type":"history_query","target":{"profile_key":"Default","tab_id":"00000000-0000-0000-0000-000000000014"},"text":"r","generation":2}"#,
            r#"event {"type":"history_query","target":{"profile_key":"Default","tab_id":"00000000-0000-0000-0000-000000000014"},"text":"r","generation":3,"archived":true}"#,
            r#"event {"type":"history_delete","urls":[],"tabs":["tab-2"],"generation":3}"#,
            r#"event {"type":"history_open","url":"https://news.example/story","archived":"tab-2"}"#,
        ],
        "{log:#?}"
    );
}

/// What the filter says with nothing to list.
#[test]
fn an_empty_archived_filter_says_why() {
    let says = |change: fn(&mut WindowState)| {
        let mut driver = with_history(crate::commands::Command::ArchivedHistory);
        driver.host(change);
        let projection = driver.frame.history_panel.projection().unwrap();
        assert_eq!(projection.view, crate::state::HistoryView::Archived);
        (
            projection.loading,
            projection.empty.title,
            projection.empty.body.unwrap(),
        )
    };
    assert!(says(|_| {}).0, "it is still being read");
    assert_eq!(
        says(|state| state.history_loading = false),
        (
            false,
            "No archived tabs",
            "Tabs you archive, or don’t use for a while, are listed here."
        )
    );
    assert_eq!(
        says(|state| {
            state.history_loading = false;
            state.history_archive_unreadable = true;
        })
        .1,
        "Archived tabs can’t be shown"
    );
    assert_eq!(
        says(|state| {
            state.history_loading = false;
            state.seal = crate::state::Seal::Refusing;
        })
        .2,
        "Tabs in a private window are never archived."
    );
}

#[test]
fn history_keyboard_navigation_scrolls_long_lists_below_the_search_field() {
    let mut driver = with_history(crate::commands::Command::History);
    driver.resize(760., 500.);
    driver.host(|state| {
        one_visit(state);
        for i in 1..22 {
            let mut visit = state.history[0].clone();
            visit.url = format!("https://example.org/{i}");
            state.history.push(visit);
        }
    });
    for _ in 0..12 {
        driver.key(&Keystroke::parse("down"));
    }
    let [_, y, _, h] = history_row(&mut driver, 12);
    let [_, search, _, height] = driver.rect_of_key(super::secant_history::FIELD).unwrap();
    assert!(
        y >= search + height && y + h <= 501.,
        "twelfth row at {y} + {h}"
    );
}

/// Where the `nth` row is, from the top and counting from one.
fn history_row(driver: &mut SecantDriver, nth: usize) -> [f32; 4] {
    use super::history::HistoryItem;
    let items = driver.frame.history_panel.projection().unwrap().items;
    let ids: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            HistoryItem::Row { id, .. } => Some(*id),
            HistoryItem::Header { .. } => None,
        })
        .collect();
    driver
        .rect_of_key(&super::secant_history::row_key(ids[nth - 1]))
        .expect("the row is laid out")
}

fn another_visit(state: &mut WindowState) {
    let mut visit = state.history[0].clone();
    visit.url = "https://new.example/".into();
    visit.title = "Just Now".into();
    visit.visit_time_unix_sec += 60;
    state.history.insert(0, visit);
}

fn history_events() -> Vec<String> {
    super::test_frame::take_events()
        .into_iter()
        .filter(|event| event.contains("history_"))
        .collect()
}

/// A visit that arrives above the armed row leaves the arming, and what
/// Return opens, where it was. A row that is gone leaves it to its place.
#[test]
fn a_new_visit_moves_the_armed_history_row_and_not_the_arming() {
    let mut driver = with_history(crate::commands::Command::History);
    driver.host(history_results);
    let armed = |driver: &SecantDriver| {
        driver
            .frame
            .history_panel
            .projection()
            .unwrap()
            .items
            .into_iter()
            .find_map(|item| match item {
                super::history::HistoryItem::Row {
                    title, armed: true, ..
                } => Some(title),
                _ => None,
            })
    };
    assert_eq!(armed(&driver), None);
    driver.key(&Keystroke::parse("up"));
    assert_eq!(armed(&driver), None, "nothing is above the first row");
    driver.key(&Keystroke::parse("down"));
    driver.key(&Keystroke::parse("down"));
    assert_eq!(armed(&driver).as_deref(), Some("Secant Guide"));
    driver.host(another_visit);
    assert_eq!(armed(&driver).as_deref(), Some("Secant Guide"));
    driver.key(&Keystroke::parse("up"));
    assert_eq!(armed(&driver).as_deref(), Some("The Rust Book"));
    driver.host(|state| {
        state.history.remove(1);
    });
    assert_eq!(
        armed(&driver).as_deref(),
        Some("Secant Guide"),
        "the next one is in its place"
    );
    driver.key(&Keystroke::parse("down"));
    driver.key(&Keystroke::parse("down"));
    assert_eq!(
        armed(&driver).as_deref(),
        Some("Daily Digest"),
        "the last row is the end"
    );
    driver.host(|state| {
        state.history.pop();
    });
    assert_eq!(armed(&driver).as_deref(), Some("Secant Guide"));
    history_events();
    driver.key(&Keystroke::parse("enter"));
    assert!(history_events()[0].contains("docs.tangent.example/secant"));
}

/// A press that began on one page can't open, or ask to remove, another that
/// arrived under the pointer meanwhile.
#[test]
fn a_history_press_stays_with_the_row_it_began_on() {
    for at_the_bin in [false, true] {
        let mut driver = with_history(crate::commands::Command::History);
        driver.host(history_results);
        let [x, y, w, h] = history_row(&mut driver, 1);
        let (x, y) = (if at_the_bin { x + w - 24. } else { x + 60. }, y + h / 2.);
        history_events();
        driver.mouse(0, x, y, 0, 0, 1);
        driver.host(another_visit);
        driver.mouse(1, x, y, 0, 0, 1);
        assert_eq!(history_events(), Vec::<String>::new());
        assert_eq!(
            driver.frame.history_panel.projection().unwrap().confirm,
            None
        );
        // The next press is for what is there now.
        driver.mouse(0, x, y, 0, 0, 1);
        driver.mouse(1, x, y, 0, 0, 1);
        if at_the_bin {
            assert_eq!(
                driver.frame.history_panel.projection().unwrap().confirm,
                Some(1)
            );
        } else {
            assert!(history_events()[0].contains("new.example"));
        }
    }
}

/// The host hears once when the list leaves its top and once when it is back.
/// Each new search starts at its top.
#[test]
fn history_follows_new_visits_only_from_its_top() {
    let mut driver = with_history(crate::commands::Command::History);
    driver.resize(760., 500.);
    driver.host(many_visits);
    history_events();
    let wheel = |driver: &mut SecantDriver, dy: f32| {
        driver.scroll(3, 380., 350., 0., dy);
        driver.settle();
    };
    wheel(&mut driver, -300.);
    wheel(&mut driver, -300.);
    assert_eq!(
        history_events(),
        [r#"{"type":"history_follow","generation":1,"following":false}"#]
    );
    driver.host(another_visit);
    assert!(
        history_events().is_empty(),
        "an answer doesn't move the list"
    );
    wheel(&mut driver, 5000.);
    assert_eq!(
        history_events(),
        [r#"{"type":"history_follow","generation":1,"following":true}"#]
    );
    let mut keys = |key: &str| {
        for _ in 0..20 {
            driver.key(&Keystroke::parse(key));
        }
        history_events()
    };
    assert_eq!(
        keys("down"),
        [r#"{"type":"history_follow","generation":1,"following":false}"#]
    );
    assert_eq!(
        keys("up"),
        [r#"{"type":"history_follow","generation":1,"following":true}"#]
    );
    wheel(&mut driver, -300.);
    history_events();
    driver.key(&Keystroke::parse("r"));
    driver.host(many_visits);
    assert_eq!(
        history_events(),
        [
            r#"{"type":"history_query","target":{"profile_key":"Default","tab_id":"00000000-0000-0000-0000-000000000014"},"text":"r","generation":2}"#
        ]
    );
    wheel(&mut driver, -300.);
    assert_eq!(
        history_events(),
        [r#"{"type":"history_follow","generation":2,"following":false}"#]
    );
    driver.command(crate::commands::Command::Downloads);
    driver.settle();
    assert!(
        history_events().is_empty(),
        "the page stays beside the Library"
    );
}

fn many_visits(state: &mut WindowState) {
    one_visit(state);
    for i in 1..40 {
        let mut visit = state.history[0].clone();
        visit.url = format!("https://example.org/{i}");
        state.history.push(visit);
    }
}

fn first_tab(state: &mut WindowState) {
    state.active_tab_id = Some(key(1));
    state.url_text = state.tabs[0].url.clone();
}

fn history_query(tab: u128, text: &str, generation: u64) -> String {
    let id = key(tab).uuid();
    format!(
        r#"{{"type":"history_query","target":{{"profile_key":"Default","tab_id":"{id}"}},"text":"{text}","generation":{generation}}}"#
    )
}

/// A History tab comes back as it was left: the same search, and the same
/// rows in the same place, in its first frame. Nobody asks the host again.
/// While it's hidden the host need not keep it up to date.
#[test]
fn history_keeps_its_place_while_another_tab_shows() {
    let mut driver = with_history(crate::commands::Command::History);
    driver.key(&Keystroke::parse("r"));
    driver.host(many_visits);
    history_events();
    driver.host(first_tab);
    assert_eq!(
        history_events(),
        [r#"{"type":"history_follow","generation":2,"following":false}"#]
    );
    driver.host(history_tab);
    assert_eq!(
        history_events(),
        [r#"{"type":"history_follow","generation":2,"following":true}"#]
    );
    for _ in 0..3 {
        driver.scroll(3, 700., 600., 0., -200.);
        driver.settle();
    }
    let place = history_row(&mut driver, 12);
    history_events();
    driver.host(first_tab);
    assert!(driver.rect_of_key(super::secant_history::PANEL).is_none());
    driver.host(history_tab);
    assert_eq!(history_row(&mut driver, 12), place);
    assert_eq!(driver.frame.history_panel.projection().unwrap().input, "r");
    assert!(history_events().is_empty());
    // The command goes to the search, and changes nothing else.
    driver.host(first_tab);
    driver.command(crate::commands::Command::History);
    driver.host(history_tab);
    assert_eq!(driver.focused_key(), super::secant_history::FIELD);
    assert_eq!(history_row(&mut driver, 12), place);
    // Typed over, as the address is.
    driver.key(&Keystroke::parse("x"));
    assert_eq!(history_events(), [history_query(20, "x", 3)]);
}

/// Two History tabs are two pages: what one searches and picks is not the
/// other's, and each asks for its own list when it shows.
#[test]
fn each_history_tab_has_a_page_of_its_own() {
    fn another(state: &mut WindowState) {
        show_tab(state, 21, "tangent://history");
    }
    let mut driver = with_history(crate::commands::Command::History);
    driver.key(&Keystroke::parse("r"));
    driver.host(history_results);
    driver
        .frame
        .history_panel
        .history_from_chrome(super::history::HistoryPress::Select);
    driver
        .frame
        .history_panel
        .history_from_chrome(super::history::HistoryPress::ToggleAll);
    history_events();
    driver.host(another);
    let shown = |driver: &SecantDriver| {
        let page = driver.frame.history_panel.projection().unwrap();
        (page.input, page.selected, page.items.len())
    };
    assert_eq!(shown(&driver), (String::new(), 0, 0));
    assert_eq!(
        history_events(),
        [
            r#"{"type":"history_follow","generation":2,"following":false}"#.to_string(),
            history_query(21, "", 3),
        ]
    );
    driver.host(history_tab);
    assert_eq!(
        history_events(),
        [
            r#"{"type":"history_follow","generation":3,"following":false}"#.to_string(),
            history_query(20, "r", 4)
        ]
    );
    driver.host(history_results);
    assert_eq!(
        shown(&driver),
        ("r".into(), 3, 5),
        "three visits on two days, all picked"
    );
    // Only the tab the host answers closes the query.
    driver.host(|state| state.tabs.retain(|tab| tab.key != key(21)));
    assert!(history_events().is_empty());
    driver.host(|state| {
        state.tabs.retain(|tab| tab.key != key(20));
        first_tab(state);
    });
    assert_eq!(history_events(), [r#"{"type":"history_closed"}"#]);
}

/// Archived tabs are asked for by name, from the archive's notice: what was
/// just archived is listed, whatever History was left at. Show History goes
/// back from there.
#[test]
fn the_history_commands_show_what_they_name() {
    use crate::commands::Command::{ArchivedHistory, History};
    use crate::state::HistoryView::{All, Archived};
    let mut driver = with_history(History);
    driver.key(&Keystroke::parse("r"));
    driver.host(history_results);
    let mut ask = |command, view, input: &str, queries: usize| {
        history_events();
        driver.command(command);
        driver.settle();
        let page = driver.frame.history_panel.projection().unwrap();
        assert_eq!(
            (page.view, page.input.as_str(), history_events().len()),
            (view, input, queries),
            "{command:?}"
        );
    };
    ask(ArchivedHistory, Archived, "", 1);
    ask(ArchivedHistory, Archived, "", 0);
    ask(History, All, "", 1);
    ask(History, All, "", 0);
}

/// Find goes to the search of the page that shows, and only there: to
/// Chromium a page drawn here is empty.
#[test]
fn find_goes_to_the_shown_pages_search() {
    use super::secant_overlay::DrawnPage;
    let mut driver = with_history(crate::commands::Command::History);
    driver.host(history_results);
    driver.key(&Keystroke::parse("escape"));
    let search = super::secant_history::FIELD;
    assert_ne!(driver.focused_key(), search);
    assert!(DrawnPage::finds(&driver.state.borrow()));
    driver.frame.search_drawn_page();
    driver.settle();
    assert_eq!(driver.focused_key(), search);
    driver.host(first_tab);
    assert!(
        !DrawnPage::finds(&driver.state.borrow()),
        "Chromium's page is Chromium's to search"
    );
    driver.host(|state| show_tab(state, 22, "tangent://settings"));
    assert!(!DrawnPage::finds(&driver.state.borrow()));
    driver.host(|state| show_tab(state, 23, "tangent://extensions"));
    assert!(DrawnPage::finds(&driver.state.borrow()));
}

/// The command puts the keyboard in the search, also when the host hands the
/// new page the keyboard before its first frame.
#[test]
fn a_page_that_shows_with_the_keyboard_keeps_it_in_the_search() {
    let mut driver = SecantDriver::mount_product(history_seed);
    driver.command(crate::commands::Command::History);
    driver.page_keyboard(true);
    driver.host(history_tab);
    assert_eq!(driver.focused_key(), super::secant_history::FIELD);
    driver.key(&Keystroke::parse("r"));
    assert!(history_events().contains(&history_query(20, "r", 2)));
    // Shown by its row in the sidebar, it starts where any page does.
    driver.host(first_tab);
    driver.page_keyboard(false);
    driver.page_keyboard(true);
    driver.host(history_tab);
    assert_ne!(driver.focused_key(), super::secant_history::FIELD);
}

/// History fits its tab's half of a split, under that half's bar, and leaves
/// the sidebar alone at every width.
#[test]
fn history_stays_in_its_pane() {
    for (width, height) in [(1280., 800.), (900., 620.), (500., 500.)] {
        for half in [false, true] {
            let mut driver = with_history(crate::commands::Command::History);
            driver.resize(width, height);
            driver.host(history_results);
            if half {
                driver.host(|state| {
                    for tab in state
                        .tabs
                        .iter_mut()
                        .filter(|tab| tab.key == key(1) || tab.key == key(20))
                    {
                        tab.split_group = 7;
                    }
                    state.page_panes = crate::devtools_dock::PaneFacts {
                        split_ratio: Some(0.5),
                        pane_count: 2,
                        devtools: [false; 4],
                        stacked: false,
                    };
                });
            }
            let ([x, y, w, h], has_bar) = driver.state.borrow().tangent_history_pane().unwrap();
            assert_eq!(has_bar, half, "{width}");
            assert_eq!(
                driver.rect_of_key(super::secant_history::PANEL),
                Some([x, y, w, h])
            );
            assert_eq!(
                driver
                    .rect_of_key(super::secant_history::DRAG_STRIP_KEY)
                    .is_some(),
                !half
            );
            for control in [
                super::secant_history::FIELD,
                "history-view-all",
                "history-view-archived",
            ] {
                let [cx, _, cw, _] = driver.rect_of_key(control).unwrap();
                assert!(
                    cx >= x && cx + cw <= x + w,
                    "{control} at {cx} + {cw} in {x} + {w}, {width}x{height} half {half}"
                );
            }
        }
    }
}
