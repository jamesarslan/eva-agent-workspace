//! macOS. The Eva app shows the notification under her own name, and a click opens the page.
//! Someone who has only the terminal programs has no such app. Then `osascript` shows it, macOS
//! counts it to Script Editor, and a click opens that. So the text says where to look instead.
use std::time::Duration;

use crate::{app, line, Message, Notice, MAX_BODY, MAX_TITLE};

const SCRIPT: &str = "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run";
/// The app asks macOS once and leaves. A busy computer takes a few seconds for it.
const WAIT: Duration = Duration::from_secs(20);

pub(crate) fn notice(title: String, text: String, link: &str) -> Notice {
    let place = place(link);
    let text = line(&text, MAX_BODY - place.chars().count() - 1);
    Notice {
        program: "/usr/bin/osascript".into(),
        args: vec!["-e".into(), SCRIPT.into(), "--".into(), title, format!("{text} {place}")],
        env: vec![],
    }
}

/// Where the page of a link stands in Eva.
fn place(link: &str) -> &'static str {
    let page = link.split_once("/#/").map_or("", |(_, page)| page);
    match page.split(['/', '?']).next().unwrap_or_default() {
        "chat" => "Look in Eva under Chat.",
        "work" => "Look in Eva under Work.",
        "routines" => "Look in Eva under Routines.",
        _ => "Look in Eva.",
    }
}

/// `None` when this Mac has no Eva app. What the person said no to stays unsaid: then the app
/// shows nothing, and that is no reason to say it in another program's name.
pub(crate) fn by_app(message: &Message) -> Option<Result<(), String>> {
    let app = app::find()?;
    // macOS writes the app's name above it already.
    let title = message.title.strip_prefix("Eva · ").unwrap_or(message.title);
    let input = serde_json::json!({
        "title": line(title, MAX_TITLE), "text": line(message.text, MAX_BODY), "link": message.link,
    });
    Some(app::run(&app, "notify", &input.to_string(), WAIT).and_then(|answer| if answer.ok { Ok(()) } else { Err(answer.text) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_the_app_the_text_says_where_to_look() {
        let n = notice("Eva".into(), "Your brief is ready.".into(), "http://127.0.0.1:4310/#/routines?routine=r-1");
        assert_eq!(n.args.last().unwrap(), "Your brief is ready. Look in Eva under Routines.");
        let long = notice("Eva".into(), "word ".repeat(80), "http://127.0.0.1:4310/#/chat/eva");
        let shown = long.args.last().unwrap();
        assert!(shown.chars().count() <= MAX_BODY && shown.ends_with("… Look in Eva under Chat."), "{shown}");
        assert_eq!(place(""), "Look in Eva.");
    }
}
