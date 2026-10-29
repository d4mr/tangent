//! Render a Tangent chrome surface to PNG, headless (docs/render-surface.md).
//! Run through `scripts/render-surface.sh`, which builds this with the
//! `render-harness` feature and injects the deterministic clock.

use std::path::PathBuf;
use tangent_ui::frame::render_test_harness::{self as render_harness, Request, SURFACES};

const USAGE: &str = "usage: render_surface <surface> --out DIR [--state fixture.json] \
[--theme Midnight,Linen,...] [--frames N --dt MS] [--settle MS] [--crop x,y,w,h | --full]";

fn main() {
    if let Err(error) = run() {
        eprintln!("render-surface: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--compose") {
        return compose(&args);
    }
    let flag = |name: &str| {
        args.iter()
            .position(|arg| arg == name)
            .and_then(|index| args.get(index + 1).cloned())
    };
    let Some(surface) = args.first().filter(|arg| !arg.starts_with("--")).cloned() else {
        anyhow::bail!("{USAGE}\nsurfaces: {}", SURFACES.join(", "));
    };
    let Some(out) = flag("--out") else {
        anyhow::bail!("{USAGE}");
    };
    let number = |name: &str, default: u64| -> anyhow::Result<u64> {
        flag(name).map_or(Ok(default), |value| Ok(value.parse()?))
    };
    let crop = match flag("--crop") {
        None => None,
        Some(value) => {
            let parts = value
                .split(',')
                .map(str::parse::<f32>)
                .collect::<Result<Vec<_>, _>>()?;
            let [x, y, w, h] = parts[..] else {
                anyhow::bail!("--crop takes x,y,w,h in window points");
            };
            Some((x, y, w, h))
        }
    };
    let request = Request {
        surface,
        fixture: render_harness::load_fixture(flag("--state").map(PathBuf::from).as_deref())?,
        themes: flag("--theme")
            .unwrap_or_else(|| "Midnight".into())
            .split(',')
            .map(str::to_owned)
            .collect(),
        frames: number("--frames", 1)? as usize,
        dt_ms: number("--dt", 16)?,
        settle_ms: number("--settle", 1500)?,
        out: PathBuf::from(out),
        crop,
        full: args.iter().any(|arg| arg == "--full"),
    };
    for path in render_harness::run(request)? {
        println!("{}", path.display());
    }
    Ok(())
}

/// `render_surface --compose BEFORE_DIR AFTER_DIR --out DIR [--labels A B]`:
/// one before | after sheet per PNG name in both directories.
fn compose(args: &[String]) -> anyhow::Result<()> {
    let [_, before, after, rest @ ..] = args else {
        anyhow::bail!("usage: render_surface --compose BEFORE_DIR AFTER_DIR --out DIR [--labels A B]");
    };
    let position = |name: &str| rest.iter().position(|arg| arg == name);
    let Some(out) = position("--out").and_then(|index| rest.get(index + 1)) else {
        anyhow::bail!("--compose needs --out DIR");
    };
    let labels = match position("--labels") {
        Some(index) => match (rest.get(index + 1), rest.get(index + 2)) {
            (Some(first), Some(second)) => [first.clone(), second.clone()],
            _ => anyhow::bail!("--labels takes two values"),
        },
        None => ["before".into(), "after".into()],
    };
    let written = render_harness::compose(before.as_ref(), after.as_ref(), labels, out.as_ref())?;
    for path in written {
        println!("{}", path.display());
    }
    Ok(())
}
