//! An owner's SearXNG always takes precedence over installing a new one.
//! Only the explicit install command or a setup choice may contact Docker.

use super::{Battery, Offer, State};
use crate::program_lookup::ProgramLookup;
use eva_webtools::{SearchChoice, SearchUse, SourceId};
use ring::rand::{SecureRandom, SystemRandom};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const IMAGE: &str = "docker.io/searxng/searxng@sha256:65fbc80818551d6709ec3e231a4c33fa10fa51102be750fae1cffa0f5d29103b";
const MANUAL: &str = "Use eva settings set web.searxng_url with your SearXNG address, or start local Docker 28 or newer and run eva batteries install searxng.";
const DISABLED: &str = "Web search is off. Your settings have not changed.";
const PREFIX: &str = "searxng:";
const REMOVE_FIRST: &str = "Eva already brought a SearXNG service. Run eva batteries remove searxng before installing another.";

fn choice(data: &Path, runtime: &Path) -> Result<SearchChoice, String> {
    if !crate::plugin_bridge::EvaPluginPolicy::read(data, runtime)?.web_enabled {
        return Err("Web tools are switched off in eva.toml.".into());
    }
    SearchChoice::read(runtime)
}

pub(super) fn look(data: &Path, runtime: &Path, lookup: &dyn ProgramLookup) -> Battery {
    let mut row = Battery { id: "searxng", name: "SearXNG", state: State::Missing, about: String::new(), offer: None, next: None };
    match choice(data, runtime) {
        Err(why) => row.about = why,
        Ok(c) if c.sources == SearchUse::Off => row.about = DISABLED.into(),
        Ok(c) if !c.searxng_url.is_empty() => {
            row.state = State::Ready;
            row.about = "Address set. Check the JSON API with eva batteries try searxng.".into();
        }
        Ok(_) => match already_brought(data) {
            Err(why) => row.about = why,
            Ok(true) => row.about = REMOVE_FIRST.into(),
            Ok(false) => {
                row.about = "Free web search. The engines you enable receive your search terms.".into();
                if lookup.find_program("docker").is_some() {
                    row.offer = Some(Offer {
                        what: "SearXNG from Docker Hub (about 104 MB to download). Runs on this computer when Docker starts and asks online engines".into(),
                        megabytes: None,
                    });
                } else {
                    row.next = Some(MANUAL.into());
                }
            }
        },
    }
    row
}

fn already_brought(data: &Path) -> Result<bool, String> {
    Ok(super::read(data)?.get("searxng").is_some_and(|p| p.iter().any(|s| s.starts_with(PREFIX))))
}

// The URL is saved only after the container is running and accepting JSON.
trait Engine {
    fn run(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<String, String>;
    fn wait_for_json(&self, url: &str) -> Result<(), String>;
}

struct Docker {
    bin: PathBuf,
    socket: String,
}

impl Docker {
    fn local(lookup: &dyn ProgramLookup) -> Result<Self, String> {
        let bin = lookup.find_program("docker").filter(|p| p.is_absolute()).ok_or(MANUAL)?;
        let mut engine = Self { bin, socket: String::new() };
        // Inspect the selected context locally. Never connect to a remote daemon,
        // even to ask its version. Pin the socket for the rest of the operation.
        let host = match std::env::var("DOCKER_HOST") {
            Ok(host) if !host.is_empty() && std::env::var_os("DOCKER_CONTEXT").is_none() => host,
            _ => engine.run(&["context", "inspect", "--format", "{{.Endpoints.docker.Host}}"], None)?,
        };
        if !local_socket(&host) {
            return Err("Choose a local Docker context first. Eva cannot run search on a remote Docker host.".into());
        }
        engine.socket = host;
        Ok(engine)
    }
}

fn local_socket(host: &str) -> bool {
    host.starts_with("unix:///") || host.starts_with("npipe:////./pipe/")
}

impl Engine for Docker {
    fn run(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<String, String> {
        let mut cmd = Command::new(&self.bin);
        if !self.socket.is_empty() {
            cmd.env_remove("DOCKER_CONTEXT").env_remove("DOCKER_HOST").arg("--host").arg(&self.socket);
        }
        // Never echo Docker output into a model or the terminal. The only input is
        // a small settings archive. Keep the service secret out of arguments and logs.
        let what = args[0];
        let error = || format!("Docker could not complete {what}. {MANUAL}");
        let mut child = cmd.args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| error())?;
        if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), input) {
            std::thread::spawn(move || drop(pipe.write_all(&bytes)));
        }
        let mut pipe = child.stdout.take().expect("piped output");
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut answer = String::new();
            if pipe.by_ref().take(4096).read_to_string(&mut answer).is_ok() {
                let _ = send.send(answer);
            }
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        });
        let start = Instant::now();
        let limit = Duration::from_secs(if what == "pull" { 300 } else { 30 });
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return receive.recv_timeout(Duration::from_secs(1)).map(|s| s.trim().to_owned()).map_err(|_| error()),
                Ok(Some(_)) => return Err(error()),
                Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(40)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Docker did not finish {what} in time."));
                }
            }
        }
    }

    fn wait_for_json(&self, url: &str) -> Result<(), String> {
        let start = Instant::now();
        loop {
            match probe(url) {
                Ok(()) => return Ok(()),
                Err(why) if start.elapsed() >= Duration::from_secs(30) => return Err(why),
                Err(_) => std::thread::sleep(Duration::from_millis(400)),
            }
        }
    }
}

fn random_hex(n: usize) -> Result<String, String> {
    let mut bytes = vec![0; n];
    SystemRandom::new().fill(&mut bytes).map_err(|_| "Could not get random bytes from this computer.")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn settings() -> Result<Vec<u8>, String> {
    let text = format!("use_default_settings: true\nserver:\n  secret_key: \"{}\"\nsearch:\n  formats: [html, json]\n", random_hex(32)?);
    let mut archive = tar::Builder::new(Vec::new());
    let mut file = tar::Header::new_ustar();
    file.set_size(text.len() as u64);
    file.set_mode(0o600);
    file.set_uid(977);
    file.set_gid(977);
    archive.append_data(&mut file, "settings.yml", text.as_bytes()).map_err(|e| e.to_string())?;
    archive.into_inner().map_err(|e| e.to_string())
}

/// An empty query checks the format without sending search terms to any engine.
fn probe(base: &str) -> Result<(), String> {
    let base = base.trim_end_matches('/');
    let path = if base.ends_with("/search") { "" } else { "/search" };
    let agent = ureq::AgentBuilder::new().try_proxy_from_env(false).redirects(0).timeout(Duration::from_secs(4)).build();
    let response = match agent.get(&format!("{base}{path}?q=&format=json")).call() {
        Ok(response) => response,
        Err(ureq::Error::Status(400, response)) => response,
        Err(ureq::Error::Status(403, _)) => return Err("Enable json in search.formats in the SearXNG settings.".into()),
        _ => return Err("Could not reach the SearXNG search API. Check the address and the service.".into()),
    };
    let status = response.status();
    let body = serde_json::from_reader::<_, serde_json::Value>(response.into_reader().take(8192)).unwrap_or_default();
    if (status == 400 && body["error"].is_string()) || (status == 200 && body["results"].is_array()) {
        Ok(())
    } else {
        Err("The SearXNG address did not return a JSON search response.".into())
    }
}

pub(super) fn check(data: &Path, runtime: &Path) -> Result<String, String> {
    let choice = choice(data, runtime)?;
    if choice.sources == SearchUse::Off { return Err(DISABLED.into()); }
    if choice.searxng_url.is_empty() { return Err(MANUAL.into()); }
    probe(&choice.searxng_url)?;
    Ok("The SearXNG JSON API answered. No search terms were sent.".into())
}

fn hex_id(id: &str, len: usize) -> bool {
    id.len() == len && id.bytes().all(|c| c.is_ascii_hexdigit())
}

struct Service<'a> {
    id: &'a str,
    label: &'a str,
    port: u16,
}

impl<'a> Service<'a> {
    fn parse(part: &'a str) -> Result<Self, String> {
        let invalid = "Eva cannot identify this SearXNG container. Nothing was removed.";
        let mut fields = part.strip_prefix(PREFIX).ok_or(invalid)?.split(':');
        let id = fields.next().filter(|s| hex_id(s, 64)).ok_or(invalid)?;
        let label = fields.next().filter(|s| hex_id(s, 32)).ok_or(invalid)?;
        let port = fields.next().and_then(|s| s.parse().ok()).filter(|p| *p >= 1024).ok_or(invalid)?;
        if fields.next().is_some() { return Err(invalid.into()); }
        Ok(Self { id, label, port })
    }

    fn url(&self) -> String { format!("http://127.0.0.1:{}", self.port) }

    fn remove(&self, engine: &dyn Engine) -> Result<(), String> {
        // An unavailable daemon is different from a container already removed.
        let found = engine.run(&["ps", "--all", "--no-trunc", "--filter", &format!("id={}", self.id), "--format", "{{.ID}}"], None)?;
        if found.is_empty() { return Ok(()); }
        let label = engine.run(&["inspect", "--type", "container", "--format", "{{index .Config.Labels \"eva.searxng\"}}", self.id], None)?;
        if found != self.id || label != self.label {
            return Err("The container does not match the one Eva installed. Nothing was removed.".into());
        }
        // Only this container and its own anonymous volumes. The image may be shared.
        engine.run(&["rm", "-f", "-v", self.id], None)?;
        Ok(())
    }
}

pub(super) fn remove(data: &Path, lookup: &dyn ProgramLookup, part: &str) -> Result<(), String> {
    let service = Service::parse(part)?;
    let docker = Docker::local(lookup)?;
    take_away(data, &docker, &service)
}

fn take_away(data: &Path, engine: &dyn Engine, service: &Service<'_>) -> Result<(), String> {
    service.remove(engine)?;
    let current = SearchChoice::read(data)?;
    if current.searxng_url == service.url() {
        // A specific first choice requires its URL. Do not silently turn it into public search.
        let sources = match current.sources {
            SearchUse::First(SourceId::Searxng) => SearchUse::Off,
            other => other,
        };
        SearchChoice::new(sources, "")?.save(data)?;
    }
    Ok(())
}

pub(super) fn install(data: &Path, runtime: &Path, lookup: &dyn ProgramLookup, part: &mut dyn FnMut(String)) -> Result<(), String> {
    let before = choice(data, runtime)?;
    if before.sources == SearchUse::Off { return Err(DISABLED.into()); }
    if !before.searxng_url.is_empty() { return Ok(()); }
    if already_brought(data)? { return Err(REMOVE_FIRST.into()); }
    let engine = Docker::local(lookup)?;
    let version = engine.run(&["version", "--format", "{{.Server.Version}}"], None)?;
    // Earlier Docker releases can expose localhost ports to other hosts on the same link.
    if !version.split('.').next().and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v >= 28) {
        return Err(format!("Local search needs Docker Engine 28 or newer. {MANUAL}"));
    }
    engine.run(&["pull", "--quiet", IMAGE], None)?;
    // An explicit host port stays the same when Docker restarts. A race to bind it
    // fails at start, before Eva probes the address or changes the preference.
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr())
        .map_err(|_| "Could not choose a local port for search.")?.port();
    bring(data, runtime, &before, &engine, port, part)
}

fn bring(data: &Path, runtime: &Path, before: &SearchChoice, engine: &dyn Engine, port: u16, part: &mut dyn FnMut(String)) -> Result<(), String> {
    let label = random_hex(16)?;
    let file = settings()?;
    let id = engine.run(&[
        "create", "--pull", "never", "--init", "--name", &format!("eva-searxng-{label}"),
        "--label", &format!("eva.searxng={label}"), "--restart", "unless-stopped",
        "--memory", "512m", "--log-driver", "none", "--publish", &format!("127.0.0.1:{port}:8080"), IMAGE,
    ], None)?;
    if !hex_id(&id, 64) { return Err("Docker did not give Eva a container ID.".into()); }
    let service = Service { id: &id, label: &label, port };
    let receipt = format!("{PREFIX}{id}:{label}:{port}");
    part(receipt.clone());
    let finish = || -> Result<(), String> {
        if !super::read(data)?.get("searxng").is_some_and(|parts| parts.contains(&receipt)) {
            return Err("Eva could not record the new SearXNG service.".into());
        }
        engine.run(&["cp", "-", &format!("{id}:/etc/searxng/")], Some(file))?;
        engine.run(&["start", &id], None)?;
        let url = service.url();
        engine.wait_for_json(&url)?;
        if choice(data, runtime)? != *before {
            return Err("Your web settings changed during setup. Eva kept your changes.".into());
        }
        SearchChoice::new(before.sources, &url)?.save(runtime)
    };
    if let Err(why) = finish() {
        return match service.remove(engine) {
            Ok(()) => Err(format!("{why} The container was removed. Clear its record with eva batteries remove searxng before trying again.")),
            Err(problem) => Err(format!("{why} {problem} Run eva batteries remove searxng.")),
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct NeverStart;
    impl ProgramLookup for NeverStart {
        fn find_program(&self, _: &str) -> Option<PathBuf> {
            panic!("An existing address or restriction must prevent a Docker lookup")
        }
    }

    #[test]
    fn configured_search_uses_the_runtime_folder_without_probing_on_install() {
        use crate::batteries::{here::Here, Computer};
        use eva_webtools::SearchChain;
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;

        let home = tempfile::tempdir().unwrap();
        let runtime = home.path().join(".eva-runtime");
        let legacy = home.path().join(".eva");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join(eva_plugins::STORE_FILE), "{}").unwrap();
        let data = crate::resolve_eva_data_dir(None, Some(home.path()));
        assert_eq!(data, legacy);
        SearchChoice::off().save(&data).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/custom/search", listener.local_addr().unwrap());
        let here = Here::at(&data, &runtime);
        let settings = crate::settings_cmd::load_settings_from_path(&data.join("settings.toml"), &Default::default()).unwrap();
        let chain = || SearchChain::from_config(&crate::web_search_cmd::web_config_in(&settings, &runtime));
        for (sources, first) in [
            (SearchUse::Auto, SourceId::Searxng),
            (SearchUse::First(SourceId::DuckDuckGo), SourceId::DuckDuckGo),
            (SearchUse::Own, SourceId::Searxng),
        ] {
            let saved = SearchChoice::new(sources, &url).unwrap();
            saved.save(&runtime).unwrap();
            assert_eq!(look(&data, &runtime, &NeverStart).state, State::Ready);
            install(&data, &runtime, &NeverStart, &mut |_| panic!("unexpected receipt")).unwrap();
            assert_eq!(SearchChoice::read(&runtime).unwrap(), saved);
            assert_eq!(chain().unwrap().sources()[0], first);
        }
        assert_eq!(chain().unwrap().sources(), [SourceId::Searxng]);
        assert!(here.look("search", "Web search").about.contains("SearXNG"));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        listener.set_nonblocking(false).unwrap();
        // Check the JSON API without search terms, then run one real search in own-only mode.
        let server = std::thread::spawn(move || {
            for (query, status, json) in [
                ("", "400 Bad Request", r#"{"error":"missing query"}"#),
                ("demo", "200 OK", r#"{"results":[{"title":"Test","url":"https://example.com/"}]}"#),
            ] {
                let (mut client, _) = listener.accept().unwrap();
                client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut lines = BufReader::new(&client).lines().map(Result::unwrap);
                assert!(lines.next().unwrap().starts_with(&format!("GET /custom/search?q={query}&format=json ")));
                assert!(lines.any(|line| line.is_empty()));
                write!(client, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{json}", json.len()).unwrap();
            }
        });
        here.try_once("searxng").unwrap();
        let answer = chain().unwrap().search("demo", 1, false, &|| false).unwrap();
        assert_eq!(answer.source, Some(SourceId::Searxng));
        server.join().unwrap();
        assert_eq!(SearchChoice::read(&data).unwrap(), SearchChoice::off());
        SearchChoice::off().save(&runtime).unwrap();
        assert!(chain().is_none());
        assert!(look(&data, &runtime, &NeverStart).offer.is_none());
        assert!(install(&data, &runtime, &NeverStart, &mut |_| unreachable!()).is_err());
        assert!(check(&data, &runtime).is_err());
    }

    #[derive(Default)]
    struct Fake {
        label: RefCell<String>,
        calls: RefCell<Vec<String>>,
        fail: bool,
    }

    impl Engine for Fake {
        fn run(&self, args: &[&str], input: Option<Vec<u8>>) -> Result<String, String> {
            self.calls.borrow_mut().push(args[0].into());
            let id = "b".repeat(64);
            match args[0] {
                "create" => {
                    assert!(args.contains(&"127.0.0.1:41414:8080") && args.contains(&IMAGE));
                    assert!(!args.iter().any(|a| a.contains("secret_key")));
                    *self.label.borrow_mut() = args.iter().find_map(|s| s.strip_prefix("eva.searxng=")).unwrap().into();
                    Ok(id)
                }
                "cp" => {
                    let mut file = tar::Archive::new(std::io::Cursor::new(input.unwrap()));
                    let mut settings = String::new();
                    file.entries().unwrap().next().unwrap().unwrap().read_to_string(&mut settings).unwrap();
                    assert!(settings.contains("formats: [html, json]"));
                    Ok(String::new())
                }
                "ps" | "start" => Ok(id),
                "inspect" => Ok(self.label.borrow().to_string()),
                "rm" => {
                    assert_eq!(args, ["rm", "-f", "-v", &id]);
                    Ok(String::new())
                }
                _ => panic!("unexpected Docker call"),
            }
        }
        fn wait_for_json(&self, url: &str) -> Result<(), String> {
            assert_eq!(url, "http://127.0.0.1:41414");
            if self.fail { Err("not ready".into()) } else { Ok(()) }
        }
    }

    #[test]
    fn only_a_healthy_container_gets_an_address_and_removal_preserves_an_owners_change() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        let before = SearchChoice::new(SearchUse::Own, "").unwrap();
        let runtime = data.join("runtime");
        before.save(&runtime).unwrap();
        let engine = Fake::default();
        let mut receipt = String::new();
        bring(data, &runtime, &before, &engine, 41414, &mut |part| {
            receipt = part.clone();
            super::super::write(data, &[("searxng".into(), vec![part])].into()).unwrap();
        }).unwrap();
        let service = Service::parse(&receipt).unwrap();
        assert_eq!(SearchChoice::read(&runtime).unwrap(), SearchChoice::new(SearchUse::Own, &service.url()).unwrap());
        assert_eq!(SearchChoice::read(data).unwrap(), SearchChoice::default());
        let owner = SearchChoice::new(SearchUse::First(SourceId::Searxng), "http://127.0.0.1:41413").unwrap();
        owner.save(&runtime).unwrap();
        let other = Fake::default();
        assert!(take_away(&runtime, &other, &service).is_err());
        assert!(!other.calls.borrow().iter().any(|s| s == "rm"));
        take_away(&runtime, &engine, &service).unwrap();
        assert_eq!(SearchChoice::read(&runtime).unwrap(), owner);
        assert!(Service::parse("searxng:any:bad:12").is_err());
        assert!(!local_socket("ssh://gpu-box") && !local_socket("tcp://127.0.0.1:2376"));
    }

    #[test]
    fn failed_start_leaves_search_unchanged_and_removes_only_the_new_container() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        let engine = Fake { fail: true, ..Default::default() };
        let before = SearchChoice::default();
        assert!(bring(data, data, &before, &engine, 41414, &mut |part| {
            super::super::write(data, &[("searxng".into(), vec![part])].into()).unwrap();
        }).is_err());
        assert_eq!(SearchChoice::read(data).unwrap(), before);
        assert_eq!(engine.calls.borrow().last().unwrap(), "rm");
    }
}
