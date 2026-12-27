//! A yes counts only for a step that the person could see as a whole.
use super::*;

/// Characters of a step in its event. The event log is no place for the text of a file, so the
/// question itself has the whole step as long as it waits.
const LOGGED: usize = 4_000;

/// Characters of a step in the list of what waits, which every open page reads again and again.
const LISTED: usize = 400;

pub(super) fn start_of(text: &str) -> String {
    match text.char_indices().nth(LISTED) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

/// What a program left out of its question cannot be allowed anywhere.
pub(super) const LEFT_OUT: &str = "The agent's program left out a part of this step, so Eva cannot show all of it. Deny it, and ask the agent for a smaller step.";

impl PendingApproval {
    /// The question as a person reads it, with every sign written out that a page would hide. What
    /// is judged and what runs is the question itself.
    pub fn shown(&self) -> Self {
        let mut shown = self.clone();
        let Self { title, detail, command, path, summary, reason, folder, also, app, whole_change, .. } = &mut shown;
        let whole = if command.is_some() { eva_approvals::visible_command } else { eva_approvals::visible };
        // The heading has the start of a command in one line, and the command itself stands under it.
        *summary = if command.is_some() { whole(summary).replace('\n', " ") } else { eva_approvals::visible_name(summary) };
        for text in [title, detail].into_iter().chain(command) {
            *text = whole(text);
        }
        for text in [reason, also] {
            *text = eva_approvals::visible(text);
        }
        for text in std::iter::once(folder).chain(path) {
            *text = eva_approvals::visible_name(text);
        }
        if let Some(app) = app {
            app.write_out();
        }
        if let Some(change) = whole_change {
            change.write_out();
        }
        shown
    }

    /// The event about this question. `logged` is what of the step may stay in the log. The page
    /// reads the question itself when there is more to it.
    pub(super) fn event(&self, logged: &str) -> Value {
        let shown = self.shown();
        let mut event = json!(shown);
        if let Some(event) = event.as_object_mut() {
            event.remove("whole_change");
        }
        let short: String = (if self.command.is_some() { eva_approvals::visible_command } else { eva_approvals::visible })(logged).chars().take(LOGGED).collect();
        if short != shown.detail {
            event["partial"] = json!(true);
        }
        event["detail"] = json!(short);
        event
    }

    pub(super) fn may_be_allowed(&self) -> Result<(), WorkSessionError> {
        if self.cut {
            return Err(WorkSessionError::conflict("not_shown", LEFT_OUT));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_writes_out_what_a_page_would_hide() {
        let hidden = "a\u{202e}b\rc\u{200b}\x1b]\nd\te";
        let written = "a<U+202E>b\\x0dc<U+200B>\\x1b]\nd\te";
        let text = || hidden.to_string();
        let app = crate::harness_chat::AppCard { title: text(), values: vec![("To".into(), text())], arguments: text(), ..Default::default() };
        let ask = PendingApproval { title: text(), detail: text(), command: Some(text()), path: Some(text()), summary: text(), folder: text(), also: text(), app: Some(app), ..Default::default() };
        let event = ask.event(hidden);
        // A name stands on one line, so that it cannot look like the next line of the question.
        let name = written.replace('\n', "\\x0a").replace('\t', "\\x09");
        for (field, written) in [("title", written), ("detail", written), ("command", written), ("path", &name), ("summary", &written.replace('\n', " ")), ("folder", &name), ("also", written)] {
            assert_eq!(event[field], written, "{field}");
        }
        assert_eq!((&event["app"]["title"], &event["app"]["values"][0][1], &event["app"]["arguments"]), (&json!(name), &json!(written), &json!(written)));
        let file = PendingApproval { summary: "Edit a.txt\n+ harmless".into(), ..Default::default() }.event("");
        assert_eq!(file["summary"], "Edit a.txt\\x0a+ harmless", "a heading is one line");
        // A shell takes the carriage return for a part of the name, and a hard space parts no words.
        let line = PendingApproval { command: Some("cd demo\r\nrm a\u{a0}b".into()), detail: "cd demo\r\nrm a\u{a0}b".into(), ..Default::default() }.event("cd demo\r\nrm a\u{a0}b");
        assert_eq!((&line["command"], &line["detail"], line.get("partial")), (&json!("cd demo\\x0d\nrm a<U+00A0>b"), &json!("cd demo\\x0d\nrm a<U+00A0>b"), None));
        assert_eq!((event.get("partial"), ask.command.as_deref()), (None, Some(hidden)), "it is judged as it is");
    }

    #[test]
    fn the_event_says_when_the_question_has_more() {
        let ask = |detail: &str| PendingApproval { detail: detail.into(), ..Default::default() };
        let event = ask("ls").event("ls");
        assert_eq!((&event["detail"], event.get("partial")), (&json!("ls"), None));
        // A change names only its file in the log.
        let event = ask("File contents, 1 line (5 bytes)\nKEY=1").event("Write .env");
        assert_eq!((&event["detail"], &event["partial"]), (&json!("Write .env"), &json!(true)));
        let change = crate::shown_change::ShownChange { file: "a".into(), ..Default::default() };
        let asked = PendingApproval { whole_change: Some(change), ..Default::default() };
        assert_eq!((json!(asked)["whole_change"]["file"].as_str(), asked.event("").get("whole_change")), (Some("a"), None));
        let long = "é".repeat(LOGGED + 1);
        let event = ask(&long).event(&long);
        assert_eq!((event["detail"].as_str().unwrap().chars().count(), &event["partial"]), (LOGGED, &json!(true)));
    }
}
