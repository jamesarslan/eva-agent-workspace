//! How much of a result can be chance: the likely range of a share, and a paired sign test.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

/// Below this, a split is called larger than chance: 5 of 100 comparisons.
const RARE: f64 = 0.05;
/// With fewer changed tasks even a split of all against none is not rare.
const FEWEST_TASKS: usize = 6;

/// Where the share of passed runs would very likely end up after very many runs of the same tasks,
/// as `(lowest, highest)` between 0 and 1. This is the Wilson score interval with 95% confidence.
/// A single new series of runs can land outside of it.
pub fn likely_range(passed: usize, runs: usize) -> (f64, f64) {
    if runs == 0 {
        return (0.0, 1.0);
    }
    const Z: f64 = 1.96;
    let n = runs as f64;
    let share = passed as f64 / n;
    let middle = share + Z * Z / (2.0 * n);
    let spread = Z * (share * (1.0 - share) / n + Z * Z / (4.0 * n * n)).sqrt();
    let scale = 1.0 + Z * Z / n;
    (((middle - spread) / scale).max(0.0), ((middle + spread) / scale).min(1.0))
}

/// The likely range as people read it, for example `59-77%`.
pub fn format_likely_range(passed: usize, runs: usize) -> String {
    let (low, high) = likely_range(passed, runs);
    format!("{:.0}-{:.0}%", 100.0 * low, 100.0 * high)
}

/// The same tasks in two reports: how many got better, how many got worse, and how often a split
/// this uneven comes up when there is no real difference.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SignTest {
    pub better: usize,
    pub worse: usize,
    pub same: usize,
    /// Between 0 and 1. When both are equally good, every changed task is a coin toss.
    pub by_chance: f64,
}

impl SignTest {
    /// One entry per task: `Greater` when it got better, `Less` when it got worse.
    pub fn of(changes: impl IntoIterator<Item = Ordering>) -> Self {
        let (mut better, mut worse, mut same) = (0, 0, 0);
        for change in changes {
            match change {
                Ordering::Greater => better += 1,
                Ordering::Less => worse += 1,
                Ordering::Equal => same += 1,
            }
        }
        Self { better, worse, same, by_chance: coin_tosses(better, worse) }
    }

    pub fn larger_than_chance(&self) -> bool {
        self.by_chance < RARE
    }

    /// What the numbers mean, in one or two sentences.
    pub fn in_words(&self) -> String {
        let changed = self.better + self.worse;
        if changed == 0 {
            return "Nothing changed.".into();
        }
        if changed < FEWEST_TASKS {
            return format!(
                "Only {changed} changed. With fewer than {FEWEST_TASKS} this cannot be told from chance, whichever way they went."
            );
        }
        let how_often = if self.by_chance < 0.01 {
            "in fewer than 1 of 100 comparisons".to_string()
        } else {
            format!("in about {:.0} of 100 comparisons", 100.0 * self.by_chance)
        };
        let verdict = if self.larger_than_chance() {
            "The difference is larger than chance."
        } else {
            "That is often enough that this can be chance."
        };
        format!("With no real difference, a split at least this uneven comes up {how_often}. {verdict}")
    }
}

/// How likely a split at least as uneven as `a` against `b` is when each one is a coin toss.
fn coin_tosses(a: usize, b: usize) -> f64 {
    let tosses = a + b;
    let mut exactly = 0.5_f64.powi(tosses as i32);
    let mut at_most = exactly;
    for heads in 0..a.min(b) {
        exactly *= (tosses - heads) as f64 / (heads + 1) as f64;
        at_most += exactly;
    }
    (2.0 * at_most).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_likely_range_matches_known_values_and_stays_between_none_and_all() {
        // Published values of the Wilson interval for 8 of 10: 0.490 to 0.943.
        let (low, high) = likely_range(8, 10);
        assert!((low - 0.490).abs() < 0.001 && (high - 0.943).abs() < 0.001, "{low} {high}");
        assert_eq!(format_likely_range(70, 102), "59-77%");
        assert_eq!(likely_range(0, 5).0, 0.0);
        assert!((likely_range(5, 5).1 - 1.0).abs() < 1e-9);
        assert_eq!(likely_range(0, 0), (0.0, 1.0));
    }

    #[test]
    fn a_split_is_judged_like_coin_tosses() {
        for (a, b, expected) in [(5, 0, 0.0625), (6, 0, 0.03125), (8, 1, 0.0390625), (9, 3, 0.1459961), (4, 4, 1.0), (0, 0, 1.0)] {
            assert!((coin_tosses(a, b) - expected).abs() < 1e-6, "{a} {b}: {}", coin_tosses(a, b));
            assert_eq!(coin_tosses(a, b), coin_tosses(b, a));
        }
    }

    #[test]
    fn the_words_say_whether_it_can_be_chance() {
        let split = |better: usize, worse: usize| {
            let mut changes = vec![Ordering::Equal];
            changes.resize(1 + better, Ordering::Greater);
            changes.resize(1 + better + worse, Ordering::Less);
            SignTest::of(changes)
        };
        assert_eq!((split(8, 1).better, split(8, 1).worse, split(8, 1).same), (8, 1, 1));
        assert!(split(8, 1).in_words().contains("about 4 of 100") && split(8, 1).in_words().contains("larger than chance"));
        assert!(split(9, 3).in_words().contains("about 15 of 100") && split(9, 3).in_words().contains("can be chance"));
        assert!(split(20, 0).in_words().contains("fewer than 1 of 100"));
        assert!(split(5, 0).in_words().contains("fewer than 6"));
        assert_eq!(split(0, 0).in_words(), "Nothing changed.");
    }
}
