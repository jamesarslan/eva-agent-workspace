//! Mixed-language speech-to-text pipeline: a faithful Rust port of `~/eva-speech/reference_pipeline.py`
//! (the executable spec), talking to the local whisper.cpp server (`eva-speech.service`).
//!
//!   normalise (ffmpeg -> 16 kHz mono s16 wav) -> pauses from a 100 ms loudness envelope
//!   -> utterances cut at pauses (<= 28 s) -> language per utterance (uncertain keeps the previous one)
//!   -> merge same-language neighbours into <= 28 s chunks -> transcribe each chunk in its language
//!   (decode in every candidate language when detection was unsure, keep the most probable decode)
//!   -> absolute timestamps.
//!
//! Every constant and rule mirrors the Python script; the only additions are a progress/cancel callback
//! and a per-chunk checkpoint so an interrupted daemon resumes instead of starting over.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const SR: u32 = 16_000;
pub const FRAME_S: f64 = 0.1;
pub const PAUSE_MIN_S: f64 = 0.3;
pub const MIN_PIECE_S: f64 = 2.5;
pub const MAX_CHUNK_S: f64 = 28.0;
pub const STICKY_BELOW: f64 = 0.80;
pub const STICKY_MIN: f64 = 0.10;
pub const CONFIDENT: f64 = 0.95;
pub const ALT_MIN: f64 = 0.05;
/// Bumped whenever the plan/merge rules change, so an old checkpoint is never reused.
pub const PIPELINE_VERSION: u32 = 1;

/// Whisper language codes (whisper.cpp `g_lang`). An unknown code is silently treated as `auto` by
/// the server, so every code is validated against this list before it is sent.
pub const WHISPER_LANGS: &[(&str, &str)] = &[
    ("en", "English"), ("zh", "Chinese"), ("de", "German"), ("es", "Spanish"), ("ru", "Russian"), ("ko", "Korean"),
    ("fr", "French"), ("ja", "Japanese"), ("pt", "Portuguese"), ("tr", "Turkish"), ("pl", "Polish"), ("ca", "Catalan"),
    ("nl", "Dutch"), ("ar", "Arabic"), ("sv", "Swedish"), ("it", "Italian"), ("id", "Indonesian"), ("hi", "Hindi"),
    ("fi", "Finnish"), ("vi", "Vietnamese"), ("he", "Hebrew"), ("uk", "Ukrainian"), ("el", "Greek"), ("ms", "Malay"),
    ("cs", "Czech"), ("ro", "Romanian"), ("da", "Danish"), ("hu", "Hungarian"), ("ta", "Tamil"), ("no", "Norwegian"),
    ("th", "Thai"), ("ur", "Urdu"), ("hr", "Croatian"), ("bg", "Bulgarian"), ("lt", "Lithuanian"), ("la", "Latin"),
    ("mi", "Maori"), ("ml", "Malayalam"), ("cy", "Welsh"), ("sk", "Slovak"), ("te", "Telugu"), ("fa", "Persian"),
    ("lv", "Latvian"), ("bn", "Bengali"), ("sr", "Serbian"), ("az", "Azerbaijani"), ("sl", "Slovenian"), ("kn", "Kannada"),
    ("et", "Estonian"), ("mk", "Macedonian"), ("br", "Breton"), ("eu", "Basque"), ("is", "Icelandic"), ("hy", "Armenian"),
    ("ne", "Nepali"), ("mn", "Mongolian"), ("bs", "Bosnian"), ("kk", "Kazakh"), ("sq", "Albanian"), ("sw", "Swahili"),
    ("gl", "Galician"), ("mr", "Marathi"), ("pa", "Punjabi"), ("si", "Sinhala"), ("km", "Khmer"), ("sn", "Shona"),
    ("yo", "Yoruba"), ("so", "Somali"), ("af", "Afrikaans"), ("oc", "Occitan"), ("ka", "Georgian"), ("be", "Belarusian"),
    ("tg", "Tajik"), ("sd", "Sindhi"), ("gu", "Gujarati"), ("am", "Amharic"), ("yi", "Yiddish"), ("lo", "Lao"),
    ("uz", "Uzbek"), ("fo", "Faroese"), ("ht", "Haitian Creole"), ("ps", "Pashto"), ("tk", "Turkmen"), ("nn", "Nynorsk"),
    ("mt", "Maltese"), ("sa", "Sanskrit"), ("lb", "Luxembourgish"), ("my", "Myanmar"), ("bo", "Tibetan"), ("tl", "Tagalog"),
    ("mg", "Malagasy"), ("as", "Assamese"), ("tt", "Tatar"), ("haw", "Hawaiian"), ("ln", "Lingala"), ("ha", "Hausa"),
    ("ba", "Bashkir"), ("jw", "Javanese"), ("su", "Sundanese"), ("yue", "Cantonese"),
];

pub fn is_valid_lang(code: &str) -> bool {
    code == "auto" || WHISPER_LANGS.iter().any(|(c, _)| *c == code)
}

pub fn lang_name(code: &str) -> String {
    WHISPER_LANGS.iter().find(|(c, _)| *c == code).map(|(_, n)| n.to_string()).unwrap_or_else(|| code.to_string())
}

// ------------------------------------------------------------------------------------------------
// Results
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub lang: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LangShare {
    pub code: String,
    pub share: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transcript {
    pub duration_s: f64,
    pub languages: Vec<LangShare>,
    pub segments: Vec<Segment>,
    pub text: String,
    /// Pipeline bookkeeping (utterances, chunks, extra decodes, wall time): not part of the transcript.
    pub stats: Value,
}

#[derive(Debug)]
pub enum SpeechError {
    /// The speech service could not be reached (connection refused, DNS, timeout): transient, retry later.
    Unreachable(String),
    /// The speech service answered with an error status or unreadable JSON.
    Service(String),
    /// ffmpeg could not read/convert the audio: the recording itself is the problem.
    Ffmpeg(String),
    /// Local IO (disk) problem.
    Io(String),
    /// The caller asked to stop (recording deleted or re-queued).
    Cancelled,
}

impl std::fmt::Display for SpeechError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(e) => write!(f, "speech service unreachable: {e}"),
            Self::Service(e) => write!(f, "speech service error: {e}"),
            Self::Ffmpeg(e) => write!(f, "ffmpeg: {e}"),
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Cancelled => write!(f, "cancelled"),
        }
    }
}

// ------------------------------------------------------------------------------------------------
// ffmpeg: normalise + loudness envelope
// ------------------------------------------------------------------------------------------------

fn short_err(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    let t = s.trim();
    let last: Vec<&str> = t.lines().rev().take(3).collect();
    let joined = last.into_iter().rev().collect::<Vec<_>>().join(" | ");
    joined.chars().take(400).collect()
}

/// Any ffmpeg-readable input (m4a/aac, wav, mp3, caf, ...) -> 16 kHz mono 16-bit wav.
pub fn normalise(src: &Path, dst: &Path) -> Result<(), SpeechError> {
    let mut cmd = Command::new("ffmpeg");
    crate::hide_console_window(&mut cmd);
    let out = cmd
        .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
        .arg(src)
        .args(["-vn", "-ac", "1", "-ar", &SR.to_string(), "-c:a", "pcm_s16le"])
        .arg(dst)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| SpeechError::Ffmpeg(format!("could not start ffmpeg: {e}")))?;
    if !out.status.success() {
        // Server paths stay on the server: the client sees ffmpeg's reason only.
        let why = short_err(&out.stderr).replace(&src.display().to_string(), "<audio>");
        return Err(SpeechError::Ffmpeg(format!("could not decode the audio ({why})")));
    }
    Ok(())
}

/// Parse the `ametadata=mode=print` output into per-frame RMS levels in dB (floored at -90).
pub fn parse_rms_levels(out: &str) -> Vec<f64> {
    let key = "RMS_level=";
    let mut v = Vec::new();
    let mut rest = out;
    while let Some(i) = rest.find(key) {
        let after = &rest[i + key.len()..];
        let tok: String = after.chars().take_while(|c| !c.is_whitespace()).collect();
        let val = match tok.as_str() {
            "-inf" | "inf" | "nan" => -90.0,
            t => t.parse::<f64>().map(|x| x.max(-90.0)).unwrap_or(-90.0),
        };
        v.push(val);
        rest = &after[tok.len()..];
    }
    v
}

/// [(start, end)] of pauses from per-frame loudness. The threshold adapts to the recording: 30 % of
/// the way from the noise floor (10th percentile) to speech level (90th percentile).
pub fn pauses_from_levels(db: &[f64]) -> Vec<(f64, f64)> {
    if db.is_empty() {
        return Vec::new();
    }
    let mut srt = db.to_vec();
    srt.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = srt.len();
    let (floor, speech) = (srt[n / 10], srt[n * 9 / 10]);
    let thr = floor + 0.3 * (speech - floor);
    let mut quiet: Vec<bool> = db.iter().map(|d| *d < thr).collect();
    quiet.push(false);
    let mut pauses = Vec::new();
    let mut run_start: Option<usize> = None;
    for (i, q) in quiet.iter().enumerate() {
        match (q, run_start) {
            (true, None) => run_start = Some(i),
            (false, Some(s)) => {
                if (i - s) as f64 * FRAME_S >= PAUSE_MIN_S {
                    pauses.push((s as f64 * FRAME_S, i as f64 * FRAME_S));
                }
                run_start = None;
            }
            _ => {}
        }
    }
    pauses
}

pub fn find_pauses(wav_path: &Path) -> Result<Vec<(f64, f64)>, SpeechError> {
    let af = format!(
        "asetnsamples=n={},astats=metadata=1:reset=1:measure_overall=RMS_level:measure_perchannel=none,ametadata=mode=print:key=lavfi.astats.Overall.RMS_level:file=-",
        (SR as f64 * FRAME_S) as u32
    );
    let mut cmd = Command::new("ffmpeg");
    crate::hide_console_window(&mut cmd);
    let out = cmd
        .args(["-nostdin", "-loglevel", "error", "-i"])
        .arg(wav_path)
        .args(["-af", &af, "-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| SpeechError::Ffmpeg(format!("could not start ffmpeg: {e}")))?;
    if !out.status.success() {
        return Err(SpeechError::Ffmpeg(format!("loudness analysis failed ({})", short_err(&out.stderr))));
    }
    Ok(pauses_from_levels(&parse_rms_levels(&String::from_utf8_lossy(&out.stdout))))
}

/// Cut at the first pause after MIN_PIECE_S; with no pause before MAX_CHUNK_S, cut at MAX_CHUNK_S
/// (the reference's "longest pause" fallback never triggers: any pause in the window is taken first).
pub fn split_utterances(duration: f64, pauses: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut pieces: Vec<(f64, f64)> = Vec::new();
    let mut start = 0.0;
    while duration - start > MIN_PIECE_S {
        let first = pauses.iter().find(|(s, e)| {
            let mid = (s + e) / 2.0;
            start + MIN_PIECE_S <= mid && mid <= start + MAX_CHUNK_S
        });
        let cut = match first {
            None => {
                if duration - start <= MAX_CHUNK_S {
                    break;
                }
                start + MAX_CHUNK_S
            }
            Some((s, e)) => (s + e) / 2.0,
        };
        pieces.push((start, cut));
        start = cut;
    }
    if !pieces.is_empty() && duration - start < MIN_PIECE_S {
        let last = pieces.len() - 1;
        pieces[last].1 = duration; // a short tail joins the last utterance
    } else if duration - start > 0.05 {
        pieces.push((start, duration));
    }
    pieces
}

/// Seconds of pause overlapping [p0, p1].
pub fn quiet_overlap(pauses: &[(f64, f64)], p0: f64, p1: f64) -> f64 {
    pauses.iter().map(|(s, e)| (e.min(p1) - s.max(p0)).max(0.0)).sum()
}

// ------------------------------------------------------------------------------------------------
// WAV access (no full load into memory: a 2 h recording is 230 MB of PCM)
// ------------------------------------------------------------------------------------------------

pub struct WavFile {
    file: File,
    data_offset: u64,
    /// Number of 16-bit mono frames.
    pub frames: u64,
}

impl WavFile {
    pub fn open(path: &Path) -> Result<Self, SpeechError> {
        let mut file = File::open(path).map_err(|e| SpeechError::Io(format!("open {}: {e}", path.display())))?;
        let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut hdr = [0u8; 12];
        file.read_exact(&mut hdr).map_err(|e| SpeechError::Ffmpeg(format!("normalised wav too short: {e}")))?;
        if &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WAVE" {
            return Err(SpeechError::Ffmpeg("normalised file is not a WAV".into()));
        }
        let mut pos = 12u64;
        let mut fmt_ok = false;
        loop {
            let mut ch = [0u8; 8];
            if file.read_exact(&mut ch).is_err() {
                return Err(SpeechError::Ffmpeg("WAV has no data chunk".into()));
            }
            let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
            pos += 8;
            if &ch[0..4] == b"fmt " {
                let mut f = vec![0u8; size.min(64) as usize];
                file.read_exact(&mut f).map_err(|e| SpeechError::Ffmpeg(format!("bad fmt chunk: {e}")))?;
                let channels = u16::from_le_bytes([f[2], f[3]]);
                let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                let bits = u16::from_le_bytes([f[14], f[15]]);
                if channels != 1 || rate != SR || bits != 16 {
                    return Err(SpeechError::Ffmpeg(format!("unexpected WAV format {channels} ch {rate} Hz {bits} bit")));
                }
                fmt_ok = true;
                file.seek(SeekFrom::Start(pos + size + (size & 1))).map_err(|e| SpeechError::Io(e.to_string()))?;
                pos += size + (size & 1);
            } else if &ch[0..4] == b"data" {
                if !fmt_ok {
                    return Err(SpeechError::Ffmpeg("WAV data before fmt".into()));
                }
                let avail = file_len.saturating_sub(pos);
                let bytes = if size == 0 || size == u32::MAX as u64 || size > avail { avail } else { size };
                return Ok(Self { file, data_offset: pos, frames: bytes / 2 });
            } else {
                pos += size + (size & 1);
                file.seek(SeekFrom::Start(pos)).map_err(|e| SpeechError::Io(e.to_string()))?;
            }
        }
    }

    pub fn duration(&self) -> f64 {
        self.frames as f64 / SR as f64
    }

    /// Slice [start, end) seconds as an in-memory wav file (same frame arithmetic as Python's
    /// `wave.setpos(int(start*SR))` + `readframes(int((end-start)*SR))`).
    pub fn slice_wav(&mut self, start: f64, end: f64) -> Result<Vec<u8>, SpeechError> {
        let first = ((start * SR as f64) as i64).max(0) as u64;
        let want = (((end - start) * SR as f64) as i64).max(0) as u64;
        let first = first.min(self.frames);
        let n = want.min(self.frames - first);
        let mut pcm = vec![0u8; (n * 2) as usize];
        self.file.seek(SeekFrom::Start(self.data_offset + first * 2)).map_err(|e| SpeechError::Io(e.to_string()))?;
        self.file.read_exact(&mut pcm).map_err(|e| SpeechError::Io(format!("read wav slice: {e}")))?;
        Ok(wav_bytes(&pcm))
    }
}

/// 16 kHz mono s16le PCM -> a canonical 44-byte-header WAV file.
pub fn wav_bytes(pcm: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + pcm.len());
    let data_len = pcm.len() as u32;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SR.to_le_bytes());
    out.extend_from_slice(&(SR * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

// ------------------------------------------------------------------------------------------------
// whisper-server client
// ------------------------------------------------------------------------------------------------

/// multipart/form-data body exactly as `post_inference()` builds it: text fields in order, then
/// `file` as `audio.wav` / `audio/wav`.
pub fn multipart_body(boundary: &str, fields: &[(&str, &str)], wav: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes(),
        );
    }
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// One `/inference` call. Implemented by the HTTP client and by test fakes.
pub trait Inference {
    fn infer(&self, wav: &[u8], fields: &[(&str, &str)]) -> Result<Value, SpeechError>;
}

pub struct WhisperHttp {
    pub base_url: String,
    pub timeout: Duration,
}

impl WhisperHttp {
    pub fn new(base_url: &str, timeout_secs: u64) -> Self {
        Self { base_url: base_url.trim_end_matches('/').to_string(), timeout: Duration::from_secs(timeout_secs.max(5)) }
    }

    /// `GET /health` -> `{"status":"ok"}` within a few seconds.
    pub fn health(&self) -> Result<(), String> {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(3)).build();
        match agent.get(&format!("{}/health", self.base_url)).call() {
            Ok(r) => {
                let v: Value = r.into_json().map_err(|e| format!("health JSON: {e}"))?;
                if v["status"].as_str() == Some("ok") {
                    Ok(())
                } else {
                    Err(format!("health says {v}"))
                }
            }
            Err(ureq::Error::Status(code, _)) => Err(format!("health returned HTTP {code}")),
            Err(e) => Err(e.to_string()),
        }
    }
}

impl Inference for WhisperHttp {
    fn infer(&self, wav: &[u8], fields: &[(&str, &str)]) -> Result<Value, SpeechError> {
        let boundary = uuid::Uuid::new_v4().simple().to_string();
        let body = multipart_body(&boundary, fields, wav);
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout(self.timeout).build();
        let res = agent
            .post(&format!("{}/inference", self.base_url))
            .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send_bytes(&body);
        match res {
            Ok(r) => r.into_json::<Value>().map_err(|e| SpeechError::Service(format!("unreadable JSON: {e}"))),
            Err(ureq::Error::Status(code, r)) => {
                let txt = r.into_string().unwrap_or_default();
                Err(SpeechError::Service(format!("HTTP {code}: {}", txt.chars().take(200).collect::<String>())))
            }
            Err(e) => Err(SpeechError::Unreachable(e.to_string())),
        }
    }
}

/// `{code: probability}` in the server's order (serde_json keeps keys sorted; ties are not expected).
pub fn detect_language(srv: &dyn Inference, wav: &[u8]) -> Result<Vec<(String, f64)>, SpeechError> {
    let r = srv.infer(wav, &[("detect_language", "true"), ("response_format", "verbose_json")])?;
    Ok(r["language_probabilities"]
        .as_object()
        .map(|m| m.iter().filter_map(|(k, v)| v.as_f64().map(|p| (k.clone(), p))).collect())
        .unwrap_or_default())
}

fn prob_of(probs: &[(String, f64)], code: &str) -> f64 {
    probs.iter().find(|(c, _)| c == code).map(|(_, p)| *p).unwrap_or(0.0)
}

fn argmax(probs: &[(String, f64)]) -> Option<&(String, f64)> {
    // Python `max()` keeps the first maximum.
    probs.iter().fold(None, |best: Option<&(String, f64)>, x| match best {
        Some(b) if b.1 >= x.1 => Some(b),
        _ => Some(x),
    })
}

/// Argmax, but an uncertain utterance keeps the previous language if that is still plausible.
pub fn choose_language(probs: &[(String, f64)], previous: Option<&str>) -> Option<String> {
    let Some((best, p)) = argmax(probs) else { return previous.map(str::to_string) };
    if let Some(prev) = previous.filter(|p| !p.is_empty()) {
        if *p < STICKY_BELOW && prob_of(probs, prev) >= STICKY_MIN {
            return Some(prev.to_string());
        }
    }
    Some(best.clone())
}

/// Candidate languages worth an extra decode: top-2 above ALT_MIN plus the previous language,
/// only when the top probability is below CONFIDENT.
pub fn alternatives(probs: &[(String, f64)], prev: Option<&str>) -> BTreeSet<String> {
    let mut alts = BTreeSet::new();
    let mut ranked: Vec<&(String, f64)> = probs.iter().collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    if let Some(top) = ranked.first() {
        if top.1 < CONFIDENT {
            for (l, p) in ranked.iter().take(2).map(|x| (&x.0, x.1)) {
                if p >= ALT_MIN {
                    alts.insert(l.clone());
                }
            }
            if let Some(p) = prev {
                alts.insert(p.to_string());
            }
        }
    }
    alts
}

/// Segments relative to the chunk start + mean token log-probability, decoded as `lang`.
/// `max_len=1000000` turns off the server's default re-split of segments at 60 characters.
pub fn transcribe(srv: &dyn Inference, wav: &[u8], lang: &str) -> Result<(Vec<(f64, f64, String)>, f64), SpeechError> {
    let lang = if is_valid_lang(lang) { lang } else { "auto" };
    let r = srv.infer(
        wav,
        &[
            ("language", lang),
            ("translate", "false"),
            ("response_format", "verbose_json"),
            ("temperature", "0.0"),
            ("max_len", "1000000"),
            ("no_language_probabilities", "true"),
        ],
    )?;
    Ok(segments_and_score(&r))
}

pub fn segments_and_score(r: &Value) -> (Vec<(f64, f64, String)>, f64) {
    let empty = Vec::new();
    let segs = r["segments"].as_array().unwrap_or(&empty);
    let ntok = |s: &Value| s["tokens"].as_array().map(Vec::len).unwrap_or(0);
    let n: usize = segs.iter().map(ntok).sum();
    let score = if n > 0 {
        segs.iter().map(|s| s["avg_logprob"].as_f64().unwrap_or(0.0) * ntok(s) as f64).sum::<f64>() / n as f64
    } else {
        f64::NEG_INFINITY
    };
    let out = segs
        .iter()
        .filter_map(|s| {
            let t = s["text"].as_str().unwrap_or("").trim();
            (!t.is_empty()).then(|| (s["start"].as_f64().unwrap_or(0.0), s["end"].as_f64().unwrap_or(0.0), t.to_string()))
        })
        .collect();
    (out, score)
}

/// Decode in each candidate language (first = detected); a later decode replaces the best only when
/// it is more probable by > 0.02 (a near-tie keeps the detected language).
pub fn best_transcript(
    srv: &dyn Inference,
    wav: &[u8],
    candidates: &[String],
) -> Result<(Vec<(f64, f64, String)>, usize), SpeechError> {
    let mut best: Option<(Vec<(f64, f64, String)>, f64)> = None;
    for lang in candidates {
        let (segs, score) = transcribe(srv, wav, lang)?;
        match &best {
            Some((_, b)) if !(score > b + 0.02) => {}
            _ => best = Some((segs, score)),
        }
    }
    Ok((best.map(|b| b.0).unwrap_or_default(), candidates.len()))
}

// ------------------------------------------------------------------------------------------------
// Plan (utterances -> chunks) and checkpoint
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Piece {
    pub start: f64,
    pub end: f64,
    pub lang: Option<String>,
    pub alts: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Chunk {
    pub start: f64,
    pub end: f64,
    pub lang: String,
    pub alts: BTreeSet<String>,
}

/// Leading silence borrows the first detected language (or `auto`), then same-language neighbours
/// merge while the chunk stays <= MAX_CHUNK_S.
pub fn merge_chunks(pieces: &[Piece]) -> Vec<Chunk> {
    let first = pieces.iter().find_map(|p| p.lang.clone()).unwrap_or_else(|| "auto".into());
    let mut chunks: Vec<Chunk> = Vec::new();
    for p in pieces {
        let l = p.lang.clone().unwrap_or_else(|| first.clone());
        match chunks.last_mut() {
            Some(c) if c.lang == l && p.end - c.start <= MAX_CHUNK_S => {
                c.end = p.end;
                c.alts.extend(p.alts.iter().cloned());
            }
            _ => chunks.push(Chunk { start: p.start, end: p.end, lang: l, alts: p.alts.clone() }),
        }
    }
    chunks
}

/// `[l] + sorted(alts - {l})`.
pub fn candidates(c: &Chunk) -> Vec<String> {
    let mut v = vec![c.lang.clone()];
    v.extend(c.alts.iter().filter(|a| **a != c.lang && !a.is_empty()).cloned());
    v
}

pub fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Chunk-relative segments -> absolute, clamped to the chunk end, tagged with the chunk language.
pub fn offset_segments(c: &Chunk, segs: &[(f64, f64, String)]) -> Vec<Segment> {
    segs.iter()
        .map(|(s, e, t)| Segment { start: round2(c.start + s), end: round2((c.start + e).min(c.end)), lang: c.lang.clone(), text: t.clone() })
        .collect()
}

/// Shares of spoken time per language (first-appearance order, then by share).
pub fn language_shares(segments: &[Segment]) -> Vec<LangShare> {
    let mut spoken: Vec<(String, f64)> = Vec::new();
    for s in segments {
        match spoken.iter_mut().find(|(l, _)| *l == s.lang) {
            Some(x) => x.1 += s.end - s.start,
            None => spoken.push((s.lang.clone(), s.end - s.start)),
        }
    }
    let total: f64 = spoken.iter().map(|x| x.1).sum();
    let total = if total > 0.0 { total } else { 1.0 };
    let mut out: Vec<LangShare> =
        spoken.into_iter().map(|(code, v)| LangShare { code, share: (v / total * 1000.0).round() / 1000.0 }).collect();
    out.sort_by(|a, b| b.share.partial_cmp(&a.share).unwrap_or(std::cmp::Ordering::Equal));
    out
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Checkpoint {
    pub version: u32,
    pub source_bytes: u64,
    pub duration: f64,
    pub utterances: usize,
    pub detections: usize,
    pub chunks: Vec<Chunk>,
    /// Absolute segments per finished chunk, in chunk order.
    pub done: Vec<Vec<Segment>>,
    pub decodes: usize,
}

fn load_checkpoint(path: &Path, source_bytes: u64) -> Option<Checkpoint> {
    let cp: Checkpoint = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    (cp.version == PIPELINE_VERSION && cp.source_bytes == source_bytes && cp.done.len() <= cp.chunks.len()).then_some(cp)
}

fn save_checkpoint(path: &Path, cp: &Checkpoint) {
    let tmp = path.with_extension("json.tmp");
    if let Ok(s) = serde_json::to_string(cp) {
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Whole pipeline
// ------------------------------------------------------------------------------------------------

/// Progress sink: `(fraction 0..1, phase)`; returning `false` cancels the run.
pub type ProgressFn<'a> = &'a mut dyn FnMut(f64, &str) -> bool;

/// Work directory layout used by [`run`]: `audio16k.wav` (normalised copy) and `checkpoint.json`.
pub fn run(
    srv: &dyn Inference,
    audio: &Path,
    work_dir: &Path,
    progress: ProgressFn,
) -> Result<Transcript, SpeechError> {
    let t0 = std::time::Instant::now();
    std::fs::create_dir_all(work_dir).map_err(|e| SpeechError::Io(format!("work dir: {e}")))?;
    let source_bytes = std::fs::metadata(audio).map(|m| m.len()).map_err(|e| SpeechError::Io(format!("audio: {e}")))?;
    let wav_path = work_dir.join("audio16k.wav");
    let cp_path = work_dir.join("checkpoint.json");
    let mut cp = load_checkpoint(&cp_path, source_bytes);
    if cp.is_none() || !wav_path.is_file() {
        cp = None;
        if !progress(0.0, "normalising") {
            return Err(SpeechError::Cancelled);
        }
        let tmp = work_dir.join("audio16k.tmp.wav");
        normalise(audio, &tmp)?;
        std::fs::rename(&tmp, &wav_path).map_err(|e| SpeechError::Io(e.to_string()))?;
    }
    let mut wav = WavFile::open(&wav_path)?;
    let duration = wav.duration();
    let resumed = cp.as_ref().map(|c| c.done.len()).unwrap_or(0);

    // 1. language per utterance (skipped when a checkpoint already holds the plan)
    let mut cp = match cp {
        Some(c) => c,
        None => {
            if !progress(0.02, "finding pauses") {
                return Err(SpeechError::Cancelled);
            }
            let pauses = find_pauses(&wav_path)?;
            let utts = split_utterances(duration, &pauses);
            let mut pieces: Vec<Piece> = Vec::new();
            let mut lang: Option<String> = None;
            let mut detections = 0;
            for (i, (p0, p1)) in utts.iter().copied().enumerate() {
                if !progress(0.05 + 0.15 * i as f64 / utts.len().max(1) as f64, "detecting languages") {
                    return Err(SpeechError::Cancelled);
                }
                if quiet_overlap(&pauses, p0, p1) > 0.9 * (p1 - p0) {
                    // silence: detection on it returns noise, skip it
                    pieces.push(Piece { start: p0, end: p1, lang: lang.clone(), alts: BTreeSet::new() });
                    continue;
                }
                let probs = detect_language(srv, &wav.slice_wav(p0, p1)?)?;
                detections += 1;
                let prev = lang.clone();
                lang = choose_language(&probs, prev.as_deref());
                let alts = alternatives(&probs, prev.as_deref());
                pieces.push(Piece { start: p0, end: p1, lang: lang.clone(), alts });
            }
            let c = Checkpoint {
                version: PIPELINE_VERSION,
                source_bytes,
                duration,
                utterances: utts.len(),
                detections,
                chunks: merge_chunks(&pieces),
                done: Vec::new(),
                decodes: 0,
            };
            save_checkpoint(&cp_path, &c);
            c
        }
    };

    // 2. transcribe each chunk (every candidate language when detection was unsure)
    let total_s: f64 = cp.chunks.iter().map(|c| c.end - c.start).sum::<f64>().max(1e-9);
    while cp.done.len() < cp.chunks.len() {
        let c = cp.chunks[cp.done.len()].clone();
        let done_s: f64 = cp.chunks[..cp.done.len()].iter().map(|c| c.end - c.start).sum();
        if !progress(0.2 + 0.8 * done_s / total_s, "transcribing") {
            return Err(SpeechError::Cancelled);
        }
        let (segs, decodes) = best_transcript(srv, &wav.slice_wav(c.start, c.end)?, &candidates(&c))?;
        cp.decodes += decodes;
        cp.done.push(offset_segments(&c, &segs));
        save_checkpoint(&cp_path, &cp);
    }
    progress(1.0, "transcribed");

    let segments: Vec<Segment> = cp.done.iter().flatten().cloned().collect();
    let text = segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
    Ok(Transcript {
        duration_s: round2(duration),
        languages: language_shares(&segments),
        text,
        stats: json!({
            "pipeline_version": PIPELINE_VERSION,
            "utterances": cp.utterances,
            "language_detections": cp.detections,
            "chunks": cp.chunks.len(),
            "decodes": cp.decodes,
            "resumed_from_chunk": resumed,
            "wall_s": (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        }),
        segments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn rms_parsing_floors_and_handles_inf() {
        let out = "frame:0 pts:0 pts_time:0\nlavfi.astats.Overall.RMS_level=-23.5\nframe:1\nlavfi.astats.Overall.RMS_level=-inf\nlavfi.astats.Overall.RMS_level=-120.0\nlavfi.astats.Overall.RMS_level=nan\n";
        assert_eq!(parse_rms_levels(out), vec![-23.5, -90.0, -90.0, -90.0]);
    }

    #[test]
    fn pauses_need_three_quiet_frames_and_close_at_the_end() {
        // speech at -20 dB, silence at -80 dB; 100 ms frames
        let mut db = vec![-20.0; 10];
        db.extend(vec![-80.0; 2]); // 0.2 s: too short
        db.extend(vec![-20.0; 10]);
        db.extend(vec![-80.0; 5]); // 0.5 s pause at 2.2..2.7
        db.extend(vec![-20.0; 10]);
        db.extend(vec![-80.0; 4]); // trailing 0.4 s pause closed by the sentinel
        let p = pauses_from_levels(&db);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!((p[0].0 - 2.2).abs() < 1e-9 && (p[0].1 - 2.7).abs() < 1e-9);
        assert!((p[1].0 - 3.7).abs() < 1e-9 && (p[1].1 - 4.1).abs() < 1e-9);
        assert!(pauses_from_levels(&[]).is_empty());
    }

    #[test]
    fn utterance_split_matches_reference_rules() {
        // pauses (midpoints 1.0, 4.0, 9.0, 40.0; exactly representable)
        let pauses = [(0.75, 1.25), (3.75, 4.25), (8.5, 9.5), (39.0, 41.0)];
        // 1.0 is before MIN_PIECE_S -> skipped; cut at 4.0, then 9.0; then no pause in (11.5, 37]
        // -> hard cut at 37.0; next window (39.5..65] has 40.0 -> cut; tail 40..50 kept.
        let u = split_utterances(50.0, &pauses);
        assert_eq!(u, vec![(0.0, 4.0), (4.0, 9.0), (9.0, 37.0), (37.0, 40.0), (40.0, 50.0)]);
        // short tail (< 2.5 s) joins the last piece
        assert_eq!(split_utterances(10.0, &[(4.75, 5.25), (8.75, 9.25)]), vec![(0.0, 5.0), (5.0, 10.0)]);
        // shorter than MIN_PIECE_S: one piece; tiny: nothing
        assert_eq!(split_utterances(2.0, &[]), vec![(0.0, 2.0)]);
        assert!(split_utterances(0.04, &[]).is_empty());
        // long with no pauses: hard cuts every 28 s, remainder <= 28 s stays whole
        assert_eq!(split_utterances(60.0, &[]), vec![(0.0, 28.0), (28.0, 56.0), (56.0, 60.0)]);
        assert!((quiet_overlap(&pauses, 3.0, 4.0) - 0.25).abs() < 1e-9);
    }

    fn probs(v: &[(&str, f64)]) -> Vec<(String, f64)> {
        v.iter().map(|(c, p)| (c.to_string(), *p)).collect()
    }

    #[test]
    fn language_choice_is_sticky_only_when_uncertain() {
        assert_eq!(choose_language(&probs(&[("en", 0.99)]), Some("sv")).as_deref(), Some("en"));
        assert_eq!(choose_language(&probs(&[("en", 0.6), ("sv", 0.3)]), Some("sv")).as_deref(), Some("sv"));
        assert_eq!(choose_language(&probs(&[("en", 0.6), ("sv", 0.05)]), Some("sv")).as_deref(), Some("en"));
        assert_eq!(choose_language(&probs(&[("en", 0.6), ("sv", 0.3)]), None).as_deref(), Some("en"));
        assert_eq!(choose_language(&[], Some("sv")).as_deref(), Some("sv"));
        assert_eq!(choose_language(&[], None), None);
        // alternatives: only below CONFIDENT; top-2 >= ALT_MIN plus previous
        assert!(alternatives(&probs(&[("sv", 0.97)]), Some("en")).is_empty());
        let a = alternatives(&probs(&[("en", 0.6), ("sv", 0.3), ("no", 0.08)]), Some("da"));
        assert_eq!(a.into_iter().collect::<Vec<_>>(), ["da", "en", "sv"]);
        let a = alternatives(&probs(&[("en", 0.9), ("sv", 0.04)]), None);
        assert_eq!(a.into_iter().collect::<Vec<_>>(), ["en"]);
    }

    fn piece(s: f64, e: f64, l: Option<&str>, alts: &[&str]) -> Piece {
        Piece { start: s, end: e, lang: l.map(str::to_string), alts: alts.iter().map(|x| x.to_string()).collect() }
    }

    #[test]
    fn merge_rule_joins_same_language_neighbours_up_to_28s() {
        let pieces = vec![
            piece(0.0, 3.0, None, &[]), // leading silence borrows the first language (sv)
            piece(3.0, 10.0, Some("sv"), &[]),
            piece(10.0, 20.0, Some("sv"), &["en"]),
            piece(20.0, 30.0, Some("sv"), &[]), // would make 30 s: new chunk
            piece(30.0, 35.0, Some("en"), &[]),
            piece(35.0, 40.0, Some("sv"), &["sv", "en"]),
        ];
        let c = merge_chunks(&pieces);
        assert_eq!(c.len(), 4, "{c:?}");
        assert_eq!((c[0].start, c[0].end, c[0].lang.as_str()), (0.0, 20.0, "sv"));
        assert_eq!(c[0].alts.iter().cloned().collect::<Vec<_>>(), ["en"]);
        assert_eq!((c[1].start, c[1].end), (20.0, 30.0));
        assert_eq!(c[2].lang, "en");
        assert_eq!(candidates(&c[3]), ["sv", "en"]);
        assert_eq!(candidates(&c[0]), ["sv", "en"]);
        assert_eq!(merge_chunks(&[piece(0.0, 5.0, None, &[])])[0].lang, "auto");
    }

    #[test]
    fn timestamps_are_offset_rounded_and_clamped() {
        let c = Chunk { start: 30.004, end: 40.0, lang: "en".into(), alts: BTreeSet::new() };
        let s = offset_segments(&c, &[(0.5, 4.256, "Hello".into()), (8.0, 12.5, "tail".into())]);
        assert_eq!(s[0], Segment { start: 30.5, end: 34.26, lang: "en".into(), text: "Hello".into() });
        assert_eq!((s[1].start, s[1].end), (38.0, 40.0));
        let shares = language_shares(&[
            Segment { start: 0.0, end: 3.0, lang: "sv".into(), text: "a".into() },
            Segment { start: 3.0, end: 4.0, lang: "en".into(), text: "b".into() },
        ]);
        assert_eq!(shares, vec![LangShare { code: "sv".into(), share: 0.75 }, LangShare { code: "en".into(), share: 0.25 }]);
    }

    #[test]
    fn multipart_body_matches_reference_layout() {
        let b = multipart_body("XYZ", &[("language", "sv"), ("translate", "false")], b"RIFFdata");
        let s = String::from_utf8(b).unwrap();
        assert_eq!(
            s,
            "--XYZ\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nsv\r\n\
             --XYZ\r\nContent-Disposition: form-data; name=\"translate\"\r\n\r\nfalse\r\n\
             --XYZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFdata\r\n--XYZ--\r\n"
        );
    }

    #[test]
    fn segments_score_and_language_validation() {
        let r = json!({"segments": [
            {"start": 0.0, "end": 1.0, "text": " Hej ", "avg_logprob": -0.1, "tokens": [1, 2, 3]},
            {"start": 1.0, "end": 2.0, "text": "  ", "avg_logprob": -1.0, "tokens": [4]}
        ]});
        let (segs, score) = segments_and_score(&r);
        assert_eq!(segs, vec![(0.0, 1.0, "Hej".to_string())]);
        assert!((score - (-0.3 - 1.0) / 4.0).abs() < 1e-9);
        assert_eq!(segments_and_score(&json!({"segments": []})).1, f64::NEG_INFINITY);
        assert!(is_valid_lang("sv") && is_valid_lang("auto") && !is_valid_lang("xx") && !is_valid_lang("swedish"));
        assert_eq!(lang_name("sv"), "Swedish");
    }

    /// Fake whisper: language by which second the slice starts in the source (encoded in the PCM),
    /// transcription returns one segment naming the requested language.
    struct Fake {
        calls: RefCell<Vec<String>>,
    }
    impl Inference for Fake {
        fn infer(&self, wav: &[u8], fields: &[(&str, &str)]) -> Result<Value, SpeechError> {
            let marker = i16::from_le_bytes([wav[44], wav[45]]);
            let detect = fields.iter().any(|(k, _)| *k == "detect_language");
            let lang = fields.iter().find(|(k, _)| *k == "language").map(|(_, v)| v.to_string()).unwrap_or_default();
            self.calls.borrow_mut().push(if detect { format!("detect@{marker}") } else { format!("tx@{marker}:{lang}") });
            if detect {
                return Ok(match marker {
                    1 => json!({"language_probabilities": {"sv": 0.99}}),
                    2 => json!({"language_probabilities": {"en": 0.7, "sv": 0.25}}),
                    _ => json!({"language_probabilities": {"en": 0.99}}),
                });
            }
            let lp = if lang == "en" && marker == 2 { -0.1 } else { -0.5 };
            Ok(json!({"segments": [{"start": 0.5, "end": 2.0, "text": format!(" {lang} text"), "avg_logprob": lp, "tokens": [1, 2]}]}))
        }
    }

    #[test]
    fn whole_pipeline_on_a_fake_server_with_checkpoint_resume() {
        let dir = std::env::temp_dir().join(format!("eva-speech-test-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        // 3 x 10 s regions, each slice's first sample carries its region marker (1 sv, 2 unsure, 3 en)
        let mut pcm = Vec::new();
        for marker in [1i16, 2, 3] {
            for _ in 0..(10 * SR) {
                pcm.extend_from_slice(&marker.to_le_bytes());
            }
        }
        let audio = dir.join("in.wav");
        std::fs::write(&audio, wav_bytes(&pcm)).unwrap();
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        // Pretend normalisation + plan already happened (no ffmpeg in unit tests): write the
        // normalised wav and a checkpoint holding the plan, as `run` would.
        std::fs::copy(&audio, work.join("audio16k.wav")).unwrap();
        let mut wav = WavFile::open(&work.join("audio16k.wav")).unwrap();
        assert!((wav.duration() - 30.0).abs() < 1e-9);
        let fake = Fake { calls: RefCell::new(Vec::new()) };
        let mut pieces = Vec::new();
        let mut lang = None;
        for (p0, p1) in [(0.0, 10.0), (10.0, 20.0), (20.0, 30.0)] {
            let pr = detect_language(&fake, &wav.slice_wav(p0, p1).unwrap()).unwrap();
            let prev = lang.clone();
            lang = choose_language(&pr, prev.as_deref());
            pieces.push(Piece { start: p0, end: p1, lang: lang.clone(), alts: alternatives(&pr, prev.as_deref()) });
        }
        let chunks = merge_chunks(&pieces);
        // region 2: en 0.7 < 0.8 but previous sv still 0.25 -> stays sv, alts {en, sv}; merges with region 1 (20 s)
        assert_eq!(chunks.len(), 2, "{chunks:?}");
        assert_eq!((chunks[0].lang.as_str(), chunks[0].end), ("sv", 20.0));
        let src_bytes = std::fs::metadata(&audio).unwrap().len();
        let cp = Checkpoint { version: PIPELINE_VERSION, source_bytes: src_bytes, duration: 30.0, utterances: 3, detections: 3, chunks, done: vec![], decodes: 0 };
        save_checkpoint(&work.join("checkpoint.json"), &cp);

        // Run, cancelling after the first chunk.
        let mut cancel_after_first = |f: f64, _: &str| f < 0.5;
        assert!(matches!(run(&fake, &audio, &work, &mut cancel_after_first), Err(SpeechError::Cancelled)));
        let saved = load_checkpoint(&work.join("checkpoint.json"), src_bytes).unwrap();
        assert_eq!(saved.done.len(), 1);
        fake.calls.borrow_mut().clear();

        // Resume: only the second chunk is decoded.
        let mut ok = |_: f64, _: &str| true;
        let t = run(&fake, &audio, &work, &mut ok).unwrap();
        assert_eq!(fake.calls.borrow().as_slice(), ["tx@3:en"]);
        assert_eq!(t.segments.len(), 2);
        assert_eq!(t.segments[0], Segment { start: 0.5, end: 2.0, lang: "sv".into(), text: "sv text".into() });
        assert_eq!(t.segments[1], Segment { start: 20.5, end: 22.0, lang: "en".into(), text: "en text".into() });
        assert_eq!(t.text, "sv text en text");
        assert_eq!(t.stats["resumed_from_chunk"], 1);
        assert_eq!(t.languages.iter().map(|l| l.code.as_str()).collect::<Vec<_>>(), ["sv", "en"]);

        // The unsure chunk decodes in sv then en; en wins only by > 0.02.
        fake.calls.borrow_mut().clear();
        let c0 = &cp.chunks[0];
        let (segs, n) = best_transcript(&fake, &wav.slice_wav(10.0, 20.0).unwrap(), &candidates(c0)).unwrap();
        assert_eq!(n, 2);
        assert_eq!(segs[0].2, "en text");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Accuracy harness against the speech service (not a unit test): run with
    /// `EVA_SPEECH_BENCH="a.m4a b.m4a" EVA_SPEECH_OUT=dir cargo test --release -- --ignored --nocapture speech_bench`.
    #[test]
    #[ignore]
    fn speech_bench() {
        let files = std::env::var("EVA_SPEECH_BENCH").unwrap_or_default();
        let out_dir = std::path::PathBuf::from(std::env::var("EVA_SPEECH_OUT").unwrap_or_else(|_| "/tmp".into()));
        let url = std::env::var("EVA_SPEECH_URL").unwrap_or_else(|_| "http://127.0.0.1:4330".into());
        let srv = WhisperHttp::new(&url, 600);
        for f in files.split_whitespace() {
            let p = std::path::PathBuf::from(f);
            let stem = p.file_stem().unwrap().to_string_lossy().to_string();
            let work = out_dir.join(format!("work-{stem}"));
            let _ = std::fs::remove_dir_all(&work);
            let t0 = std::time::Instant::now();
            let mut ok = |_: f64, _: &str| true;
            let t = run(&srv, &p, &work, &mut ok).expect("pipeline");
            let wall = t0.elapsed().as_secs_f64();
            let _ = std::fs::remove_dir_all(&work);
            std::fs::write(out_dir.join(format!("rust-{stem}.json")), serde_json::to_string_pretty(&t.segments).unwrap()).unwrap();
            println!("BENCH {stem} wall_s={wall:.1} audio_s={} segments={} stats={}", t.duration_s, t.segments.len(), t.stats);
        }
    }
}
