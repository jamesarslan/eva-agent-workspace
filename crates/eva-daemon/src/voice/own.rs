//! The speech server that Eva starts herself. It listens on this computer only, on a free port and
//! below a path that nobody can guess, and what it prints is thrown away.
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use eva_engines::{EngineHost, RealHost};
use eva_voice::engine::{Stop, Trouble};
use eva_voice::program::command;
use eva_voice::whisper::Whisper;
use serde::{Deserialize, Serialize};

/// Without speech for so long it is stopped, which gives back the memory of the model.
const IDLE: Duration = Duration::from_secs(600);
/// A large model on a slow disk.
const START: Duration = Duration::from_secs(120);
/// When another engine can write in the meantime, nobody waits longer than this for a model. On a busy
/// Mac one took 8 seconds.
pub(super) const SOON: Duration = Duration::from_secs(15);
const LOOK: Duration = Duration::from_millis(100);

/// A program and its model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Engine {
    pub program: PathBuf,
    pub model: PathBuf,
    /// The folder with the library of `eva-ears`. `None` for whisper.
    pub library: Option<PathBuf>,
}

struct Server {
    of: Engine,
    child: Child,
    whisper: Whisper,
    /// It answered once.
    up: bool,
    born: Instant,
    used: Instant,
    record: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.record);
    }
}

#[derive(Clone, Default)]
pub(crate) struct Own(Arc<Mutex<Option<Server>>>);

/// Enough to know the same process again after a restart of Eva.
#[derive(Serialize, Deserialize)]
struct Record {
    pid: u32,
    start: String,
}

/// Where the running server is noted: whisper, and the one for English.
pub(super) const WHISPER: &str = "speech.json";
pub(super) const ENGLISH: &str = "speech-english.json";

pub(super) fn record(data: &Path, of: &str) -> PathBuf {
    data.join("run").join(of)
}

/// Stop the servers that an Eva before this one left behind, for example after a crash.
pub(super) fn sweep(data: &Path) {
    [WHISPER, ENGLISH].iter().for_each(|of| sweep_one(&record(data, of)));
}

fn sweep_one(file: &Path) {
    let Ok(raw) = std::fs::read(file) else { return };
    let _ = std::fs::remove_file(file);
    let Ok(left) = serde_json::from_slice::<Record>(&raw) else { return };
    let host = RealHost::default();
    if host.process_identity(left.pid).is_some_and(|now| !left.start.is_empty() && now.start_id == left.start) {
        let _ = host.kill_process(left.pid);
    }
}

fn threads() -> usize {
    // More than eight do not make whisper quicker, and the computer has other work.
    thread::available_parallelism().map_or(4, |all| (all.get() / 2).clamp(2, 8))
}

impl Server {
    fn start(of: &Engine, record: PathBuf) -> std::io::Result<Self> {
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let path = format!("/{}", uuid::Uuid::new_v4().simple());
        let mut command = command(&of.program);
        command.args(["--host", "127.0.0.1", "--port", &port.to_string(), "--request-path", &path, "--threads", &threads().to_string(), "--model"]);
        command.arg(&of.model);
        if let Some(library) = &of.library {
            command.arg("--library").arg(library);
        }
        if let Some(folder) = of.model.parent() {
            command.current_dir(folder);
        }
        let child = command.spawn()?;
        let at = format!("http://127.0.0.1:{port}{path}");
        let whisper = if of.library.is_some() { Whisper::other(&at) } else { Whisper::new(&at) };
        let server = Self { of: of.clone(), whisper, child, up: false, born: Instant::now(), used: Instant::now(), record };
        server.note();
        Ok(server)
    }

    fn note(&self) {
        let pid = self.child.id();
        let start = RealHost::default().process_identity(pid).map_or(String::new(), |now| now.start_id);
        if let (Some(folder), Ok(raw)) = (self.record.parent(), serde_json::to_vec(&Record { pid, start })) {
            let _ = std::fs::create_dir_all(folder);
            let _ = std::fs::write(&self.record, raw);
        }
    }

    fn runs(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Own {
    fn server(&self) -> MutexGuard<'_, Option<Server>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The running server, started when it has to be, once it answers.
    pub(super) fn up(&self, of: &Engine, record: PathBuf, stop: &Stop) -> Result<Whisper, Trouble> {
        self.up_within(START, of, record, stop).inspect_err(|trouble| {
            if *trouble == Trouble::Slow {
                self.stop();
            }
        })
    }

    /// The same, but nobody waits for a server that began longer ago than this. It goes on getting
    /// ready, for the next time.
    pub(super) fn up_within(&self, patience: Duration, of: &Engine, record: PathBuf, stop: &Stop) -> Result<Whisper, Trouble> {
        let mut tries = 0;
        loop {
            let (whisper, waited) = {
                let mut now = self.server();
                if !now.as_mut().is_some_and(|server| server.of == *of && server.runs()) {
                    // A second try helps when another program took the port in between.
                    if tries == 2 {
                        *now = None;
                        return Err(Trouble::Away);
                    }
                    tries += 1;
                    *now = None;
                    *now = Some(Server::start(of, record.clone()).map_err(|_| Trouble::Away)?);
                    self.stop_when_idle();
                }
                let server = now.as_mut().ok_or(Trouble::Away)?;
                server.used = Instant::now();
                if server.up {
                    return Ok(server.whisper.clone());
                }
                (server.whisper.clone(), server.born.elapsed())
            };
            if whisper.answers(Duration::from_secs(1)) {
                if let Some(server) = self.server().as_mut() {
                    server.up = true;
                }
                return Ok(whisper);
            }
            if stop.is_stopped() {
                return Err(Trouble::Stopped);
            }
            if waited > patience {
                return Err(Trouble::Slow);
            }
            thread::sleep(LOOK);
        }
    }

    pub(super) fn used(&self) {
        if let Some(server) = self.server().as_mut() {
            server.used = Instant::now();
        }
    }

    pub(super) fn stop(&self) {
        *self.server() = None;
    }

    /// One thread for each server. It ends with it.
    fn stop_when_idle(&self) {
        let all = Arc::downgrade(&self.0);
        thread::spawn(move || {
            let mut mine = None;
            loop {
                thread::sleep(IDLE / 20);
                let Some(all) = all.upgrade() else { return };
                let mut now = all.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(server) = now.as_ref() else { return };
                if *mine.get_or_insert(server.child.id()) != server.child.id() {
                    return;
                }
                if server.used.elapsed() > IDLE {
                    *now = None;
                    return;
                }
            }
        });
    }
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A server of this name that answers. It is this test program again, with [`a_speech_server`].
    pub(crate) fn program(folder: &Path, name: &str) -> PathBuf {
        let program = folder.join(name);
        let test = std::env::current_exe().unwrap();
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}/asked'\nwhile [ $# -gt 0 ]; do [ \"$1\" = --port ] && port=$2; shift; done\n\
             EVA_TEST_SPEECH_PORT=$port exec '{}' --ignored --exact voice::own::tests::a_speech_server --nocapture\n",
            folder.display(),
            test.display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    #[test]
    #[ignore = "it is started by other tests and never ends"]
    fn a_speech_server() {
        let Some(port) = std::env::var("EVA_TEST_SPEECH_PORT").ok().and_then(|port| port.parse::<u16>().ok()) else { return };
        eva_voice::fake::Server::on(TcpListener::bind(("127.0.0.1", port)).unwrap());
        // A test that is killed leaves nothing behind for long.
        thread::sleep(Duration::from_secs(60));
    }

    fn alive(pid: u32) -> bool {
        RealHost::default().process_identity(pid).is_some()
    }

    #[test]
    fn it_starts_once_listens_only_here_and_ends_when_told() {
        let data = tempfile::tempdir().unwrap();
        let of = Engine { program: program(data.path(), "whisper-server"), model: data.path().join("model.bin"), library: None };
        let (own, note) = (Own::default(), record(data.path(), WHISPER));
        let first = own.up(&of, note.clone(), &Stop::default()).unwrap();
        let pid = own.server().as_ref().unwrap().child.id();
        assert_eq!(format!("{first:?}"), format!("{:?}", own.up(&of, note.clone(), &Stop::default()).unwrap()));
        assert_eq!(own.server().as_ref().unwrap().child.id(), pid, "one server for all");
        let asked = std::fs::read_to_string(data.path().join("asked")).unwrap();
        assert!(asked.starts_with("--host 127.0.0.1 --port ") && asked.contains("--request-path /"), "{asked}");
        assert!(!asked.contains("--convert") && !asked.contains("--print"), "{asked}");
        assert!(note.is_file());
        // Another model takes its place.
        assert!(!asked.contains("--library"), "{asked}");
        let other = Engine { model: data.path().join("other.gguf"), library: Some(data.path().join("lib")), ..of };
        own.up(&other, note.clone(), &Stop::default()).unwrap();
        assert!(!alive(pid));
        let asked = std::fs::read_to_string(data.path().join("asked")).unwrap();
        assert!(asked.trim_end().ends_with(&format!("other.gguf --library {}", data.path().join("lib").display())), "{asked}");
        let pid = own.server().as_ref().unwrap().child.id();
        own.stop();
        assert!(!alive(pid) && !note.exists());
    }

    #[test]
    fn nobody_waits_long_for_a_server_that_does_not_answer_when_another_can_write() {
        let data = tempfile::tempdir().unwrap();
        let program = data.path().join("hangs");
        std::fs::write(&program, "#!/bin/sh\nexec sleep 60\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let of = Engine { program, model: data.path().join("model.bin"), library: None };
        let (own, soon) = (Own::default(), Duration::from_millis(300));
        let ask = || own.up_within(soon, &of, record(data.path(), ENGLISH), &Stop::default());
        assert_eq!(ask().err(), Some(Trouble::Slow));
        let pid = own.server().as_ref().unwrap().child.id();
        assert_eq!(ask().err(), Some(Trouble::Slow));
        assert_eq!(own.server().as_ref().unwrap().child.id(), pid, "it goes on getting ready, and nobody waits for it again");
        own.stop();
    }

    #[test]
    fn a_program_that_does_not_run_is_away() {
        let data = tempfile::tempdir().unwrap();
        let of = Engine { program: "false".into(), model: data.path().join("model.bin"), library: None };
        assert_eq!(Own::default().up(&of, record(data.path(), WHISPER), &Stop::default()).err(), Some(Trouble::Away));
        let of = Engine { program: data.path().join("none"), ..of };
        assert_eq!(Own::default().up(&of, record(data.path(), WHISPER), &Stop::default()).err(), Some(Trouble::Away));
    }

    #[test]
    fn a_server_that_was_left_behind_ends_at_the_next_start_and_no_other_program_does() {
        let data = tempfile::tempdir().unwrap();
        let start = || std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let (mut left, mut other) = (start(), start());
        let identity = |child: &Child| RealHost::default().process_identity(child.id()).unwrap().start_id;
        let note = |of: &str, pid: u32, start: String| {
            std::fs::create_dir_all(data.path().join("run")).unwrap();
            std::fs::write(record(data.path(), of), serde_json::to_vec(&Record { pid, start }).unwrap()).unwrap();
        };
        note(WHISPER, other.id(), "another start".into());
        sweep(data.path());
        assert!(other.try_wait().unwrap().is_none(), "the number belongs to another program now");
        other.kill().unwrap();
        other.wait().unwrap();
        let mut english = start();
        note(WHISPER, left.id(), identity(&left));
        note(ENGLISH, english.id(), identity(&english));
        sweep(data.path());
        assert!(!left.wait().unwrap().success() && !english.wait().unwrap().success());
        assert!(!record(data.path(), WHISPER).exists() && !record(data.path(), ENGLISH).exists());
        sweep(data.path());
    }
}
