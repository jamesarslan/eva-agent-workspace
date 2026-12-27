//! Cut, make smaller, take pictures and the sound out.
use crate::{facts, Facts, Failed, Kind, Machine};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Which programs do the work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tools {
    Ffmpeg(PathBuf),
    /// `avconvert`, `afconvert` and `qlmanage`. They do not open WebM.
    Mac { convert: PathBuf, sound: PathBuf, picture: PathBuf },
}

/// From where to where, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub from: f64,
    pub to: f64,
}

impl Part {
    pub fn seconds(self) -> f64 {
        (self.to - self.from).max(0.0)
    }
}

#[derive(Clone)]
pub struct Kit {
    machine: Arc<dyn Machine>,
    tools: Tools,
}

const WEBM: &str = "This computer cannot open WebM videos without ffmpeg.";

impl Kit {
    /// What this computer has, or `None` when a video can only be sent as it is.
    pub fn find(machine: Arc<dyn Machine>) -> Option<Self> {
        let tools = if let Some(ffmpeg) = machine.program("ffmpeg") {
            Tools::Ffmpeg(ffmpeg)
        } else {
            Tools::Mac {
                convert: machine.program("avconvert")?,
                sound: machine.program("afconvert")?,
                picture: machine.program("qlmanage")?,
            }
        };
        Some(Self { machine, tools })
    }

    pub fn tools(&self) -> &Tools {
        &self.tools
    }

    /// What the file says. A recording that does not say how long it is gets measured.
    pub fn facts(&self, file: &Path, stop: &AtomicBool) -> Option<Facts> {
        let mut found = facts(file)?;
        if found.seconds.is_none() {
            found.seconds = self.machine.program("ffprobe").and_then(|probe| {
                let args = ["-v", "error", "-protocol_whitelist", "file", "-select_streams", "v:0", "-show_entries", "packet=pts_time", "-of", "csv=p=0"];
                let args: Vec<OsString> = args.iter().map(OsString::from).chain([file.into()]).collect();
                let said = self.machine.run(&probe, &args, stop).ok()?;
                let said = String::from_utf8_lossy(&said);
                said.lines().filter_map(|line| line.trim_end_matches(',').parse::<f64>().ok()).reduce(f64::max).filter(|s| *s > 0.0)
            });
        }
        Some(found)
    }

    /// A copy of one part that is at most `height` high and about `bytes` large. The copy is an MP4,
    /// or a MOV from the tools of a Mac.
    pub fn smaller(&self, file: &Path, part: Part, height: u32, bytes: u64, folder: &Path, stop: &AtomicBool) -> Result<PathBuf, Failed> {
        match &self.tools {
            Tools::Ffmpeg(ffmpeg) => {
                let to = folder.join("part.mp4");
                let kbit = ((bytes as f64 * 8.0 / 1000.0 / part.seconds().max(1.0)) as u64).saturating_sub(64).clamp(80, 4000);
                let scale = format!("fps='min(source_fps,15)',scale=-2:'2*trunc(min({height},ih)/2)'");
                let with = |encoder: &[&str]| {
                    let mut args = self.input(file, part)?;
                    args.extend(["-vf", &scale].map(OsString::from));
                    args.extend(encoder.iter().map(OsString::from));
                    args.extend(["-maxrate", &format!("{kbit}k"), "-bufsize", &format!("{}k", kbit * 2), "-pix_fmt", "yuv420p"].map(OsString::from));
                    args.extend(["-c:a", "aac", "-ac", "1", "-b:a", "48k", "-movflags", "+faststart"].map(OsString::from));
                    self.make(ffmpeg, args, &to, stop)
                };
                // Some builds come without the first encoder. The second try takes what the build has.
                match with(&["-c:v", "libx264", "-preset", "veryfast", "-crf", "27"]) {
                    Err(Failed::NotDone(_)) => with(&["-b:v", &format!("{kbit}k")])?,
                    other => other?,
                }
                Ok(to)
            }
            Tools::Mac { convert, .. } => {
                let to = folder.join("part.mov");
                let preset = if height > 720 { "Preset1920x1080" } else { "Preset1280x720" };
                self.convert(convert, file, part, preset, &to, stop)?;
                Ok(to)
            }
        }
    }

    /// One picture at `at` seconds, at most `side` pixels wide and high: a JPEG, or a PNG on a Mac
    /// without ffmpeg.
    pub fn picture(&self, file: &Path, at: f64, side: u32, folder: &Path, stop: &AtomicBool) -> Result<PathBuf, Failed> {
        let name = format!("at-{}", (at * 1000.0).round() as u64);
        match &self.tools {
            Tools::Ffmpeg(ffmpeg) => {
                let to = folder.join(format!("{name}.jpg"));
                let mut args = self.input(file, Part { from: at, to: at + 5.0 })?;
                let scale = format!("scale='min({side},iw)':'min({side},ih)':force_original_aspect_ratio=decrease");
                args.extend(["-frames:v", "1", "-vf", &scale, "-q:v", "4"].map(OsString::from));
                self.make(ffmpeg, args, &to, stop)?;
                Ok(to)
            }
            Tools::Mac { convert, picture, .. } => {
                let clip = folder.join(format!("{name}.mov"));
                self.convert(convert, file, Part { from: at, to: at + 0.5 }, "Preset1280x720", &clip, stop)?;
                let args = ["-t".into(), "-s".into(), side.to_string().into(), "-o".into(), folder.into(), clip.clone().into()];
                let made = self.machine.run(picture, &args, stop);
                let _ = std::fs::remove_file(&clip);
                made?;
                made_file(folder.join(format!("{name}.mov.png")))
            }
        }
    }

    /// Only the sound, small, as an M4A file.
    pub fn sound(&self, file: &Path, part: Part, folder: &Path, stop: &AtomicBool) -> Result<PathBuf, Failed> {
        let to = folder.join("sound.m4a");
        match &self.tools {
            Tools::Ffmpeg(ffmpeg) => {
                let mut args = self.input(file, part)?;
                args.extend(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "aac", "-b:a", "32k", "-f", "mp4"].map(OsString::from));
                self.make(ffmpeg, args, &to, stop)?;
            }
            Tools::Mac { convert, .. } => self.convert(convert, file, part, "PresetAppleM4A", &to, stop)?,
        }
        Ok(to)
    }

    /// The whole sound as speech programs want it: one channel, 16,000 samples a second, WAV.
    pub fn wave(&self, file: &Path, folder: &Path, stop: &AtomicBool) -> Result<PathBuf, Failed> {
        let to = folder.join("sound.wav");
        match &self.tools {
            Tools::Ffmpeg(ffmpeg) => {
                let mut args = self.input(file, Part { from: 0.0, to: f64::INFINITY })?;
                args.extend(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"].map(OsString::from));
                self.make(ffmpeg, args, &to, stop)?;
            }
            Tools::Mac { sound, .. } => {
                known(file, false)?;
                let args = ["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"].iter().map(OsString::from);
                self.machine.run(sound, &args.chain([file.into(), to.clone().into()]).collect::<Vec<_>>(), stop)?;
                made_file(to.clone())?;
            }
        }
        Ok(to)
    }

    /// The start of an ffmpeg call. The kind of the file is given, not guessed: a text file that is
    /// called a video could name other files or addresses, and ffmpeg would follow it.
    fn input(&self, file: &Path, part: Part) -> Result<Vec<OsString>, Failed> {
        let format = if known(file, true)? == Kind::WebM { "matroska" } else { "mov" };
        let mut args: Vec<OsString> = ["-nostdin", "-loglevel", "error", "-y", "-protocol_whitelist", "file", "-f", format].map(OsString::from).into();
        if part.from > 0.0 {
            args.extend(["-ss".into(), format!("{:.3}", part.from).into()]);
        }
        if part.to.is_finite() {
            args.extend(["-t".into(), format!("{:.3}", part.seconds()).into()]);
        }
        args.extend(["-i".into(), file.into()]);
        Ok(args)
    }

    fn make(&self, program: &Path, mut args: Vec<OsString>, to: &Path, stop: &AtomicBool) -> Result<(), Failed> {
        let _ = std::fs::remove_file(to);
        args.push(to.into());
        self.machine.run(program, &args, stop)?;
        made_file(to.into()).map(drop)
    }

    fn convert(&self, convert: &Path, file: &Path, part: Part, preset: &str, to: &Path, stop: &AtomicBool) -> Result<(), Failed> {
        known(file, false)?;
        let mut args: Vec<OsString> = vec!["-s".into(), file.into(), "-o".into(), to.into(), "-p".into(), preset.into(), "--replace".into()];
        if part.from > 0.0 {
            args.extend(["--start".into(), format!("{:.3}", part.from).into()]);
        }
        if part.to.is_finite() {
            args.extend(["--duration".into(), format!("{:.3}", part.seconds()).into()]);
        }
        self.machine.run(convert, &args, stop)?;
        made_file(to.into()).map(drop)
    }
}

/// Only a file that is really a video, by its full path, goes to another program.
fn known(file: &Path, webm: bool) -> Result<Kind, Failed> {
    let kind = file.is_absolute().then(|| Kind::of_file(file).ok().flatten()).flatten();
    match kind {
        Some(Kind::WebM) if !webm => Err(Failed::NotDone(WEBM.into())),
        Some(kind) => Ok(kind),
        None => Err(Failed::NotDone("This file is no MP4, MOV or WebM video.".into())),
    }
}

/// A tool can end without an error and still make nothing, so the file itself is looked at.
fn made_file(path: PathBuf) -> Result<PathBuf, Failed> {
    match std::fs::metadata(&path) {
        Ok(about) if about.len() > 0 => Ok(path),
        _ => Err(Failed::NotDone("This part of the video holds nothing that can be used.".into())),
    }
}
