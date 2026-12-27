//! Shows the events of a turn as plain lines.

use super::shown::Shown;
use crate::{plural, Style};
use eva_harness::{HarnessEvent, StopReason, TodoItem, TodoStatus};
use eva_tui::{clean, Cleaner};
use std::io::{self, IsTerminal, Write};

/// Where the events of a turn go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    /// Everything on standard output, for a person at a terminal.
    Screen,
    /// What happens on standard error. Standard output is kept for the answer.
    Aside,
    /// One JSON object per event on standard output.
    Events,
}

impl View {
    pub(super) fn event(self, event: &HarnessEvent) -> io::Result<()> {
        line(event).map_or(Ok(()), |line| crate::out_line(&line))
    }

    /// A plain message that belongs to no turn, such as a retry of the model service.
    pub(super) fn note(self, message: &str) -> io::Result<()> {
        let event = HarnessEvent::Warning { message: message.to_string() };
        match self {
            Self::Events => self.event(&event),
            Self::Screen | Self::Aside => Progress::new(self, false).show(&event),
        }
    }
}

/// The event as scripts read it. What a step did to a file is for the saved chat and for a person.
fn line(event: &HarnessEvent) -> Option<String> {
    let HarnessEvent::ToolFinished { .. } = event else { return serde_json::to_string(event).ok() };
    let mut event = event.clone();
    if let HarnessEvent::ToolFinished { change, code, .. } = &mut event {
        (*change, *code) = (None, None);
    }
    serde_json::to_string(&event).ok()
}

pub(super) struct Progress {
    view: View,
    /// A person at a terminal sees the run the way a chat looks.
    shown: Option<Shown>,
    out: Box<dyn Write>,
    style: Style,
    show_thinking: bool,
    /// Text of the reply that is running. In [`View::Aside`] it waits here, because it may be the
    /// answer, and that goes to standard output.
    held: String,
    /// What is held belongs to a reply that broke off. It counts only when no other one comes.
    held_is_old: bool,
    at_line_start: bool,
    in_thinking: bool,
    /// What a model or a tool says must not steer the terminal.
    cleaner: Cleaner,
}

impl Progress {
    pub(super) fn new(view: View, show_thinking: bool) -> Self {
        let (out, terminal): (Box<dyn Write>, bool) = match view {
            View::Aside => (Box::new(io::stderr()), io::stderr().is_terminal()),
            View::Screen | View::Events => (Box::new(io::stdout()), io::stdout().is_terminal()),
        };
        Self::to(out, view, Style { color: eva_tui::colour_on(terminal) }, show_thinking)
    }

    /// The run has the terminal for itself.
    pub(super) fn drawn(shown: Shown) -> Self {
        Self { shown: Some(shown), ..Self::new(View::Screen, false) }
    }

    pub(super) fn begin(&mut self) {
        if let Some(shown) = &mut self.shown {
            shown.begin();
        }
    }

    /// The turn is over. `worked` is false when it broke off with an error.
    pub(super) fn end(&mut self, worked: bool) {
        if let Some(shown) = &mut self.shown {
            shown.end(worked);
        }
    }

    /// Something between two turns.
    pub(super) fn note(&self, message: &str) -> io::Result<()> {
        match &self.shown {
            Some(shown) => {
                shown.note(message);
                Ok(())
            }
            None => self.view.note(message),
        }
    }

    fn to(out: Box<dyn Write>, view: View, style: Style, show_thinking: bool) -> Self {
        Self { view, shown: None, out, style, show_thinking, held: String::new(), held_is_old: false, at_line_start: true, in_thinking: false, cleaner: Cleaner::with_tabs() }
    }

    pub(super) fn show(&mut self, event: &HarnessEvent) -> io::Result<()> {
        self.show_with_refusals(event, 0)
    }

    pub(super) fn show_with_refusals(&mut self, event: &HarnessEvent, refused: usize) -> io::Result<()> {
        let style = self.style;
        if let Some(shown) = &mut self.shown {
            shown.event(event);
            return Ok(());
        }
        match event {
            _ if self.view == View::Events => self.view.event(event),
            HarnessEvent::ThinkingDelta { text } => self.thinking(text),
            HarnessEvent::TextDelta { text } if self.view == View::Aside => {
                self.forget_old();
                self.held.push_str(text);
                Ok(())
            }
            HarnessEvent::TextDelta { text } => self.text(text),
            HarnessEvent::ModelRetrying { message, .. } => {
                self.held_is_old = true;
                self.line(&style.dim(&clean(message)))
            }
            HarnessEvent::ModelWorking { message, .. } => self.line(&style.dim(&clean(message))),
            HarnessEvent::ToolStarted { name, summary, .. } => {
                self.forget_old();
                self.show_held()?;
                self.line(&style.dim(&super::step_begins(name, summary)))
            }
            HarnessEvent::ToolFinished { name, ok, summary, .. } => {
                let mark = if *ok { style.green("[ok]") } else { style.red("[fail]") };
                self.line(&format!("{mark} {}", super::step_is_over(name, summary)))
            }
            HarnessEvent::ContextCompacted { tokens_before, tokens_after, .. } => self.line(&style.dim(&format!(
                "Made room in the conversation: about {tokens_before} tokens down to {tokens_after}."
            ))),
            HarnessEvent::ContextWindowLowered { previous_window, new_window, .. } => self.line(&style.dim(&format!(
                "The model holds less than expected: now counting on {new_window} tokens instead of {previous_window}."
            ))),
            HarnessEvent::Warning { message } => self.line(&style.dim(&format!("Note: {}", clean(message)))),
            HarnessEvent::QuestionsPending { batch } => {
                let title = batch.title.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let count = plural(batch.questions.len(), "question", "questions");
                self.line(&style.dim(&format!("{} ({count})", clean(title.unwrap_or("Clarifying questions")))))
            }
            HarnessEvent::QuestionsAnswered { response } if response.cancelled => {
                self.line(&style.dim("Questions skipped."))
            }
            HarnessEvent::QuestionsAnswered { response } => {
                self.line(&style.dim(&format!("Recorded {}.", plural(response.answers.len(), "answer", "answers"))))
            }
            HarnessEvent::TodoUpdated { items } => {
                todo_lines(items, &style).iter().try_for_each(|line| self.line(line))
            }
            HarnessEvent::TurnFinished { reason, steps } => {
                self.line(&style.dim(&finished_with_refusals(reason, *steps, refused)))
            }
        }
    }

    fn forget_old(&mut self) {
        if std::mem::take(&mut self.held_is_old) {
            self.held.clear();
        }
    }

    /// Show the text that waited, because it is not the answer.
    pub(super) fn show_held(&mut self) -> io::Result<()> {
        let held = std::mem::take(&mut self.held);
        self.text(&held)?;
        self.end_line()
    }

    fn thinking(&mut self, text: &str) -> io::Result<()> {
        if !self.show_thinking || text.is_empty() {
            return Ok(());
        }
        if !self.in_thinking {
            self.line(&self.style.dim("Thinking:"))?;
            self.in_thinking = true;
        }
        let text = self.cleaner.push(text);
        self.said(&text, true)
    }

    fn text(&mut self, text: &str) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        if self.in_thinking {
            self.end_line()?;
        }
        let text = self.cleaner.push(text);
        self.said(&text, false)
    }

    fn said(&mut self, text: &str, dim: bool) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.write(&if dim { self.style.dim(text) } else { text.to_string() })?;
        self.at_line_start = text.ends_with('\n');
        Ok(())
    }

    /// One whole line, on a line of its own.
    fn line(&mut self, line: &str) -> io::Result<()> {
        self.end_line()?;
        self.write(&format!("{line}\n"))
    }

    fn end_line(&mut self) -> io::Result<()> {
        // A sequence that never ended is text.
        let rest = self.cleaner.finish();
        let dim = std::mem::take(&mut self.in_thinking);
        self.said(&rest, dim)?;
        if std::mem::replace(&mut self.at_line_start, true) {
            return Ok(());
        }
        self.write("\n")
    }

    fn write(&mut self, text: &str) -> io::Result<()> {
        self.out.write_all(text.as_bytes())?;
        self.out.flush()
    }
}

fn todo_lines(items: &[TodoItem], style: &Style) -> Vec<String> {
    if items.is_empty() {
        return vec![style.dim("Tasks cleared.")];
    }
    let done = items.iter().filter(|i| i.status == TodoStatus::Done).count();
    let mut lines = vec![style.dim(&format!("Tasks ({done}/{}):", items.len()))];
    lines.extend(items.iter().map(|item| match item.status {
        TodoStatus::Pending => format!("  [ ] {}", clean(&item.title)),
        TodoStatus::InProgress => format!("  {} {}", style.yellow("[>]"), clean(&item.title)),
        TodoStatus::Done => format!("  {} {}", style.green("[x]"), clean(&item.title)),
        TodoStatus::Skipped => style.dim(&format!("  [-] {}", clean(&item.title))),
    }));
    lines
}

pub(super) fn finished(reason: &StopReason, steps: usize) -> String {
    finished_with_refusals(reason, steps, 0)
}

pub(super) fn finished_with_refusals(reason: &StopReason, steps: usize, refused: usize) -> String {
    let steps = plural(steps, "step", "steps");
    match reason {
        StopReason::Completed if refused > 0 => {
            format!("Ended after {steps}: {} not allowed.", plural(refused, "step", "steps"))
        }
        StopReason::Completed => format!("Done in {steps}."),
        StopReason::MaxSteps => format!("Stopped at the step limit after {steps}."),
        StopReason::NoProgress => format!("Stopped after {steps}: the last ones made no progress."),
        StopReason::Cancelled => "Stopped by you.".to_string(),
        StopReason::LengthLimit => format!("Stopped at the output length limit after {steps}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Paper(Arc<Mutex<Vec<u8>>>);

    impl Write for Paper {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn shown(view: View, thinking: bool, events: &[HarnessEvent]) -> String {
        let paper = Paper::default();
        let mut progress = Progress::to(Box::new(paper.clone()), view, Style::plain(), thinking);
        events.iter().for_each(|event| progress.show(event).unwrap());
        let bytes = paper.0.lock().unwrap().clone();
        String::from_utf8(bytes).unwrap()
    }

    fn a_turn() -> Vec<HarnessEvent> {
        let text = |text: &str| HarnessEvent::TextDelta { text: text.into() };
        vec![
            HarnessEvent::ThinkingDelta { text: "first the note".into() },
            text("Let me "),
            text("look."),
            HarnessEvent::ToolStarted { tool_call_id: "1".into(), name: "read_file".into(), summary: "Reading note.txt".into() },
            HarnessEvent::ToolFinished { tool_call_id: "1".into(), name: "read_file".into(), ok: true, summary: "3 lines".into(), change: None, code: None },
            text("It says hello."),
            HarnessEvent::TurnFinished { reason: StopReason::Completed, steps: 2 },
        ]
    }

    #[test]
    fn a_person_sees_the_whole_turn_in_order() {
        assert_eq!(
            shown(View::Screen, true, &a_turn()),
            "Thinking:\nfirst the note\nLet me look.\nReading note.txt\n[ok] 3 lines\nIt says hello.\nDone in 2 steps.\n"
        );
        assert!(!shown(View::Screen, false, &a_turn()).contains("first the note"));
    }

    #[test]
    fn beside_the_answer_only_text_from_before_a_step_is_shown() {
        assert_eq!(
            shown(View::Aside, false, &a_turn()),
            "Let me look.\nReading note.txt\n[ok] 3 lines\nDone in 2 steps.\n"
        );
    }

    #[test]
    fn what_a_model_and_a_tool_say_does_not_steer_the_terminal() {
        let text = |text: &str| HarnessEvent::TextDelta { text: text.into() };
        let summary = "\x1b[2JRan it\x1b]0;TAKEN\x07".to_string();
        let events = [
            text("one\ttwo \x1b]52;c;Zm"), text("9v\x07three \x1b"), text("[31mfour\n"),
            HarnessEvent::ToolStarted { tool_call_id: "1".into(), name: "try_it".into(), summary: summary.clone() },
            HarnessEvent::ToolFinished { tool_call_id: "1".into(), name: "try_it".into(), ok: true, summary, change: None, code: None },
        ];
        for view in [View::Screen, View::Aside] {
            let shown = shown(view, true, &events);
            assert!(shown.starts_with("one\ttwo three four\n") && shown.ends_with("[ok] Ran it\n"), "{shown:?}");
            assert!(!shown.contains(['\x1b', '\x07']), "{shown:?}");
            assert!(shown.contains("\nRunning try_it: \\x1b[2JRan it\\x1b]0;TAKEN\\x07\n"), "a step that begins hides nothing: {shown:?}");
        }
        // The space in the name of a Mac's screenshot stays a space.
        let name = "Reading Screenshot 9.41\u{202f}PM.png";
        let read = HarnessEvent::ToolStarted { tool_call_id: "1".into(), name: "read_file".into(), summary: name.into() };
        assert_eq!(shown(View::Screen, false, &[read]), format!("{name}\n"));
        // A command is whole in both rows, also behind the start of a sequence.
        let command = "echo safe #\x1b[99999 && touch HIDDEN";
        let events = [
            HarnessEvent::ToolStarted { tool_call_id: "1".into(), name: "run_command".into(), summary: format!("Running {command}") },
            HarnessEvent::ToolFinished { tool_call_id: "1".into(), name: "run_command".into(), ok: true, summary: format!("Ran {command}"), change: None, code: None },
        ];
        let whole = "echo safe #\\x1b[99999 && touch HIDDEN";
        assert_eq!(shown(View::Screen, false, &events), format!("Running {whole}\n[ok] Ran {whole}\n"));
        // What only looks like the start of a sequence is still said, before what comes next.
        let end = HarnessEvent::TurnFinished { reason: StopReason::Completed, steps: 1 };
        let thought = HarnessEvent::ThinkingDelta { text: "so \x1b]then".into() };
        assert_eq!(shown(View::Screen, true, &[thought, text("see \x1b]this"), end]), "Thinking:\nso then\nsee this\nDone in 1 step.\n");
    }

    #[test]
    fn a_script_reads_the_same_events_as_before() {
        let change = Some(eva_harness::Change { path: "notes.txt".into(), added: 1, ..Default::default() });
        let event = HarnessEvent::ToolFinished { tool_call_id: "1".into(), name: "write_file".into(), ok: true, summary: "wrote notes.txt".into(), change, code: Some(3) };
        assert_eq!(line(&event).unwrap(), r#"{"type":"tool_finished","tool_call_id":"1","name":"write_file","ok":true,"summary":"wrote notes.txt"}"#);
    }

    #[test]
    fn a_long_thought_shows_that_it_goes_on() {
        let minute = |minute: u64| HarnessEvent::ModelWorking { seconds: minute * 60, begun: true, message: format!("Still thinking, {minute} minutes") };
        for view in [View::Screen, View::Aside] {
            assert_eq!(shown(view, false, &[minute(2), minute(3)]), "Still thinking, 2 minutes\nStill thinking, 3 minutes\n");
        }
        assert_eq!(serde_json::to_value(minute(3)).unwrap(), serde_json::json!({
            "type": "model_working", "seconds": 180, "begun": true, "message": "Still thinking, 3 minutes"
        }), "a line of stream-json");
    }

    #[test]
    fn turn_finished_messages_read_naturally() {
        assert_eq!(finished(&StopReason::Completed, 1), "Done in 1 step.");
        assert_eq!(finished(&StopReason::Completed, 7), "Done in 7 steps.");
        assert_eq!(finished_with_refusals(&StopReason::Completed, 2, 1), "Ended after 2 steps: 1 step not allowed.");
        assert_eq!(finished_with_refusals(&StopReason::Completed, 4, 2), "Ended after 4 steps: 2 steps not allowed.");
        assert_eq!(finished_with_refusals(&StopReason::MaxSteps, 2, 1), "Stopped at the step limit after 2 steps.");
        assert_eq!(finished(&StopReason::MaxSteps, 20), "Stopped at the step limit after 20 steps.");
        assert_eq!(finished(&StopReason::NoProgress, 15), "Stopped after 15 steps: the last ones made no progress.");
        assert_eq!(finished(&StopReason::Cancelled, 3), "Stopped by you.");
        assert_eq!(finished(&StopReason::LengthLimit, 1), "Stopped at the output length limit after 1 step.");
    }

    #[test]
    fn progress_does_not_claim_done_when_a_step_was_refused() {
        let paper = Paper::default();
        let mut progress = Progress::to(Box::new(paper.clone()), View::Aside, Style::plain(), false);
        let events = [
            HarnessEvent::ToolStarted { tool_call_id: "1".into(), name: "write_file".into(), summary: "Writing out.txt".into() },
            HarnessEvent::ToolFinished { tool_call_id: "1".into(), name: "write_file".into(), ok: false, summary: "Skipped writing out.txt: not allowed here".into(), change: None, code: None },
            HarnessEvent::TurnFinished { reason: StopReason::Completed, steps: 2 },
        ];
        for event in &events {
            progress.show_with_refusals(event, 1).unwrap();
        }
        let printed = String::from_utf8(paper.0.lock().unwrap().clone()).unwrap();
        assert!(printed.contains("Ended after 2 steps: 1 step not allowed.\n"), "{printed:?}");
        assert!(!printed.to_ascii_lowercase().contains("done"), "{printed:?}");
    }

    #[test]
    fn todo_lines_show_counts_and_statuses() {
        assert_eq!(todo_lines(&[], &Style::plain()), ["Tasks cleared."]);
        let item = |title: &str, status| TodoItem { id: title.into(), title: title.into(), status };
        let items = [
            item("Read AGENTS.md", TodoStatus::Done),
            item("Wire CLI commands", TodoStatus::InProgress),
            item("Run tests", TodoStatus::Pending),
            item("Skip legacy path", TodoStatus::Skipped),
        ];
        assert_eq!(
            todo_lines(&items, &Style::plain()),
            ["Tasks (1/4):", "  [x] Read AGENTS.md", "  [>] Wire CLI commands", "  [ ] Run tests", "  [-] Skip legacy path"]
        );
    }
}
