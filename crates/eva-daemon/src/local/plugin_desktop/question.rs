//! The question before Computer Use, asked by the Eva app of this Mac. A yes counts only from the
//! program started here: it alone reads the one-time value from its input and hands it back.
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;

use super::Action;

/// What the person reads: the title, and one sentence with what the helper can do meanwhile.
pub(super) fn words(action: &Action<'_>, model: Option<&str>) -> (String, String) {
    let (app, step) = match action {
        Action::Count(app) => (app, "count its open windows"),
        Action::Activate(app) => (app, "bring it to the front"),
    };
    let result = model.map(|model| format!("\n\nThe answer goes to {model} in this chat.")).unwrap_or_default();
    (format!("Let Eva use {app} once?"), format!("To {step}, the helper DeepSeek Computer Use may open, see and control {app} for this one step.{result}"))
}

/// Closing the question, an error and no answer within `wait` all mean no.
pub(super) async fn ask(app: &Path, title: &str, text: &str, wait: Duration) -> bool {
    let once = uuid::Uuid::new_v4().simple().to_string();
    let question = serde_json::json!({
        "once": once, "title": title, "text": text, "allow": "Allow once", "seconds": 40
    });
    let answer = async {
        let mut child = Command::new(app)
            .arg("ask")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut input = child.stdin.take()?;
        input.write_all(question.to_string().as_bytes()).await.ok()?;
        drop(input);
        child.wait_with_output().await.ok()
    };
    match timeout(wait, answer).await {
        Ok(Some(said)) => said.status.success() && String::from_utf8_lossy(&said.stdout).trim() == format!("approved {once}"),
        _ => false,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    async fn with(script: &str, wait: u64) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("eva-app");
        std::fs::write(&app, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o700)).unwrap();
        ask(&app, "Let Eva use Calculator once?", "To count its open windows.", Duration::from_secs(wait)).await
    }

    #[test]
    fn the_question_names_the_app_the_step_and_who_gets_the_answer() {
        let (title, text) = words(&Action::Count("Calculator"), Some("demo-model"));
        assert_eq!(title, "Let Eva use Calculator once?");
        assert_eq!(text, "To count its open windows, the helper DeepSeek Computer Use may open, see and control Calculator for this one step.\n\nThe answer goes to demo-model in this chat.");
        assert!(words(&Action::Activate("Notes"), None).1.starts_with("To bring it to the front, the helper"));
    }

    #[tokio::test]
    async fn only_the_value_of_this_question_means_yes() {
        let read = r#"once=$(sed 's/.*"once":"\([0-9a-f]*\)".*/\1/')"#;
        assert!(with(&format!("{read}; echo \"approved $once\""), 20).await);
        assert!(!with(&format!("{read}; echo \"approved $once\"; exit 1"), 20).await);
        assert!(!with("cat >/dev/null; echo approved", 20).await);
        assert!(!with("cat >/dev/null; echo approved 00000000000000000000000000000000", 20).await);
        assert!(!with("cat >/dev/null; echo denied", 20).await);
        assert!(!with("cat >/dev/null; sleep 30", 1).await);
        assert!(!ask(Path::new("/nowhere/eva-app"), "x", "x", Duration::from_secs(1)).await);
    }
}
