//! The words of the menu bar item. They are the ones of the Windows tray.
use serde_json::Value;

use crate::home::Address;

/// How many waiting things the menu names.
const MOST: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Running,
    Stopped,
}

pub fn status(state: State, address: &Address) -> String {
    match state {
        State::Running => format!("Status: Running ({})", address.short()),
        State::Starting => "Status: Starting...".into(),
        State::Stopped => format!("Status: Stopped ({})", address.short()),
    }
}

/// One thing that waits for the person, and the page of Eva where it waits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub text: String,
    pub page: String,
}

/// Read the answer of `/api/this-computer/waiting`.
pub fn waiting(said: &Value) -> Vec<Waiting> {
    let rows = said["waiting"].as_array().map(Vec::as_slice).unwrap_or_default();
    let row = |row: &Value| {
        let (title, text, page) = (row["title"].as_str()?, row["text"].as_str()?, row["page"].as_str()?);
        page.starts_with("#/").then(|| Waiting { text: format!("{title}: {text}"), page: page.into() })
    };
    rows.iter().filter_map(row).take(MOST).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_menu_says_the_state_and_what_waits() {
        let address = Address::of_bind("127.0.0.1:4310").unwrap();
        assert_eq!(status(State::Running, &address), "Status: Running (127.0.0.1:4310)");
        assert_eq!(status(State::Stopped, &address), "Status: Stopped (127.0.0.1:4310)");
        let said = json!({"waiting": [
            {"title": "demo-repo", "text": "Waits for your approval.", "page": "#/work/s/ws_1"},
            {"title": "odd", "text": "x", "page": "https://example.com"}, {"title": 1},
        ]});
        assert_eq!(waiting(&said), [Waiting { text: "demo-repo: Waits for your approval.".into(), page: "#/work/s/ws_1".into() }]);
        assert!(waiting(&json!({"error": "no"})).is_empty());
        let many: Vec<_> = (0..20).map(|n| json!({"title": "Chat", "text": n.to_string(), "page": "#/chat"})).collect();
        assert_eq!(waiting(&json!({"waiting": many})).len(), MOST);
    }
}
