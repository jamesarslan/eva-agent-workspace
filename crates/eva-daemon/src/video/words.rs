//! The spoken words of a video as text with times: by the speech server of this person, by
//! `whisper-cli`, or by a model that hears the sound.
use super::notes::Line;
use crate::config::EvaConfig;
use crate::speech::{self, WavFile, WhisperHttp};
use eva_video::{Failed, Kit, Machine};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The speech model that Eva installs, and where it lies in the data folder.
pub(super) const MODEL: &str = "ggml-base.bin";
pub(super) const PROGRAM: &str = "whisper-cli";
/// The speech server gets the sound in pieces, in seconds. It does one request after the other, so
/// words that somebody speaks now wait for one piece at most. Whisper listens to 30 seconds at a time.
const PIECE: f64 = 28.0;
/// A piece ends at the quietest place of its last seconds.
const TAIL: f64 = 8.0;

pub(super) fn folder(dir: &Path) -> PathBuf {
    dir.join("speech")
}

/// The program and the model to write words down with, when both are here.
pub(super) fn program(machine: &dyn Machine, dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let program = machine.program(PROGRAM)?;
    let own = folder(dir).join(MODEL);
    let found = || {
        let files = std::fs::read_dir(folder(dir)).ok()?.flatten().map(|f| f.path());
        files.filter(|p| p.extension().is_some_and(|e| e == "bin")).min()
    };
    let model = if own.is_file() { own } else { found()? };
    Some((program, model))
}

fn server(cfg: &EvaConfig) -> Option<WhisperHttp> {
    let rc = &cfg.recordings;
    let server = WhisperHttp::new(&rc.speech_url, rc.speech_timeout_secs);
    server.health().ok().map(|()| server)
}

/// What on this computer writes words down, for the Plugins page.
pub(super) fn here(cfg: &EvaConfig, dir: &Path) -> Option<&'static str> {
    if server(cfg).is_some() {
        Some("speech server")
    } else {
        program(&eva_video::ThisComputer::default(), dir).map(|_| "whisper.cpp")
    }
}

/// Write the words down on this computer. `Ok(None)` when nothing here can.
pub(super) fn write_here(
    cfg: &EvaConfig, dir: &Path, machine: &dyn Machine, kit: &Kit, file: &Path, work: &Path, stop: &AtomicBool,
) -> Result<Option<(&'static str, Vec<Line>)>, Failed> {
    let (server, program) = (server(cfg), program(machine, dir));
    if server.is_none() && program.is_none() {
        return Ok(None);
    }
    let wave = kit.wave(file, work, stop)?;
    if let Some(server) = server {
        // When it fails half way, the program may still do it.
        match by_server(&server, &wave, stop) {
            Ok(lines) => return Ok(Some(("the speech server of this computer", lines))),
            Err(Failed::Stopped) => return Err(Failed::Stopped),
            Err(_) if program.is_some() => {}
            Err(e) => return Err(e),
        }
    }
    let Some((program, model)) = program else { return Ok(None) };
    let out = work.join("words");
    let args = ["-m".into(), model.into(), "-f".into(), wave.into(), "-l".into(), "auto".into(), "-np".into(), "-oj".into(), "-of".into(), out.clone().into()];
    machine.run(&program, &args, stop)?;
    let raw = std::fs::read(out.with_extension("json")).unwrap_or_default();
    Ok(Some(("whisper.cpp on this computer", of_program(&serde_json::from_slice(&raw).unwrap_or_default()))))
}

fn by_server(server: &dyn speech::Inference, wave: &Path, stop: &AtomicBool) -> Result<Vec<Line>, Failed> {
    let trouble = |_| Failed::NotDone("The speech server of this computer did not finish.".into());
    let mut sound = WavFile::open(wave).map_err(trouble)?;
    let (end, mut from, mut lines) = (sound.duration(), 0.0, Vec::new());
    while from < end {
        if stop.load(Ordering::Relaxed) {
            return Err(Failed::Stopped);
        }
        let mut to = (from + PIECE).min(end);
        let mut piece = sound.slice_wav(from, to).map_err(trouble)?;
        if to < end {
            let heard = eva_voice::sound::read_wav(&piece).unwrap_or_default();
            to = from + eva_voice::level::quiet_place(&heard, Duration::from_secs_f64(TAIL)).as_secs_f64();
            piece = sound.slice_wav(from, to).map_err(trouble)?;
        }
        let said = speech::transcribe(server, &piece).map_err(trouble)?;
        lines.extend(said.into_iter().map(|(a, b, text)| Line { start: from + a, end: from + b, text: text.trim().into() }));
        from = to;
    }
    lines.retain(|line| !line.text.is_empty());
    Ok(lines)
}

/// The file that `whisper-cli -oj` writes.
fn of_program(out: &Value) -> Vec<Line> {
    let rows = out["transcription"].as_array().into_iter().flatten();
    rows.filter_map(|row| {
        let at = |name: &str| row["offsets"][name].as_f64().map(|ms| ms / 1000.0);
        let text = row["text"].as_str()?.trim();
        (!text.is_empty()).then(|| Some(Line { start: at("from")?, end: at("to")?, text: text.into() }))?
    }).collect()
}

/// What a model is asked for when it writes the words down.
pub(super) const ASK: &str = "Write down everything that is spoken, word for word and in the language that is spoken. \
One line for each sentence, and each line starts with the time it begins as MM:SS, then a space, then the words. \
Start a line with the name or a short description of the speaker only when several people speak. \
No heading, no summary and nothing about the pictures. When nobody speaks, answer only: NOBODY SPEAKS";

/// Lines such as `01:05 Hello`, moved by `offset` seconds. A line without a time belongs to the one
/// before it.
pub(super) fn of_model(text: &str, offset: f64, end: f64) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for row in text.lines().map(|row| row.trim().trim_start_matches(['-', '*', ' '])) {
        let row = row.strip_prefix('[').map_or_else(|| row.to_string(), |rest| rest.replacen(']', "", 1));
        let (time, said) = row.split_once(' ').unwrap_or((&row, ""));
        match (super::seconds(time.trim_end_matches(['-', ':', '–'])), lines.last_mut()) {
            (Some(at), _) if time.contains(':') => {
                let said = said.trim().trim_start_matches(['-', '–']).trim();
                if !said.is_empty() {
                    lines.push(Line { start: at + offset, end: 0.0, text: said.into() });
                }
            }
            (_, Some(last)) if !row.is_empty() => {
                last.text.push(' ');
                last.text.push_str(&row);
            }
            _ => {}
        }
    }
    // Only the start is known. A line lasts until the next one, and not longer than it takes to read.
    let starts: Vec<f64> = lines.iter().map(|l| l.start).skip(1).chain([end]).collect();
    for (line, next) in lines.iter_mut().zip(starts) {
        let long = (line.text.chars().count() as f64 / 12.0).clamp(1.5, 8.0);
        line.end = if next > line.start { next.min(line.start + long) } else { line.start + long };
    }
    lines
}

pub(super) fn as_text(lines: &[Line]) -> String {
    lines.iter().map(|line| format!("{} {}\n", super::clock(line.start), line.text)).collect()
}

/// Subtitles that every player and ffmpeg read.
pub(super) fn as_srt(lines: &[Line]) -> String {
    let time = |at: f64| {
        let ms = (at.max(0.0) * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    };
    let row = |(i, line): (usize, &Line)| format!("{}\n{} --> {}\n{}\n\n", i + 1, time(line.start), time(line.end), line.text);
    lines.iter().enumerate().map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Notes how long each piece is, in tenths of a second, and hears one word in each.
    struct Heard(Mutex<Vec<usize>>);

    impl speech::Inference for Heard {
        fn infer(&self, wav: &[u8], _: &[(&str, &str)]) -> Result<Value, String> {
            self.0.lock().unwrap().push((wav.len() - 44) / 3200);
            Ok(serde_json::json!({"segments": [{"start": 1.0, "end": 2.0, "text": " word"}]}))
        }
    }

    #[test]
    fn a_long_video_goes_in_short_pieces_that_end_at_a_pause() {
        let dir = tempfile::tempdir().unwrap();
        // Speech with a pause at 22 and at 47 seconds.
        let loud = |n: usize| !(352_000..360_000).contains(&n) && !(752_000..760_000).contains(&n);
        let sound: Vec<i16> = (0..60 * 16_000).map(|n| if loud(n) { [5000, -5000][n % 2] } else { 0 }).collect();
        let wave = dir.path().join("a.wav");
        std::fs::write(&wave, eva_voice::sound::wav(&sound)).unwrap();
        let heard = Heard(Mutex::default());
        let lines = by_server(&heard, &wave, &AtomicBool::new(false)).unwrap();
        let pieces = heard.0.into_inner().unwrap();
        assert!(pieces.len() == 3 && (220..=226).contains(&pieces[0]) && (246..=254).contains(&pieces[1]), "{pieces:?}");
        assert!((lines[1].start - (pieces[0] as f64 / 10.0 + 1.0)).abs() < 0.2, "times are those of the video: {lines:?}");
        assert!((595..=600).contains(&pieces.iter().sum::<usize>()), "{pieces:?}");
    }
}
