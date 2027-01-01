//! The sidebar's hover panels share one dwell timer per window. The anchor
//! comes from the actual row, including its scroll and disclosure offsets.
use std::cell::Cell;

use super::*;
use crate::frame::secant_media_chip::ExpandAnim;
use crate::frame::{
    drag_regions::probe_keys, secant_favicons, secant_held, secant_library,
    secant_overlay::OverlayPaint,
};
use crate::host_event::DownloadCommand;
use crate::state::{DownloadKind, DownloadRow, DownloadState, LibrarySection};
use secant::list::{VirtualList, virtual_list};

pub(crate) const STATUS: &str = "download-status";
pub(crate) const PANEL: &str = "sidebar-hover-panel";
pub(crate) const FIELD: &str = "folder-search-field";
const FLIGHT: f64 = 0.68;
const TIMER: &str = "sidebar-hover-dwell";

#[derive(Clone, PartialEq)]
pub(super) enum Trigger {
    Downloads,
    Folder(SavedKey),
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Dwell {
    #[default]
    Waiting,
    Open,
    Dismissed,
}

#[derive(Clone, Default)]
struct Hover {
    target: Option<Trigger>,
    dwell: Dwell,
}

#[derive(Clone, Default, PartialEq)]
struct Anchors {
    cover: Option<f32>,
    trigger: Option<[f32; 4]>,
    tray: Option<[f32; 4]>,
    link: Option<[f32; 4]>,
    /// How tall each open question is, drawn in full.
    questions: Vec<(String, f32)>,
}

pub(super) fn hover(act: &mut Act, target: Trigger, inside: bool) {
    let current = act.read::<Hover>();
    let same = current.target.as_ref() == Some(&target);
    if same && current.dwell == Dwell::Dismissed {
        return;
    }
    if inside {
        let delay = if target == Trigger::Downloads {
            0.11
        } else {
            0.38
        };
        if !same {
            act.update::<Hover>(|h| {
                *h = Hover {
                    target: Some(target.clone()),
                    dwell: Dwell::Waiting,
                }
            });
        }
        act.after(TIMER, delay, move |act| {
            let hover = act.read::<Hover>();
            if hover.dwell == Dwell::Waiting && hover.target.as_ref() == Some(&target) {
                act.update::<Hover>(|h| h.dwell = Dwell::Open);
                // Crossing into the panel also starts a dwell. Only the first
                // one should focus the field and select its contents.
                if matches!(target, Trigger::Folder(_)) {
                    act.focus_key(FIELD);
                }
            }
        });
    } else if same {
        // Give the pointer time to cross the sidebar edge into the panel.
        if current.dwell == Dwell::Open {
            act.after(
                TIMER,
                if target == Trigger::Downloads {
                    0.075
                } else {
                    0.19
                },
                dismiss,
            );
        } else {
            dismiss(act);
        }
    }
}

pub(super) fn dismiss(act: &mut Act) {
    act.update::<Hover>(|h| *h = Hover::default());
}

pub(crate) fn reset(ui: &mut Ui) {
    if ui.read::<Hover>().target.is_some() {
        ui.provide(Hover::default());
    }
}

/// Escape closes the flyout even if the pointer stays on its trigger.
/// Rebuilding the sidebar can send a fresh hover without any mouse motion.
pub(crate) fn escape(ui: &mut Ui) {
    ui.update::<Hover>(|h| h.dwell = Dwell::Dismissed);
}

pub(crate) fn follow_layout(ui: &mut Ui) {
    let hover = ui.read::<Hover>();
    let paint = ui.read::<OverlayPaint>();
    let flying = paint.arrival.is_some_and(|a| ui.now() - a.started < FLIGHT);
    let count = paint.recent.len();
    let tray = (flying || count > 0 || hover.target == Some(Trigger::Downloads))
        .then(|| ui.rect_of_key_in(probe_keys::SIDEBAR_FOOTER, "downloads"))
        .flatten();
    let trigger = match &hover.target {
        None => None,
        Some(Trigger::Downloads) => tray,
        Some(Trigger::Folder(key)) => {
            ui.rect_of_key_in(&row_key(&EntryId::Saved(key.clone())), "folder")
        }
    };
    let left = hover.dwell == Dwell::Dismissed
        && !trigger
            .zip(ui.pointer_position())
            .is_some_and(|([x, y, w, h], (px, py))| px >= x && px < x + w && py >= y && py < y + h);
    if left || (hover.target.is_some() && trigger.is_none()) {
        reset(ui);
    }
    let link = flying
        .then(|| {
            ui.rect_of_key_in(probe_keys::URL_PILL, "copy")
                .or_else(|| ui.rect_of_key_in(probe_keys::SIDEBAR_URL_BAR, "copy"))
        })
        .flatten();
    // As tall as it is now, a file in it open or not.
    let tall = ui
        .rect_of_key(PANEL)
        .filter(|_| hover.target == Some(Trigger::Downloads) && hover.dwell == Dwell::Open)
        .map(|[_, _, _, h]| h);
    let cover = match (tray, ui.rect_of_key("space-sheet")) {
        (Some([_, bottom, _, _]), Some([_, y, _, h])) if count > 0 => {
            // A tall media or update card can occupy the entire covered area.
            // Keep fading that slot even when no tab is underneath the files.
            Some(
                (y + h
                    - (bottom
                        - tall.unwrap_or_else(|| recent_height(count as f32 * FILE_ROW, bottom))))
                .max(0.0),
            )
        }
        _ => None,
    };
    let questions = paint
        .recent
        .iter()
        .filter(|dl| dl.state == DownloadState::Held)
        .map(|dl| recent_question(dl.id))
        .chain([QUESTION.to_owned()])
        .filter_map(|key| ui.rect_of_key(&key).map(|[_, _, _, h]| (key, h)))
        .collect();
    let anchors = Anchors {
        questions,
        cover,
        trigger,
        tray,
        link,
    };
    if *ui.read::<Anchors>() != anchors {
        ui.provide(anchors);
    }
}

const PANEL_PADDING: f32 = 6.0;
const RESULT_HEIGHT: f32 = 44.0;

fn shell(cx: &Cx, target: Trigger) -> El {
    let dark = cx.theme().dark;
    column()
        .key(PANEL)
        .radius(13.0)
        .squircle()
        .fill(Paint::Raw(
            Oklch::new(
                if dark { 0.235 } else { 0.985 },
                0.012,
                cx.theme().seed().h_deg,
            ),
            0.99,
        ))
        .hairline(if dark {
            Paint::white(0.16)
        } else {
            Paint::black(0.13)
        })
        .shadow(Shadow::drop(6.0, 24.0).paint(Paint::black(if dark { 0.42 } else { 0.19 })))
        .padding(PANEL_PADDING)
        .clip()
        .on_hover(move |act, over| hover(act, target.clone(), over))
        .on_press_outside(dismiss)
        .on_press_through(|_| {})
        .enter(|s| s.opacity(0.0).translate(0.0, 4.0))
        .animate(secant::motion::Spring::new(0.17, 0.0))
}

fn item(cx: &Cx, name: &str, subtitle: &str, mark: El) -> El {
    let g = glaze(cx);
    row()
        .fill_width()
        .height(RESULT_HEIGHT)
        .padding_xy(8.0, 0.0)
        .gap(9.0)
        .radius(8.0)
        .align(Align::Center)
        .native_cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(name.to_owned())
        .hover(move |s| s.fill(g.row_hover))
        .pressed(|s| s.fill(Tok::Press))
        .child(mark)
        .child(
            column()
                .grow()
                .min_width(0.0)
                .gap(2.0)
                .child(
                    text(name.to_owned())
                        .font_size(12.5)
                        .weight(500.0)
                        .ink(Ink::Primary)
                        .truncate(),
                )
                .child(
                    text(subtitle.to_owned())
                        .font_size(11.0)
                        .ink(Ink::Faint)
                        .truncate(),
                ),
        )
}

fn file_mark(dl: &DownloadRow, size: f32, dark: bool) -> El {
    secant_library::thumb(DownloadKind::of(dl), dl.icon_png.as_ref(), size, dark)
}

/// As tall as the row it covers, which a pointed-at file is drawn as.
const FILE_ROW: f32 = STATUS_HEIGHT;
const REVEAL: Spring = Spring::new(0.19, 0.0);

fn recent_question(id: u32) -> String {
    format!("recent-question-{id}")
}

/// Between the last file and the downloads button, so that file is drawn
/// where the sidebar's own row is. The button is 2 points inside its rail.
const TRAY_GAP: f32 = FOOTER_GAP + 2.0;
/// Over the first file: its focus ring, which the list would cut off.
const TRAY_TOP: f32 = 4.0;

/// The files, and the gap that keeps the last one's highlight off the rail.
fn recent_height(rows: f32, bottom: f32) -> f32 {
    (TRAY_TOP + rows + TRAY_GAP).min((bottom - super::LIGHTS_HEIGHT).max(0.0))
}

/// Fade only the content being covered. The actual space underlay, its
/// grain, and the footer remain in place throughout the transition.
pub(super) fn beneath_recents(cx: &Cx, sheet: El, media: Option<El>) -> (El, Option<El>) {
    let anchors = cx.read::<Anchors>();
    let Some(covered) = anchors.cover else {
        return (sheet, media);
    };
    let hover = cx.read::<Hover>();
    let showing = hover.dwell == Dwell::Open && hover.target == Some(Trigger::Downloads);
    let strength = if showing { 1.0 } else { 0.0 };
    let mask = OpacityMask::bottom(covered, 104.0).strength(strength);
    // Let the departing files clear the tab titles before the titles return.
    let fade = if showing || cx.reduced_motion() {
        Spring::new(0.15, 0.0)
    } else {
        REVEAL.delay(0.055)
    };
    // Opening Library reparents the strip into its sliding card. Hand off
    // the painted mask so the titles don't flash back under departing files.
    let sheet = sheet
        .shared("recent-cover")
        .opacity_mask(mask)
        .animate_look(fade);
    let media = media.map(|row| row.opacity(1.0 - strength).animate_look(fade));
    (sheet, media)
}

#[test]
fn library_keeps_the_tab_mask_while_the_files_leave() {
    let theme = ThemeSpec {
        seed: Seed::new(0.26, 0.7, 265.0),
        appearance: Appearance::Dark,
    };
    let mut ui = Ui::new(theme, |cx| {
        let tabs = column()
            .key("space-sheet")
            .size(200., 400.)
            .child(text("Tab title"));
        let (sheet, _) = beneath_recents(cx, tabs, None);
        // A click both dismisses the tray and moves the tab sheet into
        // a different parent. The new path must inherit the old mask.
        if cx.read::<Hover>().dwell == Dwell::Open {
            stack().key("sidebar").size(200., 400.).child(sheet)
        } else {
            stack()
                .key("sidebar")
                .size(200., 400.)
                .child(stack().key("card").size(200., 400.).child(sheet))
        }
    });
    let strength = |ui: &Ui| {
        ui.scene()
            .prims
            .iter()
            .find_map(|prim| match prim {
                secant::scene::Prim::Layer(layer) => layer.mask.map(|mask| mask.strength),
                _ => None,
            })
            .unwrap_or_default()
    };
    ui.provide(Anchors {
        cover: Some(180.),
        ..Default::default()
    });
    ui.provide(Hover {
        target: Some(Trigger::Downloads),
        dwell: Dwell::Open,
    });
    ui.settle(200., 400., 1. / 120., 120);
    assert!(strength(&ui) > 0.95);
    reset(&mut ui);
    ui.frame(200., 400., 1. / 120.);
    assert!(strength(&ui) > 0.95);
    ui.settle(200., 400., 1. / 120., 120);
    assert!(strength(&ui) < 0.01);
}

fn transfer_detail(dl: &DownloadRow) -> String {
    if dl.state == DownloadState::InProgress {
        if let Some(fraction) = dl.fraction() {
            return format!("Downloading · {}%", (fraction * 100.0) as u8);
        }
        return format!(
            "Downloading · {}",
            crate::frame::library::download_status(dl).unwrap_or_default()
        );
    }
    crate::frame::library::download_status(dl).unwrap_or_else(|| "Downloaded".into())
}

fn progress(dl: &DownloadRow) -> Option<El> {
    let fraction = dl.fraction()?;
    if !matches!(dl.state, DownloadState::InProgress | DownloadState::Paused) {
        return None;
    }
    let ink = if dl.state == DownloadState::Paused {
        Ink::Quiet
    } else {
        Ink::Accent
    };
    Some(
        row()
            .fill_width()
            .height(3.0)
            .radius(1.5)
            .fill(Tok::Press)
            .child(
                el().width_pct(100.0 * fraction)
                    .fill_height()
                    .radius(1.5)
                    .fill(ink),
            )
            .decorative(),
    )
}

/// Leave a read-only receipt over the page after Chromium releases a hold.
/// A different warning, a cancelled transfer or an open Library takes precedence.
pub(crate) fn approval_notice(cx: &mut Cx, paint: &OverlayPaint) -> Option<El> {
    let (left, top, width) = paint.download_notice?;
    let arrival = paint.arrival?;
    let end = arrival.started + 1.6;
    if cx.now() >= end || width < 120. {
        return None;
    }
    let dl = paint.recent.iter().find(|row| row.id == arrival.id)?;
    if dl.state == DownloadState::Held {
        return None;
    }
    cx.rebuild_at("download-notice-end", Some(end));
    let body = row()
        .key("download-notice")
        .left(left)
        .top(top)
        .size(width, 60.)
        .padding_xy(12., 0.)
        .gap(10.)
        .align(Align::Center)
        .radius(14.)
        .child(file_mark(dl, 32., cx.theme().dark))
        .child(
            column()
                .grow()
                .min_width(0.)
                .gap(3.)
                .child(
                    text(dl.filename.clone())
                        .font_size(13.)
                        .weight(550.)
                        .ink(Ink::Primary)
                        .truncate(),
                )
                .child(
                    text(transfer_detail(dl))
                        .font_size(12.)
                        .ink(Ink::Quiet)
                        .truncate(),
                )
                .children(progress(dl)),
        );
    Some(
        crate::frame::secant_surfaces::glazed(body, cx, 4)
            .pass_through()
            .exit(|s| s.opacity(0.))
            .animate_look(REVEAL),
    )
}

/// The held file's row opens where it stands, as the update card does.
#[derive(Default)]
struct Opening {
    over: Cell<bool>,
    entered: Cell<Option<f64>>,
    pinned: Cell<bool>,
    closed: Cell<bool>,
    motion: Cell<ExpandAnim>,
}

impl Opening {
    fn close(&self) {
        self.pinned.set(false);
        self.closed.set(self.over.get());
    }

    /// Whether the row is open now, and how far its motion has got. `asks`:
    /// there is a question to open on.
    fn advance(&self, cx: &mut Cx, asks: bool) -> (bool, f32) {
        let now = cx.now();
        let still = cx.reduced_motion() || cx.instant();
        if !asks {
            // Answered. The row closes; the next question opens afresh.
            self.pinned.set(false);
            self.closed.set(false);
            self.entered.set(None);
        } else if self.over.get() && self.entered.get().is_none() {
            self.entered.set(Some(now));
        }
        let due = self.entered.get().map(|start| start + DWELL);
        let open =
            asks && !self.closed.get() && (self.pinned.get() || due.is_some_and(|due| now >= due));
        let mut motion = self.motion.get();
        let (reveal, running) = motion.advance(if open { 1.0 } else { 0.0 }, now, still);
        self.motion.set(motion);
        cx.animate_while(running);
        if asks && !open && !self.closed.get() {
            cx.rebuild_at("download-dwell", due);
        }
        (open, reveal)
    }
}

/// The row's own part: a press opens or closes it.
fn opener(heading: El, state: &Rc<Opening>, open: bool) -> El {
    let (down, toggle) = (state.clone(), state.clone());
    heading
        .expanded(open)
        .pressed(|s| s.opacity(0.62))
        .animate_look(secant::motion::SNAPPY)
        // The dwell must not put an answer under a button held down.
        .on_pointer_down(move |act, p| {
            if !open && p.button == secant::Button::Primary {
                down.closed.set(true);
                act.request_frame();
            }
        })
        .on_press(move |act| {
            if open {
                toggle.close();
            } else {
                toggle.closed.set(false);
                toggle.pinned.set(true);
            }
            act.request_frame();
        })
}

/// The whole row, question and all: it opens while the pointer rests on it,
/// and closes when the pointer or the keyboard leaves, or on Escape.
fn opens(card: El, state: &Rc<Opening>, open: bool, heading: String) -> El {
    let (over, outside, left, escape) =
        (state.clone(), state.clone(), state.clone(), state.clone());
    card
        // The heading is what presses, so without this the card's highlight
        // would follow the sidebar around it.
        .local_states()
        .on_hover(move |act, inside| {
            over.over.set(inside);
            if !inside {
                over.entered.set(None);
                over.closed.set(false);
            }
            act.request_frame();
        })
        .on_press_outside(move |act| {
            outside.pinned.set(false);
            act.request_frame();
        })
        .on_focus_leave(move |act| {
            left.pinned.set(false);
            act.request_frame();
        })
        .on_key(move |act, key| {
            if !open || key.key != Key::Escape || key.modifiers != Modifiers::NONE {
                return Handled::No;
            }
            if !key.repeat {
                escape.close();
                act.focus_key(&heading);
                act.request_frame();
            }
            Handled::Yes
        })
}

/// What an open row adds: every line of the reason, and the answers.
/// The answers' own rings have the padding around them.
fn question(
    cx: &Cx,
    key: String,
    dl: &DownloadRow,
    size: f32,
    asked: Option<f64>,
    (open, reveal): (bool, f32),
    answer: impl Fn(&mut Act, DownloadCommand) + 'static,
) -> El {
    let height = question_height(cx, &key);
    let body = column()
        .key(key)
        .fill_width()
        .shrink(0.0)
        .padding_sides([10.0, 0.0, 10.0, 10.0])
        .gap(10.0)
        .opacity(reveal)
        .child(secant_held::reason(&dl.reason, size))
        .child(secant_held::answers(
            cx,
            &dl.filename,
            &dl.answers(),
            asked,
            answer,
        ));
    let body = if open { body } else { body.pass_through() };
    // The opening clips the question, never the row: its focus ring is
    // drawn just outside it.
    column()
        .fill_width()
        .height(height * reveal)
        .shrink(0.0)
        .clip()
        .child(body)
}

/// How tall the question `key` is, drawn in full, as of the last frame.
fn question_height(cx: &Cx, key: &str) -> f32 {
    cx.read::<Anchors>()
        .questions
        .iter()
        .find(|(of, _)| of == key)
        .map_or(0.0, |(_, height)| *height)
}

const STATUS_HEIGHT: f32 = 54.0;
const QUESTION: &str = "download-question";
const DWELL: f64 = 0.25;

/// Keep the transfer visible without covering a tab. Finished files yield
/// the slot after a short receipt, with a single wakeup for its removal.
/// A held file comes first: it is the one that waits on an answer, and its
/// row opens under the pointer, or on a press, with the reason and the
/// answers. It needs no tab, unlike the card on the page.
pub(super) fn status(cx: &mut Cx, host: &Rc<Host>) -> Option<El> {
    // The one transfer and when its receipt ends, and nothing else of the
    // window: this is built inside the sidebar, which would otherwise be
    // built again for every fact of the window.
    let (dl, end) = cx.select::<OverlayPaint, _>(|paint| {
        if paint.library.is_some() {
            return None;
        }
        let held = paint
            .recent
            .iter()
            .find(|row| row.state == DownloadState::Held);
        if let Some(row) = held.or_else(|| {
            paint
                .recent
                .iter()
                .find(|row| row.state != DownloadState::Complete)
        }) {
            return Some((row.clone(), None));
        }
        let arrival = paint.arrival?;
        let end = arrival.completed? + 3.0;
        paint
            .recent
            .iter()
            .find(|row| row.id == arrival.id)
            .map(|row| (row.clone(), Some(end)))
    })?;
    if let Some(end) = end {
        // It never leaves from under the pointer or the keyboard: a press on
        // its way would land on nothing.
        let used = cx.component("download-status", |cx| {
            cx.state("opening", || Rc::new(Opening::default()))
                .get(cx)
                .over
                .get()
                || cx.focused()
        });
        if cx.now() >= end && !used {
            return None;
        }
        cx.rebuild_at("download-receipt", Some(end));
    }
    Some(cx.component("download-status", |cx| status_card(cx, host, &dl)))
}

fn status_card(cx: &mut Cx, host: &Rc<Host>, dl: &DownloadRow) -> El {
    let g = glaze(cx);
    let detail = transfer_detail(dl);
    let offered = dl.answers();
    let asks = !offered.is_empty();
    let state = cx.state("opening", || Rc::new(Opening::default())).get(cx);
    let (open, reveal) = state.advance(cx, asks);
    let asked = secant_held::asked(cx, dl.id, &dl.reason, open);

    let mut heading = row()
        .key("download-heading")
        .fill_width()
        .height(STATUS_HEIGHT)
        .shrink(0.0)
        .padding_xy(10.0, 0.0)
        .gap(9.0)
        .align(Align::Center)
        .radius(11.0)
        .squircle()
        .role(Role::Button)
        .label(format!("{} · {detail}", dl.filename))
        .focusable()
        .native_cursor(Cursor::Pointer)
        .child(file_mark(dl, 30.0, cx.theme().dark))
        .child(
            column()
                .grow()
                .min_width(0.0)
                .gap(3.0)
                .child(
                    text(dl.filename.clone())
                        .font_size(12.5)
                        .weight(550.0)
                        .ink(Ink::Primary)
                        .truncate(),
                )
                .child(text(detail).font_size(11.0).ink(Ink::Quiet).truncate())
                .children(progress(dl)),
        );
    if asks {
        heading = opener(heading, &state, open);
    } else {
        let host = host.clone();
        heading = heading
            .pressed(move |s| s.fill(g.tile_press))
            .on_press(move |_| host.request(RootRequest::OpenLibrary(LibrarySection::Downloads)));
    }

    let height = question_height(cx, QUESTION);
    let mut card = column()
        .key(STATUS)
        .fill_width()
        .height(STATUS_HEIGHT + height * reveal)
        .radius(11.0)
        .squircle()
        .fill(g.tile)
        .hover(move |s| s.fill(g.tile_hover))
        .child(heading);
    card = opens(card, &state, open, "download-heading".into());
    if asks && (open || reveal > 0.0) {
        let (host, id) = (host.clone(), dl.id);
        card = card.child(question(
            cx,
            QUESTION.into(),
            dl,
            11.5,
            asked,
            (open, reveal),
            move |_, command| {
                host.emit(HostEvent::DownloadsCommand { id, command });
            },
        ));
    }
    card
}

fn recent(cx: &mut Cx, host: &Rc<Host>, paint: &OverlayPaint, bottom: f32, width: f32) -> El {
    // A held file's row opens in place, as the one above the tray does.
    // Where each row starts, top to bottom, and where the last one ends.
    let mut tops = vec![0.0];
    let mut openings = Vec::new();
    for dl in paint.recent.iter().rev() {
        let mut row = FILE_ROW;
        openings.push((!dl.answers().is_empty()).then(|| {
            cx.component(&format!("recent-{}", dl.id), |cx| {
                let state = cx.state("opening", || Rc::new(Opening::default())).get(cx);
                let (open, reveal) = state.advance(cx, true);
                row += question_height(cx, &recent_question(dl.id)) * reveal;
                (
                    state,
                    open,
                    reveal,
                    secant_held::asked(cx, dl.id, &dl.reason, open),
                )
            })
        }));
        tops.push(tops[tops.len() - 1] + row);
    }
    let whole = tops[paint.recent.len()];
    let height = recent_height(whole, bottom);
    // PANEL is the live input claim. Only its clipped child survives
    // dismissal. Independent row exits lose the scroll offset and clip
    // when Secant reparents them to the nearest surviving ancestor.
    let panel = column()
        .key(PANEL)
        .left(0.0)
        .top(bottom - height)
        .size(width, height)
        .role(Role::Group)
        .label("Recent downloads")
        .on_hover(|act, over| hover(act, Trigger::Downloads, over))
        .on_press_outside(dismiss)
        .on_press_through(|_| {});
    const LIST: &str = "recent-files";
    const RISE: f32 = 18.0;
    let count = paint.recent.len();
    let mut list = column()
        .key(LIST)
        .size(width, height)
        // Inset as the tabs are, so a highlight never meets the edges.
        .padding_sides([SIDEBAR_INSET, TRAY_TOP, SIDEBAR_INSET, TRAY_GAP])
        .clip()
        .enter(|s| s.opacity(0.0))
        .exit(|s| s.opacity(0.0).translate(0.0, RISE))
        .animate_look(REVEAL);
    let mut range = 0..count;
    if height < TRAY_TOP + whole + TRAY_GAP {
        list = list.scroll();
        if !paint.sidebar_extras.assistive_navigation && !cx.focused() {
            let visible = cx.scroll_window(LIST, 3.0 * FILE_ROW);
            range.start = tops[1..].partition_point(|end| TRAY_TOP + *end <= visible.start);
            range.end = tops[..count]
                .partition_point(|top| TRAY_TOP + *top < visible.end.max(height))
                .max(range.start);
        }
    }
    if range.start > 0 {
        list = list.child(el().height(tops[range.start]));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut refresh = 60;
    let g = glaze(cx);
    // The last file to arrive sits closest to the tray. Each row rises a
    // little farther than the one beneath it, then settles at its own slot.
    let visible_rows = (height / FILE_ROW).ceil() as usize;
    for index in range.clone() {
        let dl = &paint.recent[count - 1 - index];
        let open = host.clone();
        let id = dl.id;
        let complete = dl.state == DownloadState::Complete;
        let info = if complete {
            let age = now.saturating_sub(dl.time_unix_sec).max(0);
            refresh = refresh.min(if age < 60 { 1 } else { 60 - age % 60 });
            crate::frame::library::recent_detail(dl, now)
        } else {
            transfer_detail(dl)
        };
        let opening = &openings[index];
        let file = row().key(format!("recent-{id}"));
        let file = if complete {
            file.on_context_menu(secant_library::download_context(host, id))
        } else {
            file
        };
        // Travel is relative to the visible stack, even with hundreds
        // of transfers. A newly scrolled-in row is already at rest.
        let shift = RISE + 8.0 * visible_rows.saturating_sub(index + 1) as f32;
        let file = file
            .fill_width()
            .height(FILE_ROW)
            .shrink(0.0)
            .align(Align::Center)
            .padding_xy(10.0, 0.0)
            .gap(12.0)
            .native_cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(dl.filename.clone())
            .focusable()
            .radius(11.0)
            .squircle()
            .child(file_mark(dl, 40.0, cx.theme().dark))
            .child(
                column()
                    .grow()
                    .min_width(0.0)
                    .gap(2.0)
                    .child(
                        text(dl.filename.clone())
                            .font_size(14.0)
                            .weight(500.0)
                            .ink(Ink::Primary)
                            .truncate(),
                    )
                    .child(
                        text(info)
                            .font_size(12.0)
                            .weight(500.0)
                            .ink(Ink::Quiet)
                            .truncate(),
                    )
                    .children(progress(dl)),
            );
        // Hover and press snap their own look. Keep the spring on an
        // inert parent so pointing at a moving file cannot snap its rise.
        let slot = column()
            .key(format!("recent-slot-{id}"))
            .fill_width()
            .height(tops[index + 1] - tops[index]);
        let slot = if index < visible_rows {
            slot.enter(move |s| s.translate(0.0, shift))
                .animate_look(REVEAL)
        } else {
            slot
        };
        let slot = if let Some((state, open, reveal, asked)) = opening {
            let heading = opener(file, state, *open);
            let mut card = column()
                .fill_width()
                .grow()
                .radius(11.0)
                .squircle()
                .hover(move |s| s.fill(g.tile))
                .child(heading);
            card = opens(card, state, *open, format!("recent-{id}"));
            if *open || *reveal > 0.0 {
                let host = host.clone();
                card = card.child(question(
                    cx,
                    recent_question(id),
                    dl,
                    12.0,
                    *asked,
                    (*open, *reveal),
                    move |act, command| {
                        dismiss(act);
                        host.emit(HostEvent::DownloadsCommand { id, command });
                    },
                ));
            }
            slot.child(card)
        } else {
            slot.child(
                file.hover(move |s| s.fill(g.tile))
                    .pressed(move |s| s.fill(g.tile_press))
                    .on_press(move |act| {
                        dismiss(act);
                        if complete {
                            open.emit(HostEvent::DownloadsOpen { id });
                        } else {
                            open.request(RootRequest::OpenLibrary(LibrarySection::Downloads));
                        }
                    }),
            )
        };
        list = list.child(slot);
    }
    if range.end < count {
        list = list.child(el().height(whole - tops[range.end]));
    }
    let next = cx.now() + refresh as f64;
    cx.rebuild_at("recent-age", Some(next));
    panel.child(list)
}

fn activate(act: &mut Act, host: &Host, folder: &SavedKey, target: &SavedTarget) {
    let still_here = host
        .state
        .borrow()
        .folder_links(folder)
        .is_some_and(|mut links| links.any(|link| link.target == *target));
    dismiss(act);
    act.blur();
    if still_here {
        host.emit(HostEvent::SavedTabActivated {
            target: target.clone(),
        });
    }
}

fn folder(
    cx: &mut Cx,
    host: &Rc<Host>,
    key: &SavedKey,
    x: f32,
    y: f32,
    bounds: (f32, f32),
) -> Option<El> {
    let query = cx.state("query", String::new);
    let words = query.get(cx).trim().to_lowercase();
    let selection = cx.state("selection", || 0_usize);
    let revision = cx.state("search-revision", || 0_u64);
    let state = host.state.borrow();
    let links: Vec<_> = state
        .folder_links(key)?
        .filter(|link| {
            words.is_empty()
                || link.title.to_lowercase().contains(&words)
                || link.url.to_lowercase().contains(&words)
        })
        .collect();
    let count = links.len();
    let index = selection.get(cx).min(count.saturating_sub(1));
    let armed = links.get(index).map(|link| link.target());
    let list = if count == 0 {
        // Keep one row so the search field stays put as the last match drops out.
        row()
            .fill_width()
            .grow()
            .align(Align::Center)
            .justify(Justify::Center)
            .gap(6.0)
            .child(
                icon(&glyph(Glyph::Folder))
                    .size(15.0, 15.0)
                    .ink(Ink::Faint)
                    .decorative(),
            )
            .child(
                text(if words.is_empty() {
                    "Empty folder"
                } else {
                    "No matching tabs"
                })
                .key("folder-empty-message")
                .font_size(12.0)
                .weight(500.0)
                .ink(Ink::Quiet)
                .truncate(),
            )
    } else {
        // Keep URL parsing, bitmap decoding and handlers to the visible rows.
        virtual_list(
            cx,
            format!("folder-results-{}", revision.get(cx)),
            VirtualList::uniform(count, RESULT_HEIGHT),
            |cx, i| {
                let link = links[i];
                let target = link.target();
                let (host, key) = (host.clone(), key.clone());
                let title = if link.title.is_empty() {
                    &link.url
                } else {
                    &link.title
                };
                let site = url::Url::parse(&link.url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_else(|| link.url.clone());
                let favicon = state
                    .saved_favicon(link)
                    .as_ref()
                    .and_then(secant_favicons::bitmap)
                    .map(|b| image(&b).size(16.0, 16.0).decorative())
                    .unwrap_or_else(|| {
                        icon(&glyph(Glyph::Globe))
                            .size(16.0, 16.0)
                            .ink(Ink::Quiet)
                            .decorative()
                    });
                let mut result = item(cx, title, &site, favicon).key(format!("folder-result-{i}"));
                if i == index {
                    result = result.fill(glaze(cx).row_selected);
                }
                column().child(result.on_press(move |act| activate(act, &host, &key, &target)))
            },
        )
        .fill_width()
        .grow()
    };
    let (open, folder) = (host.clone(), key.clone());
    let step = move |delta: isize| {
        move |act: &mut Act| {
            let next = index
                .saturating_add_signed(delta)
                .min(count.saturating_sub(1));
            selection.set(act, next);
            if count > 0 {
                act.scroll_to(&format!("folder-result-{next}"));
            }
        }
    };
    let field = field(query)
        .key(FIELD)
        .grow()
        .font_size(12.5)
        .focus_ring(false)
        .placeholder("Search folder")
        .label("Search folder")
        .on_edit(move |act, _| {
            selection.set(act, 0);
            revision.set(act, revision.get(act).wrapping_add(1));
        })
        .on_submit(move |act| {
            if let Some(target) = &armed {
                activate(act, &open, &folder, target);
            }
        })
        .shortcut("up", step(-1))
        .shortcut("down", step(1))
        .shortcut("escape", |act| {
            act.blur();
            dismiss(act);
        });
    const SEARCH_HEIGHT: f32 = 34.0;
    const DIVIDER_HEIGHT: f32 = 1.0;
    const RESULTS_GAP: f32 = 4.0;
    let fixed = 2.0 * PANEL_PADDING + SEARCH_HEIGHT + DIVIDER_HEIGHT + RESULTS_GAP;
    let height =
        (fixed + RESULT_HEIGHT * count.clamp(1, 6) as f32).min((bounds.1 - 16.0).max(fixed));
    let width = (bounds.0 - 16.0).clamp(1.0, 288.0);
    Some(
        shell(cx, Trigger::Folder(key.clone()))
            .left(x.min((bounds.0 - width - 8.0).max(0.0)))
            .top((y - 5.0).clamp(8.0, (bounds.1 - height - 8.0).max(8.0)))
            .size(width, height)
            .role(Role::Group)
            .label("Folder search")
            .child(
                row()
                    .height(SEARCH_HEIGHT)
                    .fill_width()
                    .align(Align::Center)
                    .gap(8.0)
                    .padding_xy(9.0, 0.0)
                    .child(
                        icon(&glyph(Glyph::Search))
                            .size(14.0, 14.0)
                            .ink(Ink::Quiet)
                            .decorative(),
                    )
                    .child(field),
            )
            .child(
                el().key("folder-search-divider")
                    .fill_width()
                    .height(DIVIDER_HEIGHT)
                    .margin_sides([0.0, 0.0, 0.0, RESULTS_GAP])
                    .fill(glaze(cx).rule)
                    .decorative(),
            )
            .child(list),
    )
}

pub(crate) fn layer(cx: &mut Cx, host: &Rc<Host>, paint: &OverlayPaint) -> Option<El> {
    let sidebar = paint.sidebar.as_ref()?;
    if cx.drag_source().is_some() {
        return None;
    }
    let hover = cx.read::<Hover>();
    let anchors = cx.read::<Anchors>();
    if hover.dwell == Dwell::Open
        && let (Some(target), Some([_, y, _, _])) = (&hover.target, anchors.trigger)
    {
        match target {
            Trigger::Downloads if !paint.recent.is_empty() => {
                return Some(cx.scope("recent-downloads", |cx| {
                    recent(cx, host, paint, y, sidebar.presence.width)
                }));
            }
            Trigger::Folder(key) => {
                return cx.component(&format!("search-{}", key.uuid()), |cx| {
                    folder(
                        cx,
                        host,
                        key,
                        sidebar.presence.width - 1.0,
                        y,
                        (paint.width, paint.height),
                    )
                });
            }
            _ => {}
        }
    }
    let arrival = paint.arrival?;
    let (id, start) = (arrival.id, arrival.started);
    let dl = paint.recent.iter().find(|dl| dl.id == id)?;
    let t = ((cx.now() - start) / FLIGHT).clamp(0.0, 1.0) as f32;
    if t >= 1.0 {
        return None;
    }
    cx.request_frame();
    let [x, y, w, h] = anchors.tray?;
    let end = (x + w * 0.5, y + h * 0.5);
    // A missing copy button must not collapse the entire flight into
    // the footer. Start near the top of the page in compact layouts.
    let notice = paint
        .download_notice
        .map(|(x, y, _)| [x + 12., y + 14., 32., 32.]);
    let [x, y, w, h] = notice.or(anchors.link).unwrap_or([
        (sidebar.presence.width + 40.0).min(paint.width - 20.0),
        56.0,
        0.0,
        0.0,
    ]);
    let from = (x + w * 0.5, y + h * 0.5);
    let reduced = cx.reduced_motion();
    let travel = ((t - 0.12) / 0.76).clamp(0.0, 1.0);
    let u = if reduced {
        1.0
    } else {
        travel * travel * (3.0 - 2.0 * travel)
    };
    let size = if reduced { 23.0 } else { 32.0 - 12.0 * u };
    let left = from.0 + (end.0 - from.0) * (1.0 - (1.0 - u).powi(2)) - size * 0.5;
    let top = from.1 + (end.1 - from.1) * u - size * 0.5;
    let alpha = (t / 0.1).min((1.0 - t) / 0.16).min(1.0);
    Some(
        file_mark(dl, size, cx.theme().dark)
            .key("download-arrival")
            .left(left)
            .top(top)
            .opacity(alpha)
            .pass_through()
            .decorative(),
    )
}
