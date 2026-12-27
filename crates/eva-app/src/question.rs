//! A question that only the person at this Mac can answer, for example before Computer Use.
//! The service that asks makes up a one-time value and hands it over on the standard input. Only
//! the app that it started knows it, so only that app can say yes.
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Question {
    pub once: String,
    pub title: String,
    pub text: String,
    /// The word on the button that says yes.
    pub allow: String,
    pub seconds: u64,
}

impl Question {
    pub fn read(text: &str) -> Result<Self, String> {
        let question: Self = serde_json::from_str(text).map_err(|_| "This is no question of Eva.")?;
        let complete = question.once.len() >= 16 && !question.title.is_empty() && !question.allow.is_empty() && (1..=120).contains(&question.seconds);
        complete.then_some(question).ok_or_else(|| "This question is not complete.".into())
    }

    /// Only the yes carries the value. A no, a closed window and a late answer carry nothing.
    pub fn answer(&self, yes: bool) -> String {
        if yes { format!("approved {}", self.once) } else { "denied".into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_yes_carries_the_value() {
        let text = r#"{"once":"0123456789abcdef","title":"Computer Use","text":"Count windows","allow":"Allow once","seconds":40}"#;
        let question = Question::read(text).unwrap();
        assert_eq!(question.answer(true), "approved 0123456789abcdef");
        assert_eq!(question.answer(false), "denied");
        assert!(Question::read(&text.replace("0123456789abcdef", "")).is_err());
        assert!(Question::read(&text.replace("40", "4000")).is_err());
        assert!(Question::read("approved").is_err());
    }
}
