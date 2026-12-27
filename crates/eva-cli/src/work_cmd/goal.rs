//! What Eva Native does by itself, in words for the terminal: a round that follows, the report about
//! a goal, and the next steps under an answer.
use super::str_of;
use serde_json::Value;

/// The lines for one `status` event. Empty when it is about something else.
pub(super) fn lines(what: &Value) -> Vec<String> {
    let texts = |list: &Value| -> Vec<String> { list.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect() };
    let mut lines = Vec::new();
    match str_of(what, &["state"]) {
        "going_on" => lines.push(str_of(what, &["text"]).to_string()),
        "next_steps" => lines.extend(texts(&what["steps"]).into_iter().map(|step| format!("Next: {step}"))),
        "goal" => {
            lines.push(str_of(what, &["text"]).to_string());
            let report = &what["goal"]["report"];
            if report.is_object() {
                lines.push(format!("{} {}", if report["reached"] == true { "Goal reached." } else { "Not finished." }, str_of(report, &["why"])));
                for task in report["done"].as_array().into_iter().flatten() {
                    let proof = str_of(task, &["proof"]);
                    let checked = if proof.is_empty() { String::new() } else { format!(" (checked with {proof})") };
                    lines.push(format!("Done: {}{checked}", str_of(task, &["title"])));
                }
                for (label, key) in [("Open", "open"), ("Left out", "left_out"), ("Waits for your answer", "unanswered")] {
                    lines.extend(texts(&report[key]).into_iter().map(|title| format!("{label}: {title}")));
                }
            }
        }
        _ => {}
    }
    lines.retain(|line| !line.is_empty());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_goal_and_the_next_steps_read_as_plain_lines() {
        assert_eq!(lines(&json!({"state": "goal", "text": "Persistent is on.", "goal": {"report": null}})), ["Persistent is on."]);
        let report = json!({"reached": false, "why": "The time is over.", "done": [{"title": "Fix the sum", "proof": "cargo test"}],
            "open": ["Write the guide"], "left_out": [], "unanswered": ["Which port?"]});
        assert_eq!(
            lines(&json!({"state": "goal", "goal": {"report": report}})),
            ["Not finished. The time is over.", "Done: Fix the sum (checked with cargo test)", "Open: Write the guide", "Waits for your answer: Which port?"]
        );
        assert_eq!(lines(&json!({"state": "next_steps", "steps": ["Commit it"]})), ["Next: Commit it"]);
        assert!(lines(&json!({"state": "routing", "text": "Using a model"})).is_empty());
    }
}
