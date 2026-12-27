//! Installing a speech program on this computer, only after the person said yes on a card.
use super::{words, Question, Reply, Room, Trouble};
use eva_catalog::{fetch, CancelToken, FetchOptions, UreqHttpClient};
use eva_video::Failed;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// The speech model from the makers of whisper.cpp, with the hash that its page shows.
const URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin";
const SHA256: &str = "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe";
const SIZE: u64 = 147_951_465;

/// Gets a file from the internet. Tests put their own here.
pub(super) type Fetch = Box<dyn Fn(&Path, &AtomicBool) -> Result<(), String> + Send + Sync>;

pub(super) fn from_the_internet() -> Fetch {
    Box::new(|to, stop| {
        let cancel = CancelToken::new();
        let options = FetchOptions { sha256: Some(SHA256), size: Some(SIZE), cancel: Some(cancel.clone()), ..Default::default() };
        let done = fetch(URL, to, &options, &UreqHttpClient::default(), |_, _| {
            if stop.load(Ordering::Relaxed) {
                cancel.cancel();
            }
        });
        done.map(drop).map_err(|e| e.to_string())
    })
}

impl Room {
    /// Ask to install whisper.cpp with Homebrew, and do it. False without Homebrew, and when the
    /// person said no.
    pub(super) fn offer_whisper(&self, stop: &AtomicBool) -> Result<bool, Trouble> {
        let brew = self.machine.program("brew");
        let installed = self.machine.program(words::PROGRAM).is_some();
        if brew.is_none() && !installed {
            return Ok(false);
        }
        let folder = words::folder(&self.db.data_dir());
        let first = if installed { "" } else { "Eva runs: brew install whisper-cpp\n" };
        let reply = self.ask(&Question {
            title: "Install whisper.cpp to write down spoken words?".into(),
            action: "install whisper.cpp".into(),
            body: format!(
                "{first}Eva downloads its speech model ggml-base (148 MB) from huggingface.co to {}\nAfter that, spoken words are \
                 written down on this computer and the sound goes to nobody.",
                folder.display()
            ),
            why: "This installs a program and downloads a file.",
        });
        match reply {
            Reply::Yes { keep: true } => {}
            // A program is installed by the person at this computer, not from a phone.
            Reply::Yes { keep: false } => {
                return Err(Trouble::Said("Eva installs a program only after a yes on the computer running it. Open Eva there and ask again.".into()));
            }
            Reply::No | Reply::Nobody => return Ok(false),
        }
        self.db.append_audit("local-owner", "whisper_installed", "brew whisper-cpp, ggml-base");
        if let Some(brew) = brew.filter(|_| !installed) {
            self.machine.run(&brew, &["install".into(), "whisper-cpp".into()], stop).map_err(|failed| match failed {
                Failed::Stopped => Trouble::Stopped,
                _ => Trouble::Said("Homebrew could not install whisper.cpp. Try it in a terminal: brew install whisper-cpp".into()),
            })?;
        }
        std::fs::create_dir_all(&folder).map_err(|_| Trouble::Said("Eva could not make a folder for the speech model.".into()))?;
        (self.fetch)(&folder.join(words::MODEL), stop).map_err(|_| {
            if stop.load(Ordering::Relaxed) {
                Trouble::Stopped
            } else {
                Trouble::Said("The speech model could not be downloaded. Check the connection and ask again.".into())
            }
        })?;
        Ok(true)
    }
}
