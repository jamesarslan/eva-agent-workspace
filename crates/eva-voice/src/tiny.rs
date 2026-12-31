//! Verified host-side speech packs. Keep only the last recognizer and the
//! small language detector in memory. Audio never becomes a file.
use crate::engine::{About, Engine, Heard, Stop, Trouble};
use crate::files::File;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tinyasr::{lid, Files, Models, Transcription};

macro_rules! pack {
    ($name:literal,$bytes:literal,$sha:literal) => {
        File {
            name: $name,
            url: concat!("https://raw.githubusercontent.com/dkaraush/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/models/", $name),
            bytes: $bytes, sha256: $sha,
        }
    };
}

pub const PACKS: [File; 5] = [
    pack!(
        "en-es-it-pt.tzf.gz",
        32201841,
        "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20"
    ),
    pack!(
        "nl-sv-no-da-is-af.tzf.gz",
        38278216,
        "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234"
    ),
    pack!(
        "tr-az.tzf.gz",
        31313514,
        "84120b4649fa4d0d44888ef149d03cac9e4cdfd895d3dd17739f07cc63c85f67"
    ),
    pack!(
        "tinylid.bin.gz",
        3878012,
        "3c5a84e8ef21c8245f07a9fe1f3ea2c0bf1366b2a2db7ecc26668d491ecf8e79"
    ),
    pack!(
        "silero_vad.onnx.gz",
        1936861,
        "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"
    ),
];
pub const CODES: [&str; 3] = ["en", "sv", "tr"];

pub fn supports(asked: &[String]) -> bool {
    !asked.is_empty() && asked.iter().all(|l| CODES.contains(&l.as_str()))
}

pub trait Packs: Send + Sync {
    fn open(&self, file: File) -> std::io::Result<Box<dyn Read>>;
}

fn bytes(source: &dyn Packs, file: File) -> Result<Vec<u8>, Trouble> {
    let mut raw = Vec::new();
    source
        .open(file)
        .map_err(|_| Trouble::Away)?
        .take(file.bytes + 1)
        .read_to_end(&mut raw)
        .map_err(|_| Trouble::Away)?;
    if raw.len() as u64 != file.bytes || format!("{:x}", Sha256::digest(&raw)) != file.sha256 {
        return Err(Trouble::Unclear);
    }
    let mut data = Vec::new();
    const MAX: u64 = 128 * 1024 * 1024;
    GzDecoder::new(raw.as_slice())
        .take(MAX + 1)
        .read_to_end(&mut data)
        .map_err(|_| Trouble::Unclear)?;
    if data.len() as u64 > MAX {
        return Err(Trouble::Unclear);
    }
    Ok(data)
}

#[derive(Default)]
struct Cache {
    detector: Option<lid::Model>,
    last: Option<(usize, Models)>,
}

pub struct Tiny {
    files: Arc<dyn Packs>,
    cache: Mutex<Cache>,
}

impl Tiny {
    pub fn new(files: Arc<dyn Packs>) -> Self {
        Self {
            files,
            cache: Mutex::default(),
        }
    }
}

impl Engine for Tiny {
    fn hear(&self, sound: &[i16], about: About<'_>, stop: &Stop) -> Result<Heard, Trouble> {
        if stop.is_stopped() {
            return Err(Trouble::Stopped);
        }
        if !supports(about.languages) {
            return Err(Trouble::Unclear);
        }
        if sound.is_empty() {
            return Ok(Heard::default());
        }
        let pcm: Vec<_> = sound.iter().map(|&x| x as f32 / 32768.0).collect();
        let mut cache = self.cache.lock().map_err(|_| Trouble::Away)?;
        if stop.is_stopped() {
            return Err(Trouble::Stopped);
        }
        let load = |i| bytes(self.files.as_ref(), PACKS[i]);
        let allowed: Vec<_> = about.languages.iter().map(String::as_str).collect();
        let language = if let Some(lang) = about.known.filter(|l| allowed.contains(l)) {
            lang.to_string()
        } else if allowed.len() == 1 {
            allowed[0].to_string()
        } else {
            if cache.detector.is_none() {
                let mut lid = lid::Model::from_bytes(&load(3)?).map_err(|_| Trouble::Unclear)?;
                lid.set_threads(2);
                cache.detector = Some(lid);
            }
            let lid = cache.detector.as_ref().ok_or(Trouble::Away)?;
            // The raw ranking includes “other” even after restriction. On
            // short takes it can win. Ask for a recognizer language directly.
            let Some((candidate, probability)) = lid.detect(&pcm, &allowed) else {
                return Ok(Heard::default());
            };
            if !probability.is_finite() || probability <= 0.0 {
                return Ok(Heard::default());
            }
            candidate
        };
        if stop.is_stopped() {
            return Err(Trouble::Stopped);
        }
        if let Some(found) = about.found {
            let _ = found.set(language.clone());
        }
        if about.only_language {
            return Ok(Heard {
                language,
                ..Heard::default()
            });
        }
        let index = CODES
            .iter()
            .position(|&l| l == language)
            .ok_or(Trouble::Unclear)?;
        if cache.last.as_ref().map(|(i, _)| *i) != Some(index) {
            cache.last = None;
            let mut model = Models::load(Files {
                asr: &load(index)?,
                vad: &load(4)?,
            })
            .map_err(|_| Trouble::Unclear)?;
            if !model.langs().contains(&language.as_str()) {
                return Err(Trouble::Unclear);
            }
            model.set_threads(2);
            cache.last = Some((index, model));
        }
        let start = Instant::now();
        let (_, model) = cache.last.as_ref().ok_or(Trouble::Away)?;
        let mut text = String::new();
        let mut recording =
            Transcription::new(model, &language, 1).map_err(|_| Trouble::Unclear)?;
        recording.push(&pcm);
        recording.finish();
        for piece in recording {
            if stop.is_stopped() {
                return Err(Trouble::Stopped);
            }
            for word in piece {
                if !text.is_empty() && !word.join {
                    text.push(' ');
                }
                text.push_str(&word.text);
            }
        }
        if stop.is_stopped() {
            return Err(Trouble::Stopped);
        }
        if text.is_empty() {
            return Ok(Heard::default());
        }
        Ok(Heard {
            text,
            language,
            took: start.elapsed(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Wrong;
    impl Packs for Wrong {
        fn open(&self, _: File) -> std::io::Result<Box<dyn Read>> {
            Ok(Box::new(std::io::empty()))
        }
    }
    #[test]
    fn only_selected_languages_and_verified_files_are_used() {
        assert!(!supports(&[]));
        assert!(!supports(&["de".into()]));
        let engine = Tiny::new(Arc::new(Wrong));
        let stop = Stop::default();
        for languages in [
            vec!["tr".into()],
            vec!["sv".into(), "en".into(), "tr".into()],
        ] {
            assert!(supports(&languages));
            let about = About {
                languages: &languages,
                ..About::default()
            };
            assert_eq!(
                engine.hear(&[123; 1600], about, &stop),
                Err(Trouble::Unclear)
            );
        }
        stop.stop();
        assert_eq!(
            engine.hear(&[123; 1600], About::default(), &stop),
            Err(Trouble::Stopped)
        );
    }
}
