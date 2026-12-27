//! Programs of whisper.cpp on this computer.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::engine::{About, Engine, Heard, Stop, Trouble};
use crate::languages::{for_whisper, from_whisper};
use crate::sound::wav;
use crate::whisper::{to_the_end, words};

/// What a program needs from the settings of this computer. Nothing else is handed on, because Eva
/// itself may hold keys there.
const KEEP: [&str; 9] = ["PATH", "HOME", "TMPDIR", "TEMP", "TMP", "SystemRoot", "SYSTEMROOT", "USERPROFILE", "LD_LIBRARY_PATH"];
const MOST_OUTPUT: u64 = 16 * 1024 * 1024;

/// A program without a window whose words nobody reads. The libraries beside it are found.
pub fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).env_clear();
    command.envs(KEEP.iter().filter_map(|key| Some((key, std::env::var_os(key)?))));
    if let (true, Some(folder)) = (cfg!(target_os = "linux"), program.parent()) {
        let before = std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default();
        let all = std::iter::once(folder.to_path_buf()).chain(std::env::split_paths(&before).filter(|path| !path.as_os_str().is_empty()));
        if let Ok(all) = std::env::join_paths(all) {
            command.env("LD_LIBRARY_PATH", all);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    command
}

/// `whisper-cli`. It loads the model for each piece, so it is for the end of a take only.
#[derive(Clone, Debug)]
pub struct WhisperCli {
    pub program: PathBuf,
    pub model: PathBuf,
}

/// The end of a take answers within a minute.
const LIMIT: Duration = Duration::from_secs(55);

impl WhisperCli {
    /// The sound goes to the program's standard input, never into a file. The names that may be
    /// spoken are left out: everybody on a computer can read what programs are started with.
    fn run(&self, sound: &[u8], language: &str, stop: &Stop) -> Result<Value, Trouble> {
        let mut command = command(&self.program);
        command.arg("-m").arg(&self.model).args(["-f", "-", "-l", language, "-np", "-oj"]);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|_| Trouble::Away)?;
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let ended = std::thread::scope(|scope| {
            // A program that ends early closes its input. Its answer says enough.
            scope.spawn(move || input.map(|mut input| input.write_all(sound)));
            let answer = scope.spawn(move || {
                let mut said = Vec::new();
                output.map(|output| output.take(MOST_OUTPUT).read_to_end(&mut said));
                said
            });
            let start = Instant::now();
            let ended = loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => break Ok(()),
                    Ok(Some(_)) | Err(_) => break Err(Trouble::Unclear),
                    Ok(None) if stop.is_stopped() => break Err(Trouble::Stopped),
                    Ok(None) if start.elapsed() > LIMIT => break Err(Trouble::Slow),
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                }
            };
            if ended.is_err() {
                let _ = child.kill();
                let _ = child.wait();
            }
            ended.map(|()| answer.join().unwrap_or_default())
        });
        serde_json::from_slice(&ended?).map_err(|_| Trouble::Unclear)
    }
}

impl Engine for WhisperCli {
    fn hear(&self, sound: &[i16], about: About<'_>, stop: &Stop) -> Result<Heard, Trouble> {
        let start = Instant::now();
        let first = about.known.or(about.languages.first().map(String::as_str)).ok_or(Trouble::Unclear)?;
        let mut language = if about.known.is_some() || about.languages.len() == 1 { first } else { "auto" };
        let mut said = self.run(&wav(sound), for_whisper(language).unwrap_or("auto"), stop)?;
        if language == "auto" {
            let found = said["result"]["language"].as_str().and_then(from_whisper);
            let own = about.languages.iter().find(|code| found.is_some() && for_whisper(code) == found);
            language = own.map_or(first, String::as_str);
            if own.is_none() {
                // The program does not say how likely the others are.
                said = self.run(&wav(sound), for_whisper(language).ok_or(Trouble::Unclear)?, stop)?;
            }
        }
        let mut first = Some(said);
        let text = to_the_end(sound, language, |rest| {
            let said = match first.take() {
                Some(said) => said,
                None => self.run(&wav(rest), for_whisper(language).ok_or(Trouble::Unclear)?, stop)?,
            };
            let parts = said["transcription"].as_array().ok_or(Trouble::Unclear)?;
            let end = parts.last().and_then(|part| part["offsets"]["to"].as_u64()).map(Duration::from_millis);
            Ok((words(parts.iter().filter_map(|part| part["text"].as_str()), "", language), end))
        })?;
        let language = if text.is_empty() { String::new() } else { language.into() };
        Ok(Heard { text, language, took: start.elapsed() })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A program that notes what it was started with and answers with this.
    fn program(folder: &Path, script: &str) -> WhisperCli {
        let program = folder.join("whisper-cli");
        std::fs::write(&program, format!("#!/bin/sh\necho \"$*\" >> {0}/asked\nwc -c < /dev/stdin >> {0}/bytes\n{script}\n", folder.display())).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        WhisperCli { program, model: folder.join("model.bin") }
    }

    fn hear(cli: &WhisperCli, languages: &[&str], stop: &Stop) -> Result<Heard, Trouble> {
        let (languages, hints) = (languages.iter().map(|code| code.to_string()).collect::<Vec<_>>(), ["secret-name".to_string()]);
        cli.hear(&[500; 16_000], About { languages: &languages, hints: &hints, ..About::default() }, stop)
    }

    #[test]
    fn the_sound_goes_in_and_the_words_come_out() {
        let folder = tempfile::tempdir().unwrap();
        let cli = program(folder.path(), r#"echo '{"result":{"language":"sv"},"transcription":[{"text":" Hej."},{"text":" [Musik]"},{"text":" Vi ses."}]}'"#);
        let heard = hear(&cli, &["en", "sv"], &Stop::default()).unwrap();
        assert_eq!((heard.text.as_str(), heard.language.as_str()), ("Hej. Vi ses.", "sv"));
        // Swedish was not among these, so the program is asked for the first of them.
        assert_eq!(hear(&cli, &["de", "en"], &Stop::default()).unwrap().language, "de");
        let asked = std::fs::read_to_string(folder.path().join("asked")).unwrap();
        let languages: Vec<&str> = asked.lines().map(|line| line.split(" -l ").nth(1).unwrap().split(' ').next().unwrap()).collect();
        assert_eq!(languages, ["auto", "auto", "de"]);
        assert!(asked.contains("-f - ") && !asked.contains("secret-name"), "{asked}");
        assert!(std::fs::read_to_string(folder.path().join("bytes")).unwrap().trim_start().starts_with("32044"));
    }

    #[test]
    fn a_program_that_fails_or_hangs_is_trouble() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(hear(&program(folder.path(), "exit 3"), &["en"], &Stop::default()), Err(Trouble::Unclear));
        assert_eq!(hear(&program(folder.path(), "echo words"), &["en"], &Stop::default()), Err(Trouble::Unclear));
        let hangs = program(folder.path(), "exec sleep 30");
        let stop = Stop::default();
        let start = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(150));
                stop.stop();
            });
            assert_eq!(hear(&hangs, &["en"], &stop), Err(Trouble::Stopped));
        });
        assert!(start.elapsed() < Duration::from_secs(10));
        let nowhere = WhisperCli { program: folder.path().join("none"), model: PathBuf::new() };
        assert_eq!(hear(&nowhere, &["en"], &Stop::default()), Err(Trouble::Away));
    }
}
