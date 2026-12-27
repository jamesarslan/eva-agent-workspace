//! How long a command asks to run, in words for the person who approves it.

use serde_json::Value;
use std::time::Duration;

/// "for up to 5 minutes", when the call asks for a time of its own. `limit` is the owner's limit:
/// a command never gets more, so nothing longer is shown.
pub fn asked_time(arguments: &Value, limit: Duration) -> Option<String> {
    let asked = arguments.get("timeout_secs")?.as_u64().filter(|secs| *secs > 0)?;
    let secs = asked.min(limit.as_secs());
    let (count, unit) = if secs >= 60 && secs % 60 == 0 { (secs / 60, "minute") } else { (secs, "second") };
    let plural = if count == 1 { "" } else { "s" };
    Some(format!("for up to {count} {unit}{plural}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_time_is_said_in_whole_words_and_never_above_the_limit() {
        let said = |asked: Value| asked_time(&json!({ "timeout_secs": asked }), Duration::from_secs(600));
        assert_eq!(said(json!(1)).unwrap(), "for up to 1 second");
        assert_eq!(said(json!(60)).unwrap(), "for up to 1 minute");
        assert_eq!(said(json!(90)).unwrap(), "for up to 90 seconds");
        assert_eq!(said(json!(300)).unwrap(), "for up to 5 minutes");
        assert_eq!(said(json!(9000)).unwrap(), "for up to 10 minutes");
        assert_eq!((said(json!(0)), said(json!("300"))), (None, None));
        assert_eq!(asked_time(&json!({ "program": "make" }), Duration::from_secs(600)), None);
    }
}
