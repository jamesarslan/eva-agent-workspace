//! `eva-app hear` on a file that macOS has spoken itself. Nothing here uses the microphone or asks the
//! person for anything.
#![cfg(target_os = "macos")]
#![forbid(unsafe_code)]

use std::io::Write;
use std::process::{Command, Stdio};

const SAID: &str = "Please open the settings page and add a dark theme. Then run all the tests again.";
/// Why a Mac may not be able to do this: before macOS 26 a person has to allow it, and English may not
/// be there.
const NOT_HERE: [&str; 2] = ["macOS does not let Eva write down speech yet.", "This Mac does not have that language."];

#[test]
fn macos_writes_down_a_file_without_the_microphone_and_without_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("said.wav");
    let spoken = Command::new("say").args(["-v", "Samantha", "--file-format=WAVE", "--data-format=LEI16@16000", "-o"]).arg(&file).arg(SAID).output().unwrap();
    if !spoken.status.success() {
        return eprintln!("skipped, because this Mac has no English voice: {}", String::from_utf8_lossy(&spoken.stderr));
    }
    let mut app = Command::new(env!("CARGO_BIN_EXE_eva-app")).env_remove("EVA_STARTED_BY_EVA").arg("hear")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let wants = serde_json::json!({ "file": file, "language": "en", "hints": ["demo-repo"] });
    app.stdin.take().unwrap().write_all(wants.to_string().as_bytes()).unwrap();
    let heard = String::from_utf8(app.wait_with_output().unwrap().stdout).unwrap();
    if NOT_HERE.iter().any(|one| heard.starts_with(one)) {
        return eprintln!("skipped: {heard}");
    }
    let answer: serde_json::Value = serde_json::from_str(&heard).unwrap_or_else(|_| panic!("{heard}"));
    let text = answer["text"].as_str().unwrap().to_lowercase();
    assert!(["open the settings", "dark theme", "run all the tests"].iter().all(|part| text.contains(part)), "{answer}");
}
