//! Getting what is missing, after one press. Everything is first put into `speech/new` and tried
//! there. Only what works takes its place, so a setup that ends half way changes nothing, and the
//! next one goes on where it stopped. Whisper comes first, because it writes down every language. The
//! engine for English follows, and speech works in the meantime.
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eva_catalog::{DownloadError, SPACE_HEADROOM_BYTES};
use eva_engines::unpack;
use eva_voice::engine::{About, Stop};
use eva_voice::files::{File, LIBRARY};
use eva_voice::program::WhisperCli;
use eva_voice::wire::{Setup, SetupState};

use super::here::{best_model, folder, program_in, From, Here, Missing, CLI, SERVER};
use super::machine::Cancel;
use super::own::{record, Engine, Own, WHISPER};
use super::Voice;

#[derive(Default)]
struct Job {
    running: Option<Arc<Cancel>>,
    why: String,
    /// All that the running setup gets, and the bytes of it that took their place already.
    files: Vec<File>,
    placed: u64,
}

#[derive(Clone, Default)]
pub(super) struct Jobs(Arc<Mutex<Job>>);

/// Says that nothing runs any more, however the setup ended.
struct Running(Jobs);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.job().running = None;
    }
}

impl Jobs {
    fn job(&self) -> MutexGuard<'_, Job> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn running(&self) -> bool {
        self.job().running.is_some()
    }

    pub(super) fn cancel(&self) {
        let mut job = self.job();
        job.why.clear();
        if let Some(running) = &job.running {
            running.cancel();
        }
    }

    /// Start, or do nothing while one runs or when nothing is missing.
    pub(super) fn start(&self, st: &Voice, here: &Here, languages: &[String]) {
        let Some(missing) = here.missing.clone() else { return };
        let cancel = Arc::new(Cancel::default());
        {
            let mut job = self.job();
            if job.running.is_some() {
                return;
            }
            *job = Job { running: Some(cancel.clone()), files: missing.files(), ..Job::default() };
        }
        st.db.append_audit("local-owner", "speech_setup", &missing.files().iter().map(|file| file.name).collect::<Vec<_>>().join(", "));
        let languages = languages.to_vec();
        let (st, running) = (st.clone(), Running(self.clone()));
        std::thread::spawn(move || {
            let ended = Work { st: &st, missing: &missing, languages: &languages, cancel: &cancel, new: folder(&st.data).join("new") }.run();
            // The page asks right after the end, so the look has to be there by then.
            st.look_again(&languages, true);
            eva_local::default_cache().invalidate_doctor();
            if let Err(why) = ended {
                running.0.job().why = if cancel.is_cancelled() { String::new() } else { why.into() };
            }
        });
    }

    /// What the page shows. `may` is false for a page that is not on this computer.
    pub(super) fn state(&self, data: &Path, here: &Here, may: bool) -> Option<Setup> {
        let missing = here.missing.as_ref()?;
        let better = here.ready() && !missing.needs_whisper();
        let new = folder(data).join("new");
        let size = |path: PathBuf| std::fs::metadata(path).map_or(0, |found| found.len());
        let here = |file: &File| size(new.join(file.name)).max(size(new.join(format!("{}.part", file.name)))).min(file.bytes);
        let job = self.job();
        let state = match (&job.running, job.why.is_empty()) {
            (Some(_), _) => SetupState::Running,
            (None, false) => SetupState::Failed,
            (None, true) => SetupState::Offer,
        };
        // A half that is done does not make the whole smaller.
        let (files, placed) = if job.running.is_some() { (job.files.clone(), job.placed) } else { (missing.files(), 0) };
        let (bytes, done) = files.iter().fold((0, placed), |(bytes, done), file| (bytes + file.bytes, done + here(file)));
        Some(Setup { state, bytes, done, why: job.why.clone(), may, better })
    }
}

const NOT_WRITTEN: &str = "Eva cannot write to her data folder on this computer.";
const NO_ROOM: &str = "There is not enough room on the disk.";
const NO_START: &str = "The speech engine does not start on this computer.";

fn sentence(why: DownloadError) -> &'static str {
    match why {
        DownloadError::NoSpace { .. } | DownloadError::DiskFull => NO_ROOM,
        DownloadError::Unwritable { .. } => NOT_WRITTEN,
        DownloadError::ChecksumMismatch { .. } | DownloadError::ExistingMismatch { .. } => "The download was damaged. Try again.",
        DownloadError::NotAvailable { .. } => "A file is no longer there. Update Eva and try again.",
        _ => "The download stopped. Check the connection and try again.",
    }
}

/// What an archive that was unpacked is for. The usual one has a single folder in it.
fn unpacked<T>(archive: &Path, find: impl Fn(&Path) -> Option<T>) -> Option<T> {
    let inside = std::fs::read_dir(archive).ok()?.flatten().map(|entry| entry.path());
    std::iter::once(archive.to_path_buf()).chain(inside).find_map(|folder| find(&folder))
}

const ARCHIVES: [&str; 2] = [".zip", ".tar.gz"];

struct Work<'a> {
    st: &'a Voice,
    missing: &'a Missing,
    languages: &'a [String],
    cancel: &'a Cancel,
    new: PathBuf,
}

impl Work<'_> {
    fn run(&self) -> Result<(), &'static str> {
        std::fs::create_dir_all(&self.new).map_err(|_| NOT_WRITTEN)?;
        self.has_room()?;
        for file in &self.missing.packs {
            let from = self.get(file)?;
            if self.cancel.is_cancelled() { return Err(NOT_WRITTEN); }
            std::fs::rename(from, folder(&self.st.data).join(file.name)).map_err(|_| NOT_WRITTEN)?;
            self.placed(&[*file]);
        }
        if self.missing.needs_whisper() {
            self.whisper()?;
            self.placed(&self.missing.of_whisper());
            // Speech works from now on.
            self.st.look_again(self.languages, true);
        }
        if !self.missing.english.is_empty() {
            self.english()?;
        }
        let _ = std::fs::remove_dir_all(&self.new);
        Ok(())
    }

    fn placed(&self, files: &[File]) {
        files.iter().for_each(|file| drop(std::fs::remove_file(self.new.join(file.name))));
        self.st.desk.setup.job().placed += files.iter().map(|file| file.bytes).sum::<u64>();
    }

    fn whisper(&self) -> Result<(), &'static str> {
        let machine = &self.st.desk.machine;
        let engine = match &self.missing.program {
            Some(From::Files(files)) => self.first_that_runs(files)?,
            other => {
                if let Some(From::Homebrew(brew)) = other {
                    if !machine.brew(brew, self.cancel) {
                        return Err("Homebrew could not install whisper-cpp. Try it in a terminal: brew install whisper-cpp");
                    }
                }
                let program = program_in(&folder(&self.st.data).join("engine")).or_else(|| machine.program(SERVER)).or_else(|| machine.program(CLI));
                let engine = Engine { program: program.ok_or(NO_START)?, model: self.model()?, library: None };
                if self.runs(&engine) { engine } else { return Err(NO_START) }
            }
        };
        self.take_their_place(&engine)
    }

    /// The library, the model and Eva's own program are tried together, like those of whisper.
    fn english(&self) -> Result<(), &'static str> {
        let machine = &self.st.desk.machine;
        let (home, files) = (folder(&self.st.data), machine.computer().english().ok_or(NO_START)?);
        let mut engine = Engine { program: machine.ears().ok_or(NO_START)?, model: home.join(files.model.name), library: Some(home.join(files.folder())) };
        for file in &self.missing.english {
            let got = self.get(file)?;
            if *file == files.model {
                engine.model = got;
                continue;
            }
            let to = self.new.join("english");
            let _ = std::fs::remove_dir_all(&to);
            unpack(&got, &to).map_err(|_| NOT_WRITTEN)?;
            engine.library = Some(unpacked(&to, |folder| folder.join(LIBRARY).is_file().then(|| folder.to_path_buf())).ok_or(NO_START)?);
        }
        if !self.runs(&engine) {
            // The next look offers whisper, when nothing else writes English down.
            if !self.cancel.is_cancelled() {
                self.st.desk.no_english.store(true, Ordering::SeqCst);
            }
            return Err(NO_START);
        }
        self.st.desk.english.stop();
        for (from, to) in [(engine.library, home.join(files.folder())), (Some(engine.model), home.join(files.model.name))] {
            if let Some(from) = from.filter(|from| from.starts_with(&self.new)) {
                let _ = std::fs::remove_dir_all(&to);
                std::fs::rename(from, to).map_err(|_| NOT_WRITTEN)?;
            }
        }
        Ok(())
    }

    /// An archive grows to about three times its size, and both are there for a moment.
    fn has_room(&self) -> Result<(), &'static str> {
        let files = self.missing.files();
        let unpacked: u64 = files.iter().filter(|file| ARCHIVES.iter().any(|end| file.name.ends_with(end))).map(|file| file.bytes * 3).sum();
        let need = files.iter().map(|file| file.bytes).sum::<u64>() + unpacked + SPACE_HEADROOM_BYTES;
        let done: u64 = std::fs::read_dir(&self.new).into_iter().flatten().flatten().filter_map(|entry| entry.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
        let free = self.st.desk.machine.free(&self.new).unwrap_or(u64::MAX);
        if free.saturating_add(done) < need { Err(NO_ROOM) } else { Ok(()) }
    }

    fn get(&self, file: &File) -> Result<PathBuf, &'static str> {
        let to = self.new.join(file.name);
        self.st.desk.machine.fetch(file, &to, self.cancel).map_err(|why| {
            if matches!(why, DownloadError::ExistingMismatch { .. }) {
                let _ = std::fs::remove_file(&to);
            }
            sentence(why)
        })?;
        Ok(to)
    }

    fn model(&self) -> Result<PathBuf, &'static str> {
        match &self.missing.model {
            Some(file) => self.get(file),
            None => best_model(&folder(&self.st.data), self.st.desk.machine.computer().model(self.languages)).ok_or(NO_START),
        }
    }

    fn first_that_runs(&self, files: &[File]) -> Result<Engine, &'static str> {
        let engine = self.new.join("engine");
        for file in files {
            let archive = self.get(file)?;
            let _ = std::fs::remove_dir_all(&engine);
            unpack(&archive, &engine).map_err(|_| NOT_WRITTEN)?;
            let model = self.model()?;
            if let Some(program) = unpacked(&engine, program_in) {
                let found = Engine { program, model, library: None };
                if self.runs(&found) {
                    return Ok(found);
                }
            }
            if self.cancel.is_cancelled() {
                break;
            }
        }
        Err(NO_START)
    }

    /// The program is really started and writes down a second of silence.
    fn runs(&self, engine: &Engine) -> bool {
        let hears = |ear: &dyn eva_voice::engine::Engine| ear.hear(&[0; 16_000], About { languages: &["en".into()], ..About::default() }, &Stop::default()).is_ok();
        let runs = if engine.program.file_stem().is_some_and(|name| name == CLI) {
            hears(&WhisperCli { program: engine.program.clone(), model: engine.model.clone() })
        } else {
            let own = Own::default();
            let runs = own.up(engine, record(&self.new, WHISPER), &Stop::default()).is_ok_and(|server| hears(&server));
            own.stop();
            runs
        };
        runs && !self.cancel.is_cancelled()
    }

    fn take_their_place(&self, engine: &Engine) -> Result<(), &'static str> {
        // The old program and its model may be in use.
        self.st.desk.own.stop();
        let home = folder(&self.st.data);
        if engine.program.starts_with(&self.new) {
            let _ = std::fs::remove_dir_all(home.join("engine"));
            let folder = engine.program.parent().ok_or(NOT_WRITTEN)?;
            std::fs::rename(folder, home.join("engine")).map_err(|_| NOT_WRITTEN)?;
        }
        if let (true, Some(name)) = (engine.model.starts_with(&self.new), engine.model.file_name()) {
            std::fs::rename(&engine.model, home.join(name)).map_err(|_| NOT_WRITTEN)?;
        }
        // Speech in between may have started the old ones again.
        self.st.desk.own.stop();
        Ok(())
    }
}
