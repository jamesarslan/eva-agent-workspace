//! Who sent a request? A program that one of Eva's agents started may look at Eva, and may use
//! what her own tools for agents need. It may not change her: not her rules, settings, sign-ins,
//! models or approvals. The sign-in token does not tell the two apart, because an agent runs as the
//! same person and can read that file. So Eva asks the computer which program sent the request, and
//! which program started that one, up to herself.
//!
//! This holds however the program was started: through any number of other programs, with an empty
//! environment, or cut loose from the one that started it, when Eva runs as a service. On Windows
//! that holds without a service too, because there Eva keeps what she starts together herself. When
//! she cannot see who sends a request of this computer, she says no. It is no wall. A program that has
//! another program of the person do it, or that writes into Eva's folder itself, passes.
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

mod computer;

use computer::ThisComputer;

/// Whether another Eva started this one, for example in the tests of a project. Then everything
/// around her carries the mark, and it tells nothing.
static BY_ANOTHER: OnceLock<bool> = OnceLock::new();

/// Call once at the start of the service, before she puts the mark on herself.
pub(crate) fn note_start() {
    let _ = BY_ANOTHER.set(eva_worklevel::started_by_eva());
    #[cfg(windows)]
    if let Err(why) = computer::windows::keep_together() {
        eprintln!("Eva cannot tell the programs of her agents from yours once they cut themselves loose: {why}");
    }
}

fn is_first() -> bool {
    BY_ANOTHER.get() == Some(&false)
}

/// The port she really has, from the start of `eva-d` on. The settings may leave the choice to the
/// computer. It is 0 only in tests that serve her pages without starting her.
static PORT: AtomicU16 = AtomicU16::new(0);

pub(crate) fn serving(port: u16) {
    PORT.store(port, Ordering::Relaxed);
}

/// Programs start and end while Eva looks, so she looks again before she gives up.
const LOOKS: usize = 3;

pub(crate) const REFUSED: &str = "Eva does not do this for a program that one of her agents started. Do it yourself, in Eva’s window or in a terminal that you opened outside Eva. If this is your own browser, close it and open it again.";
const HIDDEN: &str = "Eva cannot see which program on this computer asked for this, so she does not do it. Do it in Eva’s window or in a terminal that you opened.";
const GONE: &str = "The program that asked for this has already ended, so Eva cannot tell who it was. Try again.";

/// What this computer knows about its programs.
pub(crate) trait Programs: Send + Sync {
    /// The program that started this one. `None` when there is no such program.
    fn parent(&self, pid: u32) -> Option<u32>;
    /// The command line, empty when it cannot be read.
    fn words(&self, pid: u32) -> Vec<String>;
    /// Whether it carries the mark that Eva puts on what she starts.
    fn is_marked(&self, pid: u32) -> bool;
    /// Whether the mark on the program that asks counts as well as on those above it.
    fn its_own_mark_counts(&self) -> bool {
        true
    }
    /// Whether it belongs to the service that Eva runs as, or on Windows to all that came from her.
    /// That stays so when a program cuts itself loose from the one that started it.
    fn is_in_her_service(&self, pid: u32) -> bool;
    /// Whether a connection from there comes from this computer.
    fn is_here(&self, peer: SocketAddr) -> bool;
    /// The programs that hold the other end of a connection to Eva's `port`, as far as she sees
    /// what they have open.
    fn behind(&self, peer: SocketAddr, port: u16) -> Vec<u32>;
    /// What else the computer knows, when Eva found nobody.
    fn unseen(&self, peer: SocketAddr, port: u16) -> Unseen;
    /// Eva's own ends of the connections with that address: whether the other end still holds on.
    fn her_ends(&self, peer: SocketAddr, port: u16) -> Vec<bool>;
}

/// Whose connection it is when no program shows it as its own.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Unseen {
    /// It is one of these. On Linux they can be many.
    #[cfg_attr(windows, allow(dead_code))]
    By(Vec<u32>),
    /// A program of another account, such as a tunnel's. Eva cannot look into those. The Mac names
    /// the program itself.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    OfAnotherAccount,
    /// A program can hide a connection, for example in a message that nobody has read yet.
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Caller {
    Agent,
    Person,
    /// It ended before Eva could look.
    Gone,
    /// It is on this computer, and Eva cannot see which program it is.
    Hidden,
    /// The computer does not say, for example for a request that came through a tunnel.
    Unknown,
}

/// The programs above this one, nearest first, up to the first one. There is no limit: a line that
/// is too long to follow would hide who started it. `None` when one of them ended meanwhile.
fn above(programs: &dyn Programs, pid: u32) -> Option<Vec<u32>> {
    let mut line: Vec<u32> = Vec::new();
    let mut known = HashSet::from([pid]);
    loop {
        let at = line.last().copied().unwrap_or(pid);
        match programs.parent(at) {
            Some(parent) if parent > 0 && known.insert(parent) => line.push(parent),
            Some(_) => return Some(line),
            None => {
                // Some computers do not show the programs of other accounts. Then the line ends
                // here. When the program below it has another parent now, this one has ended.
                let below = line.len().checked_sub(2).map_or(pid, |at| line[at]);
                return (at != pid && programs.parent(below) == Some(at)).then_some(line);
            }
        }
    }
}

/// Who started `pid`? `me` is Eva herself. `by_mark` also counts the mark: only on the socket,
/// because a browser that `eva open` started carries it and is the person's all the same.
/// `shells` are the terminals in Eva's own page: a person types there, although Eva started them.
pub(crate) fn who(programs: &dyn Programs, me: u32, shells: &[u32], pid: u32, by_mark: bool) -> Caller {
    if pid == me {
        return Caller::Person;
    }
    let look = || Some((above(programs, me)?, above(programs, pid)?));
    let Some((mine, its)) = (0..LOOKS).find_map(|_| look()) else { return Caller::Gone };
    // What Eva and the caller both come from says nothing about the caller.
    let mine: HashSet<u32> = mine.into_iter().collect();
    let mut line = vec![pid];
    line.extend(its.into_iter().take_while(|parent| !mine.contains(parent)));
    // The nearest one decides: a shell of the page, Eva herself or another program with agents.
    let shell = line.iter().position(|one| shells.contains(one));
    let eva = line.iter().position(|one| *one == me);
    if eva.is_some_and(|eva| shell.is_none_or(|shell| eva < shell)) {
        return Caller::Agent;
    }
    if line[..shell.unwrap_or(line.len())].iter().skip(1).any(|one| eva_worklevel::has_agents(&programs.words(*one))) {
        return Caller::Agent;
    }
    if shell.is_some() {
        return Caller::Person;
    }
    if programs.is_in_her_service(pid) || by_mark && line.iter().skip(usize::from(!programs.its_own_mark_counts())).any(|one| programs.is_marked(*one)) {
        return Caller::Agent;
    }
    Caller::Person
}

/// The same for a network connection, which several programs may hold.
fn behind(programs: &dyn Programs, peer: SocketAddr, port: u16, who: impl Fn(u32) -> Caller) -> Caller {
    if !programs.is_here(peer) {
        return Caller::Unknown;
    }
    for look in 0..LOOKS {
        if look > 0 {
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        let hers = programs.her_ends(peer, port);
        // Two connections that differ only at Eva's end. She cannot tell which one this is.
        if hers.len() > 1 {
            return Caller::Hidden;
        }
        let all: Vec<Caller> = programs.behind(peer, port).into_iter().map(&who).collect();
        if let Some(one) = all.iter().find(|one| **one == Caller::Agent).or(all.iter().find(|one| **one != Caller::Gone)) {
            return *one;
        }
        // A program that sends and ends at once must not pass as the first.
        if hers.contains(&false) {
            return Caller::Gone;
        }
        match programs.unseen(peer, port) {
            Unseen::OfAnotherAccount => return Caller::Unknown,
            Unseen::By(them) => {
                let all: Vec<Caller> = them.into_iter().map(&who).collect();
                // An agent's program among those of the person could be the one, so all have to agree.
                if let Some(one) = [Caller::Agent, Caller::Person].into_iter().find(|one| !all.is_empty() && all.iter().all(|it| it == one)) {
                    return one;
                }
            }
            Unseen::Hidden => {}
        }
    }
    Caller::Hidden
}

/// What Eva's own tools for agents send. `eva mcp`, the tools of a chat and the checks of a build
/// have limits of their own behind these.
fn is_for_agents(method: &Method, path: &str) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        // These answers can contain a one-time pairing link.
        return !matches!(path, "/api/local/phone/pair" | "/api/local/channels");
    }
    *method == Method::POST
        && (matches!(
            path,
            "/api/local/mcp" | "/api/local/mcp/chat" | "/api/local/mcp/chat/own-memory" | "/api/evidence/check" | "/api/wb/launch" | "/api/memory/patch" | "/api/spaces"
        ) || path.strip_prefix("/api/runs/").and_then(|rest| rest.strip_suffix("/reply")).is_some_and(|run| !run.is_empty() && !run.contains('/')))
}

/// Eva's own terminal pages and address, to tell who calls.
#[derive(Clone)]
pub(crate) struct Door {
    programs: Arc<dyn Programs>,
    terminal: Arc<eva_terminal::TerminalManager>,
    port: u16,
}

/// The program at the other end of the local socket.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Peer(pub Option<u32>);

#[cfg(unix)]
impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, tokio::net::UnixListener>> for Peer {
    fn connect_info(stream: axum::serve::IncomingStream<'_, tokio::net::UnixListener>) -> Self {
        Self(stream.io().peer_cred().ok().and_then(|peer| peer.pid()).and_then(|pid| u32::try_from(pid).ok()))
    }
}

impl Door {
    pub(crate) fn new(terminal: Arc<eva_terminal::TerminalManager>) -> Self {
        Self { programs: Arc::new(ThisComputer), terminal, port: PORT.load(Ordering::Relaxed) }
    }

    /// `by_mark` also counts the mark on a network connection. That is for `eva` herself.
    fn caller(&self, socket: Option<Peer>, peer: Option<SocketAddr>, by_mark: bool) -> Caller {
        let me = std::process::id();
        let shells = self.terminal.shells();
        let who = |pid, by_mark| who(self.programs.as_ref(), me, &shells, pid, by_mark);
        match (socket, peer) {
            (Some(Peer(Some(pid))), _) => who(pid, is_first()),
            // The socket is on this computer, so there was a program.
            (Some(Peer(None)), _) => Caller::Gone,
            (None, Some(peer)) if computer::CAN_LOOK && self.port != 0 => behind(self.programs.as_ref(), peer, self.port, |pid| who(pid, by_mark && is_first())),
            _ => Caller::Unknown,
        }
    }

    async fn ask(self, ends: Ends, by_mark: bool) -> Caller {
        tokio::task::spawn_blocking(move || self.caller(ends.0, ends.1, by_mark)).await.unwrap_or(Caller::Gone)
    }

    /// Why Eva does not change anything for this program.
    async fn refuses(self, ends: Ends) -> Option<&'static str> {
        match self.ask(ends, false).await {
            Caller::Agent => Some(REFUSED),
            Caller::Gone => Some(GONE),
            Caller::Hidden => Some(HIDDEN),
            Caller::Person | Caller::Unknown => None,
        }
    }

    /// The same for the program at the other end of a pipe.
    #[cfg(windows)]
    pub(crate) async fn refuses_on_pipe(self, peer: Peer) -> Option<&'static str> {
        self.refuses(Ends(Some(peer), None)).await
    }
}

/// The other end of the local socket or of a network connection.
struct Ends(Option<Peer>, Option<SocketAddr>);

impl Ends {
    fn of(req: &Request) -> Self {
        let on_network = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|info| info.0);
        Self(req.extensions().get::<ConnectInfo<Peer>>().map(|info| info.0), on_network)
    }
}

/// In front of everything that changes Eva.
pub(crate) async fn keep_agents_out(State(door): State<Door>, req: Request, next: Next) -> Response {
    if is_for_agents(req.method(), req.uri().path()) {
        return next.run(req).await;
    }
    let Some(why) = door.refuses(Ends::of(&req)).await else { return next.run(req).await };
    crate::phone_pair::drain_body(req.into_body()).await;
    (StatusCode::FORBIDDEN, Json(json!({ "error": why, "code": "started_by_an_agent" }))).into_response()
}

/// `GET /api/local/caller`: what Eva sees of the program that asks. The commands of `eva` that
/// write files themselves ask this first, on the socket or, on Windows, with the token.
pub(crate) async fn api_show(State(door): State<Door>, req: Request) -> Response {
    let agent = match door.ask(Ends::of(&req), true).await {
        Caller::Agent | Caller::Gone | Caller::Hidden => Some(true),
        Caller::Person => Some(false),
        Caller::Unknown => None,
    };
    Json(json!({ "agent": agent })).into_response()
}

#[cfg(test)]
mod tests;
