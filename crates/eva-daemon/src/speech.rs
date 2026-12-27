//! The speech server that a person runs themselves (whisper.cpp): where it is, and how the sound of a
//! video becomes words with times there. The microphone has its own way in `voice.rs`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const SR: u32 = 16_000;

/// `[recordings]` in eva.toml. The section kept its name when Recordings left Eva, so the address
/// that somebody set there still holds. Its other settings are read over.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SpeechConfig {
    /// The whisper.cpp server that writes down speech and the words of videos.
    pub speech_url: String,
    /// How long one request to it may take.
    pub speech_timeout_secs: u64,
}

impl Default for SpeechConfig {
    fn default() -> Self {
        Self { speech_url: "http://127.0.0.1:4330".into(), speech_timeout_secs: 600 }
    }
}

/// A 16 kHz mono WAV file with 16 bits, read in parts and never as a whole.
pub struct WavFile {
    file: File,
    data_offset: u64,
    /// Number of 16-bit mono frames.
    pub frames: u64,
}

impl WavFile {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut hdr = [0u8; 12];
        file.read_exact(&mut hdr).map_err(|e| format!("WAV too short: {e}"))?;
        if &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WAVE" {
            return Err("not a WAV file".into());
        }
        let mut pos = 12u64;
        let mut fmt_ok = false;
        loop {
            let mut ch = [0u8; 8];
            if file.read_exact(&mut ch).is_err() {
                return Err("WAV has no data chunk".into());
            }
            let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
            pos += 8;
            if &ch[0..4] == b"fmt " {
                let mut f = vec![0u8; size.min(64) as usize];
                file.read_exact(&mut f).map_err(|e| format!("bad fmt chunk: {e}"))?;
                let channels = u16::from_le_bytes([f[2], f[3]]);
                let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                let bits = u16::from_le_bytes([f[14], f[15]]);
                if channels != 1 || rate != SR || bits != 16 {
                    return Err(format!("unexpected WAV format {channels} ch {rate} Hz {bits} bit"));
                }
                fmt_ok = true;
                file.seek(SeekFrom::Start(pos + size + (size & 1))).map_err(|e| e.to_string())?;
                pos += size + (size & 1);
            } else if &ch[0..4] == b"data" {
                if !fmt_ok {
                    return Err("WAV data before fmt".into());
                }
                let avail = file_len.saturating_sub(pos);
                let bytes = if size == 0 || size == u32::MAX as u64 || size > avail { avail } else { size };
                return Ok(Self { file, data_offset: pos, frames: bytes / 2 });
            } else {
                pos += size + (size & 1);
                file.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
            }
        }
    }

    pub fn duration(&self) -> f64 {
        self.frames as f64 / SR as f64
    }

    /// The part from `start` to `end`, in seconds, as a WAV file in memory.
    pub fn slice_wav(&mut self, start: f64, end: f64) -> Result<Vec<u8>, String> {
        let first = ((start * SR as f64) as i64).max(0) as u64;
        let want = (((end - start) * SR as f64) as i64).max(0) as u64;
        let first = first.min(self.frames);
        let n = want.min(self.frames - first);
        let mut pcm = vec![0u8; (n * 2) as usize];
        self.file.seek(SeekFrom::Start(self.data_offset + first * 2)).map_err(|e| e.to_string())?;
        self.file.read_exact(&mut pcm).map_err(|e| format!("read wav slice: {e}"))?;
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

/// A multipart/form-data body: the text fields in order, then the sound as `file`.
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
    fn infer(&self, wav: &[u8], fields: &[(&str, &str)]) -> Result<Value, String>;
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
    fn infer(&self, wav: &[u8], fields: &[(&str, &str)]) -> Result<Value, String> {
        let boundary = uuid::Uuid::new_v4().simple().to_string();
        let body = multipart_body(&boundary, fields, wav);
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout(self.timeout).build();
        let res = agent
            .post(&format!("{}/inference", self.base_url))
            .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
            .send_bytes(&body);
        match res {
            Ok(r) => r.into_json::<Value>().map_err(|e| format!("unreadable JSON: {e}")),
            Err(ureq::Error::Status(code, r)) => {
                let txt = r.into_string().unwrap_or_default();
                Err(format!("HTTP {code}: {}", txt.chars().take(200).collect::<String>()))
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

/// What is said in `wav`, in whatever language it is: start, end and text of each segment.
/// `max_len=1000000` turns off the server's default re-split of segments at 60 characters.
pub fn transcribe(srv: &dyn Inference, wav: &[u8]) -> Result<Vec<(f64, f64, String)>, String> {
    let said = srv.infer(
        wav,
        &[
            ("language", "auto"),
            ("translate", "false"),
            ("response_format", "verbose_json"),
            ("temperature", "0.0"),
            ("max_len", "1000000"),
            ("no_language_probabilities", "true"),
        ],
    )?;
    Ok(segments(&said))
}

fn segments(said: &Value) -> Vec<(f64, f64, String)> {
    let rows = said["segments"].as_array().into_iter().flatten();
    rows.filter_map(|s| {
        let text = s["text"].as_str().unwrap_or("").trim();
        (!text.is_empty()).then(|| (s["start"].as_f64().unwrap_or(0.0), s["end"].as_f64().unwrap_or(0.0), text.to_string()))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn segments_without_words_are_left_out() {
        let said = json!({"segments": [{"start": 0.0, "end": 1.0, "text": " Hej "}, {"start": 1.0, "end": 2.0, "text": "  "}]});
        assert_eq!(segments(&said), vec![(0.0, 1.0, "Hej".to_string())]);
        assert!(segments(&json!({"segments": []})).is_empty());
    }

    /// The address that somebody set for Recordings goes on to serve speech and videos.
    #[test]
    fn an_old_recordings_section_still_names_the_speech_server() {
        let old = "enabled = false\nspeech_url = \"http://192.0.2.10:4330\"\nstorage_dir = \"/home/user/notes\"\nretention_days = 30\n";
        let kept: SpeechConfig = toml::from_str(old).unwrap();
        assert_eq!((kept.speech_url.as_str(), kept.speech_timeout_secs), ("http://192.0.2.10:4330", 600));
    }
}
