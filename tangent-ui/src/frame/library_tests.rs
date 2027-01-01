//! The Library's pure parts: what the list shows, what Enter opens, how
//! downloads group by day.

use super::*;

fn row(id: u32, filename: &str, kind: &str) -> DownloadRow {
    DownloadRow {
        filename: filename.into(),
        kind: kind.into(),
        host: String::new(),
        time_unix_sec: 0,
        id,
        icon_png: None,
        received_bytes: 0,
        total_bytes: None,
        state: DownloadState::Complete,
        actions: crate::state::DownloadActions::default(),
        reason: String::new(),
    }
}

fn in_flight(id: u32, state: DownloadState) -> DownloadRow {
    DownloadRow {
        state,
        actions: crate::state::DownloadActions {
            pause: state == DownloadState::InProgress,
            resume: state == DownloadState::Paused,
            cancel: true,
            ..Default::default()
        },
        ..row(id, "file.zip", "Zip Archive")
    }
}

/// The active set is the one source of in-flight rows. The list's copy of a
/// live download (possibly a push behind) never doubles it.
#[test]
fn a_live_download_is_never_listed_twice() {
    let active = [in_flight(10, DownloadState::Paused)];
    let listed = [
        in_flight(10, DownloadState::InProgress),
        row(1, "a.pdf", "PDF"),
        row(2, "b.zip", "Zip Archive"),
    ];
    let settled = settled_downloads(&listed, &active);
    assert_eq!(settled.iter().map(|r| r.id).collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(settled_downloads(&listed, &[]).len(), 3);
}

#[test]
fn controls_are_exactly_the_hosts_actions_in_a_fixed_order() {
    use crate::state::DownloadActions as A;
    use DownloadCommand as C;
    let mut download = row(1, "a.zip", "Zip Archive");
    assert_eq!(download.commands().count(), 0);
    download.actions = A {
        pause: true,
        resume: false,
        cancel: true,
        retry: false,
        ..Default::default()
    };
    assert_eq!(
        download.commands().collect::<Vec<_>>(),
        vec![C::Pause, C::Cancel]
    );
    download.actions = A {
        pause: false,
        resume: true,
        cancel: true,
        retry: false,
        ..Default::default()
    };
    assert_eq!(
        download.commands().collect::<Vec<_>>(),
        vec![C::Resume, C::Cancel]
    );
    download.actions = A {
        pause: false,
        resume: false,
        cancel: false,
        retry: true,
        ..Default::default()
    };
    assert_eq!(download.commands().collect::<Vec<_>>(), vec![C::Retry]);
}

/// Keep and Delete are answers under the row, never controls on it, and
/// Chromium's preferred one comes first.
#[test]
fn a_held_downloads_answers_are_not_controls() {
    use DownloadCommand as C;
    let mut download = row(1, "a.dmg", "Disk image");
    assert!(download.answers().is_empty());
    download.actions = crate::state::DownloadActions {
        keep: true,
        discard: true,
        ..Default::default()
    };
    assert_eq!(download.answers(), vec![C::Discard, C::Keep]);
    assert_eq!(download.commands().count(), 0);
}

/// Removing a running download would cancel it unasked; it offers Cancel.
#[test]
fn only_a_download_that_cannot_be_cancelled_is_removable() {
    assert!(!in_flight(1, DownloadState::InProgress).removable());
    assert!(!in_flight(1, DownloadState::Paused).removable());
    assert!(row(1, "a.zip", "Zip Archive").removable());
}

#[test]
fn status_reads_the_transfer_and_the_state() {
    let mut download = in_flight(1, DownloadState::InProgress);
    download.received_bytes = 12_345_678;
    download.total_bytes = Some(40_000_000);
    assert_eq!(
        download_status(&download).as_deref(),
        Some("12.3 MB of 40.0 MB")
    );
    assert_eq!(download.fraction(), Some(12_345_678.0 / 40_000_000.0));
    download.total_bytes = None;
    assert_eq!(download_status(&download).as_deref(), Some("12.3 MB"));
    assert_eq!(download.fraction(), None);
    download.state = DownloadState::Paused;
    assert_eq!(
        download_status(&download).as_deref(),
        Some("Paused · 12.3 MB")
    );
    download.state = DownloadState::Cancelled;
    assert_eq!(download_status(&download).as_deref(), Some("Cancelled"));
    download.state = DownloadState::Interrupted;
    assert_eq!(download_status(&download).as_deref(), Some("Failed"));
    download.state = DownloadState::Complete;
    assert_eq!(download_status(&download), None);
    assert_eq!(format_bytes(999), "999 B");
    assert_eq!(format_bytes(1_000), "1.0 KB");
    assert_eq!(format_bytes(2_500_000_000), "2.5 GB");
}

/// Rows past the 200 cap stay reachable, through "Show more".
#[test]
fn the_library_offers_the_rows_it_does_not_hold() {
    assert_eq!(show_more_label(200, 200), None);
    assert_eq!(show_more_label(3, 2), None);
    assert_eq!(
        show_more_label(200, 950).as_deref(),
        Some("Show more · 750 not shown")
    );
}

/// With a kind chip on, Enter on the first armed row opens the first row shown,
/// never `downloads_list[0]` hidden by the filter.
#[test]
fn enter_opens_the_armed_row_of_the_filtered_list() {
    let rows = [
        row(1, "a.pdf", "PDF"),
        row(2, "b.png", "Image"),
        row(3, "c.zip", "Zip Archive"),
        row(4, "d.jpg", ""),
    ];
    let images: Vec<DownloadRow> = visible_downloads(&rows, Some(DownloadKind::Image))
        .cloned()
        .collect();
    assert_eq!(armed_download_id(&images, 0), Some(2));
    assert_eq!(armed_download_id(&images, 1), Some(2));
    assert_eq!(armed_download_id(&images, 2), Some(4));
    assert_eq!(armed_download_id(&images, 3), None);
    assert_eq!(visible_downloads(&rows, None).count(), 4);
    assert_eq!(media_rows(&rows).count(), 2);
}

#[test]
fn the_extension_decides_the_kind_before_the_host_label() {
    assert_eq!(
        DownloadKind::of(&row(1, "form.pdf", "Document")),
        DownloadKind::Pdf
    );
    assert_eq!(
        DownloadKind::of(&row(1, "installer-1.54.2.dmg", "")),
        DownloadKind::App
    );
    assert_eq!(
        DownloadKind::of(&row(1, "clip.MP4", "")),
        DownloadKind::Video
    );
    assert_eq!(
        DownloadKind::of(&row(1, "noext", "Zip Archive")),
        DownloadKind::Archive
    );
    assert_eq!(
        DownloadKind::of(&row(1, "noext", "Download")),
        DownloadKind::Other
    );
}

#[test]
fn grid_selection_moves_in_two_dimensions_and_stays_inside() {
    assert_eq!(step_selection(0, 2, 5), 1);
    assert_eq!(step_selection(1, 2, 5), 3);
    assert_eq!(step_selection(5, 2, 5), 5);
    assert_eq!(step_selection(2, -2, 5), 1);
    assert_eq!(step_selection(3, 1, 0), 0);
}

#[test]
fn days_group_by_local_calendar_not_by_elapsed_hours() {
    let now = LocalTime {
        day: 100,
        year: 2026,
        month: 9,
        month_day: 30,
        weekday: 5,
        hour: 9,
        minute: 0,
    };
    let at = |day: i64, month: u32, year: i32| LocalTime {
        day,
        year,
        month,
        ..now
    };
    assert_eq!(DayGroup::of(&at(100, 9, 2026), &now), DayGroup::Today);
    assert_eq!(DayGroup::of(&at(99, 9, 2026), &now), DayGroup::Yesterday);
    assert!(matches!(
        DayGroup::of(&at(96, 9, 2026), &now),
        DayGroup::Weekday(_)
    ));
    assert_eq!(DayGroup::of(&at(92, 9, 2026), &now), DayGroup::LastWeek);
    assert_eq!(DayGroup::of(&at(60, 7, 2026), &now).label(&now), "August");
    assert_eq!(
        DayGroup::of(&at(-200, 2, 2025), &now).label(&now),
        "March 2025"
    );
}
