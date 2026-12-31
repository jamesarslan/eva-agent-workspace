//! What on this computer writes speech down, and what is missing for it.
use std::path::{Path, PathBuf};
use std::time::Duration;

use eva_voice::both::is_english;
use eva_voice::files::{English, File, LIBRARY, SMALL, TURBO};
use eva_voice::program::WhisperCli;
use eva_voice::whisper::Whisper;
use eva_voice::tiny::{self, CODES, PACKS};

use super::machine::Machine;
use super::own::Engine;

pub(super) const SERVER: &str = "whisper-server";
pub(super) const CLI: &str = "whisper-cli";

/// Models, and Eva's own program in `engine`.
pub(super) fn folder(data: &Path) -> PathBuf {
    data.join("speech")
}

/// Where a program that is missing comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum From {
    Homebrew(PathBuf),
    /// The best first. The next one is for a computer where it does not start.
    Files(Vec<File>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Missing {
    pub packs: Vec<File>,
    pub program: Option<From>,
    pub model: Option<File>,
    /// The library and the model of the engine for English.
    pub english: Vec<File>,
}

impl Missing {
    /// The files that are downloaded, when all goes well.
    pub(super) fn files(&self) -> Vec<File> {
        self.of_whisper().into_iter().chain(self.english.iter().copied()).chain(self.packs.iter().copied()).collect()
    }

    pub(super) fn of_whisper(&self) -> Vec<File> {
        let program = match &self.program {
            Some(From::Files(files)) => files.first().copied(),
            _ => None,
        };
        program.into_iter().chain(self.model).collect()
    }

    pub(super) fn needs_whisper(&self) -> bool {
        self.program.is_some() || self.model.is_some()
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Here {
    pub tiny: bool,
    /// The speech server of the settings answers.
    pub server: bool,
    /// Eva can start one herself. It is quick enough for words while the person speaks when a
    /// graphics card helps, or when nobody knows.
    pub own: Option<(Engine, bool)>,
    /// The program that writes a whole file down.
    pub cli: Option<WhisperCli>,
    /// It writes English down with fewer mistakes, and nothing else. It always has a graphics card.
    pub english: Option<Engine>,
    /// Nothing but English is written down: the person speaks nothing else, or whisper cannot come here.
    pub only_english: bool,
    /// Languages other than English are written down here, or can be after a setup.
    pub others: bool,
    /// What one press would get.
    pub missing: Option<Missing>,
}

impl Here {
    pub(super) fn tiny_installed(data: &Path) -> bool {
        let folder = folder(data);
        PACKS.into_iter().all(|file| is_whole(&folder, file))
    }

    /// `languages` may be spoken. None means that nobody said which. `no_english` says that the
    /// engine for English did not start here, so whisper writes or is offered, where it can come.
    pub(super) fn look(machine: &dyn Machine, data: &Path, url: &str, languages: &[String], no_english: bool) -> Self {
        if Whisper::new(url).answers(Duration::from_secs(3)) {
            return Self { server: true, others: true, ..Self::default() };
        }
        let folder = folder(data);
        let packs = if tiny::supports(languages) {
            let absent: Vec<_> = PACKS.into_iter().filter(|f| !is_whole(&folder, *f)).collect();
            if absent.is_empty() {
                return Self { tiny: true, others: true, ..Self::default() };
            }
            absent
        } else {
            Vec::new()
        };
        let computer = machine.computer();
        let wanted = computer.model(languages);
        let model = best_model(&folder, wanted);
        let own = program_in(&folder.join("engine"));
        let quick = own.as_deref().is_none_or(for_a_graphics_card);
        let program = own.or_else(|| machine.program(SERVER));
        let from = || match computer.programs() {
            files if !files.is_empty() => Some(From::Files(files)),
            // Homebrew brings both programs. When it left out the server, asking it again does not help.
            _ if machine.program(CLI).is_some() => None,
            _ => machine.program("brew").map(From::Homebrew),
        };
        let mut missing = Missing {
            packs: Vec::new(),
            program: if program.is_some() { None } else { from() },
            model: (!is_whole(&folder, wanted)).then_some(wanted),
            english: Vec::new(),
        };
        let cli = machine.program(CLI);
        let by_whisper = model.is_some() && (program.is_some() || cli.is_some());
        let others = program.is_some() || cli.is_some() || missing.program.is_some();
        let spoken = languages.is_empty() || languages.iter().any(|code| is_english(code));
        let parts = |files: &English| {
            let (library, model) = (folder.join(files.folder()), folder.join(files.model.name));
            let missing: Vec<File> = [(files.library, library.join(LIBRARY).is_file()), (files.model, is_whole(&folder, files.model))]
                .into_iter().filter(|(_, here)| !here).map(|(file, _)| file).collect();
            (library, model, missing)
        };
        // Somebody who has whisper still hears why the better engine did not come.
        let hopeless = |files: &English| no_english && others && (!by_whisper || parts(files).2.is_empty());
        let ears = computer.english().filter(|files| spoken && !hopeless(files)).and_then(|files| Some((machine.ears()?, files)));
        let only_english = ears.is_some() && (!others || (!languages.is_empty() && languages.iter().all(|code| is_english(code))));
        if only_english || !others {
            missing = Missing::default();
        }
        let english = ears.and_then(|(program, files)| {
            let (library, model, not_here) = parts(&files);
            missing.english = not_here;
            missing.english.is_empty().then_some(Engine { program, model, library: Some(library) })
        });
        // The three-language setup can run without an external program.
        // Leave working engines and all other language choices alone.
        if !by_whisper && !packs.is_empty() && CODES.iter().all(|l| languages.iter().any(|a| a == l)) {
            return Self { others: true, missing: Some(Missing { packs, ..Missing::default() }), ..Self::default() };
        }
        Self {
            tiny: false,
            server: false,
            cli: cli.zip(model.clone()).map(|(program, model)| WhisperCli { program, model }),
            own: program.zip(model).map(|(program, model)| (Engine { program, model, library: None }, quick)),
            english, only_english, others,
            missing: (missing != Missing::default()).then_some(missing),
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.tiny || self.has_server() || self.cli.is_some()
    }

    pub(super) fn has_server(&self) -> bool {
        self.server || self.own.is_some() || self.by_english_alone()
    }

    fn by_english_alone(&self) -> bool {
        self.only_english && self.english.is_some()
    }

    /// Words may come while the person speaks.
    pub(super) fn live(&self) -> bool {
        self.server || self.by_english_alone() || self.own.as_ref().is_some_and(|(_, quick)| *quick)
    }
}

/// The server in this folder.
pub(super) fn program_in(folder: &Path) -> Option<PathBuf> {
    Some(folder.join(format!("{SERVER}{}", std::env::consts::EXE_SUFFIX))).filter(|program| program.is_file())
}

/// Libraries for a graphics card lie beside the program.
fn for_a_graphics_card(program: &Path) -> bool {
    let beside = program.parent().and_then(|folder| std::fs::read_dir(folder).ok());
    beside.into_iter().flatten().flatten().any(|entry| entry.file_name().to_string_lossy().contains("cuda"))
}

/// A file whose size is right was checked when it came.
fn is_whole(folder: &Path, file: File) -> bool {
    std::fs::metadata(folder.join(file.name)).is_ok_and(|found| found.is_file() && found.len() == file.bytes)
}

/// The wanted model, else the best that is here.
pub(super) fn best_model(folder: &Path, wanted: File) -> Option<PathBuf> {
    let known = [wanted, TURBO, SMALL].into_iter().find(|file| is_whole(folder, *file)).map(|file| folder.join(file.name));
    known.or_else(|| {
        let ours = |path: &Path| [TURBO, SMALL].iter().any(|file| path.file_name().is_some_and(|name| name == file.name));
        let files = std::fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path());
        files.filter(|path| path.extension().is_some_and(|end| end == "bin") && !ours(path)).min()
    })
}
