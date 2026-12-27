//! The plan of a turn, ticked off as Eva works.

use crate::line::Line;
use crate::signs::{DONE, DOT, OPEN};
use crate::theme::Role;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanState {
    Open,
    Now,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanItem {
    pub state: PlanState,
    pub text: String,
}

/// Rows that are worth a list: the heading, what is under way, and one on each side of it.
const LIST: usize = 4;

/// The whole plan when it fits in `most` rows. A longer one shows what is under way, the step
/// before it and what comes next. With little room it is one row.
pub fn plan_rows(items: &[PlanItem], most: usize) -> Vec<Line> {
    if items.is_empty() || most == 0 {
        return Vec::new();
    }
    let done = items.iter().filter(|i| i.state == PlanState::Done).count();
    let head = Line::new().with(Role::Strong, "Plan").with(Role::Dim, &format!(" {done} of {}", items.len()));
    if items.len() + 1 > most && most >= LIST {
        let shown = most - 1;
        let at = items.iter().position(|i| i.state == PlanState::Now).or_else(|| items.iter().position(|i| i.state == PlanState::Open)).unwrap_or(items.len());
        let first = at.saturating_sub(1).min(items.len() - shown);
        let head = head.with(Role::Dim, &format!(" done, and {} more", items.len() - shown));
        return std::iter::once(head).chain(items[first..first + shown].iter().map(row)).collect();
    }
    if items.len() + 1 > most {
        let now = items.iter().find(|i| i.state == PlanState::Now).or_else(|| items.iter().find(|i| i.state == PlanState::Open));
        return vec![match now {
            Some(item) => head.with(Role::Dim, " · now: ").text(&item.text),
            None => head.with(Role::Dim, " done"),
        }];
    }
    std::iter::once(head.with(Role::Dim, " done")).chain(items.iter().map(row)).collect()
}

fn row(item: &PlanItem) -> Line {
    let line = Line::new().text("  ");
    match item.state {
        PlanState::Done => line.with(Role::Ok, DONE).with(Role::Dim, &format!(" {}", item.text)),
        PlanState::Now => line.with(Role::Accent, DOT).with(Role::Strong, &format!(" {}", item.text)),
        PlanState::Open => line.with(Role::Dim, OPEN).text(&format!(" {}", item.text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_is_whole_or_one_row() {
        let item = |state, text: &str| PlanItem { state, text: text.into() };
        let plan = [item(PlanState::Done, "Repair the sum"), item(PlanState::Now, "Correct the old test"), item(PlanState::Open, "Run all tests")];
        let words = |most| plan_rows(&plan, most).iter().map(Line::plain).collect::<Vec<_>>();
        assert_eq!(words(7), ["Plan 1 of 3 done", "  ✓ Repair the sum", "  ● Correct the old test", "  ○ Run all tests"]);
        assert_eq!(words(3), ["Plan 1 of 3 · now: Correct the old test"]);
        let long: Vec<PlanItem> = (1..=12).map(|n| item(if n < 5 { PlanState::Done } else if n == 5 { PlanState::Now } else { PlanState::Open }, &format!("Part {n}"))).collect();
        let rows = plan_rows(&long, 7).iter().map(Line::plain).collect::<Vec<_>>();
        assert_eq!(rows, ["Plan 4 of 12 done, and 6 more", "  ✓ Part 4", "  ● Part 5", "  ○ Part 6", "  ○ Part 7", "  ○ Part 8", "  ○ Part 9"]);
        let over: Vec<PlanItem> = long.iter().map(|i| PlanItem { state: PlanState::Done, ..i.clone() }).collect();
        assert_eq!(plan_rows(&over, 7).last().unwrap().plain(), "  ✓ Part 12");
        assert!(words(0).is_empty() && plan_rows(&[], 7).is_empty());
        assert_eq!(plan_rows(&[item(PlanState::Done, "a")], 1)[0].plain(), "Plan 1 of 1 done");
    }
}
