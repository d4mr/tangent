//! What Downloads costs, by how many downloads the list holds.

use super::*;
use crate::state::{DownloadRow, DownloadState};

fn download(id: u32, state: DownloadState, received: i64) -> DownloadRow {
    DownloadRow {
        id,
        filename: format!("Report {id}.pdf"),
        kind: "PDF".into(),
        host: "example.com".into(),
        time_unix_sec: 1_798_000_000 - id as i64 * 9000,
        icon_png: icon(id),
        received_bytes: received,
        total_bytes: Some(1 << 20),
        state,
        actions: Default::default(),
    }
}

/// The most elements one frame builds: while Downloads opens (after the frame
/// that first shows it), for a key, for progress and for a tab's new title.
fn built(downloads: u32) -> [(&'static str, u64); 4] {
    let mut window = Window::new();
    window.driver.state.borrow_mut().downloads_list =
        (1..=downloads).map(|id| download(id, DownloadState::Complete, 1 << 20)).collect();
    window.driver.frame.run_command(Command::Downloads);
    let mut slide = window.rest();
    assert!(slide.frames.len() > 2, "{} frames", slide.frames.len());
    slide.frames.remove(0);
    let most = |cost: Cost| cost.most(|work| work.built);
    let slide = most(slide);
    let key = most(window.key("down"));
    // Its bar moves for as long as it is shown: only the first frames count.
    let progress = |window: &mut Window, received| {
        window.driver.state.borrow_mut().active_downloads = vec![download(90_000, DownloadState::InProgress, received)];
        most(window.run(0.1))
    };
    progress(&mut window, 1000);
    let progress = progress(&mut window, 2000);
    for row in window.driver.state.borrow_mut().tabs.iter_mut().filter(|row| row.title == "Field notes 22") {
        row.title = "Notes, part 2".into();
    }
    let title = most(window.run(0.1));
    [("slide", slide), ("key", key), ("progress", progress), ("title", title)]
}

/// A thousand downloads cost a frame no more than what the panel shows of
/// them, and the slide builds none of them.
#[test]
fn downloads_cost_what_is_shown_of_them() {
    let (few, many) = (built(12), built(1000));
    println!("{few:?} {many:?}");
    // What more rows, more days and the room between them add.
    const MORE: u64 = 150;
    for ((name, few), (_, many)) in few.into_iter().zip(many) {
        assert!(many <= few + MORE, "{name}: {many} elements built in one frame, {few} with 12 downloads");
    }
    // One row of the list is about 17 elements.
    assert!(many[0].1 < 150, "the slide builds {} elements in a frame", many[0].1);
}
