//! The recordings that come in now. Each has one thread, which has the engine write down what the
//! take asks for.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use eva_voice::engine::{About, Engine, Heard, Stop, Trouble};
use eva_voice::spell::names;
use eva_voice::take::{Pace, Take};
use eva_voice::wire::{NewTake, Said, IDLE_SECONDS, TAKES_AT_ONCE};
use tokio::sync::Notify;

use super::here::Here;
use super::Voice;

/// The end of a take answers within a minute.
const END: Duration = Duration::from_secs(58);
const IDLE: Duration = Duration::from_secs(IDLE_SECONDS);

#[derive(Clone, Default)]
pub(super) struct Takes(Arc<Mutex<HashMap<String, Arc<Running>>>>);

pub(super) struct Running {
    about: NewTake,
    take: Mutex<Take>,
    /// For the thread: there may be something to do.
    work: Condvar,
    /// For the page: something was done.
    done: Notify,
    /// Ends the request that runs now, when nobody needs it after the end.
    look: Mutex<Option<Arc<Stop>>>,
    /// Ends whatever runs, because the take is gone.
    gone: AtomicBool,
    all: Mutex<Option<Arc<Stop>>>,
    seen: Mutex<Instant>,
    /// Requests that wait for the text now.
    waits: AtomicUsize,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Counts a request that waits, also when its page goes away.
struct Waits<'a>(&'a Running);

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        self.0.waits.fetch_sub(1, Ordering::SeqCst);
        self.0.see();
    }
}

impl Takes {
    /// `None` when enough of them are written down already.
    pub(super) fn start(&self, st: &Voice, here: &Here, about: NewTake) -> Option<String> {
        let id = uuid::Uuid::new_v4().simple().to_string();
        // `whisper-cli` finds the language and the words in one go.
        let find = about.languages.len() > 1 && here.has_server();
        let pace = Pace { live: here.live(), before: *lock(&st.desk.quickest), find };
        let running = Arc::new(Running {
            about, take: Mutex::new(Take::new(pace)), work: Condvar::new(), done: Notify::new(), look: Mutex::default(), gone: AtomicBool::new(false),
            all: Mutex::default(), seen: Mutex::new(Instant::now()), waits: AtomicUsize::new(0),
        });
        {
            let mut all = lock(&self.0);
            if all.values().filter(|other| !other.is_written()).count() >= TAKES_AT_ONCE {
                return None;
            }
            all.insert(id.clone(), running.clone());
        }
        let (own, voice) = (running.clone(), st.clone());
        if std::thread::Builder::new().name("speech".into()).spawn(move || own.write_down(&voice)).is_err() {
            self.drop(&id);
            return None;
        }
        let (all, name) = (self.clone(), id.clone());
        tokio::spawn(async move {
            while !running.gone.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if lock(&running.seen).elapsed() >= IDLE && running.waits.load(Ordering::SeqCst) == 0 {
                    all.drop(&name);
                }
            }
        });
        Some(id)
    }

    pub(super) fn get(&self, id: &str) -> Option<Arc<Running>> {
        let found = lock(&self.0).get(id).cloned();
        found.inspect(|running| running.see())
    }

    pub(super) fn drop(&self, id: &str) {
        let found = lock(&self.0).remove(id);
        if let Some(running) = found {
            running.leave();
        }
    }

    pub(super) fn drop_all(&self) {
        let all: Vec<_> = lock(&self.0).drain().collect();
        all.iter().for_each(|(_, running)| running.leave());
    }
}

impl Running {
    fn see(&self) {
        *lock(&self.seen) = Instant::now();
    }

    pub(super) fn take(&self) -> MutexGuard<'_, Take> {
        lock(&self.take)
    }

    pub(super) fn wake(&self) {
        self.work.notify_all();
    }

    fn is_written(&self) -> bool {
        matches!(self.take().said(), Some(Ok(_)))
    }

    fn leave(&self) {
        self.gone.store(true, Ordering::SeqCst);
        if let Some(stop) = lock(&self.all).take() {
            stop.stop();
        }
        self.wake();
        self.done.notify_waiters();
    }

    /// The text of everything. A look at words that this replaces does not hold it up. A server with
    /// a graphics card notices only after a part of its work that nobody waits any more, so a look
    /// that has all the speech goes on: its words are the text.
    pub(super) async fn end(&self) -> Result<Said, Trouble> {
        let start = Instant::now();
        self.waits.fetch_add(1, Ordering::SeqCst);
        let _waits = Waits(self);
        let has_all = self.take().end();
        if let Some(look) = lock(&self.look).take().filter(|_| !has_all) {
            look.stop();
        }
        self.wake();
        loop {
            let done = self.done.notified();
            let (said, sound_ms) = {
                let take = self.take();
                (take.said(), take.ms())
            };
            if let Some(said) = said {
                return said.map(|(text, language)| Said { text, language, sound_ms, took_ms: start.elapsed().as_millis() as u64 });
            }
            if self.gone.load(Ordering::SeqCst) {
                return Err(Trouble::Stopped);
            }
            if tokio::time::timeout(END.saturating_sub(start.elapsed()), done).await.is_err() {
                return Err(Trouble::Slow);
            }
        }
    }

    /// The thread of this take.
    fn write_down(&self, st: &Voice) {
        // A server that has to start begins with it while the person speaks.
        let warm = Arc::new(Stop::default());
        *lock(&self.all) = Some(warm.clone());
        let mut engine = if self.gone.load(Ordering::SeqCst) { None } else { st.engine(&self.about.languages, &warm).ok() };
        while let Some((job, stop)) = self.wait_for_a_job() {
            let found = OnceLock::new();
            let about = About { languages: &self.about.languages, hints: &self.about.hints, known: job.known(), found: Some(&found), only_language: job.only_language() };
            let heard = st.hear(&mut engine, &job.sound, about, &stop);
            lock(&self.look).take();
            let mut take = self.take();
            if let Some(language) = found.get() {
                take.found(&job, language);
            }
            take.done(job, heard, Instant::now());
            if let Some(quickest) = take.quickest() {
                *lock(&st.desk.quickest) = Some(quickest);
            }
            drop(take);
            self.done.notify_waiters();
        }
        self.done.notify_waiters();
    }

    /// `None` when the text is whole or the take is gone.
    fn wait_for_a_job(&self) -> Option<(eva_voice::take::Job, Arc<Stop>)> {
        let mut take = self.take();
        loop {
            if self.gone.load(Ordering::SeqCst) {
                return None;
            }
            if let Some(job) = take.next(Instant::now()) {
                let stop = Arc::new(Stop::default());
                *lock(&self.all) = Some(stop.clone());
                // The take is still locked, so its end sees this request.
                *lock(&self.look) = job.may_be_stopped().then(|| stop.clone());
                if self.gone.load(Ordering::SeqCst) {
                    stop.stop();
                }
                return Some((job, stop));
            }
            if matches!(take.said(), Some(Ok(_))) {
                return None;
            }
            self.done.notify_waiters();
            take = self.work.wait_timeout(take, Duration::from_millis(500)).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl Voice {
    /// One request. An engine that went away in the meantime is looked for again, once.
    fn hear(&self, engine: &mut Option<Arc<dyn Engine>>, sound: &[i16], about: About<'_>, stop: &Stop) -> Result<Heard, Trouble> {
        let had = engine.is_some();
        for again in [had, false] {
            let own = match engine {
                Some(own) => own.clone(),
                None => engine.insert(self.engine(about.languages, stop)?).clone(),
            };
            self.desk.own.used();
            let heard = own.hear(sound, about, stop);
            self.desk.own.used();
            match heard {
                Err(Trouble::Away) => *engine = None,
                // Here, so that the words while somebody speaks are the ones of the text.
                other => return other.map(|heard| Heard { text: names(&heard.text, about.hints), ..heard }),
            }
            if !again {
                break;
            }
        }
        Err(Trouble::Away)
    }
}

#[cfg(test)]
impl Takes {
    /// As if no request had come for this long.
    pub(super) fn wait(&self, id: &str, time: Duration) {
        *lock(&lock(&self.0)[id].seen) -= time;
    }
}
