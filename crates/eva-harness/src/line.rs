//! Connections to model servers that a stop ends right away.
//!
//! A server goes on with an answer as long as the connection is open, and a thread that waits for
//! its next word cannot close it. So another thread needs a hand on the connection. `ureq` gives it
//! away only where it asks for TLS. For a server without TLS this module answers that question with
//! the connection as it is.

use std::cell::RefCell;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use eva_endpoints::proxy::Proxy;
use ureq::{ReadWrite, TlsConnector};

static NEXT: AtomicU64 = AtomicU64::new(1);

/// An agent for long answers. It follows no redirect, so a key never reaches another host.
#[derive(Clone, Debug)]
pub struct StreamAgent {
    tls: ureq::Agent,
    plain: ureq::Agent,
    proxied: Option<Proxied>,
}

/// For a network that lets nobody out but through its proxy.
#[derive(Clone, Debug)]
struct Proxied {
    agent: ureq::Agent,
    proxy: Proxy,
}

/// `wait` limits each silent stretch, not the whole answer: a local model can think for minutes.
/// It keeps no connection for later: `ureq` 2 takes the time limits off such a connection and puts
/// them back only after the headers of the next reply, so a server that sends none would hold a
/// turn for ever.
pub fn stream_agent(wait: Duration) -> StreamAgent {
    let agent = || {
        ureq::AgentBuilder::new()
            // Some services want to know which program asks.
            .user_agent(concat!("Eva/", env!("CARGO_PKG_VERSION")))
            .max_idle_connections(0)
            .redirects(0)
            .timeout_connect(wait.min(Duration::from_secs(30)))
            .timeout_read(wait)
            .timeout_write(wait)
    };
    let proxied = Proxy::from_env().map(|proxy| Proxied { agent: agent().tls_connector(Arc::new(Tls)).proxy(proxy.server.clone()).build(), proxy });
    StreamAgent { tls: agent().tls_connector(Arc::new(Tls)).build(), plain: agent().tls_connector(Arc::new(Plain)).build(), proxied }
}

impl StreamAgent {
    pub fn post(&self, url: &str) -> ureq::Request {
        match as_asked_with_tls(url) {
            Some((url, None)) => self.plain.post(&url),
            Some((url, Some(host))) => self.plain.post(&url).set("Host", &host),
            None => match &self.proxied {
                Some(proxied) if proxied.proxy.is_for(url) => proxied.agent.post(url),
                _ => self.tls.post(url),
            },
        }
    }
}

/// An address without TLS in the form that makes `ureq` ask, and the name of the host when it
/// would send another one. Without this the port 80 becomes a part of that name.
fn as_asked_with_tls(url: &str) -> Option<(String, Option<String>)> {
    let rest = url.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("http://")).map(|_| &url[7..])?;
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let name = host.rsplit('@').next().unwrap_or(host);
    let has_port = name.rsplit(']').next().unwrap_or(name).contains(':');
    Some(if has_port { (format!("https://{rest}"), None) } else { (format!("https://{host}:80{path}"), Some(name.to_string())) })
}

/// What went wrong, with the address that was asked for.
pub fn transport_text(error: &ureq::Transport, url: &str) -> String {
    let said = error.to_string();
    match error.url() {
        Some(used) => said.replacen(used.as_str(), url, 1),
        None => said,
    }
}

/// The connection of one request, for the thread that may end it.
#[derive(Clone, Default)]
pub struct Line(Arc<Held>);

struct Held {
    id: u64,
    stopped: AtomicBool,
    socket: Mutex<Option<Socket>>,
}

/// A second hand on a connection. As long as it is there the connection stays open.
struct Socket {
    connection: u64,
    /// The [`Held::id`] of the request that uses the connection. It can serve another one later.
    user: Arc<AtomicU64>,
    stream: TcpStream,
}

impl Default for Held {
    fn default() -> Self {
        Self { id: NEXT.fetch_add(1, Ordering::Relaxed), stopped: AtomicBool::new(false), socket: Mutex::new(None) }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Line>> = const { RefCell::new(None) };
}

impl Line {
    /// Do `work`, which sends one request on this thread and reads its answer.
    pub fn during<T>(&self, work: impl FnOnce() -> T) -> T {
        struct Ends<'a>(&'a Line, Option<Line>);
        impl Drop for Ends<'_> {
            fn drop(&mut self) {
                CURRENT.set(self.1.take());
                *self.0.socket() = None;
            }
        }
        let _ends = Ends(self, CURRENT.replace(Some(self.clone())));
        work()
    }

    /// End the request, wherever it is. The thread that works on it then finds a broken connection.
    pub fn stop(&self) {
        self.0.stopped.store(true, Ordering::SeqCst);
        if let Some(socket) = self.socket().take() {
            if socket.user.load(Ordering::SeqCst) == self.0.id {
                let _ = socket.stream.shutdown(Shutdown::Both);
            }
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.0.stopped.load(Ordering::SeqCst)
    }

    fn socket(&self) -> MutexGuard<'_, Option<Socket>> {
        self.0.socket.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn uses(&self, connection: &Connection) {
        let mut socket = self.socket();
        connection.user.store(self.0.id, Ordering::SeqCst);
        if socket.as_ref().is_none_or(|socket| socket.connection != connection.id) {
            let stream = connection.io.socket().and_then(|stream| stream.try_clone().ok());
            *socket = stream.map(|stream| Socket { connection: connection.id, user: Arc::clone(&connection.user), stream });
        }
        // The stop came before there was anything to end.
        if self.is_stopped() {
            if let Some(socket) = socket.take() {
                let _ = socket.stream.shutdown(Shutdown::Both);
            }
        }
    }
}

/// Ends a request when it is dropped, because then nobody waits for the answer any more.
#[derive(Default)]
pub struct Listening(Line);

impl Listening {
    pub fn line(&self) -> Line {
        self.0.clone()
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Tells the request of this thread about itself whenever it is used.
struct Connection {
    id: u64,
    user: Arc<AtomicU64>,
    io: Box<dyn ReadWrite>,
}

impl Connection {
    fn over(io: Box<dyn ReadWrite>) -> Box<dyn ReadWrite> {
        Box::new(Self { id: NEXT.fetch_add(1, Ordering::Relaxed), user: Arc::default(), io })
    }

    fn used(&self) {
        CURRENT.with_borrow(|line| match line {
            Some(line) => line.uses(self),
            None => self.user.store(0, Ordering::SeqCst),
        });
    }
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.used();
        // On Windows a receive already in progress can outlive shutdown on a
        // cloned socket. The clone can even report that it isn't connected.
        // Let the reader end the request itself, under TLS as well as plain
        // HTTP. Keep the socket blocking for writes and its original deadline.
        #[cfg(windows)]
        if let (Some(line), Some(socket)) = (CURRENT.with_borrow(Clone::clone), self.io.socket()) {
            let limit = socket.read_timeout()?;
            socket.set_nonblocking(true)?;
            let result = read_until_stopped(&mut self.io, buf, &line, limit);
            if let Some(socket) = self.io.socket() {
                socket.set_nonblocking(false)?;
            }
            return result;
        }
        self.io.read(buf)
    }
}

#[cfg(windows)]
fn read_until_stopped(input: &mut dyn Read, buf: &mut [u8], line: &Line, limit: Option<Duration>) -> io::Result<usize> {
    let start = std::time::Instant::now();
    loop {
        if line.is_stopped() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        match input.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let left = limit.map_or(Duration::MAX, |t| t.saturating_sub(start.elapsed()));
                if left.is_zero() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(left.min(Duration::from_millis(10)));
            }
            result => return result,
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.used();
        self.io.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.io.flush()
    }
}

impl ReadWrite for Connection {
    fn socket(&self) -> Option<&TcpStream> {
        self.io.socket()
    }
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection").field("id", &self.id).finish_non_exhaustive()
    }
}

struct Plain;

impl TlsConnector for Plain {
    fn connect(&self, _: &str, io: Box<dyn ReadWrite>) -> Result<Box<dyn ReadWrite>, ureq::Error> {
        Ok(Connection::over(io))
    }
}

struct Tls;

impl TlsConnector for Tls {
    fn connect(&self, name: &str, io: Box<dyn ReadWrite>) -> Result<Box<dyn ReadWrite>, ureq::Error> {
        // As in `ureq` itself.
        static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
        let config = CONFIG.get_or_init(|| {
            let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let config = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
                .with_safe_default_protocol_versions()
                .expect("ring knows both versions of TLS")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        });
        config.connect(name, Connection::over(io))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_without_tls_keeps_its_port_and_its_name() {
        let asked = |url| as_asked_with_tls(url).map(|(url, host)| (url, host.unwrap_or_default()));
        for (url, with_tls, host) in [
            ("http://127.0.0.1:8080/v1", "https://127.0.0.1:8080/v1", ""),
            ("HTTP://gpu-box/v1?a=http://b:1", "https://gpu-box:80/v1?a=http://b:1", "gpu-box"),
            ("http://[::1]:80", "https://[::1]:80", ""),
            ("http://[::1]/v1", "https://[::1]:80/v1", "[::1]"),
            ("http://user:word@gpu-box/v1", "https://user:word@gpu-box:80/v1", "gpu-box"),
        ] {
            assert_eq!(asked(url), Some((with_tls.to_string(), host.to_string())), "{url}");
        }
        assert_eq!(asked("https://example.com/v1"), None);
        assert_eq!(asked("http"), None);
    }

    #[test]
    fn stop_frees_the_reading_thread_while_the_server_keeps_the_connection_open() {
        use std::sync::mpsc;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let here = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        here.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let (mut there, _) = listener.accept().unwrap();
        let line = Line::default();
        let reading = line.clone();
        let (finished, result) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            reading.during(|| {
                let mut connection = Connection::over(Box::new(here));
                connection.write_all(b"?").unwrap();
                finished.send(connection.read(&mut [0])).unwrap();
            })
        });
        there.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        there.read_exact(&mut [0]).unwrap();
        // Wait for a read that actually needs a reply. The peer sends none,
        // even after it sees the end of our request.
        assert!(matches!(result.recv_timeout(Duration::from_millis(100)), Err(mpsc::RecvTimeoutError::Timeout)));
        line.stop();
        let ended = result.recv_timeout(Duration::from_secs(2));
        drop(there);
        worker.join().unwrap();
        assert!(matches!(ended, Ok(Ok(0) | Err(_))), "the worker still needed a reply: {ended:?}");
    }

    #[test]
    fn a_connection_that_serves_another_request_is_left_alone() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let here = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut there, _) = listener.accept().unwrap();
        #[derive(Debug)]
        struct Socket(TcpStream);
        impl Read for Socket {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0.read(buf)
            }
        }
        impl Write for Socket {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl ReadWrite for Socket {
            fn socket(&self) -> Option<&TcpStream> {
                Some(&self.0)
            }
        }
        let mut connection = Connection::over(Box::new(Socket(here)));
        let (first, second) = (Line::default(), Line::default());
        first.during(|| {
            connection.write_all(b"1").unwrap();
            // The second request takes the connection before the first one lets go of it.
            second.during(|| connection.write_all(b"2").unwrap());
            first.stop();
            second.during(|| connection.write_all(b"3").unwrap());
        });
        let mut got = [0; 3];
        there.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"123");
        second.stop();
        // A request that was stopped before it began does not reach the server.
        assert!(second.during(|| connection.write_all(b"4")).is_err());
        assert_eq!(there.read(&mut got).unwrap(), 0);
    }
}
