//! Secant artwork for the native account sheet. Run scripts/render-account-controls.sh
//! to refresh. Only the surface, with the brand, and empty controls are exported.
//! AppKit lays out the form and owns all other text, input, accessibility and
//! credential handling.
use super::secant_about::{
    Craft, Mark, PANEL_RADIUS, Weight, mark, push_button, raised_rim, recessed,
};
use super::secant_onboarding::{MARK, ghost_button};
use secant::gpu::{Headless, Image};
use secant::paint::{BorderPlace, Fit};
use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph};
use std::path::PathBuf;

const WIDTH: f32 = 444.;
const COLUMN: f32 = WIDTH - 60.;
const PANEL: f32 = 212.;
const ROW: f32 = 52.;
const ICON_SIZE: f32 = 18.;
/// The small button at the end of a card's row.
const CHIP: [f32; 2] = [76., 30.];

fn panel(sky: &Bitmap, dark: bool) -> El {
    let paper = if dark {
        Paint::rgb8(25, 26, 34)
    } else {
        Paint::rgb8(248, 248, 250)
    };

    stack()
        .size(WIDTH, PANEL)
        .radius(PANEL_RADIUS)
        .squircle()
        .clip()
        .fill(paper)
        .child(
            image(sky)
                .left(0.)
                .top(0.)
                .size(WIDTH, 150.)
                .fit(Fit::Cover),
        )
        .child(
            el().left(0.).top(0.).size(WIDTH, 150.).fill(
                Gradient::vertical()
                    .stop(0., Paint::rgba8(23, 26, 64, 145))
                    .stop(0.32, Paint::rgba8(30, 32, 70, 66))
                    .stop(0.79, paper)
                    .stop(1., paper),
            ),
        )
        .child(
            MARK.with(icon)
                .left(26.)
                .top(21.)
                .size(31., 31.)
                .ink(Paint::white(1.)),
        )
        .child(
            el().left(38.5)
                .top(43.)
                .size(6., 6.)
                .radius(3.)
                .fill(Paint::rgb8(255, 196, 74)),
        )
        .child(
            super::brand::wordmark(25.)
                .left(63.)
                .top(22.5)
                .ink(Paint::white(1.)),
        )
        .child(
            el().inset(0.)
                .radius(PANEL_RADIUS)
                .squircle()
                .hairline(raised_rim(true))
                .border_place(BorderPlace::Inside),
        )
}

#[derive(Clone, Copy)]
enum Part {
    Field,
    Focus,
    Primary,
    Danger,
    Back,
    Close,
    Remove,
    Card,
    Chip,
    Laptop,
    Icons(usize),
}

/// The small pictures of the native rows, in the order of `AccountIcon` there.
/// The flag marks a row that takes something away.
pub(super) const ICONS: [(Glyph, bool); 26] = {
    use Glyph::*;
    [
        (Key, false),
        (Laptop, false),
        (History, false),
        (UserRound, false),
        (SignOut, true),
        (Lock, false),
        (Mail, false),
        (Recovery, false),
        (KeyRenew, false),
        (Trash, true),
        (Undo, false),
        (Swap, false),
        (Bookmark, false),
        (Space, false),
        (Home, false),
        (Contact, false),
        (Puzzle, false),
        (Words, false),
        (Shield, false),
        (Cog, false),
        (Sliders, false),
        (CreditCard, false),
        (Bank, false),
        (Search, false),
        (Eye, false),
        (EyeOff, false),
    ]
};
const ICONS_IN_ROW: usize = 12;
const ICON_CELL: f32 = 36.;

fn icons(dark: bool, line: usize) -> El {
    stack().size(ICON_CELL * ICONS_IN_ROW as f32, ROW).children(
        ICONS
            .iter()
            .skip(line * ICONS_IN_ROW)
            .take(ICONS_IN_ROW)
            .enumerate()
            .map(|(at, (which, leaves))| {
                let ink = match (leaves, dark) {
                    (true, true) => Paint::rgb8(255, 170, 170),
                    (true, false) => Paint::rgb8(177, 42, 55),
                    (false, true) => Paint::rgb8(202, 204, 216),
                    (false, false) => Paint::rgb8(78, 80, 96),
                };
                icon(&glyph(*which))
                    .size(ICON_SIZE, ICON_SIZE)
                    .left((at as f32 + 0.5) * ICON_CELL - ICON_SIZE * 0.5)
                    .top((ROW - ICON_SIZE) * 0.5)
                    .ink(ink)
                    .decorative()
            }),
    )
}

/// A laptop that shows the sky.
fn laptop(sky: &Bitmap, dark: bool) -> El {
    let edge = if dark { 0.5 } else { 0.34 };
    stack()
        .size(56., 40.)
        .child(
            el().left(5.)
                .top(1.)
                .size(46., 34.)
                .radius(6.)
                .squircle()
                .fill(Paint::rgb8(34, 35, 43))
                .hairline(Paint::rgba8(147, 149, 162, (edge * 255.) as u8 + 90))
                .border_place(BorderPlace::Inside),
        )
        .child(
            image(sky)
                .left(7.5)
                .top(3.5)
                .size(41., 29.)
                .radius(3.5)
                .fit(Fit::Cover),
        )
        .child(
            el().left(0.)
                .top(35.)
                .size(56., 4.)
                .radius(2.)
                .fill(
                    Gradient::vertical()
                        .stop(0., Paint::rgb8(222, 223, 229))
                        .stop(1., Paint::rgb8(133, 135, 152)),
                )
                .shadow(Shadow::drop(1., 2.).paint(Paint::black(0.2))),
        )
}

fn control(cx: &mut Cx, part: Part, sky: &Bitmap) -> El {
    let mut c = Craft::of(cx.theme());
    let dark = c.dark;
    let choose = |d, l| if dark { d } else { l };
    let body = match part {
        Part::Field | Part::Focus => {
            let well = recessed(el().size(COLUMN, 42.).radius(12.).squircle(), &c);
            if matches!(part, Part::Focus) {
                well.border(
                    1.5,
                    choose(Paint::rgb8(154, 168, 254), Paint::rgb8(94, 102, 196)),
                )
            } else {
                well
            }
        }
        Part::Primary => {
            c.plate = choose(Paint::rgb8(241, 241, 253), Paint::rgb8(38, 39, 60));
            c.plate_hover = choose(Paint::white(1.), Paint::rgb8(57, 59, 88));
            c.plate_press = choose(Paint::rgb8(212, 214, 241), Paint::rgb8(23, 24, 43));
            push_button(&c, Weight::Raised, 44., el()).width(COLUMN)
        }
        Part::Danger => {
            let red = |alpha| {
                if dark {
                    Paint::rgba8(255, 128, 130, alpha)
                } else {
                    Paint::rgba8(180, 32, 52, alpha)
                }
            };
            c.wash.rest = red(24);
            c.wash.hover = red(37);
            c.wash.press = red(49);
            c.wash.rim = red(36);
            push_button(&c, Weight::Quiet, 44., el()).width(COLUMN)
        }
        Part::Remove => {
            // Solid red, under white words, in both appearances.
            c.plate = Paint::rgb8(200, 32, 47);
            c.plate_hover = Paint::rgb8(218, 43, 58);
            c.plate_press = Paint::rgb8(168, 22, 36);
            push_button(&c, Weight::Raised, 44., el()).width(COLUMN)
        }
        Part::Back => {
            c.wash.rest = Paint::Clear;
            c.wash.rim = Paint::Clear;
            push_button(&c, Weight::Quiet, 30., el()).width(COLUMN)
        }
        Part::Close => ghost_button(
            row()
                .size(30., 30.)
                .align(Align::Center)
                .justify(Justify::Center),
            10.,
        )
        .child(mark(Mark::Close, 16., Paint::white(1.))),
        // The host stretches it between its corners.
        Part::Card => el()
            .size(COLUMN, ROW)
            .radius(16.)
            .squircle()
            .fill(choose(Paint::white(0.055), Paint::white(1.)))
            .hairline(choose(Paint::white(0.1), Paint::rgba8(37, 32, 53, 30)))
            .border_place(BorderPlace::Inside),
        Part::Chip => push_button(&c, Weight::Quiet, CHIP[1], el()).width(CHIP[0]),
        Part::Laptop => laptop(sky, dark),
        Part::Icons(line) => icons(dark, line),
    };
    // The host shrinks a pressed button, with its title.
    super::secant_about::centered(body.key("control").press_scale(1.).on_press(|_| {}))
}

/// The native sheet finds an icon by its place, so both lists go together.
#[test]
fn the_icons_are_in_the_native_order() {
    let sheet =
        include_str!("../../../tangent-chromium/browser/sync/tangent_account_sheet_mac.inc");
    let names = sheet
        .split_once("enum class AccountIcon {")
        .unwrap()
        .1
        .split_once('}')
        .unwrap()
        .0;
    let native: Vec<&str> = names.split(',').map(str::trim).collect();
    assert_eq!(native, ICONS.map(|(which, _)| format!("{which:?}")));
}

#[test]
#[ignore = "exports native account artwork"]
fn render_account_controls() {
    let dir = PathBuf::from(std::env::var_os("TANGENT_ACCOUNT_ART").unwrap());
    let sky = Bitmap::from_png(&std::fs::read(dir.join("sky.png")).unwrap()).unwrap();
    let mut gpu = Headless::new().unwrap();
    for (appearance, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
        // A fixed account palette. Never take a Space's current theme.
        let spec = ThemeSpec {
            seed: Seed::new(0.26, 0.55, 265.),
            appearance,
        };
        let bitmap = sky.clone();
        let mut ui = Ui::new(spec, move |cx| panel(&bitmap, cx.theme().dark));
        ui.frame_at(WIDTH, PANEL, 0.);
        let mut sheet = gpu.render(ui.scene(), WIDTH, PANEL, 2.).unwrap();
        assert_eq!(sheet.pixel(0, 0)[3], 0);
        // Rows after the stretchable panel follow AccountPart in the host.
        for part in [
            Part::Field,
            Part::Focus,
            Part::Primary,
            Part::Danger,
            Part::Back,
            Part::Close,
            Part::Remove,
            Part::Card,
            Part::Chip,
            Part::Laptop,
            Part::Icons(0),
            Part::Icons(1),
            Part::Icons(2),
        ] {
            let bitmap = sky.clone();
            let mut ui = Ui::new(spec, move |cx| control(cx, part, &bitmap));
            ui.frame_at(WIDTH, ROW, 0.);
            let (x, y) = (WIDTH / 2., ROW / 2.);
            let mut previous = None;
            for input in [
                None,
                Some(Input::PointerMove { x, y }),
                Some(Input::PointerDown { x, y }),
            ] {
                if let Some(input) = input {
                    ui.input(input);
                    ui.settle(WIDTH, ROW, 1. / 60., 90);
                }
                let art = gpu.render(ui.scene(), WIDTH, ROW, 2.).unwrap();
                if matches!(part, Part::Close) {
                    // Beside the X, the sky must show through at rest.
                    let alpha = art.pixel(art.width / 2 + 22, art.height / 2)[3];
                    assert_eq!(alpha == 0, previous.is_none());
                }
                let Image { height, rgba, .. } = art;
                // Missing hit regions would silently export three resting states.
                if let Some(start) = previous {
                    assert!(sheet.rgba[start..] != rgba);
                }
                previous = Some(sheet.rgba.len());
                sheet.height += height;
                sheet.rgba.extend(rgba);
                if matches!(
                    part,
                    Part::Field | Part::Focus | Part::Card | Part::Laptop | Part::Icons(_)
                ) {
                    break;
                }
            }
        }
        assert_eq!(sheet.height, 2 * (PANEL as u32 + 25 * ROW as u32));
        sheet
            .write_png(dir.join(format!("account-{name}.png")))
            .unwrap();
    }
}
