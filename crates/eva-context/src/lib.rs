//! Context budgeting for a single model request. The caller owns the
//! original transcript. This crate only builds smaller, temporary views.
#![forbid(unsafe_code)]

// Rust adaptation of excerpt_running_turn from Nous Research's Hermes Agent
// (agent/context_compressor_prune.py at 89d051cef4283d8006fb52186e751282c05f9d42).
// Copyright (c) 2025 Nous Research. See NOTICE.hermes for the MIT notice.
// Eva budgets Unicode scalar values and shares unused space from short
// results with the rest of the batch. No shell command is replayed.
const MIN_EXCERPT: usize = 240;

/// Plan excerpts for one batch in chronological order. Pass only text tool
/// results that are safe to shorten. Do not pass user messages, call metadata,
/// images, active skill instructions or a request that must be kept verbatim.
///
/// `shorten` gets the position of a result and the characters it may have, never
/// less than 240. What it returns is used when it is really shorter.
///
/// Return replacements keyed by position. The limit is a soft target. Stop as
/// soon as the batch fits, preferring newer output.
pub fn excerpt_running_turn(
    results: &[&str],
    max_chars: usize,
    shorten: impl Fn(usize, usize) -> String,
) -> Vec<(usize, String)> {
    let lengths: Vec<_> = results.iter().map(|text| text.chars().count()).collect();
    let mut total = lengths.iter().copied().fold(0usize, usize::saturating_add);
    if total <= max_chars {
        return Vec::new();
    }
    let mut left = lengths.iter().filter(|&&n| n > MIN_EXCERPT).count();
    let reserved = lengths.iter().map(|&n| n.min(MIN_EXCERPT)).sum::<usize>();
    let mut spare = max_chars.saturating_sub(reserved);
    // Reserve the newest result intact if shortening the rest can cover
    // the deficit. Otherwise give every large result a share.
    let last = lengths.last().copied().unwrap_or_default();
    let keep_last = last > MIN_EXCERPT && spare >= last - MIN_EXCERPT;
    if keep_last {
        spare -= last - MIN_EXCERPT;
        left -= 1;
    }
    let mut changes = Vec::new();
    for (index, &len) in lengths.iter().enumerate() {
        if total <= max_chars || (keep_last && index == lengths.len() - 1) {
            break;
        }
        if len <= MIN_EXCERPT {
            continue;
        }
        let limit = (MIN_EXCERPT + spare / left).max(len.saturating_sub(total - max_chars));
        left -= 1;
        if len <= limit {
            spare = spare.saturating_sub(len - MIN_EXCERPT);
            continue;
        }
        let excerpt = shorten(index, limit);
        let kept = excerpt.chars().count();
        if kept >= len {
            spare = spare.saturating_sub(len - MIN_EXCERPT);
            continue;
        }
        spare = spare.saturating_sub(kept.saturating_sub(MIN_EXCERPT));
        total -= len - kept;
        changes.push((index, excerpt));
    }
    changes
}

/// The start and the end of a text. Lines are counted from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ends {
    pub head: String,
    pub tail: String,
    /// First line that is missing or shown only in part.
    pub first_missing: usize,
    /// Last line that is missing or shown only in part.
    pub last_missing: usize,
}

/// Keep both ends: at most `head` and `tail` characters and `max_lines` lines each. Lines stay
/// whole, unless the next one is so long that half of the room would be unused: then as much of
/// it is kept as fits. Returns `None` when nothing would be missing.
pub fn keep_ends(text: &str, head: usize, tail: usize, max_lines: usize) -> Option<Ends> {
    let lines: Vec<&str> = text.lines().collect();
    let (top, head_room) = lines_that_fit(lines.iter(), head, max_lines);
    let (bottom, tail_room) = lines_that_fit(lines[top..].iter().rev(), tail, max_lines);
    let (first, last) = (top, lines.len() - bottom);
    if first >= last {
        return None;
    }
    let cut_first = top < max_lines && 2 * head_room > head;
    let cut_last = bottom < max_lines && 2 * tail_room > tail;
    if last - first == 1 && cut_first && cut_last && lines[first].chars().count() <= head_room + tail_room {
        return None;
    }
    let mut start = lines[..first].to_vec();
    let mut end = lines[last..].to_vec();
    let (part_of_first, part_of_last) = (first_chars(lines[first], head_room), last_chars(lines[last - 1], tail_room));
    if cut_first {
        start.push(&part_of_first);
    }
    if cut_last {
        end.insert(0, &part_of_last);
    }
    Some(Ends { head: start.join("\n"), tail: end.join("\n"), first_missing: first + 1, last_missing: last })
}

/// How many of the lines fit into `chars`, and the characters that are left for the next one.
fn lines_that_fit<'a>(lines: impl Iterator<Item = &'a &'a str>, chars: usize, max_lines: usize) -> (usize, usize) {
    let (mut fit, mut used) = (0, 0);
    for line in lines.take(max_lines) {
        let with_this = used + line.chars().count() + 1;
        if with_this > chars + 1 {
            break;
        }
        (fit, used) = (fit + 1, with_this);
    }
    (fit, chars.saturating_sub(used))
}

fn first_chars(line: &str, chars: usize) -> String {
    let kept: String = line.chars().take(chars.saturating_sub(3)).collect();
    format!("{kept}...")
}

fn last_chars(line: &str, chars: usize) -> String {
    let skipped = line.chars().count().saturating_sub(chars.saturating_sub(3));
    let kept: String = line.chars().skip(skipped).collect();
    format!("...{kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both_ends(results: &[&str], max_chars: usize) -> Vec<(usize, String)> {
        excerpt_running_turn(results, max_chars, |index, limit| {
            let ends = keep_ends(results[index], (limit - 16) / 2, (limit - 16) / 2, usize::MAX).unwrap();
            format!("{}\nmiddle omitted\n{}", ends.head, ends.tail)
        })
    }

    #[test]
    fn small_results_and_originals_stay_intact() {
        let old = "a".repeat(2000);
        let fresh = "z".repeat(1100);
        let results = ["ok", &old, &fresh];
        assert!(both_ends(&results, 3102).is_empty());
        let changes = both_ends(&results, 1500);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].0, 1);
        assert_eq!(changes[0].1.chars().count(), 398);
        assert_eq!(old.len(), 2000);
        assert_eq!(fresh.len(), 1100);
    }

    #[test]
    fn aggregate_pressure_handles_parallel_unicode_and_tiny_budgets() {
        let line = format!("BEGIN\n{}\nEND", "東京 🦊\n".repeat(850));
        let batch = vec![line.as_str(); 20];
        let changes = both_ends(&batch, 8000);
        assert_eq!(changes.len(), 20);
        for (_, text) in &changes {
            assert!(text.starts_with("BEGIN\n") && text.ends_with("\nEND"));
            assert!(text.contains("middle omitted"));
            assert!(text.chars().count() < line.chars().count());
        }
        assert!(
            changes
                .iter()
                .map(|(_, text)| text.chars().count())
                .sum::<usize>()
                <= 8000
        );
        let tiny = both_ends(&batch, 0);
        assert_eq!(tiny.len(), 20);
        assert!(tiny.iter().all(|(_, v)| v.chars().count() <= MIN_EXCERPT));
        assert!(both_ends(&["error"; 10], 0).is_empty());
        assert!(both_ends(&[], 0).is_empty());
    }

    #[test]
    fn varied_sizes_fit_when_parts_can_be_preserved() {
        let long = "🎈".repeat(5981);
        let medium = "m".repeat(625);
        let small = "s".repeat(240);
        let data = [&long[..], "ok", &medium, &small, &long, &medium, "end"];
        let min: usize = data
            .iter()
            .map(|s| s.chars().count().min(MIN_EXCERPT))
            .sum();
        for budget in (0..15_000).step_by(103) {
            let replacements = both_ends(&data, budget);
            let mut view = data;
            for (i, text) in &replacements {
                assert!(text.chars().count() < data[*i].chars().count());
                view[*i] = text;
            }
            assert!(view.iter().map(|s| s.chars().count()).sum::<usize>() <= budget.max(min));
        }
    }

    #[test]
    fn both_ends_keep_whole_lines_and_name_the_missing_ones() {
        let text: String = (1..=50).map(|n| format!("line {n:02} 🦊\n")).collect();
        let ends = keep_ends(&text, 31, 21, usize::MAX).unwrap();
        assert_eq!(ends.head, "line 01 🦊\nline 02 🦊\nline 03 🦊");
        assert_eq!(ends.tail, "line 49 🦊\nline 50 🦊");
        assert_eq!((ends.first_missing, ends.last_missing), (4, 48));
        let one = keep_ends(&text, 100, 100, 1).unwrap();
        assert_eq!((one.head.as_str(), one.tail.as_str()), ("line 01 🦊", "line 50 🦊"));
        assert_eq!((one.first_missing, one.last_missing), (2, 49));
        assert_eq!(keep_ends(&text, 300, 300, usize::MAX), None);
        assert_eq!(keep_ends("", 10, 10, 5), None);
        assert_eq!(keep_ends("a\nb", 10, 10, 1), None);
    }

    #[test]
    fn a_line_that_is_too_long_is_cut_and_counts_as_missing() {
        let one = "東".repeat(500);
        let ends = keep_ends(&one, 20, 30, 1).unwrap();
        assert_eq!((ends.head.chars().count(), ends.tail.chars().count()), (20, 30));
        assert_eq!((ends.first_missing, ends.last_missing), (1, 1));
        let ends = keep_ends(&format!("{one}\nmiddle\n{one}"), 20, 30, 1).unwrap();
        assert!(ends.head.ends_with("...") && ends.head.chars().count() == 20);
        assert_eq!((ends.first_missing, ends.last_missing), (1, 3));
    }

    #[test]
    fn a_long_line_uses_the_room_it_has_and_the_end_of_the_text_stays() {
        let line = format!("{}REASON", "x".repeat(5000));
        let ends = keep_ends(&format!("exit status: 101\n{line}"), 500, 1500, usize::MAX).unwrap();
        assert!(ends.head.starts_with("exit status: 101\nxxx") && ends.head.ends_with("..."));
        assert!(ends.tail.starts_with("...") && ends.tail.ends_with("REASON"));
        assert_eq!((ends.head.chars().count(), ends.tail.chars().count()), (500, 1500));
        assert_eq!((ends.first_missing, ends.last_missing), (2, 2));
        let json = keep_ends(&format!("{{\n{line}\n}}"), 500, 500, usize::MAX).unwrap();
        assert!(json.head.starts_with("{\nxxx") && json.tail.ends_with("REASON\n}"));
        assert_eq!((json.first_missing, json.last_missing), (2, 2));
        assert_eq!(keep_ends(&format!("short\n{}", "y".repeat(140)), 100, 100, usize::MAX), None, "all of it fits");
    }

    #[test]
    fn a_caller_that_cannot_shorten_a_result_leaves_it_as_it_was() {
        let long = "x".repeat(3000);
        let kept = excerpt_running_turn(&[&long, &long], 1000, |index, limit| {
            if index == 0 { long.clone() } else { "y".repeat(limit) }
        });
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, 1);
    }
}
