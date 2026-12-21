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
/// Return replacements keyed by position. The limit is a soft target. Even
/// if many tools ran in parallel, preserve both ends of each result and a
/// visible marker. Stop as soon as the batch fits, preferring newer output.
pub fn excerpt_running_turn(results: &[&str], max_chars: usize) -> Vec<(usize, String)> {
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
    for (index, (&text, &len)) in results.iter().zip(&lengths).enumerate() {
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
        let excerpt = elide_middle(text, len, limit);
        let kept = excerpt.chars().count();
        debug_assert!(kept <= limit);
        spare = spare.saturating_sub(kept.saturating_sub(MIN_EXCERPT));
        total -= len - kept;
        changes.push((index, excerpt));
    }
    changes
}

fn elide_middle(text: &str, len: usize, limit: usize) -> String {
    const MARKER: &str = "\n[... tool output shortened for context, middle omitted ...]\n";
    let available = limit - MARKER.len();
    let half = available / 2;
    let start_end = text.char_indices().nth(half).unwrap().0;
    let end_start = text
        .char_indices()
        .rev()
        .nth(available - half - 1)
        .unwrap()
        .0;
    // Prefer a whole first/last line to a broken line, provided the cut
    // remains near its original position, even for one long line of JSON.
    let head = &text[..start_end];
    let tail = &text[end_start..];
    let head = head
        .rsplit_once('\n')
        .filter(|(_, fragment)| fragment.len() <= half / 4)
        .map_or(head, |(lines, _)| lines);
    let tail = tail
        .split_once('\n')
        .filter(|(fragment, _)| fragment.len() <= half / 4)
        .map_or(tail, |(_, lines)| lines);
    debug_assert!(available < len);
    format!("{head}{MARKER}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_results_and_originals_stay_intact() {
        let old = "a".repeat(2000);
        let fresh = "z".repeat(1100);
        let results = ["ok", &old, &fresh];
        assert!(excerpt_running_turn(&results, 3102).is_empty());
        let changes = excerpt_running_turn(&results, 1500);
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
        let changes = excerpt_running_turn(&batch, 8000);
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
        let tiny = excerpt_running_turn(&batch, 0);
        assert_eq!(tiny.len(), 20);
        assert!(tiny.iter().all(|(_, v)| v.chars().count() <= MIN_EXCERPT));
        assert!(excerpt_running_turn(&["error"; 10], 0).is_empty());
        assert!(excerpt_running_turn(&[], 0).is_empty());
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
            let replacements = excerpt_running_turn(&data, budget);
            let mut view = data;
            for (i, text) in &replacements {
                assert!(text.chars().count() < data[*i].chars().count());
                view[*i] = text;
            }
            assert!(view.iter().map(|s| s.chars().count()).sum::<usize>() <= budget.max(min));
        }
    }
}
