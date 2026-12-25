//! What each frame of the chrome costs, counted: views built, layouts,
//! texts measured and shaped, render passes, whole redraws, uploads, and
//! frames that draw nothing. Counts, not wall time, so a regression fails
//! on any machine. Each action runs on the product's root with its host
//! tick ([`secant_overlay::tick_root`]), on a real GPU, motion on.

use secant::gpu::{Drawn, Headless};

use super::*;
use crate::frame::secant_host::{Demand, Schedule};

const FRAME: f64 = 1.0 / 120.0;

/// What one frame did.
#[derive(Clone, Copy, Debug)]
struct Work {
    builds: u64,
    built: u64,
    /// Remembered views used again without running them.
    reused: u64,
    measures: u64,
    shapes: u64,
    /// System fonts loaded for symbols the text's own lack.
    fonts: u64,
    passes: u32,
    uploads: u64,
    /// How much of the window was drawn, 0 to 1.
    drew: f32,
    /// Microseconds spent on views, layout and paint: to read, never to
    /// hold a test to.
    spent: [u64; 3],
}

/// What an action's frames did.
#[derive(Debug, Default)]
struct Cost {
    frames: Vec<Work>,
    /// Wakes that were waited for rather than ticked through.
    waits: usize,
}

impl Cost {
    fn most(&self, of: impl Fn(&Work) -> u64) -> u64 {
        self.frames.iter().map(of).max().unwrap_or(0)
    }

    /// Frames that drew nothing, but the last: a drawn frame asks for the
    /// one that ends it.
    fn empty(&self) -> usize {
        self.frames.iter().filter(|work| work.drew == 0.0).count()
    }

    fn whole(&self) -> usize {
        self.frames.iter().filter(|work| work.drew == 1.0).count()
    }

    /// How many windows its frames drew together.
    fn drawn(&self) -> f32 {
        self.frames.iter().map(|work| work.drew).sum()
    }

    fn line(&self, name: &str) -> String {
        format!(
            "{name:<18} frames={:<4} empty={:<3} waits={:<2} whole={:<3} drew={:.2}/{:.2} | most per frame: builds={} built={} reused={} measures={} shapes={} passes={} uploads={} | us view={} layout={} paint={}",
            self.frames.len(),
            self.empty(),
            self.waits,
            self.whole(),
            self.drawn(),
            self.frames.iter().map(|work| work.drew).fold(0.0, f32::max),
            self.most(|w| w.builds),
            self.most(|w| w.built),
            self.most(|w| w.reused),
            self.most(|w| w.measures),
            self.most(|w| w.shapes),
            self.most(|w| w.passes as u64),
            self.most(|w| w.uploads),
            self.most(|w| w.spent[0]),
            self.most(|w| w.spent[1]),
            self.most(|w| w.spent[2]),
        )
    }
}

/// The product's window, ticked as its host ticks it.
struct Window {
    driver: SecantDriver,
    schedule: Schedule<OverlayPaint>,
    gpu: Headless,
    uploads: u64,
    /// What was counted by the end of the last frame: an input settles in a
    /// build of its own, which counts for the frame that shows it.
    seen: secant::Stats,
}

impl Window {
    fn new() -> Self {
        let driver = SecantDriver::mount_product(busy);
        anim::set_reduce_motion(false);
        anim::hold_frames(false);
        driver.root.borrow_mut().ui().set_reduced_motion(false);
        let mut window = Self {
            driver,
            schedule: Schedule::default(),
            gpu: Headless::new().expect("a GPU"),
            uploads: 0,
            seen: secant::Stats::default(),
        };
        window.rest();
        window
    }

    /// One host tick at `now`: what it drew, if it did, and what it asks
    /// the host's clock for.
    fn tick(&mut self, now: f64) -> (Option<Work>, Demand) {
        let driver = &mut self.driver;
        let _guard = DispatchGuard::enter();
        let moving = driver.frame.advance_unseen().next_vsync;
        let facts = driver.frame.root_facts();
        let theme = driver.frame.theme_shared.borrow().clone();
        let paint = (driver.paint)(&driver.state.borrow(), &theme, &facts);
        let (width, height) = driver.size;
        let (gpu, uploads, seen) = (&mut self.gpu, &mut self.uploads, &mut self.seen);
        let mut work = None;
        let mut root = driver.root.borrow_mut();
        secant_overlay::tick_root(&mut root, &mut self.schedule, paint, now, |ui, now| {
            let before = std::mem::take(seen);
            ui.frame_at(width, height, now);
            let after = ui.stats();
            *seen = after;
            let times = ui.frame_times();
            let (_, drawn) = gpu
                .redraw(ui.scene(), width, height, 1.0, None)
                .expect("a frame");
            let stats = gpu.stats();
            work = Some(Work {
                builds: after.builds - before.builds,
                built: after.nodes_built - before.nodes_built,
                reused: after.memo_reuses - before.memo_reuses,
                measures: after.measures - before.measures,
                shapes: after.shapes - before.shapes,
                fonts: after.fonts_loaded - before.fonts_loaded,
                passes: if drawn == Drawn::Nothing {
                    0
                } else {
                    stats.passes
                },
                uploads: stats.image_uploads - *uploads,
                drew: if drawn == Drawn::Nothing {
                    0.0
                } else {
                    stats.pixels as f32 / (width * height)
                },
                spent: [times.view, times.layout, times.paint]
                    .map(|spent| spent.as_micros() as u64),
            });
            *uploads = stats.image_uploads;
            true
        });
        let requests = root.take_requests();
        drop(root);
        driver.frame.run_root_requests(requests);
        (
            work,
            if moving {
                Demand::NextVsync
            } else {
                self.schedule.demand(now)
            },
        )
    }

    /// Ticks until the window is at rest, or `seconds` of host time passed.
    fn run(&mut self, seconds: f64) -> Cost {
        let mut cost = Cost::default();
        let started = self.driver.now();
        let mut due = started;
        while due - started < seconds {
            // The frame's own clocks run on real time.
            let ahead = due - self.driver.now();
            if ahead > 0.0 {
                std::thread::sleep(std::time::Duration::from_secs_f64(ahead));
            }
            let now = self.driver.now();
            let (work, demand) = self.tick(now);
            cost.frames.extend(work);
            due = match demand {
                Demand::Idle => {
                    // What the host did at rest is no part of a motion.
                    self.seen = self.driver.root.borrow_mut().ui().stats();
                    break;
                }
                Demand::NextVsync => (due + FRAME).max(now),
                Demand::After(ms) => {
                    cost.waits += 1;
                    now + ms as f64 / 1000.0
                }
            };
        }
        cost
    }

    fn rest(&mut self) -> Cost {
        self.run(3.0)
    }

    /// The host pushes `change`, and the window runs until it rests.
    fn push(&mut self, change: impl FnOnce(&mut WindowState)) -> Cost {
        change(&mut self.driver.state.borrow_mut());
        self.rest()
    }

    fn command(&mut self, command: Command) -> Cost {
        self.driver.frame.run_command(command);
        self.rest()
    }

    fn mouse(&mut self, kind: u32, x: f32, y: f32, dy: f32) {
        secant_overlay::dispatch(&self.driver.root, |root| {
            root.handle_mouse(kind, x as f64, y as f64, 0, 0, 1, 0.0, dy as f64)
        });
        let requests = self.driver.root.borrow_mut().take_requests();
        self.driver.frame.run_root_requests(requests);
    }

    /// Two fingers on the sidebar, sideways.
    fn wheel(&mut self, kind: u32, dx: f32) {
        secant_overlay::dispatch(&self.driver.root, |root| {
            root.handle_mouse(kind, 100.0, 500.0, 0, 0, 1, dx as f64, 0.0)
        });
        let requests = self.driver.root.borrow_mut().take_requests();
        self.driver.frame.run_root_requests(requests);
    }

    fn key(&mut self, key: &str) -> Cost {
        for down in [true, false] {
            secant_overlay::dispatch(&self.driver.root, |root| {
                root.handle_key(
                    down,
                    key,
                    down.then_some(key).filter(|key| key.len() == 1),
                    0,
                )
            });
        }
        let requests = self.driver.root.borrow_mut().take_requests();
        self.driver.frame.run_root_requests(requests);
        self.rest()
    }
}

fn icon(n: u32) -> Option<std::sync::Arc<crate::ui_types::PngImage>> {
    let files: [&[u8]; 3] = [
        include_bytes!("../../../assets/search/startpage.png"),
        include_bytes!("../../../assets/search/perplexity.png"),
        include_bytes!("../../../assets/search/qwant.png"),
    ];
    Some(std::sync::Arc::new(crate::ui_types::PngImage::from_bytes(
        files[n as usize % 3].to_vec(),
    )))
}

/// Sixty tabs with icons, two folders of saved tabs, a second space with
/// forty tabs in a theme of its own: between the two, the window's changes in
/// every frame.
fn busy(state: &mut WindowState) {
    page_seed(state);
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        let home = browser.spaces.iter_mut().find(|space| space.id == HOME);
        home.expect("Home").theme = crate::theme::PRESETS[3].space_theme();
    });
    for n in 20..80 {
        let mut tab = tab(n, &format!("Field notes {n}"));
        tab.favicon_png = icon(n as u32);
        state.tabs.push(tab);
    }
    for n in 120..160 {
        let mut tab = tab(n, &format!("Home notes {n}"));
        tab.favicon_png = icon(n as u32);
        tab.space_id = HOME;
        state.tabs.push(tab);
    }
    let mut trips = saved(20, "Trips", 0);
    trips.is_folder = true;
    state.saved_tabs.push(trips);
    for n in 21..29 {
        let mut row = saved(n, &format!("Trip {n}"), 1);
        row.favicon_png = icon(n as u32);
        state.saved_tabs.push(row);
    }
}

/// The most one frame of an action may do, and how many of its frames may
/// draw the whole window.
#[derive(Clone, Copy)]
struct Most {
    /// Views built, and the elements in them. An input settles in builds of
    /// its own, before the frame that shows it.
    builds: u64,
    built: u64,
    /// Texts measured by layout, and shaped.
    measures: u64,
    shapes: u64,
    passes: u32,
    whole: Whole,
}

#[derive(Clone, Copy, PartialEq)]
enum Whole {
    /// This many frames at most.
    Frames(usize),
    /// It covers or dims the window, so each of its frames may.
    Every,
}

/// The sidebar with its sixty tabs built once, for a change to one of them:
/// each row is remembered, and only that one is built.
const LIST: Most = Most {
    builds: 1,
    built: 340,
    measures: 120,
    shapes: 12,
    passes: 4,
    whole: Whole::Frames(0),
};
/// Nothing built.
const STILL: Most = Most {
    builds: 0,
    built: 0,
    measures: 0,
    shapes: 0,
    passes: 2,
    whole: Whole::Frames(0),
};
/// The sidebar comes back: all of it is built and measured, none of it shaped.
const BACK: Most = Most {
    built: 850,
    measures: 750,
    shapes: 0,
    passes: 6,
    ..LIST
};
/// Another space's list, its forty rows built and measured.
const ARRIVES: Most = Most {
    built: 440,
    measures: 320,
    shapes: 50,
    passes: 6,
    ..LIST
};
/// Two spaces' lists move: what is around them takes on the window's theme
/// between the two and is built, neither list is. A hundred rows moving are
/// more than the renderer tells apart, so it may draw all of a frame.
const RIDES: Most = Most {
    built: 80,
    measures: 0,
    shapes: 0,
    passes: 6,
    whole: Whole::Every,
    ..LIST
};
/// The sidebar around its list: the list itself is remembered.
const AROUND: Most = Most {
    builds: 2,
    built: 60,
    ..LIST
};
/// The playing card at the sidebar's foot.
const CARD: Most = Most {
    builds: 2,
    built: 200,
    ..LIST
};
/// A surface over the window, its glass included.
const OVER: Most = Most {
    builds: 3,
    built: 430,
    measures: 450,
    shapes: 45,
    passes: 12,
    whole: Whole::Every,
};

/// Runs the list of actions and holds each to its row.
struct Report {
    lines: Vec<String>,
    broken: Vec<String>,
}

impl Report {
    fn note(&mut self, name: &str, cost: Cost, most: Most) {
        let line = cost.line(name);
        let mut over = |what: &str, is: u64, most: u64| {
            if is > most {
                self.broken
                    .push(format!("{name}: {is} {what} in one frame, at most {most}"));
            }
        };
        over("builds", cost.most(|w| w.builds), most.builds);
        over("elements built", cost.most(|w| w.built), most.built);
        over("texts measured", cost.most(|w| w.measures), most.measures);
        over("texts shaped", cost.most(|w| w.shapes), most.shapes);
        over("fonts loaded", cost.most(|w| w.fonts), 0);
        over(
            "render passes",
            cost.most(|w| w.passes as u64),
            most.passes as u64,
        );
        if let Whole::Frames(most) = most.whole
            && cost.whole() > most
        {
            self.broken.push(format!(
                "{name}: {} of {} frames drew the whole window, at most {most}",
                cost.whole(),
                cost.frames.len()
            ));
        }
        self.lines.push(line);
    }
}

/// Every motion of the chrome, held to the work its frames may do. A row
/// that fails names what grew. Raise a limit only for work a person sees.
#[test]
fn every_motion_keeps_to_its_work_per_frame() {
    let mut window = Window::new();
    let mut report = Report {
        lines: Vec::new(),
        broken: Vec::new(),
    };

    // At rest nothing runs, and nothing is drawn.
    let rest = window.run(1.0);
    assert!(
        rest.frames.is_empty(),
        "{} frames at rest",
        rest.frames.len()
    );

    // Over a folder's header the wait for its panel starts, over a tab
    // nothing does.
    for y in [300.0, 320.0, 340.0] {
        window.mouse(1, 100.0, y, 0.0);
        report.note("sidebar.hover.folder", window.run(0.05), AROUND);
    }
    for n in 0..12 {
        window.mouse(1, 100.0, 400.0 + n as f32 * 20.0, 0.0);
        report.note("sidebar.hover", window.run(0.05), STILL);
    }
    report.note("sidebar.hover.end", window.rest(), STILL);
    for _ in 0..12 {
        window.mouse(3, 100.0, 500.0, -12.0);
        // Rows that come into view are built.
        report.note("sidebar.scroll", window.run(FRAME * 0.9), LIST);
    }
    report.note("sidebar.scroll.end", window.rest(), LIST);

    let folder = window.push(|state| {
        state
            .saved_tabs
            .iter_mut()
            .find(|row| row.title == "Trips")
            .unwrap()
            .folder_open = true
    });
    report.note("sidebar.folder", folder, LIST);
    let newtab = window.push(|state| {
        state.tabs.insert(0, tab(90, "New"));
        state.active_tab_id = Some(key(90));
    });
    report.note("sidebar.newtab", newtab, LIST);
    report.note(
        "tab.switch",
        window.push(|state| state.active_tab_id = Some(key(3))),
        LIST,
    );
    let title = window.push(|state| {
        let row = state.tabs.iter_mut().find(|row| row.title == "Field notes 22");
        row.unwrap().title = "Notes, part 2".into();
    });
    report.note("tab.title", title, LIST);
    window.driver.state.borrow_mut().tabs[0].is_loading = true;
    report.note("tab.loading", window.run(0.5), LIST);
    report.note(
        "tab.loaded",
        window.push(|state| state.tabs[0].is_loading = false),
        LIST,
    );
    let closetab = window.push(|state| {
        state.tabs.remove(0);
    });
    report.note("sidebar.closetab", closetab, LIST);

    report.note(
        "sidebar.collapse",
        window.command(Command::ToggleSidebar),
        Most { passes: 6, ..LIST },
    );
    report.note(
        "sidebar.reveal",
        window.command(Command::ToggleSidebar),
        // Every row arrives at once, so its first frames may draw all of it.
        Most { whole: Whole::Frames(2), ..BACK },
    );
    report.note(
        "space.switch",
        window.push(|state| state.active_space_id = Some(HOME)),
        ARRIVES,
    );
    report.note(
        "space.back",
        window.push(|state| state.active_space_id = Some(SPACE)),
        BACK,
    );

    // Fingers that rest on the pad have the neighbour's list built, out of
    // sight. Under a finger that swipes the two lists then only move, from
    // the first frame on.
    window.mouse(1, 100.0, 500.0, 0.0);
    window.rest();
    for (name, active, dx) in [
        ("space.swipe", SPACE, -6.0),
        ("space.swipe.before", HOME, 6.0),
    ] {
        window.push(|state| state.active_space_id = Some(active));
        window.wheel(5, 0.0);
        report.note(
            "space.touch",
            window.rest(),
            Most {
                built: 850,
                measures: 750,
                ..ARRIVES
            },
        );
        for _ in 0..12 {
            window.wheel(3, dx);
            report.note(name, window.run(FRAME * 0.9), RIDES);
        }
        window.wheel(6, 0.0);
        report.note("space.swipe.back", window.rest(), RIDES);
    }
    window.push(|state| state.active_space_id = Some(SPACE));

    // A lifted hand leaves nothing standing that a change would build again.
    window.wheel(5, 0.0);
    window.rest();
    window.wheel(6, 0.0);
    window.rest();
    let elsewhere = window.push(|state| {
        let row = state
            .tabs
            .iter_mut()
            .find(|row| row.space_id == HOME)
            .unwrap();
        row.title = "Renamed while nobody looks".into();
    });
    report.note("space.elsewhere", elsewhere, STILL);

    report.note("bar.open", window.command(Command::OpenLocation), OVER);
    report.note("bar.type", window.key("f"), OVER);
    report.note("bar.select", window.key("down"), OVER);
    report.note("bar.close", window.key("escape"), OVER);
    report.note(
        "bar.open again",
        window.command(Command::OpenLocation),
        Most { shapes: 2, ..OVER },
    );
    report.note(
        "bar.type again",
        window.key("f"),
        Most { shapes: 2, ..OVER },
    );
    window.key("escape");

    // The page is as large as the window, and the list goes to its tab.
    let page = Most {
        builds: 2,
        built: 1100,
        measures: 450,
        shapes: 90,
        passes: 4,
        whole: Whole::Frames(2),
    };
    let settings = window.push(|state| {
        let mut row = tab(91, "Settings");
        row.url = "tangent://settings".into();
        state.tabs.push(row);
        state.active_tab_id = Some(key(91));
        state.url_text = "tangent://settings".into();
    });
    report.note("settings.open", settings, page);
    let settings = window.push(|state| {
        state.tabs.pop();
        state.active_tab_id = Some(key(3));
        state.url_text = "https://beta.example/docs/page".into();
    });
    report.note(
        "settings.close",
        settings,
        Most {
            shapes: 2,
            built: 330,
            ..page
        },
    );
    report.note(
        "about.open",
        window.push(|state| state.about_open = true),
        OVER,
    );
    report.note(
        "about.close",
        window.push(|state| state.about_open = false),
        OVER,
    );

    let library = Most {
        builds: 2,
        built: 950,
        measures: 800,
        passes: 8,
        whole: Whole::Frames(2),
        ..LIST
    };
    report.note("library.open", window.command(Command::Downloads), library);
    report.note("library.close", window.key("escape"), library);
    window.driver.frame.open_theme_picker_for_space(SPACE);
    report.note("theme.open", window.rest(), OVER);
    report.note("theme.close", window.key("escape"), OVER);

    // The card's clock runs beside the list, which it leaves alone, a split
    // pair's drawer included.
    window.push(|state| {
        state.tabs[0].split_group = 7;
        state.tabs[1].split_group = 7;
    });
    let card = window.push(|state| {
        state.media = Some(crate::state::MediaStatus {
            key: key(3),
            player_muted: Some(false),
            title: "Night drive".into(),
            playing: true,
            can_previous: true,
            can_next: true,
            artwork_png: None,
            duration_ms: 240_000,
            position_ms: 30_000,
            playback_rate: 1.0,
            position_updated_at: Some(std::time::Instant::now()),
        })
    });
    report.note("media.shows", card, LIST);
    report.note("media.playing", window.run(2.2), CARD);
    let [x, y, w, h] = window
        .driver
        .root
        .borrow_mut()
        .ui()
        .rect_of_key(crate::frame::secant_media_chip::CHIP)
        .expect("the playing card");
    window.mouse(1, x + w / 2.0, y + h / 2.0, 0.0);
    report.note("media.expand", window.run(1.5), CARD);
    window.mouse(1, x + w / 2.0, y - 200.0, 0.0);
    report.note("media.shrink", window.run(1.5), CARD);

    let size = window.driver.size;
    for n in 0..12 {
        window.driver.size = (size.0 - n as f32 * 6.0, size.1 - n as f32 * 3.0);
        {
            let mut state = window.driver.state.borrow_mut();
            (state.width, state.height) =
                (window.driver.size.0 as f64, window.driver.size.1 as f64);
        }
        window
            .driver
            .root
            .borrow_mut()
            .set_size(window.driver.size.0, window.driver.size.1);
        window.schedule.invalidate();
        report.note(
            "window.resize",
            window.run(FRAME * 0.9),
            Most {
                measures: 40,
                shapes: 20,
                whole: Whole::Every,
                ..LIST
            },
        );
    }
    // The window under the page takes on another space's theme: only what
    // shows around the page is drawn.
    let mut under = crate::frame::secant_underlay::new_ui(1.0);
    let mut gpu = Headless::new().expect("a GPU");
    // The page's own color, which no theme changes.
    let page = crate::oklch::constrain(0.97, 0.0, 0.0).to_hsla();
    window.driver.state.borrow_mut().url_bar_color = Some(page);
    let state = window.driver.state.borrow();
    for hue in [288.0, 235.0, 152.0] {
        let theme = Theme::resolve(&crate::theme::SpaceTheme {
            seed_colors: vec![crate::oklch::constrain(0.22, 0.70, hue).to_hsla()],
            ..crate::theme::SpaceTheme::default_dark()
        });
        let facts = crate::frame::underlay::UnderlayFacts::capture(&state, &theme);
        under.provide(crate::frame::underlay::UnderlayPaint::new(&facts, &theme));
        under.frame_at(size.0, size.1, 1.0);
        gpu.redraw(under.scene(), size.0, size.1, 1.0, None)
            .expect("a frame");
        let drew = gpu.stats().pixels as f32 / (size.0 * size.1);
        report
            .lines
            .push(format!("space.theme under the page: drew {drew:.2}"));
        if hue != 288.0 && !(0.01..0.4).contains(&drew) {
            report.broken.push(format!(
                "space.theme: {drew:.2} of the window drawn under a page that covers most of it"
            ));
        }
    }
    println!("{}", report.lines.join("\n"));
    assert!(report.broken.is_empty(), "{}", report.broken.join("\n"));
}

/// A long list of saved logins costs what shows of it, and nothing while the
/// rest of the window changes. What the page shows, it still follows.
#[test]
fn a_page_of_saved_passwords_is_built_only_when_it_changes() {
    use crate::frame::secant_saved_data::Model;
    let model = |status: &str, more: serde_json::Value| {
        let rows: Vec<_> = (0..1000)
            .map(|i| serde_json::json!({"title": format!("site-{i}.example"), "detail": format!("person-{i}")}))
            .collect();
        let mut all = serde_json::json!({"token": "t", "category": "passwords", "status": status, "rows": rows});
        all.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        serde_json::from_value::<Model>(all).unwrap()
    };
    let none = || serde_json::json!({});
    let mut window = Window::new();
    let shows = |window: &Window, label: &str| {
        window
            .driver
            .root
            .borrow_mut()
            .ui()
            .find_label(label)
            .is_some()
    };
    let built = |cost: &Cost| cost.frames.iter().map(|work| work.built).sum::<u64>();
    let opened = window.push(|state| {
        let mut row = tab(91, "Passwords");
        row.url = "tangent://passwords".into();
        state.tabs.push(row);
        state.active_tab_id = Some(key(91));
        state.url_text = "tangent://passwords".into();
        state.saved_data = Some(Rc::new(model("ready", none())));
    });
    assert!(shows(&window, "Show password for site-0.example"));
    assert!(
        opened.most(|work| work.built) < 2500,
        "{}",
        opened.line("passwords.open")
    );

    // Another tab's title is the sidebar's business alone.
    let title = window.push(|state| {
        state
            .tabs
            .iter_mut()
            .find(|row| row.key == key(22))
            .unwrap()
            .title = "Progress".into()
    });
    assert!(
        built(&title) <= LIST.built,
        "{}",
        title.line("passwords.title")
    );

    // The device prompt takes the list away, the password comes, and hides.
    window.push(|state| state.saved_data = Some(Rc::new(model("checking", none()))));
    assert!(shows(&window, "Autofill") && !shows(&window, "Show password for site-0.example"));
    let mut revealed = model("ready", serde_json::json!({"selected": 0}));
    revealed.reveal = Some(secant::Bitmap::from_png(icon(0).unwrap().bytes()).unwrap());
    let revealed = Rc::new(revealed);
    let held = Rc::downgrade(&revealed);
    window.push(|state| state.saved_data = Some(revealed));
    assert!(shows(&window, "Hide password for site-0.example"));
    window.push(|state| state.saved_data = Some(Rc::new(model("ready", none()))));
    assert!(shows(&window, "Show password for site-0.example"));
    assert!(
        held.upgrade().is_none(),
        "something keeps a password that is hidden"
    );

    // A theme colors it, and a narrow window has room for the list alone.
    let themed = window.push(|_| {
        BROWSER.with(|browser| {
            let mut browser = browser.borrow_mut();
            let space = browser.spaces.iter_mut().find(|space| space.id == SPACE);
            space.unwrap().theme = crate::theme::PRESETS[5].space_theme();
        });
    });
    assert!(
        built(&themed) > 2 * built(&title),
        "{}",
        themed.line("passwords.theme")
    );
    window.driver.size.0 = 760.0;
    window.driver.state.borrow_mut().width = 760.0;
    window
        .driver
        .root
        .borrow_mut()
        .set_size(760.0, window.driver.size.1);
    window.schedule.invalidate();
    window.rest();
    assert!(
        shows(&window, "Open site-0.example")
            && !shows(&window, "Show password for site-0.example")
    );

    // Leaving the page takes all of it along.
    let last = Rc::downgrade(window.driver.state.borrow().saved_data.as_ref().unwrap());
    window.push(|state| {
        state.saved_data = None;
        state.active_tab_id = Some(key(3));
    });
    assert!(last.upgrade().is_none() && !shows(&window, "Autofill"));
}

mod sidebar_drag;
