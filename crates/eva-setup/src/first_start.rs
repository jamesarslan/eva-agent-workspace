//! The first start after an installation: Eva sets herself up, and the first window that opens
//! brings a one-time link along, so nobody has to look for a sign-in token.

use std::fs;
use std::path::Path;

use crate::plan::CONFIG_FILE_NAME;

/// Lies in the data folder until Eva's window was opened for the first time.
const FIRST_OPEN: &str = "first-open";

/// Whether nobody has set up an Eva in this folder yet. Lost settings are not a new Eva.
pub fn is_new(data_dir: &Path) -> bool {
    [CONFIG_FILE_NAME, eva_doctor::LAST_GOOD_SETTINGS_FILE, "eva.db"].iter().all(|file| !data_dir.join(file).exists())
}

/// Note after setting up that the first window is still to come.
pub fn expect_first_open(data_dir: &Path) {
    let _ = fs::write(data_dir.join(FIRST_OPEN), "Eva's window was not opened yet.\n");
}

pub fn first_open_is_due(data_dir: &Path) -> bool {
    data_dir.join(FIRST_OPEN).is_file()
}

pub fn first_open_done(data_dir: &Path) {
    let _ = fs::remove_file(data_dir.join(FIRST_OPEN));
}

/// Only a page of Eva's own web interface: `#/` and the characters that `eva_notify::link` lets
/// through. No other address, no sign-in link and no command.
pub fn own_page(page: &str) -> Option<&str> {
    let fine = |c: char| c.is_ascii_alphanumeric() || "#/?=&%-_.~".contains(c);
    (page.starts_with("#/") && page.len() <= 400 && page.chars().all(fine)).then_some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_empty_folder_is_a_new_eva() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_new(&dir.path().join("not-there")) && is_new(dir.path()));
        fs::write(dir.path().join("eva.db"), "").unwrap();
        assert!(!is_new(dir.path()), "lost settings are repaired, not started anew");

        assert!(!first_open_is_due(dir.path()));
        expect_first_open(dir.path());
        assert!(first_open_is_due(dir.path()));
        first_open_done(dir.path());
        assert!(!first_open_is_due(dir.path()));
    }

    #[test]
    fn only_evas_own_pages_can_be_opened_from_outside() {
        for page in ["#/", "#/routines?routine=r-1", "#/work/s/a%20b"] {
            assert_eq!(own_page(page), Some(page));
        }
        let long = format!("#/{}", "a".repeat(400));
        for other in ["", "/", "#pair=abc", "https://example.com/#/", "//example.com", "#/a b", "#/\" --home x", "#/a\\b", "#/a\n", &long] {
            assert_eq!(own_page(other), None, "{other:?}");
        }
    }
}
