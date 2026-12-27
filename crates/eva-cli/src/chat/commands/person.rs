//! Whether a person sits at this terminal. What gives Eva more freedom, or changes Eva herself, is
//! only for them and never for a program that Eva or another agent started.
//!
//! Every command that needs this asks here, so there is one place that decides it.

use crate::asking_off::{an_agent_asks, keep_quiet, started_by_eva, starter_is_known};
use eva_tui::{Keys, Paint, Screen};
use std::io::{self, Write};
use std::sync::mpsc::channel;
use std::time::Duration;

/// Looking can take longer than a moment, when it is the running Eva that knows.
const A_MOMENT: Duration = Duration::from_millis(150);

const NOT_HERE: &str = "Only a person can do that, in a terminal of their own. This one was started by Eva or by another agent.";

/// Find it out beside the start, so that no command has to wait for it later.
pub(crate) fn begin() {
    keep_quiet();
    std::thread::spawn(|| {
        gives_more();
        changes_eva();
    });
}

/// Whether a program that Eva started asks for more freedom.
pub(crate) fn gives_more() -> bool {
    started_by_eva()
}

/// Whether an agent asks for another change to Eva.
pub(crate) fn changes_eva() -> bool {
    an_agent_asks()
}

/// Wait until it is known, and say so when that takes longer than a moment. For what names the mode.
pub(crate) fn known<K: Keys, W: Write>(screen: &mut Screen<K, W>) -> io::Result<()> {
    if !starter_is_known() {
        find_out(screen, gives_more)?;
    }
    Ok(())
}

/// Go on only for a person. Anybody else is told why not.
pub(crate) fn only<K: Keys, W: Write>(screen: &mut Screen<K, W>, an_agent: fn() -> bool) -> io::Result<bool> {
    let an_agent = find_out(screen, an_agent)?;
    if an_agent {
        screen.say(NOT_HERE, Paint::warn)?;
    }
    Ok(!an_agent)
}

pub(crate) fn find_out<K: Keys, W: Write>(screen: &mut Screen<K, W>, an_agent: fn() -> bool) -> io::Result<bool> {
    let (tell, answer) = channel();
    std::thread::spawn(move || {
        let _ = tell.send(an_agent());
    });
    match answer.recv_timeout(A_MOMENT) {
        Ok(known) => Ok(known),
        Err(_) => {
            screen.set_status("Eva checks who is asking…")?;
            // No answer counts as an agent.
            let known = answer.recv().unwrap_or(true);
            screen.set_status("")?;
            Ok(known)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::testing::Reader;

    #[test]
    fn an_agent_is_told_why_not_and_a_slow_answer_is_waited_for() {
        let (mut screen, paper) = Reader::sit((60, 24), vec![]);
        assert!(only(&mut screen, || false).unwrap() && paper.text().is_empty());
        let slow = || {
            std::thread::sleep(Duration::from_millis(400));
            true
        };
        assert!(!only(&mut screen, slow).unwrap());
        let seen = paper.text();
        assert!(seen.contains("Eva checks who is asking") && seen.contains("Only a person can do that"), "{seen}");
        assert!(!only(&mut screen, || panic!("cannot be known")).unwrap(), "no answer is a no");
    }
}
