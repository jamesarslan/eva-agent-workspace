//! One door for each other computer: a port on this one that leads to the Eva there.
//!
//! Eva herself holds the port, not ssh, and passes on what comes through without reading it. So the
//! port never belongs to another program while ssh is away, and the page comes back by itself: the
//! next request after a sleep or a broken connection starts ssh again. When nothing has gone
//! through for a while ssh ends, and a day after the last use a person has to open the door again.
use super::Way;
use eva_machines::eva_way::Door as Kept;
use eva_machines::MachineError;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

/// The ports for doors. The checks for agents know them, so they stay the same few.
const FRONT: RangeInclusive<u16> = 24300..=24319;
/// Where ssh listens for the door in front of it, counted from that door.
const BEHIND: u16 = 20;
/// Every port here that leads to the Eva of another computer.
pub(crate) const PORTS: RangeInclusive<u16> = *FRONT.start()..=*FRONT.end() + BEHIND;

/// How often a door that is in use looks whether the Eva there still answers, and how long it waits.
/// After a sleep ssh would only notice after minutes that its connection is gone.
const PULSE: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 5_000 });
/// It counts as hanging only after two such waits in a row: a busy computer can miss one.
const PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 800 } else { 4_000 });
/// ssh ends when nothing has gone through for this long.
const QUIET: Duration = Duration::from_millis(if cfg!(test) { 1_500 } else { 90_000 });
/// An open page asks again and again. ssh is not started more often than this.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 3_000 });
/// After this long without use a person opens the door again.
const DAY: u64 = 24 * 60 * 60;

/// What a page says when it is loaded while the other computer is away.
const AWAY: &str = "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\n\
Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n\
<!doctype html><meta name=viewport content=\"width=device-width\"><meta http-equiv=refresh content=5><title>Eva</title>\
<style>:root{color-scheme:light dark}body{font:16px system-ui;display:grid;place-items:center;min-height:90vh;margin:0 24px}</style>\
<p>The other computer does not answer. Eva keeps trying.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    /// Nobody uses it.
    Idle,
    Open,
    /// The computer answers and its Eva does not.
    Stopped,
    Away,
}

/// The doors of this Eva. The database handle carries them, like the other things that every route
/// shares.
#[derive(Clone, Default)]
pub(crate) struct Doors(Arc<Mutex<Hung>>);

#[derive(Default)]
struct Hung {
    doors: HashMap<String, Listening>,
    /// The ports of computers that were removed. A page that is still open there holds the sign-in
    /// of its Eva, so the next computer gets another port as long as there is one.
    left: HashSet<u16>,
}

struct Listening {
    door: Arc<Door>,
    task: tokio::task::JoinHandle<()>,
}

impl Hung {
    fn clear(&mut self) {
        let left = &mut self.left;
        self.doors.retain(|_, Listening { door, .. }| {
            let stays = !door.is_over();
            if !stays {
                left.insert(door.port());
            }
            stays
        });
    }
}

impl Doors {
    fn all(&self) -> MutexGuard<'_, Hung> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Take the ports of the doors that were open before, so that a page which is still open finds
    /// its way again. An ssh that was left running ends here, and starts again when it is needed.
    pub async fn restore(&self, way: Arc<dyn Way>) {
        let from = Arc::clone(&way);
        let before = blocking(move || from.doors().into_iter().inspect(|(target, _)| from.close(target)).collect::<Vec<_>>());
        for (target, kept) in before.await.unwrap_or_default() {
            if let Ok(listener) = listen(kept.port).await {
                self.hang(Door::new(Arc::clone(&way), target, kept), listener);
            }
        }
    }

    /// Open the door to `target`, whose Eva listens on port `there`. A person asked for it.
    pub async fn open(&self, way: &Arc<dyn Way>, target: &str, there: u16) -> Result<Arc<Door>, MachineError> {
        let (known, left) = {
            let mut all = self.all();
            all.clear();
            (all.doors.get(target).map(|open| Arc::clone(&open.door)), all.left.clone())
        };
        let door = match known {
            Some(door) => door,
            None => {
                let from = Arc::clone(way);
                let before = blocking(move || from.doors()).await.unwrap_or_default();
                let own = before.iter().find(|(host, _)| host == target).map(|(_, kept)| kept.port);
                let fresh = |port: &u16| !left.contains(port) && before.iter().all(|(_, kept)| kept.port != *port);
                let listener = free(own.into_iter().chain(FRONT.filter(fresh)).chain(left.iter().copied())).await?;
                let port = listener.local_addr().map_err(|e| MachineError::Message(e.to_string()))?.port();
                self.hang(Door::new(Arc::clone(way), target.into(), Kept { port, there, until: 0 }), listener)
            }
        };
        door.renew(there).await?;
        door.turn.lock().await.failed = None;
        door.reach().await?;
        Ok(door)
    }

    /// Two people cannot open the same door twice: the first one stays.
    fn hang(&self, door: Arc<Door>, listener: TcpListener) -> Arc<Door> {
        let mut all = self.all();
        all.clear();
        let hung = all.doors.entry(door.target.clone()).or_insert_with(|| Listening {
            task: tokio::spawn(serve(Arc::clone(&door), listener)),
            door,
        });
        Arc::clone(&hung.door)
    }

    pub fn state(&self, target: &str) -> State {
        self.all().doors.get(target).map_or(State::Idle, |open| open.door.now().state)
    }

    /// The computer is removed. Whatever is open there ends now, and nothing starts after this.
    pub async fn end(&self, target: &str) {
        let Listening { door, task } = {
            let mut all = self.all();
            let Some(open) = all.doors.remove(target) else { return };
            open.door.ended.send_replace(true);
            all.left.insert(open.door.port());
            open
        };
        door.close(State::Idle).await;
        // Closing ssh does not release the listening port. Wait for serve to drop it too.
        let _ = task.await;
    }

    /// This Eva stops, and no way to another computer stays behind. The doors open again with her.
    pub async fn end_all(&self) {
        let targets: Vec<String> = self.all().doors.keys().cloned().collect();
        for target in targets {
            self.end(&target).await;
        }
    }
}

async fn listen(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}

async fn free(ports: impl Iterator<Item = u16>) -> Result<TcpListener, MachineError> {
    for port in ports {
        if let Ok(listener) = listen(port).await {
            return Ok(listener);
        }
    }
    let (first, last) = (FRONT.start(), FRONT.end());
    Err(MachineError::Message(format!("Every port from {first} to {last} is in use on this computer. Close a program that uses one, then try again.")))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

fn broken() -> MachineError {
    MachineError::Message("The connection ended again.".into())
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

struct Now {
    kept: Kept,
    state: State,
    /// Where ssh listens, once it does.
    near: Option<u16>,
    /// When something last went through.
    used: Instant,
}

pub(crate) struct Door {
    way: Arc<dyn Way>,
    target: String,
    now: Mutex<Now>,
    /// Starting and ending ssh, one at a time, and when that last failed.
    turn: tokio::sync::Mutex<Turn>,
    ended: watch::Sender<bool>,
}

#[derive(Default)]
struct Turn {
    failed: Option<(Instant, MachineError)>,
    /// Somebody looks after this door.
    watched: bool,
}

impl Door {
    fn new(way: Arc<dyn Way>, target: String, kept: Kept) -> Arc<Self> {
        let now = Mutex::new(Now { kept, state: State::Idle, near: None, used: Instant::now() });
        Arc::new(Self { way, target, now, turn: Default::default(), ended: watch::Sender::new(false) })
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_over(&self) -> bool {
        *self.ended.borrow()
    }

    pub fn port(&self) -> u16 {
        self.now().kept.port
    }

    /// The port of ssh behind this door.
    pub fn near(&self) -> Option<u16> {
        self.now().near
    }

    /// One day from now, written down with the computer.
    async fn renew(self: &Arc<Self>, there: u16) -> Result<(), MachineError> {
        let kept = {
            let mut now = self.now();
            now.kept = Kept { there, until: seconds() + DAY, ..now.kept };
            now.kept
        };
        let door = Arc::clone(self);
        blocking(move || door.way.keep(&door.target, kept)).await.unwrap_or_else(|| Err(broken()))
    }

    /// A connection to the Eva there. ssh is started when it does not run.
    async fn reach(self: &Arc<Self>) -> Result<TcpStream, MachineError> {
        let mut turn = self.turn.lock().await;
        if let Some((_, why)) = turn.failed.as_ref().filter(|(at, _)| at.elapsed() < AGAIN) {
            return Err(why.clone());
        }
        let reached = self.connect().await;
        match &reached {
            Ok(_) => {
                turn.failed = None;
                if !std::mem::replace(&mut turn.watched, true) {
                    tokio::spawn(Arc::clone(self).look_after());
                }
            }
            Err(why) => {
                let state = if matches!(why, MachineError::PortClosed { .. }) { State::Stopped } else { State::Away };
                let mut now = self.now();
                (now.near, now.state) = (None, state);
                turn.failed = Some((Instant::now(), why.clone()));
            }
        }
        reached
    }

    async fn connect(self: &Arc<Self>) -> Result<TcpStream, MachineError> {
        let kept = self.now().kept;
        if self.is_over() || seconds() >= kept.until || !self.still_saved().await {
            return Err(MachineError::Message("A person has to open this again.".into()));
        }
        let door = Arc::clone(self);
        let near = blocking(move || door.way.open(&door.target, kept.there, kept.port + BEHIND)).await.unwrap_or_else(|| Err(broken()))?;
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, near)).await.map_err(|_| broken())?;
        // ssh still has the port, so it had it all the while and this is not another program.
        let door = Arc::clone(self);
        if !blocking(move || door.way.holds(&door.target, near)).await.unwrap_or(false) {
            return Err(broken());
        }
        let mut now = self.now();
        now.used = Instant::now();
        if now.near.replace(near) != Some(near) {
            now.state = State::Open;
        }
        Ok(stream)
    }

    /// The computer can also be removed with a command, which tells nobody.
    async fn still_saved(self: &Arc<Self>) -> bool {
        let door = Arc::clone(self);
        let saved = blocking(move || door.way.saved(&door.target)).await.unwrap_or(true);
        if !saved {
            self.ended.send_replace(true);
        }
        saved
    }

    /// While the door is in use: end what hangs, and end ssh when nobody uses it any more.
    async fn look_after(self: Arc<Self>) {
        let mut ended = self.ended.subscribe();
        let mut silent = false;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(PULSE) => {}
                _ = over(&mut ended) => return,
            }
            if !self.still_saved().await {
                return;
            }
            if self.now().used.elapsed() >= QUIET {
                return self.close(State::Idle).await;
            }
            match pulse(self.near().unwrap_or_default()).await {
                Some(state) => (self.now().state, silent) = (state, false),
                None if !silent => silent = true,
                None => return self.close(State::Away).await,
            }
            let kept = self.now().kept;
            if kept.until < seconds() + DAY - 60 * 60 {
                let _ = self.renew(kept.there).await;
            }
        }
    }

    /// End ssh. The next request starts it again.
    async fn close(self: &Arc<Self>, state: State) {
        let mut turn = self.turn.lock().await;
        let door = Arc::clone(self);
        blocking(move || door.way.close(&door.target)).await;
        let mut now = self.now();
        (now.near, now.state) = (None, state);
        turn.watched = false;
    }

    async fn carry(self: Arc<Self>, page: TcpStream) {
        let Ok(there) = self.reach().await else { return say_away(page).await };
        let _ = (page.set_nodelay(true), there.set_nodelay(true));
        let ((from_page, to_page), (from_there, to_there)) = (page.into_split(), there.into_split());
        let mut ended = self.ended.subscribe();
        tokio::select! {
            _ = async { tokio::join!(self.pass(from_page, to_there), self.pass(from_there, to_page)) } => {}
            _ = over(&mut ended) => {}
        }
    }

    async fn pass(&self, mut from: OwnedReadHalf, mut to: OwnedWriteHalf) {
        let mut some = vec![0; 16 * 1024];
        while let Ok(length @ 1..) = from.read(&mut some).await {
            self.now().used = Instant::now();
            if to.write_all(&some[..length]).await.is_err() {
                break;
            }
        }
        let _ = to.shutdown().await;
    }
}

async fn over(ended: &mut watch::Receiver<bool>) {
    let _ = ended.wait_for(|ended| *ended).await;
}

async fn serve(door: Arc<Door>, listener: TcpListener) {
    let mut ended = door.ended.subscribe();
    loop {
        tokio::select! {
            page = listener.accept() => match page {
                Ok((page, _)) => drop(tokio::spawn(Arc::clone(&door).carry(page))),
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            _ = over(&mut ended) => return,
        }
    }
}

/// How it looks behind `near`. `None` when ssh is there and nothing comes back at all: it hangs.
async fn pulse(near: u16) -> Option<State> {
    let ask = async {
        // ssh is gone already. A request may be starting it again right now, so it is left alone.
        let Ok(mut stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, near)).await else { return State::Away };
        let _ = stream.write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").await;
        let mut first = [0; 5];
        // ssh takes the connection and closes it when nothing listens there.
        let answers = stream.read_exact(&mut first).await.is_ok() && &first == b"HTTP/";
        if answers { State::Open } else { State::Stopped }
    };
    tokio::time::timeout(PATIENCE, ask).await.ok()
}

/// Only somebody who loads a page reads this. A request of a page that is open just fails, and that
/// page says so itself.
async fn say_away(mut page: TcpStream) {
    let mut asked = vec![0; 8 * 1024];
    let read = tokio::time::timeout(Duration::from_secs(1), page.read(&mut asked)).await;
    let Ok(Ok(length)) = read else { return };
    if String::from_utf8_lossy(&asked[..length]).to_lowercase().contains("\r\nsec-fetch-mode: navigate") {
        let _ = page.write_all(AWAY.as_bytes()).await;
        let _ = page.shutdown().await;
    }
}
