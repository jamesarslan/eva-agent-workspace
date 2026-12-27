//! `eva machines free-work`: whether the owner's other Evas work on this computer without
//! questions. The Eva that runs here keeps the answer. Turning it on takes a person at a terminal.
use crate::work_cmd::{connect_work_api, WorkApi};
use crate::{emit_error, out_line, print_json, Style, ToggleArg};
use clap::{Args, ValueEnum};
use serde_json::{json, Value};
use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;

const PATH: &str = "/api/asking-off";
const HERE: [(&str, &str); 1] = [("X-Eva-Agent", "active")];
const NO_PERSON: &str = "Only you can turn this on, in a terminal on this computer and without --json: eva machines free-work on";

/// Let your other Evas work on this computer without questions, or see whether they may.
#[derive(Args)]
pub(crate) struct FreeWorkArgs {
    /// Leave it out to see how it stands.
    #[arg(value_enum)]
    state: Option<ToggleArg>,
    /// With `on`: do this without a question as well. Can be given twice.
    #[arg(long, value_enum, value_name = "WHAT", requires = "state")]
    also: Vec<Also>,
}

impl FreeWorkArgs {
    /// Without a word it only shows how it stands.
    pub(crate) fn changes(&self) -> bool {
        self.state.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Also {
    /// Paying, and sending or publishing in your name.
    Publish,
    /// Deleting outside the project, or overwriting history that others use.
    Delete,
}

struct Person<'a> {
    /// Somebody sits at a terminal, and it is not one that Eva started for an agent.
    there: bool,
    answers: &'a mut dyn BufRead,
    sees: &'a mut dyn Write,
}

pub(crate) fn run(args: &FreeWorkArgs, json: bool, _style: &Style) -> io::Result<ExitCode> {
    let api = match connect_work_api() {
        Ok(api) => api,
        Err(e) => return emit_error(&e.user_message(), json, 1),
    };
    let there = !json && io::stdin().is_terminal() && !crate::asking_off::started_by_eva();
    let person = Person { there, answers: &mut io::stdin().lock(), sees: &mut io::stderr() };
    match free_work(api.as_ref(), args, person)? {
        Ok(state) if json => print_json(&state),
        Ok(state) => {
            out_line(&describe(&state))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(why) => emit_error(&why, json, 1),
    }
}

/// How it stands afterwards, or why nothing changed.
fn free_work(api: &dyn WorkApi, args: &FreeWorkArgs, person: Person<'_>) -> io::Result<Result<Value, String>> {
    let turn_on = matches!(args.state, Some(ToggleArg::On));
    if !turn_on && !args.also.is_empty() {
        return Ok(Err("--also goes with on: eva machines free-work on --also publish".into()));
    }
    if turn_on && !person.there {
        return Ok(Err(NO_PERSON.into()));
    }
    let ask = |method: &str, body: Option<&Value>| {
        let path = if body.is_some() { PATH.to_string() } else { format!("{PATH}?other_evas=true") };
        match api.send_here(method, &path, &HERE, body) {
            Ok((200..=299, state)) => Ok(state),
            Ok((_, answer)) => Err(answer["error"].as_str().unwrap_or("Eva could not do that.").to_string()),
            Err(e) => Err(e.user_message()),
        }
    };
    if matches!(args.state, Some(ToggleArg::Off)) {
        return Ok(ask("DELETE", None));
    }
    let state = match ask("GET", None) {
        Ok(state) if turn_on => state,
        seen => return Ok(seen),
    };
    if state["offered"] != true {
        return Ok(Err(text(&state, "reason").into()));
    }
    let asks = |what| !args.also.contains(&what);
    let choice = json!({"other_evas": true, "understood": true, "in_my_name": asks(Also::Publish), "deletes": asks(Also::Delete)});
    let mut shown = state.clone();
    for (n, key) in ["in_my_name", "deletes"].into_iter().enumerate() {
        shown["boxes"][n]["ticked"] = choice[key].clone();
    }
    let still = still_asks(&shown).map_or_else(String::new, |rows| format!("{rows}\n"));
    write!(person.sees, "{}\n{}\n{still}\nLet your other Evas work freely here? [y/N] ", text(&state, "warning"), text(&state, "never"))?;
    person.sees.flush()?;
    let mut answer = String::new();
    person.answers.read_line(&mut answer)?;
    if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        return Ok(Err("Nothing was changed.".into()));
    }
    Ok(ask("POST", Some(&choice)))
}

fn text<'a>(state: &'a Value, key: &str) -> &'a str {
    state[key].as_str().unwrap_or("")
}

/// The groups that still ask, one on each line.
fn still_asks(state: &Value) -> Option<String> {
    let rows = state["boxes"].as_array().into_iter().flatten().filter(|row| row["ticked"] == true);
    let rows: Vec<_> = rows.map(|row| format!("  {}", text(row, "label"))).collect();
    (!rows.is_empty()).then(|| rows.join("\n"))
}

fn describe(state: &Value) -> String {
    if state["asking_off"] != true {
        let how = if state["offered"] == true { "Let them work freely: eva machines free-work on" } else { text(state, "reason") };
        return format!("Your other Evas ask before they work on this computer.\n{how}");
    }
    let since = chrono::DateTime::parse_from_rfc3339(text(state, "since"))
        .map_or_else(|_| String::new(), |at| format!(" since {}", at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")));
    let still = still_asks(state).map_or_else(String::new, |rows| format!("\n{rows}"));
    format!("Your other Evas work freely on this computer{since}.{still}\nTurn it off: eva machines free-work off")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon_client::DaemonError;
    use std::sync::Mutex;

    /// The part of the running Eva that this command talks to.
    #[derive(Default)]
    struct Eva {
        on: Mutex<Option<Value>>,
        safe: bool,
        asked: Mutex<Vec<String>>,
    }

    impl WorkApi for Eva {
        fn base_url(&self) -> String {
            String::new()
        }
        fn get_json(&self, _: &str) -> Result<Value, DaemonError> {
            unreachable!()
        }
        fn post_json(&self, _: &str, _: &Value) -> Result<Value, DaemonError> {
            unreachable!()
        }
        fn open_sse(&self, _: &str) -> Result<Box<dyn io::Read + Send>, DaemonError> {
            unreachable!()
        }
        fn send_here(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), DaemonError> {
            assert_eq!(headers, HERE);
            assert!(body.is_some_and(|body| body["other_evas"] == true) || path.ends_with("?other_evas=true"), "{path}");
            self.asked.lock().unwrap().push(method.into());
            let mut on = self.on.lock().unwrap();
            match method {
                "POST" => *on = body.cloned(),
                "DELETE" => *on = None,
                _ => {}
            }
            let ticked = |key: &str| on.as_ref().map_or(json!(true), |body| body[key].clone());
            Ok((200, json!({
                "asking_off": on.is_some(), "offered": !self.safe, "reason": self.safe.then_some("This computer is at the Safe level."),
                "since": "2026-12-23T10:00:00Z", "warning": "WARNING", "never": "NEVER",
                "boxes": [{"label": "PAY", "ticked": ticked("in_my_name")}, {"label": "DELETE", "ticked": ticked("deletes")}],
            })))
        }
    }

    fn go(eva: &Eva, state: Option<ToggleArg>, also: &[Also], there: bool, answer: &str) -> (Result<Value, String>, String) {
        let mut seen = Vec::new();
        let person = Person { there, answers: &mut answer.as_bytes(), sees: &mut seen };
        let done = free_work(eva, &FreeWorkArgs { state, also: also.to_vec() }, person).unwrap();
        (done, String::from_utf8(seen).unwrap())
    }

    #[test]
    fn it_takes_a_yes_at_a_terminal_to_turn_it_on_and_nothing_to_turn_it_off() {
        let eva = Eva::default();
        let (refused, _) = go(&eva, Some(ToggleArg::On), &[], false, "y\n");
        assert!(refused.unwrap_err().contains("in a terminal on this computer"));
        for answer in ["", "\n", "n\n", "on\n"] {
            assert_eq!(go(&eva, Some(ToggleArg::On), &[], true, answer).0.unwrap_err(), "Nothing was changed.", "{answer}");
        }
        assert!(eva.on.lock().unwrap().is_none() && !eva.asked.lock().unwrap().iter().any(|m| m == "POST"));

        let (state, seen) = go(&eva, Some(ToggleArg::On), &[], true, "y\n");
        assert_eq!(seen, "WARNING\nNEVER\n  PAY\n  DELETE\n\nLet your other Evas work freely here? [y/N] ");
        let said = describe(&state.unwrap());
        assert!(said.starts_with("Your other Evas work freely on this computer since 2026-12-2") && said.contains("\n  PAY\n  DELETE\nTurn it off:"), "{said}");
        let (state, _) = go(&eva, Some(ToggleArg::Off), &[], false, "");
        assert_eq!(describe(&state.unwrap()), "Your other Evas ask before they work on this computer.\nLet them work freely: eva machines free-work on");
    }

    #[test]
    fn what_goes_on_without_a_question_as_well_is_said_first() {
        let eva = Eva::default();
        let (state, seen) = go(&eva, Some(ToggleArg::On), &[Also::Publish], true, "yes\n");
        assert!(seen.contains("NEVER\n  DELETE\n") && !seen.contains("PAY"), "{seen}");
        assert_eq!(eva.on.lock().unwrap().as_ref().map(|b| (b["in_my_name"].clone(), b["deletes"].clone())), Some((json!(false), json!(true))));
        assert!(!describe(&state.unwrap()).contains("PAY"));
        for state in [None, Some(ToggleArg::Off)] {
            assert!(go(&eva, state, &[Also::Delete], true, "y\n").0.is_err());
        }
        assert!(eva.on.lock().unwrap().is_some(), "nothing changed");
    }

    #[test]
    fn at_the_safe_level_it_says_why() {
        let eva = Eva { safe: true, ..Eva::default() };
        assert_eq!(go(&eva, Some(ToggleArg::On), &[], true, "y\n").0.unwrap_err(), "This computer is at the Safe level.");
        let (state, _) = go(&eva, None, &[], false, "");
        assert_eq!(describe(&state.unwrap()), "Your other Evas ask before they work on this computer.\nThis computer is at the Safe level.");
        assert_eq!(*eva.asked.lock().unwrap(), ["GET", "GET"]);
    }
}
