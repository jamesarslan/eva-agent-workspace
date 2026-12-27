//! `eva machines open`: the whole Eva of a saved computer, in the browser of this one.
//!
//! The command only shows the page of the Eva that runs here. The person presses Open there, so a
//! command alone never opens another computer and no one-time code stands in a list of programs.

use std::io;
use std::process::ExitCode;

use eva_machines::{MachineHost, Machines, SystemHost};

use crate::open_cmd::{run_open, OpenArgs};
use crate::{emit_error, resolve_saved_machine, Style};

const STARTED_BY_EVA: &str = "Opening another computer’s Eva hands her sign-in to a browser, so it needs a person at this computer. Open a terminal yourself and run: eva machines open NAME";

pub(crate) fn run(name: &str, json: bool, style: &Style) -> io::Result<ExitCode> {
    let machines = Machines::new(crate::eva_data_dir(), SystemHost::new());
    match page(&machines, name, crate::asking_off::started_by_eva()) {
        Ok(page) => run_open(OpenArgs { print: false, app: false, start: true, page: Some(page), home: None }, json, style),
        Err((text, exit)) => emit_error(&text, json, exit),
    }
}

fn page<H: MachineHost>(machines: &Machines<H>, name: &str, started_by_eva: bool) -> Result<String, (String, u8)> {
    if started_by_eva {
        return Err((STARTED_BY_EVA.into(), 2));
    }
    let (name, _) = resolve_saved_machine(machines, name).map_err(|text| (text, 1))?;
    Ok(format!("#/machines?open={}", eva_pair::percent_encode(&name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_person_gets_the_page_that_opens_another_computer() {
        let home = tempfile::tempdir().unwrap();
        let machines = Machines::new(home.path(), SystemHost::new());
        machines.save("Büro & GPU", "demo@192.0.2.10").unwrap();
        let shown = page(&machines, "demo@192.0.2.10", false).unwrap();
        assert_eq!(shown, "#/machines?open=B%C3%BCro%20%26%20GPU");
        assert_eq!(eva_setup::own_page(&shown), Some(shown.as_str()));
        assert_eq!(page(&machines, "Büro & GPU", true).unwrap_err().1, 2);
        assert!(page(&machines, "other-box", false).unwrap_err().0.contains("other-box"));
    }
}
