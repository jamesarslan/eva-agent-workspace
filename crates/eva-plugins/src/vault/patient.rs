//! Reading a vault that may ask for its password first. A window that nobody answers must not hold
//! up the program, and one window is enough.
use super::{HostVault, Vault, VaultError, WithFile};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

type Answer = Result<Option<String>, VaultError>;

/// One read that several can wait for.
struct Read {
    since: Instant,
    answer: Mutex<Option<Answer>>,
    done: Condvar,
}

#[derive(Default)]
struct Reads {
    running: Mutex<BTreeMap<(String, String), Arc<Read>>>,
    /// One after the other: the first opens the vault for the next ones.
    turn: Mutex<()>,
}

static READS: std::sync::LazyLock<Arc<Reads>> = std::sync::LazyLock::new(Arc::default);

/// A vault whose reads end after a while with "could not be opened". The question stays open, and a
/// later read of the same key gets its answer instead of asking again.
#[derive(Clone)]
pub struct PatientVault {
    inner: Arc<dyn Vault + Send + Sync>,
    reads: Arc<Reads>,
    patience: Duration,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|e| e.into_inner())
}

impl PatientVault {
    /// The store of `data_dir`, where `eva` keeps its keys too: the system vault, whose questions
    /// the whole program shares, with the file behind it that a person agreed to.
    pub fn for_dir(data_dir: impl AsRef<Path>, patience: Duration) -> Self {
        let store = HostVault::open(&data_dir);
        let reads = if matches!(store, HostVault::System(_)) { Arc::clone(&READS) } else { Arc::default() };
        Self { inner: Arc::new(WithFile::new(store, data_dir)), reads, patience }
    }

    /// Another vault, with questions of its own.
    pub fn of(inner: Arc<dyn Vault + Send + Sync>, patience: Duration) -> Self {
        Self { inner, reads: Arc::default(), patience }
    }

    /// Whether a question is still open.
    pub fn is_asking(&self) -> bool {
        !held(&self.reads.running).is_empty()
    }

    /// The same questions, waited for longer or shorter.
    pub fn with_patience(&self, patience: Duration) -> Self {
        Self { patience, ..self.clone() }
    }
}

impl Vault for PatientVault {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        self.inner.put(service, account, value)
    }

    fn get(&self, service: &str, account: &str) -> Answer {
        let place = (service.to_string(), account.to_string());
        let (read, since) = {
            let mut running = held(&self.reads.running);
            let read = match running.get(&place) {
                Some(read) => Arc::clone(read),
                None => {
                    let read = Arc::new(Read { since: Instant::now(), answer: Mutex::new(None), done: Condvar::new() });
                    let (reads, inner, own) = (Arc::clone(&self.reads), Arc::clone(&self.inner), Arc::clone(&read));
                    let at = place.clone();
                    let work = move || {
                        let answer = {
                            let _turn = held(&reads.turn);
                            inner.get(&at.0, &at.1)
                        };
                        *held(&own.answer) = Some(answer);
                        held(&reads.running).remove(&at);
                        own.done.notify_all();
                    };
                    std::thread::Builder::new()
                        .name("vault".into())
                        .spawn(work)
                        .map_err(|e| VaultError::Backend(e.to_string()))?;
                    running.insert(place, Arc::clone(&read));
                    read
                }
            };
            // Several keys wait for the same window, so all together wait only once.
            let since = running.values().map(|read| read.since).min().unwrap_or(read.since);
            (read, since)
        };
        let left = self.patience.saturating_sub(since.elapsed());
        let (answer, _) = read
            .done
            .wait_timeout_while(held(&read.answer), left, |answer| answer.is_none())
            .unwrap_or_else(|e| e.into_inner());
        answer.clone().unwrap_or_else(|| Err(VaultError::Backend("the credential vault is locked and waits for its password".into())))
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        self.inner.delete(service, account)
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        self.inner.has(service, account)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryVault;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Asks for a password that nobody types before `open`.
    #[derive(Default)]
    struct Locked {
        inner: MemoryVault,
        open: Mutex<bool>,
        opened: Condvar,
        windows: AtomicUsize,
    }

    impl Vault for Locked {
        fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
            self.inner.put(service, account, value)
        }
        fn get(&self, service: &str, account: &str) -> Answer {
            let open = held(&self.open);
            if !*open {
                self.windows.fetch_add(1, Ordering::SeqCst);
            }
            drop(self.opened.wait_while(open, |open| !*open).unwrap());
            self.inner.get(service, account)
        }
        fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
            self.inner.delete(service, account)
        }
        fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
            self.inner.has(service, account)
        }
    }

    #[test]
    fn a_locked_vault_holds_nobody_up_and_asks_once() {
        let locked = Arc::new(Locked::default());
        for account in ["one", "two", "three"] {
            locked.put("demo", account, account).unwrap();
        }
        let vault = PatientVault::of(locked.clone(), Duration::from_millis(200));
        let start = Instant::now();
        for account in ["one", "two", "three", "one"] {
            assert!(matches!(vault.get("demo", account), Err(VaultError::Backend(_))));
        }
        assert!(start.elapsed() < Duration::from_millis(700), "{:?}", start.elapsed());
        assert!(vault.is_asking());
        let patient = vault.with_patience(Duration::from_secs(60));
        let later = std::thread::spawn(move || patient.get("demo", "two"));
        std::thread::sleep(Duration::from_millis(50));
        *held(&locked.open) = true;
        locked.opened.notify_all();
        assert_eq!(later.join().unwrap().unwrap().as_deref(), Some("two"));
        assert_eq!(locked.windows.load(Ordering::SeqCst), 1, "one window is enough");
        assert_eq!(vault.get("demo", "none").unwrap(), None);
    }
}
