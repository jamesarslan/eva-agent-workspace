//! Which words of a sentence carry its subject, and how alike two texts are.
use std::collections::BTreeSet;

/// Words that appear in almost any English request. In a small collection
/// BM25 gives every match nearly the same score, so a note that only shares
/// "the" with the question would look as good as one about its subject.
/// Other languages keep all their words and rely on the relevance floor.
const FILLER: &[&str] = &[
    "a", "about", "again", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be", "been",
    "but", "by", "can", "could", "did", "do", "does", "for", "from", "get", "give", "had", "has",
    "have", "hello", "help", "here", "hey", "hi", "how", "i", "if", "in", "instead", "into", "is",
    "it", "its", "just", "let", "make", "me", "my", "need", "no", "not", "now", "of", "ok", "on",
    "or", "our", "out", "please", "really", "remind", "shall", "should", "so", "some", "tell",
    "thank", "thanks", "that", "the", "their", "them", "then", "there", "these", "they", "this",
    "those", "to", "up", "us", "use", "used", "using", "want", "was", "we", "were", "what", "when",
    "where", "which", "who", "why", "will", "with", "would", "yes", "you", "your",
];

fn split(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|w| w.trim_matches(['-', '_']))
        .filter(|w| !w.is_empty())
}

/// The words of a request worth searching for, in the order they were written.
/// Repeats and filler are left out. When there are more than `max`, the middle
/// goes first: a request usually names its subject at the start or the end.
pub fn search_words(request: &str, max: usize) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut words: Vec<String> = split(request)
        .filter(|w| w.len() >= 2)
        .filter(|w| {
            let lower = w.to_lowercase();
            FILLER.binary_search(&lower.as_str()).is_err() && seen.insert(lower)
        })
        .map(str::to_owned)
        .collect();
    if words.len() > max {
        words.drain(max / 2..words.len() - (max - max / 2));
    }
    words
}

/// A light English stem, so "exports", "exported" and "exporting" compare equal.
/// Words in other scripts and short words stay as they are.
fn stem(word: &str) -> String {
    let word = word.to_lowercase();
    if !word.is_ascii() || word.len() < 4 {
        return word;
    }
    let long = |root: &&str| root.len() >= 3;
    if let Some(root) = word.strip_suffix("ies").filter(long) {
        return format!("{root}y");
    }
    let root = word.strip_suffix("ing").filter(long)
        .or_else(|| word.strip_suffix("ed").filter(long))
        .or_else(|| word.strip_suffix('s').filter(|root| root.len() >= 3 && !root.ends_with('s')))
        .unwrap_or(&word);
    root.strip_suffix('e').filter(long).unwrap_or(root).to_owned()
}

/// The stemmed words that say what a text is about.
#[derive(Clone, Debug, Default)]
pub(crate) struct Subject(BTreeSet<String>);

impl Subject {
    pub(crate) fn of(text: &str) -> Self {
        // "Use" is filler in a question but part of the statement in a rule
        // such as "Use the jade finish".
        Self(split(text)
            .map(str::to_lowercase)
            .filter(|w| w == "use" || FILLER.binary_search(&w.as_str()).is_err())
            .map(|w| stem(&w))
            .collect())
    }

    fn shared(&self, other: &Self) -> usize {
        self.0.intersection(&other.0).count()
    }

    pub(crate) fn similarity(&self, other: &Self) -> f64 {
        let total = self.0.len() + other.0.len();
        if total == 0 { 0.0 } else { 2.0 * self.shared(other) as f64 / total as f64 }
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        self.shared(other) >= 2 && self.similarity(other) >= 0.6
    }
}

/// How many words two texts share, from 0 (none) to 1 (all of them).
pub fn similarity(a: &str, b: &str) -> f64 {
    Subject::of(a).similarity(&Subject::of(b))
}

/// Two short notes that probably answer the same question, such as
/// "Lantern finish is jade" and "Lantern finish is teal".
/// This is a hint, never proof: a person decides whether one replaces the other.
pub fn same_subject(a: &str, b: &str) -> bool {
    Subject::of(a).same(&Subject::of(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filler_list_is_sorted_for_lookup() {
        assert!(FILLER.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_request_is_reduced_to_its_subject() {
        assert_eq!(search_words("Which finish should I use on the lantern?", 8), ["finish", "lantern"]);
        assert_eq!(search_words("Please, can you help me with this?", 8), [""; 0]);
        assert_eq!(search_words("Mått mått MÅTT --- _", 8), ["Mått"]);
        assert_eq!(search_words("one two three four five six", 4), ["one", "two", "five", "six"]);
        assert_eq!(search_words("one two three four", 3), ["one", "three", "four"]);
    }

    #[test]
    fn word_forms_compare_equal() {
        assert_eq!(similarity("Exporting reports", "export report"), 1.0);
        assert_eq!(similarity("Exported batteries", "exports battery"), 1.0);
        assert_eq!(similarity("release notes, finishes", "releasing note finish"), 1.0);
        assert_eq!(similarity("機器 記録", "機器 記録"), 1.0);
        assert_eq!(similarity("lantern", "invoice"), 0.0);
        assert_eq!(similarity("the", "and"), 0.0);
    }

    #[test]
    fn a_changed_answer_has_the_same_subject_and_a_new_topic_does_not() {
        assert!(same_subject("Lantern finish is jade", "Lantern finish is teal"));
        assert!(same_subject("Keep export files for 41 hours", "Keep export files for 48 hours"));
        assert!(same_subject("Use the jade finish", "Use the teal finish instead"));
        assert!(!same_subject("Lantern finish is jade", "Lantern sizes use millimetres"));
        assert!(!same_subject("Jade", "Jade"), "one shared word is not enough to compare");
    }
}
