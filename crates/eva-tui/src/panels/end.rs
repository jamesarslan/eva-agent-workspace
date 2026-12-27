//! The row that stands at the end of a turn.

use crate::line::Line;
use crate::signs::END;
use crate::status::{count, lasted};
use crate::theme::Role;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum End {
    #[default]
    Done,
    Stopped,
    Failed,
}

/// What is known about a turn that is over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnEnd {
    pub end: End,
    /// Why it ended, when it is not done.
    pub why: String,
    pub time: Duration,
    pub steps: usize,
    pub files: usize,
    pub added: u32,
    pub removed: u32,
    /// What Eva saw of the tests, for a turn that changed files.
    pub tests: String,
    /// Done and all steps of the plan.
    pub plan: Option<(usize, usize)>,
    /// Total tokens counted for this turn (new, reused and written).
    pub tokens: u64,
    pub cost: Option<String>,
    /// The time of day (HH:MM).
    pub at: String,
}

/// The facts that are known, and as many of them as fit.
pub fn end_row(end: &TurnEnd, columns: usize) -> Line {
    let (sign_role, word_role, word) = match end.end {
        End::Done => (Role::Accent, Role::Dim, "Done"),
        End::Stopped => (Role::Dim, Role::Dim, "Stopped"),
        End::Failed => (Role::Bad, Role::Bad, "Failed"),
    };
    let many = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let time = if end.time.as_secs() > 0 { lasted(end.time) } else { String::new() };
    let mut files = if end.files > 0 { many(end.files, "file") } else { String::new() };
    for (sign, lines) in [('+', end.added), ('−', end.removed)] {
        if end.files > 0 && lines > 0 {
            files.push_str(&format!(" {sign}{lines}"));
        }
    }
    // The last one that does not fit goes first, so HH:MM goes before the other facts.
    let mut facts = vec![
        time,
        if end.tokens > 0 { format!("{} tokens", count(end.tokens)) } else { String::new() },
        end.why.clone(),
        if end.steps > 0 { many(end.steps, "step") } else { String::new() },
        files,
        end.tests.clone(),
        end.plan.map(|(done, all)| format!("plan {done} of {all}")).unwrap_or_default(),
        end.cost.clone().unwrap_or_default(),
        end.at.clone(),
    ];
    facts.retain(|f| !f.is_empty());
    loop {
        let tail: String = facts.iter().map(|f| format!(" · {f}")).collect();
        let mut line = Line::new().with(sign_role, END).with(word_role, &format!(" {word}"));
        if !tail.is_empty() {
            line = line.with(Role::Dim, &tail);
        }
        if line.width() < columns || facts.is_empty() {
            return line.clip(columns.saturating_sub(1));
        }
        facts.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Depth, Paint, Signs};

    #[test]
    fn the_end_of_a_turn_says_what_came_of_it() {
        let sheet = TurnEnd { time: Duration::from_secs(66), steps: 20, at: "14:38".into(), ..TurnEnd::default() };
        let row = end_row(&sheet, 80);
        assert_eq!(row.plain(), "▪ Done · 1 min 6 s · 20 steps · 14:38");
        assert_eq!(row.spans()[0].role, Role::Accent);
        assert_eq!(row.spans()[1].role, Role::Dim);

        let done = TurnEnd {
            time: Duration::from_secs(92), steps: 9, files: 3, added: 41, removed: 7, at: "14:31".into(), ..TurnEnd::default()
        };
        assert_eq!(end_row(&done, 80).plain(), "▪ Done · 1 min 32 s · 9 steps · 3 files +41 −7 · 14:31");
        assert_eq!(end_row(&done, 52).plain(), "▪ Done · 1 min 32 s · 9 steps · 3 files +41 −7");
        assert_eq!(end_row(&done, 20).plain(), "▪ Done · 1 min 32 s");
        assert_eq!(end_row(&TurnEnd { files: 1, added: 3, ..TurnEnd::default() }, 80).plain(), "▪ Done · 1 file +3");
        let checked = TurnEnd { files: 1, added: 2, removed: 2, tests: "tests passed".into(), at: "14:38".into(), ..TurnEnd::default() };
        assert_eq!(end_row(&checked, 80).plain(), "▪ Done · 1 file +2 −2 · tests passed · 14:38");

        let stopped = TurnEnd { end: End::Stopped, time: Duration::from_secs(21), steps: 1, at: "14:38".into(), ..TurnEnd::default() };
        let srow = end_row(&stopped, 80);
        assert_eq!(srow.plain(), "▪ Stopped · 21 s · 1 step · 14:38");
        assert_eq!(srow.spans()[0].role, Role::Dim);

        let failed = TurnEnd { end: End::Failed, why: "the model stopped answering".into(), at: "14:38".into(), ..TurnEnd::default() };
        let frow = end_row(&failed, 80);
        assert_eq!(frow.plain(), "▪ Failed · the model stopped answering · 14:38");
        assert_eq!((frow.spans()[0].role, frow.spans()[0].text.as_str(), frow.spans()[1].role), (Role::Bad, "▪ Failed", Role::Dim));

        assert_eq!(end_row(&TurnEnd::default(), 80).plain(), "▪ Done");

        // ASCII and NO_COLOR stay readable.
        let ascii = Paint::new(Paint::PLAIN.theme(), Depth::None, Signs::Ascii);
        assert_eq!(row.paint(ascii).replace("\x1b[2m", "").replace("\x1b[0m", ""), "* Done - 1 min 6 s - 20 steps - 14:38");

        let priced = TurnEnd { cost: Some("free".into()), ..done };
        assert_eq!(end_row(&priced, 80).plain(), "▪ Done · 1 min 32 s · 9 steps · 3 files +41 −7 · free · 14:31");
        assert_eq!(end_row(&priced, 60).plain(), "▪ Done · 1 min 32 s · 9 steps · 3 files +41 −7 · free");
        let checked = TurnEnd { at: String::new(), cost: Some("free".into()), ..checked };
        assert_eq!(end_row(&checked, 80).plain(), "▪ Done · 1 file +2 −2 · tests passed · free");
        let plan_turn = TurnEnd {
            time: Duration::from_secs(114),
            tokens: 34_000,
            cost: Some("worth $0.55, in your plan".into()),
            ..TurnEnd::default()
        };
        assert_eq!(end_row(&plan_turn, 80).plain(), "▪ Done · 1 min 54 s · 34k tokens · worth $0.55, in your plan");
    }
}
