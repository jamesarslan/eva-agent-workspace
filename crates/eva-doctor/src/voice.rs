//! Which engine writes down speech for the message box.
use std::path::Path;

use crate::checks::{parse_loopback_url, settings_in_use};
use crate::{HostEnv, Os, Row, Status};

/// The best model first. The last one comes with the setup for videos.
pub const SPEECH_MODELS: [&str; 3] = ["ggml-large-v3-turbo-q5_0.bin", "ggml-small-q5_1.bin", "ggml-base.bin"];
/// The engine for English: the folder of its library, and its model.
pub const SPEECH_ENGLISH: [&str; 2] = ["transcribe-native-0.6.0-macos-arm64-metal", "cohere-transcribe-2.0-Q5_K_M.gguf"];
const USUAL: &str = "http://127.0.0.1:4330";
const ID: &str = "voice";
const TITLE: &str = "Speaking";

/// Nobody has to speak to Eva, so this is never a warning.
pub fn check_voice(env: &dyn HostEnv) -> Row {
    let url = settings_in_use(env).and_then(|cfg| cfg.recordings).and_then(|recordings| recordings.speech_url).unwrap_or(USUAL.into());
    match parse_loopback_url(&url) {
        Some((port, path, _)) => {
            let health = format!("{}/health", path.trim_end_matches('/'));
            if env.listening(port) && env.local_text(port, &health).contains("\"ok\"") {
                return Row::ok(ID, TITLE, format!("The speech server at {url} writes down what you say."));
            }
        }
        None if !url.trim().is_empty() => {
            let detail = format!("The speech server at {url} is on another computer.");
            return Row::new(ID, TITLE, Status::Skip, detail, "See whether it answers with: eva voice");
        }
        None => {}
    }
    let speech = env.data_dir().join("speech");
    let end = if env.os() == Os::Windows { ".exe" } else { "" };
    let engine = speech.join("engine");
    let own = env.is_file(&engine.join(format!("whisper-server{end}")));
    let installed = |name: &str| {
        // A program that starts at login gets a short list of folders without Homebrew.
        env.which(name).is_some() || (env.os() != Os::Windows && ["/opt/homebrew/bin", "/usr/local/bin"].iter().any(|dir| env.is_file(&Path::new(dir).join(name))))
    };
    let model = SPEECH_MODELS.iter().find(|name| env.is_file(&speech.join(name)));
    let [library, english] = SPEECH_ENGLISH;
    let has_english = env.is_file(&speech.join(library).join("libtranscribe.dylib")) && env.is_file(&speech.join(english));
    let row = by_whisper(env, &engine, own, model, installed);
    match row.status {
        Status::Ok if has_english => Row::ok(ID, TITLE, format!("{} English goes to {english}.", row.detail)),
        _ if has_english => Row::ok(ID, TITLE, format!("Eva writes down English on this computer, with {english}.")),
        _ => row,
    }
}

fn by_whisper(env: &dyn HostEnv, engine: &Path, own: bool, model: Option<&&str>, installed: impl Fn(&str) -> bool) -> Row {
    let slow = "The processor does the work, so words take a few seconds.";
    match model {
        Some(model) if own && env.is_file(&engine.join("ggml-cuda.dll")) => Row::ok(ID, TITLE, format!("Eva writes down what you say on this computer, with {model}.")),
        Some(model) if own => Row::ok(ID, TITLE, format!("Eva writes down what you say on this computer, with {model}. {slow}")),
        Some(model) if installed("whisper-server") => Row::ok(ID, TITLE, format!("Eva writes down what you say on this computer, with whisper.cpp and {model}.")),
        Some(model) if installed("whisper-cli") => {
            Row::ok(ID, TITLE, format!("Eva writes down what you say when you stop, with whisper-cli and {model}."))
        }
        _ => Row::new(ID, TITLE, Status::Skip, "Eva cannot write down what you say yet.", "Press the microphone in the message box, or run: eva voice setup"),
    }
}
