//! A file of the project in Eva's own browser, the way a double click opens it. The browser refuses
//! `file:` addresses, because a page there could show any file of the computer. So Eva hands out the
//! files of the project herself: only to whoever knows a long random name, only in this command, no
//! hidden ones and none that keep secrets. What a page may not do after a double click, such as
//! fetching another file, it may not do here either, so that it is tried as the person will see it.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Follows the answer of the browser, which names an address that nobody typed.
pub(super) const NOTE: &str = "[eva: this is the file as a double click opens it. A page opened like that cannot load modules or fetch other files; one that must needs a server.]";

#[derive(Default)]
pub(super) struct ProjectFiles(Mutex<Option<Served>>);

struct Served {
    root: PathBuf,
    port: u16,
    key: String,
    ends: Arc<AtomicBool>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.ends.store(true, Ordering::SeqCst);
        // It waits for the next visitor.
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port));
    }
}

impl ProjectFiles {
    /// The address for a `file:` address of the project. `None` for every other one.
    pub(super) fn address(&self, url: &str, folder: &Path) -> Option<String> {
        let (file, rest) = eva_webtools::file_in_address(url)?;
        let file = shared(&file, folder)?;
        let mut served = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let root = folder.canonicalize().ok()?;
        if served.as_ref().is_none_or(|served| served.root != root) {
            *served = Some(Served::start(root).ok()?);
        }
        let Served { root, port, key, .. } = served.as_ref()?;
        let name: Vec<String> = file.strip_prefix(root).ok()?.iter().map(|part| encoded(&part.to_string_lossy())).collect();
        Some(format!("http://127.0.0.1:{port}/{key}/{}{rest}", name.join("/")))
    }

    pub(super) fn is_at(&self, port: u16) -> bool {
        self.0.lock().is_ok_and(|served| served.as_ref().is_some_and(|served| served.port == port))
    }
}

/// Whether a `file:` address names a file that Eva's browser may show.
pub(super) fn is_of_project(url: &str, folder: &Path) -> bool {
    eva_webtools::file_in_address(url).is_some_and(|(file, _)| shared(&file, folder).is_some())
}

/// The real place of a file of the project that is neither hidden nor keeps a secret.
fn shared(file: &Path, folder: &Path) -> Option<PathBuf> {
    let (file, root) = (file.canonicalize().ok()?, folder.canonicalize().ok()?);
    let inside = file.strip_prefix(&root).ok()?;
    let hidden = inside.iter().any(|part| part.to_string_lossy().starts_with('.'));
    let secret = eva_approvals::reads_secret_in("read_file", &serde_json::json!({ "path": inside.to_string_lossy() }), &root);
    (file.is_file() && !hidden && !secret).then_some(file)
}

impl Served {
    fn start(root: PathBuf) -> std::io::Result<Self> {
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let part = || RandomState::new().build_hasher().finish();
        let (port, key, ends) = (door.local_addr()?.port(), format!("{:016x}{:016x}", part(), part()), Arc::new(AtomicBool::new(false)));
        let (folder, name, over) = (root.clone(), key.clone(), Arc::clone(&ends));
        std::thread::spawn(move || {
            for visit in door.incoming() {
                if over.load(Ordering::SeqCst) {
                    return;
                }
                let (Ok(visit), folder, name) = (visit, folder.clone(), name.clone()) else { continue };
                std::thread::spawn(move || answer(visit, port, &name, &folder));
            }
        });
        Ok(Self { root, port, key, ends })
    }
}

fn answer(mut visit: TcpStream, port: u16, key: &str, folder: &Path) {
    let _ = visit.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = visit.set_write_timeout(Some(Duration::from_secs(30)));
    let mut asked = Vec::new();
    let mut room = [0u8; 4096];
    while !asked.windows(4).any(|end| end == b"\r\n\r\n") {
        match visit.read(&mut room) {
            Ok(more) if more > 0 && asked.len() < 64 * 1024 => asked.extend_from_slice(&room[..more]),
            _ => return,
        }
    }
    let (status, kind, body) = match file_for(&String::from_utf8_lossy(&asked), port, key, folder) {
        Ok(file) => match std::fs::read(&file) {
            Ok(body) => ("200 OK", kind_of(&file), body),
            Err(_) => ("404 Not Found", "text/plain", b"This file cannot be read.".to_vec()),
        },
        Err(why) => (why.0, "text/plain", why.1.as_bytes().to_vec()),
    };
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n", body.len());
    let _ = visit.write_all(head.as_bytes()).and_then(|()| visit.write_all(&body));
}

const MISSING: (&str, &str) = ("404 Not Found", "There is no such file in the project.");

/// The file that a request asks for.
fn file_for(asked: &str, port: u16, key: &str, folder: &Path) -> Result<PathBuf, (&'static str, &'static str)> {
    let mut lines = asked.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
    let said = |name: &str| asked.lines().skip(1).find_map(|line| line.split_once(':').filter(|(own, _)| own.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim()));
    // A website whose name was turned to this computer asks for its own name.
    if method != "GET" || said("host") != Some(format!("127.0.0.1:{port}").as_str()) {
        return Err(MISSING);
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let name = path.strip_prefix('/').and_then(|path| path.strip_prefix(key)).and_then(|path| path.strip_prefix('/')).and_then(decoded).ok_or(MISSING)?;
    let to = said("sec-fetch-dest").unwrap_or("document");
    if matches!(to, "empty" | "worker" | "sharedworker" | "serviceworker") || to == "script" && said("sec-fetch-mode") == Some("cors") {
        return Err(("403 Forbidden", "A page that was opened with a double click cannot load this. It needs a server."));
    }
    shared(&folder.join(name), folder).ok_or(MISSING)
}

fn kind_of(file: &Path) -> &'static str {
    match file.extension().and_then(|end| end.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        "txt" | "md" | "csv" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn encoded(name: &str) -> String {
    name.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

fn decoded(name: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(name.len());
    let mut rest = name.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        rest = after;
        if *first == b'%' {
            bytes.push(u8::from_str_radix(std::str::from_utf8(rest.get(..2)?).ok()?, 16).ok()?);
            rest = &rest[2..];
        } else {
            bytes.push(*first);
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_project_preview_cannot_serve_a_registered_secret_with_an_ordinary_name() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("index.html");
        std::fs::write(&file, "<p>Example</p>").unwrap();
        assert!(shared(&file, root.path()).is_some());
        eva_approvals::protect_secret_file(&file);
        assert!(shared(&file, root.path()).is_none());
    }

    fn get(port: u16, path: &str, more: &str) -> String {
        let mut visit = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let host = if more.contains("Host:") { String::new() } else { format!("Host: 127.0.0.1:{port}\r\n") };
        visit.write_all(format!("GET {path} HTTP/1.1\r\n{host}{more}\r\n").as_bytes()).unwrap();
        let mut answer = String::new();
        visit.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn a_file_of_the_project_opens_like_after_a_double_click_and_nothing_else_does() {
        let (folder, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let write = |name: &str, text: &str| {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("my site/index.html", "<p>hello</p>");
        write("my site/app.js", "one()");
        write(".env", "KEY=value");
        write(".git/config", "url");
        write("id_rsa", "key");
        std::fs::write(other.path().join("diary.txt"), "mine").unwrap();
        let files = ProjectFiles::default();
        let url = |path: &Path| format!("file://{}", path.to_string_lossy().replace(' ', "%20"));

        let page = files.address(&format!("{}?a=1#top", url(&folder.path().join("my site/index.html"))), folder.path()).unwrap();
        assert!(page.starts_with("http://127.0.0.1:") && page.ends_with("/my%20site/index.html?a=1#top"), "{page}");
        let port = eva_webtools::port_on_this_computer(&page).unwrap();
        assert!(files.is_at(port) && !files.is_at(port ^ 1));
        let key = page.split('/').nth(3).unwrap().to_string();
        let shown = get(port, &format!("/{key}/my%20site/index.html?a=1"), "");
        assert!(shown.starts_with("HTTP/1.1 200") && shown.contains("Content-Type: text/html\r\n") && shown.ends_with("<p>hello</p>"), "{shown}");

        // As after a double click: a plain script loads, a module, a fetch and a worker do not.
        let script = format!("/{key}/my%20site/app.js");
        assert!(get(port, &script, "Sec-Fetch-Dest: script\r\nSec-Fetch-Mode: no-cors\r\n").starts_with("HTTP/1.1 200"));
        for more in ["Sec-Fetch-Dest: script\r\nSec-Fetch-Mode: cors\r\n", "Sec-Fetch-Dest: empty\r\nSec-Fetch-Mode: cors\r\n", "Sec-Fetch-Dest: worker\r\n"] {
            assert!(get(port, &script, more).starts_with("HTTP/1.1 403"), "{more}");
        }

        for hidden in [folder.path().join(".env"), folder.path().join(".git/config"), folder.path().join("id_rsa"), folder.path().join("none.html"), folder.path().to_path_buf(), other.path().join("diary.txt"), PathBuf::from("/etc/passwd")] {
            assert!(!is_of_project(&url(&hidden), folder.path()) && files.address(&url(&hidden), folder.path()).is_none(), "{hidden:?}");
        }
        let up = format!("/{key}/../{}/diary.txt", other.path().file_name().unwrap().to_string_lossy());
        for path in ["/my%20site/index.html", &format!("/{key}/.env"), &format!("/{key}/id_rsa"), &format!("/{key}//etc/passwd"), &up, &up.replace("..", "%2e%2e"), "/wrong/my%20site/index.html"] {
            assert!(get(port, path, "").starts_with("HTTP/1.1 404"), "{path}");
        }
        assert!(get(port, &script, "Host: evil.example\r\n").starts_with("HTTP/1.1 404"), "another name for this computer");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(other.path().join("diary.txt"), folder.path().join("link.txt")).unwrap();
            assert!(!is_of_project(&url(&folder.path().join("link.txt")), folder.path()));
            assert!(get(port, &format!("/{key}/link.txt"), "").starts_with("HTTP/1.1 404"));
        }

        drop(files);
        std::thread::sleep(Duration::from_millis(100));
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err(), "it ends with the command");
    }
}
