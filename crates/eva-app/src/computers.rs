//! The Evas of other computers, each opened in a window of its own. The Eva of this Mac knows the
//! computers and holds the way to them. The app asks her for a link, as her own page does. The
//! sign-in of the other Eva goes from her to that window and never comes by here.
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::home::{self, Address};
use crate::start::{button, Does, Page};

const PATH: &str = "/api/local/open-eva";
/// A computer far away, its Eva still starting.
const LONGEST: Duration = Duration::from_secs(90);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Computer {
    pub name: String,
    /// `user@host`. It stays the same when the person gives the computer another name.
    pub address: String,
    /// Whether it answered the last time. `None` when nobody has asked yet.
    pub answers: Option<bool>,
}

impl Computer {
    pub fn line(&self) -> String {
        format!("{} ({})", self.name, self.address)
    }

    pub fn title(&self) -> String {
        format!("Eva on {}", self.name)
    }
}

/// Read which computers this Mac's Eva has saved. It asks none of them.
pub fn saved(home: &Address, token: &str) -> Option<Vec<Computer>> {
    home::get(home, token, PATH).map(|said| read(&said))
}

fn read(said: &Value) -> Vec<Computer> {
    let row = |row: &Value| {
        let answers = match row["door"].as_str()? {
            "open" => Some(true),
            "stopped" | "away" => Some(false),
            _ => row["answered"].as_bool(),
        };
        Some(Computer { name: row["name"].as_str()?.into(), address: row["address"].as_str()?.into(), answers })
    };
    said["computers"].as_array().map(Vec::as_slice).unwrap_or_default().iter().filter_map(row).collect()
}

/// A link that opens the other Eva, signed in, once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Way {
    pub url: String,
    /// Where its pages come from: a port of this Mac.
    pub address: Address,
}

impl Way {
    /// At the page (`#/...`) where the window was before.
    pub fn to(self, page: Option<&str>) -> Self {
        let Some(page) = page.filter(|page| page.starts_with("#/")) else { return self };
        let go: String = page.bytes().map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
        Self { url: format!("{}&go={go}", self.url), ..self }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub text: String,
    /// The Eva there is only stopped.
    pub can_start: bool,
}

pub fn open(home: &Address, token: &str, name: &str) -> Result<Way, Refused> {
    ask(home, token, PATH, name).and_then(|said| way(&said).ok_or_else(|| unclear(None)))
}

pub fn start(home: &Address, token: &str, name: &str) -> Result<(), Refused> {
    ask(home, token, &format!("{PATH}/start"), name).map(|_| ())
}

fn way(said: &Value) -> Option<Way> {
    let url = said["url"].as_str()?;
    let (origin, rest) = url.strip_prefix("http://")?.split_once('/')?;
    let address = Address::of_bind(origin).filter(|_| origin.starts_with("127.0.0.1:") && rest.starts_with("app/#pair="))?;
    Some(Way { url: url.into(), address })
}

fn unclear(said: Option<Value>) -> Refused {
    let said = said.unwrap_or_default();
    Refused {
        text: said["error"].as_str().unwrap_or("Eva on this Mac did not answer. Try again.").into(),
        can_start: said["code"] == "not_running",
    }
}

pub fn no_answer(computer: &Computer) -> Refused {
    Refused { text: format!("{} did not answer. Check that it is on and connected, then try again.", computer.name), can_start: false }
}

/// Eva lets only her own page on this Mac open another computer. The app is as near to the person
/// as that page and says the same about itself.
fn ask(home: &Address, token: &str, path: &str, name: &str) -> Result<Value, Refused> {
    let request = ureq::post(&format!("{}{path}", home.origin())).timeout(LONGEST)
        .set("Authorization", &format!("Bearer {token}")).set("Origin", &home.origin()).set("Sec-Fetch-Site", "same-origin");
    match request.send_json(json!({"name": name})) {
        Ok(answer) => answer.into_json().map_err(|_| unclear(None)),
        Err(ureq::Error::Status(_, answer)) => Err(unclear(answer.into_json().ok())),
        Err(_) => Err(unclear(None)),
    }
}

/// What a page of Eva asks of the app: the Eva of another computer.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asks {
    pub open: String,
}

pub fn connecting(computer: &Computer) -> Page {
    Page { title: computer.title(), text: "Connecting...".into(), ..Page::default() }
}

pub fn not_open(computer: &Computer, why: Refused) -> Page {
    let main = if why.can_start { button("Start it", Does::Start) } else { button("Try again", Does::Open) };
    Page { title: computer.title(), text: why.text, main, ..Page::default() }
}

pub fn removed(computer: &Computer) -> Page {
    let text = format!("{} is no longer saved on this Mac. Add it again under Computers to open its Eva.", computer.name);
    Page { title: computer.title(), text, ..Page::default() }
}

fn file(data: &Path) -> PathBuf {
    data.join("run").join("app-computer")
}

/// Keep which computer is open, so that the app opens it again. The address is all that is kept.
pub fn remember(data: &Path, address: Option<&str>) {
    let kept = match address {
        Some(address) => std::fs::create_dir_all(data.join("run")).and_then(|()| std::fs::write(file(data), address)),
        None => std::fs::remove_file(file(data)).or_else(|why| if why.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(why) }),
    };
    if let Err(why) = kept {
        eprintln!("The app could not keep which computer is open: {why}");
    }
}

/// The computer that was open when the app ended, unless it was removed since.
pub fn last(data: &Path, saved: &[Computer]) -> Option<Computer> {
    let address = std::fs::read_to_string(file(data)).ok()?;
    let found = saved.iter().find(|computer| computer.address == address.trim()).cloned();
    if found.is_none() {
        remember(data, None);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn gpu_box() -> Computer {
        Computer { name: "gpu-box".into(), address: "demo@192.0.2.10".into(), answers: None }
    }

    /// An Eva that gives one answer. It hands back what it was asked.
    fn answers(status: &'static str, body: &'static str) -> (Address, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = Address::of_bind(&listener.local_addr().unwrap().to_string()).unwrap();
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (mut said, mut some) = (Vec::new(), [0; 4096]);
            while !said.ends_with(b"}") {
                let n = stream.read(&mut some).unwrap();
                said.extend_from_slice(&some[..n]);
            }
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8(said).unwrap()
        });
        (address, asked)
    }

    #[test]
    fn the_menu_names_each_computer_and_what_is_known_of_it() {
        let said = json!({"here": true, "computers": [
            {"name": "gpu-box", "address": "demo@192.0.2.10", "door": "idle", "answered": null},
            {"name": "nas", "address": "demo@192.0.2.11", "door": "idle", "answered": true},
            {"name": "nas-2", "address": "demo@192.0.2.12", "door": "away", "answered": true}, {"name": "odd"},
        ]});
        let read = read(&said);
        assert_eq!(read[0], gpu_box());
        assert_eq!(read.iter().map(|c| c.answers).collect::<Vec<_>>(), [None, Some(true), Some(false)]);
        assert_eq!((read[0].line().as_str(), read[0].title().as_str()), ("gpu-box (demo@192.0.2.10)", "Eva on gpu-box"));
    }

    #[test]
    fn the_app_asks_like_evas_own_page_and_takes_only_a_link_to_this_mac() {
        let (home, asked) = answers("200 OK", r##"{"name":"gpu-box","url":"http://127.0.0.1:24300/app/#pair=0123456789abcdef&at=gpu-box&home=127.0.0.1%3A4310"}"##);
        let way = open(&home, "example-token", "gpu-box").unwrap();
        let asked = asked.join().unwrap().to_ascii_lowercase();
        for line in ["post /api/local/open-eva http/1.1", "authorization: bearer example-token", &format!("origin: {}", home.origin()), "sec-fetch-site: same-origin"] {
            assert!(asked.contains(line), "{line} in {asked}");
        }
        assert_eq!(way.address.origin(), "http://127.0.0.1:24300");
        assert!(way.clone().to(Some("#/work/s/ws_1")).url.ends_with("&go=%23%2Fwork%2Fs%2Fws%5F1"));
        assert_eq!(way.clone().to(Some("https://example.com")), way.clone().to(None));
        for url in ["https://127.0.0.1:24300/app/#pair=1", "http://example.com/app/#pair=1", "http://127.0.0.1:24300@example.com/app/#pair=1", "http://127.0.0.1:24300/other"] {
            assert_eq!(super::way(&json!({"url": url})), None, "{url}");
        }
    }

    #[test]
    fn a_stopped_eva_can_be_started_and_everything_else_tried_again() {
        let (home, asked) = answers("409 Conflict", r#"{"error":"Eva is installed on gpu-box but is not running.","code":"not_running"}"#);
        let page = not_open(&gpu_box(), open(&home, "example-token", "gpu-box").unwrap_err());
        asked.join().unwrap();
        assert_eq!((page.title.as_str(), page.main.unwrap().label), ("Eva on gpu-box", "Start it"));
        let (home, asked) = answers("409 Conflict", r#"{"error":"gpu-box did not answer.","code":"not_reachable"}"#);
        let page = not_open(&gpu_box(), open(&home, "example-token", "gpu-box").unwrap_err());
        asked.join().unwrap();
        assert_eq!((page.text.as_str(), page.main.unwrap().label), ("gpu-box did not answer.", "Try again"));
        assert!(serde_json::from_str::<Asks>(r#"{"open":"gpu-box"}"#).is_ok_and(|asks| asks.open == "gpu-box"));
        assert!(serde_json::from_str::<Asks>(r#"{"open":"gpu-box","does":"quit"}"#).is_err());
    }

    #[test]
    fn the_app_opens_the_last_computer_again_until_it_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(last(dir.path(), &[gpu_box()]), None);
        remember(dir.path(), Some("demo@192.0.2.10"));
        assert_eq!(last(dir.path(), &[gpu_box()]), Some(gpu_box()));
        assert_eq!(std::fs::read_to_string(file(dir.path())).unwrap(), "demo@192.0.2.10");
        assert_eq!(last(dir.path(), &[]), None);
        assert!(!file(dir.path()).exists(), "nothing of a removed computer stays");
    }
}
