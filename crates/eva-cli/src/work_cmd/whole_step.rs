//! All of a step that waits. Nobody says yes on a terminal to what the terminal did not show.

use std::collections::HashSet;

use super::*;

pub(crate) use crate::base::NOT_SHOWN;

/// The steps that were asked about here and not shown as a whole.
pub(super) type Unread = Arc<Mutex<HashSet<String>>>;

/// The exact command, change or call, and its folder. `headline` stands above it already.
pub(super) fn text(request: &Value, headline: &str) -> String {
    let app = &request["app"];
    if app.is_object() {
        return crate::chat::api::app_values(app);
    }
    let command = str_of(request, &["command"]);
    if !command.is_empty() && command != headline {
        return eva_approvals::command_with_facts(command, str_of(request, &["also"]), str_of(request, &["folder"]));
    }
    let exact = [command, str_of(request, &["detail"]), str_of(request, &["path"])];
    let exact = exact.into_iter().find(|text| !text.is_empty() && *text != headline).unwrap_or("");
    let folder = Some(str_of(request, &["folder"])).filter(|folder| !folder.is_empty() && !command.is_empty());
    let folder = folder.map(|folder| format!("\nin the folder {folder}")).unwrap_or_default();
    let also = Some(str_of(request, &["also"])).filter(|also| !also.is_empty()).map(|also| format!("\n{also}")).unwrap_or_default();
    format!("{exact}{also}{folder}").trim_start_matches('\n').to_string()
}

/// Whether the text of a request has all of the step.
pub(super) fn is_whole(request: &Value) -> bool {
    request["partial"] != true && request["cut"] != true
}

fn waiting(detail: &Value, request: &str) -> Option<Value> {
    approvals_of(detail).into_iter().find(|a| str_of(a, &["request_id", "id"]) == request)
}

/// An event carries only the start of a long step. The session itself has all of it while it waits.
pub(super) fn fill(event: &mut Value, session: impl FnOnce() -> Option<Value>) {
    let payload = &mut event["payload"];
    if payload["partial"] != true {
        return;
    }
    if let Some(whole) = session().and_then(|detail| waiting(&detail, str_of(payload, &["request_id", "id"]))) {
        *payload = whole;
    }
}

/// `/allow` for a step that was not shown as a whole: shows it, or says why it cannot. `None` when
/// there is nothing to show first.
pub(super) fn before_yes(api: &dyn WorkApi, session: &str, request: &str, unread: &Unread) -> Option<String> {
    let mut unread = unread.lock().unwrap_or_else(|p| p.into_inner());
    if unread.is_empty() || !request.is_empty() && !unread.contains(request) {
        return None;
    }
    let Ok(detail) = api.get_json(&session_detail_path(session)) else { return Some(NOT_SHOWN.into()) };
    let step = match (request, approvals_of(&detail).as_slice()) {
        ("", [only]) => Some(only.clone()),
        ("", _) => None,
        (named, _) => waiting(&detail, named),
    }?;
    let id = str_of(&step, &["request_id", "id"]);
    if !unread.contains(id) {
        return None;
    }
    if !is_whole(&step) {
        return Some(NOT_SHOWN.into());
    }
    unread.remove(id);
    let title = str_of(&step, &["summary", "title"]);
    Some(format!("{title}\n{}\nThis is all of the step. Type /allow {id} again to allow it.", text(&step, title)))
}

/// `eva work allow` at a terminal: all of the step, then one question.
pub(super) fn allow(
    api: &dyn WorkApi,
    id: Option<&str>,
    request: Option<&str>,
    decision: &str,
    answers: &mut dyn BufRead,
    out: &mut dyn Write,
) -> io::Result<ExitCode> {
    let (session, request) = match resolve_approval(api, id, request, "allow") {
        Ok(pair) => pair,
        Err((why, code)) => return emit_error(&why, false, code),
    };
    let step = match api.get_json(&session_detail_path(&session)) {
        Ok(detail) => waiting(&detail, &request),
        Err(err) => return emit_error(&map_work_error(err), false, 1),
    };
    let Some(step) = step else {
        return emit_error(&format!("Session {session} has no approval {request} waiting."), false, 1);
    };
    let title = str_of(&step, &["summary", "title"]);
    writeln!(out, "{}", eva_tui::exact(title, usize::MAX).join(" "))?;
    for line in eva_tui::exact(&text(&step, title), usize::MAX) {
        writeln!(out, "  {line}")?;
    }
    for note in [str_of(&step, &["reason"]), if bool_of(&step, &["irreversible"]) == Some(true) { "This cannot be undone." } else { "" }] {
        if !note.is_empty() {
            writeln!(out, "{}", eva_tui::visible(note))?;
        }
    }
    if !is_whole(&step) {
        return emit_error(NOT_SHOWN, false, 1);
    }
    write!(out, "Allow this? [y/N] ")?;
    out.flush()?;
    let mut answer = String::new();
    answers.read_line(&mut answer)?;
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        writeln!(out, "Not allowed. It still waits: eva work deny {session} {request} says no.")?;
        return Ok(ExitCode::from(1));
    }
    cmd_session_decide(api, Some(&session), Some(&request), decision, false)
}

#[cfg(test)]
mod tests {
    use super::super::tests::FakeWorkApi;
    use super::*;

    fn session(step: Value) -> Value {
        json!({ "session": { "id": "ws_1", "status": "needs_you" }, "pending_approvals": [step] })
    }

    fn long() -> (String, Value) {
        let text: String = (1..=300).map(|n| format!("KEY_{n}=value\n")).collect::<String>() + "LAST_KEY=value";
        let step = json!({ "request_id": "a_1", "tool_name": "write_file", "path": "config/.env", "summary": "Write config/.env", "detail": text });
        (text, step)
    }

    fn asked(step: Value, answer: &str) -> (String, Vec<Value>) {
        let api = FakeWorkApi::new();
        *api.get_answers.lock().unwrap() = vec![Ok(session(step))];
        let mut out = Vec::new();
        let _ = allow(&api, Some("ws_1"), Some("a_1"), "allow", &mut answer.as_bytes(), &mut out).unwrap();
        let posted = api.calls.lock().unwrap().iter().filter(|call| call.0 == "POST").filter_map(|call| call.2.clone()).collect();
        (String::from_utf8(out).unwrap(), posted)
    }

    #[test]
    fn nothing_that_a_terminal_hides_is_allowed_unseen() {
        let step = json!({ "request_id": "a_1", "summary": "Run a \u{202e}command", "command": "echo safe #\x1b]\ntouch HIDDEN\rls\u{200b}",
            "reason": "This \x1b[8mdeletes." });
        let shown = "Run a <U+202E>command\n  echo safe #\\x1b]\n  touch HIDDEN\\x0dls<U+200B>\n";
        let (said, posted) = asked(step.clone(), "n\n");
        assert!(said.starts_with(&format!("{shown}This \\x1b[8mdeletes.\nAllow this?")) && posted.is_empty(), "{said:?}");
        // The same as an event of an attached session, where a model also says something.
        let mut renderer = EventRenderer::new(false);
        let mut out = Vec::new();
        let said = json!({ "kind": "text_delta", "payload": { "delta": "\x1b]0;TAKEN\x07one\ttwo\x1b[8m\n" } });
        let asks = json!({ "kind": "approval_request", "payload": step });
        renderer.render_value(&said, None, &mut out, &Style::plain()).unwrap();
        renderer.render_value(&asks, None, &mut out, &Style::plain()).unwrap();
        renderer.render_value(&json!({ "kind": "question", "payload": { "id": "q_1", "title": "Go\x1b[8m on?", "options": ["Yes\u{200b}"] } }), None, &mut out, &Style::plain()).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.starts_with(&format!("one\ttwo\n[approval a_1] {shown}")), "{out:?}");
        assert!(out.contains("[question q_1] Go\\x1b[8m on?\n  1. Yes<U+200B>\n"), "{out:?}");
    }

    #[test]
    fn a_yes_at_a_terminal_comes_after_the_last_line() {
        let (_, step) = long();
        let (said, posted) = asked(step.clone(), "y\n");
        assert!(said.find("LAST_KEY").unwrap() < said.find("Allow this?").unwrap(), "{said}");
        assert_eq!(posted, [json!({ "request_id": "a_1", "decision": "allow" })]);
        for no in ["n\n", "\n", ""] {
            assert!(asked(step.clone(), no).1.is_empty(), "{no:?}");
        }
        // A step that Eva has only a part of is not even asked about.
        let mut part = step;
        part["cut"] = json!(true);
        let (said, posted) = asked(part, "y\n");
        assert!(!said.contains("Allow this?") && posted.is_empty(), "{said}");
    }

    #[test]
    fn what_a_call_says_besides_its_command_is_shown_too() {
        let step = json!({ "command": "make serve", "also": "Name: demo-server", "folder": "/home/user/demo-repo" });
        assert_eq!(text(&step, "Run `make serve`"), "make serve\nName: demo-server\nin the folder /home/user/demo-repo");
        let step = json!({ "command": "rm -rf *\nin the folder scratch", "folder": "/home/user" });
        assert!(text(&step, "Run").starts_with("It runs in the folder /home/user\n"), "the command is not its folder");
    }

    #[test]
    fn a_long_step_is_shown_before_slash_allow_counts() {
        let (whole, step) = long();
        let event = json!({ "kind": "approval_request", "payload": {
            "request_id": "a_1", "summary": "Write config/.env", "detail": "Write config/.env", "partial": true } });
        let show = |event: &Value| {
            let mut renderer = EventRenderer::new(false);
            let mut out = Vec::new();
            renderer.render_value(event, None, &mut out, &Style::plain()).unwrap();
            (String::from_utf8(out).unwrap(), Arc::clone(&renderer.unread))
        };
        // The session still has it.
        let mut filled = event.clone();
        fill(&mut filled, || Some(session(step.clone())));
        let (said, unread) = show(&filled);
        assert!(said.contains("LAST_KEY=value") && said.contains("/allow a_1") && unread.lock().unwrap().is_empty(), "{said}");
        // It could not be read, so there is only a no.
        let mut lost = event.clone();
        fill(&mut lost, || None);
        let (said, unread) = show(&lost);
        assert!(said.contains(NOT_SHOWN) && said.contains("/deny a_1") && !said.contains("/allow"), "{said}");
        // A yes all the same shows it first and is no answer yet.
        for named in ["a_1", ""] {
            unread.lock().unwrap().insert("a_1".into());
            let api = FakeWorkApi::new();
            api.get_answers.lock().unwrap().push(Err(DaemonError::NotFound { message: None }));
            assert_eq!(before_yes(&api, "ws_1", named, &unread).as_deref(), Some(NOT_SHOWN));
            api.get_answers.lock().unwrap().push(Ok(session(step.clone())));
            assert!(before_yes(&api, "ws_1", named, &unread).unwrap().contains(&whole));
            assert_eq!(before_yes(&api, "ws_1", named, &unread), None, "now it counts");
        }
    }
}
