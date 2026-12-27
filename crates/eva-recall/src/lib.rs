//! Decides which saved notes and old messages are worth showing.
//!
//! The caller searches (Eva uses SQLite's BM25) and passes the matches in.
//! These functions order them, drop the weak ones and keep near copies apart.
//! They never read files, a database, the network or the clock.

#![forbid(unsafe_code)]

mod rank;
mod words;

pub use rank::{rank, Candidate, Rules};
pub use words::{same_subject, search_words, similarity};

/// Order in which core notes claim room in the prompt. Lower goes first.
/// Rules come before taste, and both come before facts that change over time.
pub fn core_priority(category: &str) -> u8 {
    match category.trim().to_ascii_lowercase().as_str() {
        "constraint" => 0,
        "style" => 1,
        "preference" => 2,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rules_and_taste_come_before_changing_facts() {
        let mut categories = ["project", "Preference", "style", " constraint ", "fact"];
        categories.sort_by_key(|c| super::core_priority(c));
        assert_eq!(categories, [" constraint ", "style", "Preference", "project", "fact"]);
    }
}
