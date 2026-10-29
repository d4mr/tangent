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
    }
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
    assert_eq!(DownloadKind::of(&row(1, "form.pdf", "Document")), DownloadKind::Pdf);
    assert_eq!(DownloadKind::of(&row(1, "installer-1.54.2.dmg", "")), DownloadKind::App);
    assert_eq!(DownloadKind::of(&row(1, "clip.MP4", "")), DownloadKind::Video);
    assert_eq!(DownloadKind::of(&row(1, "noext", "Zip Archive")), DownloadKind::Archive);
    assert_eq!(DownloadKind::of(&row(1, "noext", "Download")), DownloadKind::Other);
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
    assert!(matches!(DayGroup::of(&at(96, 9, 2026), &now), DayGroup::Weekday(_)));
    assert_eq!(DayGroup::of(&at(92, 9, 2026), &now), DayGroup::LastWeek);
    assert_eq!(DayGroup::of(&at(60, 7, 2026), &now).label(&now), "August");
    assert_eq!(DayGroup::of(&at(-200, 2, 2025), &now).label(&now), "March 2025");
}

#[test]
fn list_child_index_counts_the_headers_above_a_row() {
    let now = local_now();
    let mut today = row(1, "a.pdf", "");
    today.time_unix_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let rows = [today.clone(), today.clone(), row(3, "old.pdf", "")];
    assert_eq!(list_child_index(&rows, None, now, 0), 1);
    assert_eq!(list_child_index(&rows, None, now, 1), 2);
    // A new group header precedes the old row.
    assert_eq!(list_child_index(&rows, None, now, 2), 4);
}
