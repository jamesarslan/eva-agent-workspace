//! A bar as one stroke: how full something is.

use crate::line::Line;
use crate::signs::{EMPTY, FULL};
use crate::theme::Role;

/// From here on a bar warns.
pub const NEARLY: u64 = 70;
pub const FULL_SOON: u64 = 90;
/// A bar is only whole when hardly anything is left.
const WHOLE: u64 = 95;

/// `percent` of `cells`: at least one cell from 1%, and all of them only from 95%.
pub fn bar(percent: u64, cells: usize) -> Line {
    let percent = percent.min(100);
    let exact = percent * cells as u64;
    // Rounded to the nearest, and halves to the even one.
    let (whole, rest) = (exact / 100, exact % 100);
    let up = rest > 50 || (rest == 50 && whole % 2 == 1);
    let mut full = (whole + u64::from(up)) as usize;
    if percent > 0 {
        full = full.max(1);
    }
    if percent < WHOLE && full == cells && cells > 1 {
        full = cells - 1;
    }
    let role = match percent {
        FULL_SOON.. => Role::Bad,
        NEARLY.. => Role::Warn,
        _ => Role::Accent,
    };
    Line::new().with(role, &FULL.repeat(full)).with(Role::Faint, &EMPTY.repeat(cells - full))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_shows_the_first_percent_and_is_whole_only_at_the_end() {
        let full = |p: u64, cells| bar(p, cells).plain().chars().filter(|c| *c == '━').count();
        assert_eq!([0, 1, 9, 15, 25, 38, 41, 52, 55, 92, 94, 95, 100, 250].map(|p| full(p, 10)), [0, 1, 1, 2, 2, 4, 4, 5, 6, 9, 9, 10, 10, 10]);
        assert_eq!([41, 94, 95].map(|p| full(p, 5)), [2, 4, 5]);
        assert!((0..=100).all(|p| bar(p, 10).width() == 10));
        let role = |p| bar(p, 10).spans()[0].role;
        assert_eq!([69, 70, 89, 90].map(role), [Role::Accent, Role::Warn, Role::Warn, Role::Bad]);
    }
}
