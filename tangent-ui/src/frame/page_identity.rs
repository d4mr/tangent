//! What the URL pill says about the page it names: a short label and a
//! security marker.
//!
//! Both are pure projections of two host facts that cross the FFI together:
//! the page's visible URL and the [`SecurityLevel`] Chromium reports for it.
//! The host sends no scheme class and no wording; everything that follows
//! from the URL itself (is this a file, an internal page, a hostless URL) is
//! derived here, every render, from the URL the bar already holds.

use crate::state::SecurityLevel;

/// The marker the pill shows in front of its label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SiteMarker {
    /// HTTPS with a valid certificate: a lock.
    Secure,
    /// Chromium shows this page as not secure (HTTP, data:, insecure content).
    NotSecure,
    /// Certificate error, malware, phishing.
    Dangerous,
    /// A file on this Mac. Without it a local `invoice.zip` and the web host
    /// `invoice.zip` would read the same.
    File,
}

impl SiteMarker {
    /// The words shown beside the glyph. A lock needs none; a warning must
    /// say what it warns about.
    pub(super) fn label(self) -> Option<&'static str> {
        match self {
            Self::NotSecure => Some("Not secure"),
            Self::Dangerous => Some("Dangerous"),
            Self::Secure | Self::File => None,
        }
    }
}

/// The one phrase for "type where to go": the command bar's and Landing's
/// placeholder, and the top bar's when it has no address.
pub(super) const ADDRESS_PLACEHOLDER: &str = "Search or enter address";

/// The pill's projection of one page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PageIdentity {
    /// Short text for the pill. Empty only for an empty URL, which the bar
    /// shows as its "Search or enter address" placeholder.
    pub(super) label: String,
    pub(super) marker: Option<SiteMarker>,
}

impl PageIdentity {
    /// No page: the placeholder and no marker.
    pub(super) const EMPTY: Self = Self {
        label: String::new(),
        marker: None,
    };
}

/// Labels are display text, and a data: URL can be megabytes; text shaping
/// must not scale with it.
const MAX_LABEL_CHARS: usize = 96;

/// The pill projects every frame, so parsing is bounded too. Every part of a
/// URL the label uses (scheme, host, a file path) sits in its first 4 KB.
const MAX_PARSED_BYTES: usize = 4096;

pub(super) fn project_page_identity(url: &str, level: SecurityLevel) -> PageIdentity {
    if url.is_empty() {
        return PageIdentity::EMPTY;
    }
    // Everything that names a page sits in its first few KB.
    let mut end = url.len().min(MAX_PARSED_BYTES);
    while !url.is_char_boundary(end) {
        end -= 1;
    }
    let url = &url[..end];
    let parsed = url::Url::parse(url).ok();
    let is_file = parsed
        .as_ref()
        .is_some_and(|parsed| parsed.scheme() == "file");
    let marker = match level {
        SecurityLevel::Dangerous => Some(SiteMarker::Dangerous),
        SecurityLevel::Warning => Some(SiteMarker::NotSecure),
        SecurityLevel::Secure => Some(SiteMarker::Secure),
        SecurityLevel::Neutral => is_file.then_some(SiteMarker::File),
    };
    PageIdentity {
        label: bounded(match &parsed {
            Some(parsed) => label_for(url, parsed),
            None => url.to_owned(),
        }),
        marker,
    }
}

/// The shortest text that still names the page. Anything without a host to
/// show keeps its whole URL (bounded), so a hostless page is never blank.
fn label_for(url: &str, parsed: &url::Url) -> String {
    match parsed.scheme() {
        // The file's own name, decoded; the directory's for a listing.
        "file" => parsed
            .to_file_path()
            .ok()
            .map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| url.to_owned()),
        // Internal pages keep their scheme: a bare "settings" could be
        // anything, and no website can show "tangent://".
        "tangent" => match parsed.host_str() {
            Some(host) if !host.is_empty() => format!("tangent://{host}"),
            _ => url.to_owned(),
        },
        // A blob belongs to the origin that minted it.
        "blob" => url::Url::parse(parsed.path())
            .ok()
            .and_then(|inner| inner.host_str().map(bare_host))
            .unwrap_or_else(|| url.to_owned()),
        _ => match parsed.host_str() {
            Some(host) if !host.is_empty() => bare_host(host),
            _ => url.to_owned(),
        },
    }
}

fn bare_host(host: &str) -> String {
    host.strip_prefix("www.").unwrap_or(host).to_owned()
}

fn bounded(label: String) -> String {
    match label.char_indices().nth(MAX_LABEL_CHARS) {
        Some((cut, _)) => format!("{}…", &label[..cut]),
        None => label,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(url: &str, level: SecurityLevel) -> PageIdentity {
        project_page_identity(url, level)
    }

    #[test]
    fn web_pages_keep_the_bare_host_and_take_their_marker_from_the_level() {
        assert_eq!(
            page("https://www.example.com/a?b", SecurityLevel::Secure),
            PageIdentity {
                label: "example.com".into(),
                marker: Some(SiteMarker::Secure),
            }
        );
        assert_eq!(
            page("http://example.com/", SecurityLevel::Warning),
            PageIdentity {
                label: "example.com".into(),
                marker: Some(SiteMarker::NotSecure),
            }
        );
        assert_eq!(
            page("https://expired.example/", SecurityLevel::Dangerous),
            PageIdentity {
                label: "expired.example".into(),
                marker: Some(SiteMarker::Dangerous),
            }
        );
        // localhost is potentially trustworthy, so Chromium reports it neutral.
        assert_eq!(
            page("http://localhost:3000/", SecurityLevel::Neutral).marker,
            None
        );
    }

    #[test]
    fn http_and_https_never_look_the_same() {
        let http = page("http://example.com/", SecurityLevel::Warning);
        let https = page("https://example.com/", SecurityLevel::Secure);
        assert_eq!(http.label, https.label);
        assert_ne!(http.marker, https.marker);
        assert_eq!(http.marker.and_then(SiteMarker::label), Some("Not secure"));
    }

    #[test]
    fn the_marker_follows_the_level_not_the_scheme() {
        // HTTPS that ran insecure content is reported WARNING: no lock.
        assert_eq!(
            page("https://example.com/", SecurityLevel::Warning).marker,
            Some(SiteMarker::NotSecure)
        );
        // An https URL whose level the host has not classified earns nothing.
        assert_eq!(
            page("https://example.com/", SecurityLevel::Neutral).marker,
            None
        );
    }

    #[test]
    fn an_unknown_host_level_never_earns_a_lock() {
        for raw in [0u8, 1, 2, 4, 7, 200, 255] {
            assert_eq!(
                page("https://example.com/", SecurityLevel::from_host(raw)).marker,
                None,
                "raw level {raw}"
            );
        }
        assert_eq!(SecurityLevel::from_host(3), SecurityLevel::Secure);
        assert_eq!(SecurityLevel::from_host(5), SecurityLevel::Dangerous);
        assert_eq!(SecurityLevel::from_host(6), SecurityLevel::Warning);
    }

    #[test]
    fn a_local_file_shows_its_name_and_a_file_marker() {
        assert_eq!(
            page(
                "file:///Users/me/Downloads/report.pdf",
                SecurityLevel::Neutral
            ),
            PageIdentity {
                label: "report.pdf".into(),
                marker: Some(SiteMarker::File),
            }
        );
        assert_eq!(
            page("file:///Users/me/My%20Notes.txt", SecurityLevel::Neutral).label,
            "My Notes.txt"
        );
        // A directory listing names the directory.
        assert_eq!(
            page("file:///Users/me/Downloads/", SecurityLevel::Neutral).label,
            "Downloads"
        );
        assert_eq!(page("file:///", SecurityLevel::Neutral).label, "/");
    }

    #[test]
    fn about_blank_is_named_not_blank() {
        assert_eq!(
            page("about:blank", SecurityLevel::Neutral),
            PageIdentity {
                label: "about:blank".into(),
                marker: None,
            }
        );
    }

    #[test]
    fn internal_pages_keep_their_scheme_so_no_site_can_pass_for_one() {
        assert_eq!(
            page("tangent://settings/privacy", SecurityLevel::Neutral),
            PageIdentity {
                label: "tangent://settings".into(),
                marker: None,
            }
        );
    }

    #[test]
    fn a_data_url_is_marked_and_its_label_is_bounded() {
        let huge = format!("data:text/html,{}", "x".repeat(1 << 20));
        let projected = page(&huge, SecurityLevel::Warning);
        assert_eq!(projected.marker, Some(SiteMarker::NotSecure));
        assert!(projected.label.starts_with("data:text/html,"));
        assert!(projected.label.chars().count() <= MAX_LABEL_CHARS + 1);
        assert!(projected.label.ends_with('…'));
    }

    #[test]
    fn a_huge_url_is_only_read_as_far_as_its_name() {
        let long = format!("https://www.example.com/{}", "a".repeat(1 << 20));
        assert_eq!(page(&long, SecurityLevel::Secure).label, "example.com");
        // The parse bound must not split a multi-byte character either.
        let wide = format!("https://example.com/{}", "é".repeat(4096));
        assert_eq!(page(&wide, SecurityLevel::Secure).label, "example.com");
    }

    #[test]
    fn truncation_never_splits_a_character() {
        let wide = format!("data:text/plain,{}", "é".repeat(500));
        let label = page(&wide, SecurityLevel::Warning).label;
        assert_eq!(label.chars().count(), MAX_LABEL_CHARS + 1);
    }

    #[test]
    fn a_blob_url_names_the_origin_that_made_it() {
        assert_eq!(
            page(
                "blob:https://www.example.com/1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed",
                SecurityLevel::Secure
            )
            .label,
            "example.com"
        );
    }

    #[test]
    fn an_empty_url_is_empty() {
        assert_eq!(
            page("", SecurityLevel::Secure),
            PageIdentity {
                label: String::new(),
                marker: None,
            }
        );
    }
}
