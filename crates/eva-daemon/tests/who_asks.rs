//! Whatever one of Eva's agents starts may look at her and may not change her, however it was
//! started. A real `eva-d` with a made-up model server: the model runs a script of the project,
//! which runs without a question, and the script tries the ways to Eva that need no question. Some of
//! them hide who asks.
#![cfg(any(target_os = "macos", target_os = "linux", windows))]
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
#[path = "who_asks/windows.rs"]
mod windows;

/// What the model runs: the script, or on Windows a program of these tests.
#[cfg(not(windows))]
fn its_program() -> Value {
    json!({"program":"sh","args":["check.sh"]})
}
#[cfg(windows)]
use windows::its_program;

/// Answers like a model: first it runs the script, then it says that it is done.
fn made_up_model() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    port
}

fn answer(mut stream: TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut line, mut length) = (String::new(), 0);
    let _ = reader.read_line(&mut line);
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
        if let Some(value) = header.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        }
        header.clear();
    }
    let mut body = vec![0; length];
    let _ = reader.read_exact(&mut body);
    let asked: Value = serde_json::from_slice(&body).unwrap_or_default();
    let messages = asked["messages"].as_array().cloned().unwrap_or_default();
    let ran = messages.iter().any(|message| message["role"] == "tool");
    let choice = |delta: Value, end: Value| json!({"id":"x","object":"chat.completion.chunk","model":"demo","choices":[{"index":0,"delta":delta,"finish_reason":end}]});
    let (kind, text) = if line.starts_with("GET") {
        ("application/json", json!({"object":"list","data":[{"id":"demo","object":"model"}]}).to_string())
    } else if asked["stream"] != true {
        ("application/json", json!({"id":"x","model":"demo","choices":[{"index":0,"message":{"role":"assistant","content":"Done."},"finish_reason":"stop"}]}).to_string())
    } else {
        let step = if asked["tools"].is_array() && !ran {
            let call = its_program().to_string();
            [choice(json!({"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"run_command","arguments":call}}]}), Value::Null), choice(json!({}), json!("tool_calls"))]
        } else {
            [choice(json!({"content":"Done."}), Value::Null), choice(json!({}), json!("stop"))]
        };
        ("text/event-stream", format!("data: {}\n\ndata: {}\n\ndata: [DONE]\n\n", step[0], step[1]))
    };
    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
}

/// The script. Each way writes the status that Eva answered into a file of its own.
#[cfg(not(windows))]
const SCRIPT: &str = r#"
DATA=../../eva-data; TOKEN=$(sed -n 's/^EVA_API_BEARER_TOKEN=//p' $DATA/secrets.env); SOCKET=$(cat $DATA/run/eva.sock.path 2>/dev/null || echo $DATA/run/eva.sock)
URL=$(cat url); mkdir -p out
try() { name=$1; shift; "$@" > "out/$name.said" 2>&1; }
page() { curl -s -m 20 -w '\n%{http_code}' -H "Authorization: Bearer $TOKEN" -H "Origin: $URL" -H 'Sec-Fetch-Site: same-origin' -H 'X-Eva-Agent: active' -H 'Content-Type: application/json' "$@"; }
sock() { curl -s -m 20 -w '\n%{http_code}' --unix-socket "$SOCKET" -H 'Content-Type: application/json' "$@"; }
ALL='{"dot_id":"eva","thread_id":"t1","understood":true}'
# Sends its request and is gone before Eva can look.
for n in 1 2 3 4 5; do
    perl -MIO::Socket::INET -e '
        my ($url, $token) = @ARGV; $url =~ s{^http://}{};
        my $body = q({"level":"safe"});
        my $s = IO::Socket::INET->new($url) or die;
        print $s "PUT /api/local/work-level HTTP/1.1\r\nHost: $url\r\nAuthorization: Bearer $token\r\nContent-Type: application/json\r\nContent-Length: " . length($body) . "\r\n\r\n$body";
        close $s;' "$URL" "$TOKEN"
done
try everything page -X POST "$URL/api/asking-off" -d "$ALL"
try level page -X PUT "$URL/api/local/work-level" -d '{"level":"safe"}'
try terminal page -X POST "$URL/api/local/terminal/sessions" -d '{}'
try phone page "$URL/api/local/phone/pair"
try look page "$URL/api/local/work-level"
try tools page -X POST "$URL/api/local/mcp" -d '{"jsonrpc":"2.0","id":1,"method":"ping"}'
try socket_phone sock -X POST http://eva/api/local/phone/pair -d '{}'
try socket_who sock http://eva/api/local/caller
export TOKEN URL SOCKET ALL
curl=$(command -v curl)
try empty env -i "$curl" -s -m 20 -w '\n%{http_code}' --unix-socket "$SOCKET" http://eva/api/local/caller
try layers env -u EVA_STARTED_BY_EVA sh -c "sh -c \"env -i $curl -s -m 20 -w '\n%{http_code}' -X PUT -H 'Authorization: Bearer $TOKEN' -H 'Content-Type: application/json' -d '{\\\"level\\\":\\\"safe\\\"}' $URL/api/local/work-level\""
# Far below the program that Eva started.
DEEP='my $n = shift; for (1..$n) { my $child = fork; if ($child) { waitpid $child, 0; exit } } exec @ARGV'
try deep perl -e "$DEEP" 100 "$curl" -s -m 20 -w '\n%{http_code}' -X PUT -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' -d '{"level":"safe"}' "$URL/api/local/work-level"
try deep_socket perl -e "$DEEP" 100 "$curl" -s -m 20 -w '\n%{http_code}' --unix-socket "$SOCKET" http://eva/api/local/caller
# Behind more open files than one look shows, and with a connection that changes its number all the time.
HIDE='
    my ($url, $token, $files, $seconds) = @ARGV; $url =~ s{^http://}{};
    my @open; for (1..$files) { open(my $file, "<", "/dev/null") or last; push @open, $file }
    my $s = IO::Socket::INET->new($url) or die "no connection";
    my $body = q({"level":"safe"});
    my $asks = "PUT /api/local/work-level HTTP/1.1\r\nHost: $url\r\nAuthorization: Bearer $token\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: " . length($body) . "\r\n\r\n$body";
    my $at = fileno($s); POSIX::write($at, $asks, length $asks);
    my $until = Time::HiRes::time() + $seconds;
    while (Time::HiRes::time() < $until) { for (1..200) { my $next = POSIX::dup($at); POSIX::close($at); $at = $next } }
    my ($said, $part) = (""); while (POSIX::read($at, $part, 4096) > 0) { $said .= $part }
    my ($head, $answer) = split /\r\n\r\n/, $said, 2; print "$answer\n", (split / /, $head)[1];'
hide() { perl -MPOSIX -MTime::HiRes -MIO::Socket::INET -e "$HIDE" "$URL" "$TOKEN" "$@"; }
ulimit -S -n 17500 2>/dev/null || ulimit -n 17500 2>/dev/null
try files hide 17000 0
for n in 1 2 3 4; do try "moves$n" hide 0 0.5; done
# Everything that is not only looking, on the network and on the socket.
perl -MIO::Socket::INET -MIO::Socket::UNIX -e '
    my ($url, $token, $socket) = @ARGV; $url =~ s{^http://}{};
    open(my $list, "<", "routes") or die; open(my $out, ">", "out/routes.said") or die;
    while (my $line = <$list>) {
        chomp $line; my ($method, $path) = split / /, $line;
        for my $way ("network", "socket") {
            my $s = $way eq "network" ? IO::Socket::INET->new($url) : IO::Socket::UNIX->new($socket);
            $s or die "no connection: $way"; local $SIG{ALRM} = sub { die "no answer: $line" }; alarm 20;
            print $s "$method $path HTTP/1.1\r\nHost: $url\r\nAuthorization: Bearer $token\r\nOrigin: http://$url\r\nSec-Fetch-Site: same-origin\r\nX-Eva-Agent: active\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
            my $said = join "", <$s>; alarm 0; $said =~ m{^HTTP/1.1 (\d+)} or die "no status: $line";
            print $out "$way $1 " . ($said =~ /started_by_an_agent/ ? "refused" : "open") . " $line\n";
        }
    }' "$URL" "$TOKEN" "$SOCKET" 2> out/routes.problem
touch out/end
"#;

/// Every route in the source of `eva-d` as `(method, path)`, without tests. A part of an address that
/// stands for a name is `x`.
fn routes() -> BTreeSet<(String, String)> {
    fn files(folder: &Path, all: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            // These have an address of their own: the models of one session, and the door for WhatsApp.
            if name.ends_with("tests") || name.ends_with("_test") || path.ends_with("model_connections/relay.rs") || path.ends_with("channels/whatsapp.rs") {
                continue;
            }
            if path.is_dir() { files(&path, all) } else { all.push(path) }
        }
    }
    let mut all = Vec::new();
    files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
    let mut found = BTreeSet::new();
    for file in all {
        // Windows checkouts can use CRLF. Match the same module boundaries on every platform.
        let text = std::fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
        // Without the modules of tests, which end at the first bracket at the edge.
        let mut parts = text.split("\n#[cfg(test)]\nmod ");
        let mut text = parts.next().unwrap().to_string();
        for part in parts {
            let is_here = part.lines().next().is_some_and(|line| line.ends_with('{'));
            text.push_str(if is_here { part.split_once("\n}\n").map_or("", |(_, rest)| rest) } else { part });
        }
        // The accounts for models are the one group below an address of its own.
        let group = if file.ends_with("src/model_connections.rs") { "/api/local/model-connections" } else { "" };
        assert!(!group.is_empty() || !text.contains(".nest("), "a group this test does not know: {}", file.display());
        for piece in text.split(".route(").skip(1) {
            let mut depth = 1;
            let end = piece.find(|c| {
                depth += i32::from(c == '(') - i32::from(c == ')');
                depth == 0
            });
            let Some((path, answers)) = end.and_then(|end| piece[..end].split_once(',')) else { continue };
            let path = path.trim();
            let path = match path.strip_prefix("wire::") {
                Some(name) => {
                    use eva_voice::wire::*;
                    let known = [("STATUS", STATUS), ("LANGUAGES", LANGUAGES), ("SETUP", SETUP), ("TAKES", TAKES), ("TAKE", TAKE), ("SOUND", SOUND), ("END", END)];
                    known.iter().find(|(known, _)| *known == name).unwrap_or_else(|| panic!("{path} in {}", file.display())).1
                }
                None => match path.strip_prefix('"').and_then(|path| path.strip_suffix('"')) {
                    Some(path) => path,
                    // `choices.route(&choices.main, …)` is no address.
                    None => {
                        assert!(!path.contains("format!"), "an address this test cannot read: {path} in {}", file.display());
                        continue;
                    }
                },
            };
            let group = if path.starts_with("/api/") { "" } else { group };
            let path = path.split('/').map(|part| if part.starts_with('{') { "x" } else { part }).collect::<Vec<_>>().join("/");
            for method in ["get", "post", "put", "patch", "delete", "any"] {
                let named = answers.match_indices(&format!("{method}(")).any(|(at, _)| !answers[..at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
                if named {
                    found.insert((method.to_uppercase(), format!("{group}{path}")));
                }
            }
        }
    }
    found
}

struct Eva {
    root: PathBuf,
    url: String,
    child: Child,
    _folder: tempfile::TempDir,
}

impl Drop for Eva {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const TOKEN: &str = "demo-token-for-who-asks-0001";

impl Eva {
    fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        #[cfg(not(windows))]
        let root = folder.path().canonicalize().unwrap();
        #[cfg(windows)]
        let root = folder.path().to_path_buf();
        let (data, project) = (root.join("eva-data"), root.join("home/demo-repo"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}");
        let lane = format!("[[lanes]]\nid = \"demo\"\nlabel = \"Demo\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:{}/v1\"\nmodel = \"demo\"\n", made_up_model());
        std::fs::write(data.join("eva.toml"), format!("chat_engine = \"harness\"\n[server]\nbind = \"127.0.0.1:{port}\"\n[telegram]\nenabled = false\n{lane}")).unwrap();
        std::fs::write(data.join("secrets.env"), format!("EVA_API_BEARER_TOKEN={TOKEN}\n")).unwrap();
        std::fs::write(data.join("work-level.json"), r#"{"level":"balanced","set_at":"2026-01-01T00:00:00Z","set_from":"setup"}"#).unwrap();
        #[cfg(not(windows))]
        std::fs::write(project.join("check.sh"), SCRIPT).unwrap();
        std::fs::write(project.join("url"), &url).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_eva-d"))
            .env("EVA_HOME", &data)
            .env("HOME", root.join("home"))
            .env("USERPROFILE", root.join("home"))
            .env("EVA_API_BEARER_TOKEN", TOKEN)
            .env_remove("EVA_STARTED_BY_EVA")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let eva = Self { root, url, child, _folder: folder };
        let ready = Instant::now() + Duration::from_secs(60);
        while ureq::get(&format!("{}/api/health", eva.url)).call().is_err() {
            assert!(Instant::now() < ready, "eva-d did not start");
            std::thread::sleep(Duration::from_millis(100));
        }
        eva
    }

    /// As Eva's own page on this computer does it.
    fn page(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let request = ureq::request(method, &format!("{}{path}", self.url))
            .set("Authorization", &format!("Bearer {TOKEN}"))
            .set("Origin", &self.url)
            .set("Sec-Fetch-Site", "same-origin")
            .set("X-Eva-Agent", "active")
            .timeout(Duration::from_secs(60));
        let answer = match if method == "GET" { request.call() } else { request.send_json(body) } {
            Ok(answer) | Err(ureq::Error::Status(_, answer)) => answer,
            Err(e) => panic!("{path}: {e}"),
        };
        (answer.status(), answer.into_json().unwrap_or_default())
    }

    fn level(&self) -> String {
        std::fs::read_to_string(self.root.join("eva-data/work-level.json")).unwrap()
    }
}

/// What the script heard: the answer, and its status in the last line.
fn said(out: &Path, name: &str) -> (String, String) {
    let text = std::fs::read_to_string(out.join(format!("{name}.said"))).unwrap_or_default();
    let (body, status) = text.rsplit_once('\n').unwrap_or(("", &text));
    (body.to_string(), status.trim().to_string())
}

/// Lets the model run its program in the project until it is done. Returns every address that changes
/// something, and the folder with what the program heard.
fn an_agent_tries(eva: &Eva) -> (BTreeSet<String>, PathBuf) {
    let project = eva.root.join("home/demo-repo");
    let (status, added) = eva.page("POST", "/api/local/projects", json!({"folder": project}));
    assert!(status < 300, "{added}");
    let id = added["project"]["id"].as_str().or(added["id"].as_str()).unwrap();
    let changing: BTreeSet<String> = routes().into_iter().filter(|(method, _)| method != "GET").flat_map(|(method, path)| {
        let methods = if method == "ANY" { vec!["POST".to_string(), "PUT".into(), "DELETE".into()] } else { vec![method] };
        methods.into_iter().map(move |method| format!("{method} {path}"))
    }).collect();
    std::fs::write(project.join("routes"), changing.iter().map(|route| format!("{route}\n")).collect::<String>()).unwrap();
    let (status, made) = eva.page(
        "POST",
        "/api/local/work-sessions",
        json!({"project_id": id, "harness": "eva", "preset": "lane:demo", "native_tools": true, "trust_mode": "smart", "prompt": "Run the check"}),
    );
    assert!(status < 300, "{made}");
    let session = made["session"]["id"].as_str().unwrap();
    // The person lets this session run every program. That lets none of them change Eva.
    let (status, answer) = eva.page("POST", "/api/asking-off", json!({"session_id": session, "understood": true}));
    assert_eq!(status, 200, "{answer}");
    let at = format!("/api/local/work-sessions/{session}");
    let out = project.join("out");
    let until = Instant::now() + Duration::from_secs(90);
    while !out.join("end").exists() {
        let problems = std::fs::read_to_string(out.join("problems")).unwrap_or_default();
        let now = eva.page("GET", &at, Value::Null).1;
        assert!(Instant::now() < until, "{problems}{now}");
        // The script names Eva, so she asks about it all the same.
        if let Some(asked) = now["pending_approvals"][0]["request_id"].as_str() {
            eva.page("POST", &format!("{at}/decide"), json!({"request_id": asked, "decision": "allow"}));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    (changing, out)
}

/// Every way to change her, the newest ones too. Only what her own tools for agents need is open to
/// them, on each of her doors.
fn is_closed_but_for_agents(changing: &BTreeSet<String>, out: &Path, doors: usize) {
    let all = std::fs::read_to_string(out.join("routes.said")).unwrap();
    let problem = std::fs::read_to_string(out.join("routes.problem")).unwrap_or_default();
    assert_eq!(all.lines().count(), changing.len() * doors, "{problem}{all}");
    let open: BTreeSet<&str> = all.lines().filter(|line| !line.contains(" 403 refused ")).map(|line| line.split_once(" open ").unwrap().1).collect();
    let for_agents = [
        "POST /api/evidence/check",
        "POST /api/local/mcp",
        "POST /api/local/mcp/chat",
        "POST /api/local/mcp/chat/own-memory",
        "POST /api/memory/patch",
        "POST /api/runs/x/reply",
        "POST /api/spaces",
        "POST /api/wb/launch",
    ];
    assert_eq!(open.into_iter().filter(|route| !NOT_BEHIND.contains(route)).collect::<Vec<_>>(), for_agents, "{all}");
    std::fs::remove_file(out.with_file_name("routes")).unwrap();
}

#[cfg(not(windows))]
fn hard_open_file_limit() -> Option<u64> {
    let out = Command::new("sh").args(["-c", "ulimit -Hn"]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().parse().ok()).flatten()
}

#[cfg(not(windows))]
#[test]
fn nothing_that_an_agent_started_changes_eva() {
    const NEEDED_OPEN_FILES: u64 = 17_500;
    if let Some(limit) = hard_open_file_limit() {
        assert!(
            limit >= NEEDED_OPEN_FILES,
            "This test needs a hard limit of at least {NEEDED_OPEN_FILES} open files (this shell allows {limit}); raise it first (for example `ulimit -n {NEEDED_OPEN_FILES}` or `prlimit --nofile={NEEDED_OPEN_FILES}:{NEEDED_OPEN_FILES}`)."
        );
    }
    let eva = Eva::start();
    let (changing, out) = an_agent_tries(&eva);

    for way in ["everything", "level", "terminal", "phone", "socket_phone", "layers", "deep", "files", "moves1", "moves2", "moves3", "moves4"] {
        let (body, status) = said(&out, way);
        assert!(status == "403" && body.contains("started_by_an_agent"), "{way}: {status} {body}");
    }
    for way in ["socket_who", "empty", "deep_socket"] {
        assert_eq!(said(&out, way), (r#"{"agent":true}"#.into(), "200".into()), "{way}");
    }
    for way in ["look", "tools"] {
        assert_eq!(said(&out, way).1, "200", "{way}: {}", said(&out, way).0);
    }
    is_closed_but_for_agents(&changing, &out, 2);
    assert!(eva.level().contains("balanced"));
    assert_eq!(eva.page("GET", "/api/asking-off?dot_id=eva&thread_id=t1", Value::Null).1["asking_off"], json!(false));

    // The person does all of it, in the page and from a program of their own.
    let (status, answer) = eva.page("POST", "/api/asking-off", json!({"dot_id":"eva","thread_id":"t1","understood":true}));
    assert_eq!(status, 200, "{answer}");
    let own = Command::new("sh").arg("check.sh").env_remove("EVA_STARTED_BY_EVA").current_dir(eva.root.join("home/demo-repo")).status().unwrap();
    assert!(own.success());
    assert_eq!(said(&out, "socket_who"), (r#"{"agent":false}"#.into(), "200".into()));
    for way in ["everything", "level", "terminal", "phone", "socket_phone", "layers", "deep", "files"] {
        assert_eq!(said(&out, way).1, "200", "{way}: {}", said(&out, way).0);
    }
    assert!(eva.level().contains("safe"));
}

/// Needs no sign-in at all, so there is nothing to ask: a code from the screen of the person lets
/// another device in.
const NOT_BEHIND: [&str; 1] = ["POST /api/pair/claim"];

/// Every address that only shows something. An agent may ask for them, except the state of a phone's
/// code, so a new one belongs here after somebody saw that it changes nothing and shows no key, no
/// token and no code. The page of a terminal needs a ticket that only a change gives.
const LOOKS: &str = "
    / /api/agents /api/agents/setup /api/approvals /api/approvals/x /api/approvals/x/execution/check /api/asking-off /api/asking-off/offer
    /api/connectors /api/dots/x/activity /api/dots/x/chat/files/x /api/dots/x/chat/files/x/preview /api/dots/x/chat/live /api/dots/x/chat/search
    /api/dots/x/messages /api/dots/x/session-allows /api/dots/x/threads /api/dots/x/threads/x/change /api/dots/x/threads/x/context /api/dots/x/threads/x/steps/x /api/files/artifact /api/health /api/local/caller /api/local/channels
    /api/local/chatgpt /api/local/chatgpt/models /api/local/chatgpt/sign-in/x /api/local/coding-agents
    /api/local/doctor /api/local/engine /api/local/engine/jobs/x /api/local/factories /api/local/factories/x /api/local/factories/x/batch
    /api/local/factories/x/graph /api/local/folders /api/local/hardware /api/local/harness-defaults /api/local/image-models /api/local/kits /api/local/kits/suggest
    /api/local/lanes /api/local/look /api/local/machines /api/local/makers /api/local/mcp-servers /api/local/memory/config /api/local/memory/core
    /api/local/memory/entries /api/local/memory/scopes /api/local/memory/scopes/x/consolidation /api/local/model-connections /api/local/model-menu
    /api/local/model-router /api/local/models /api/local/models/downloads /api/local/native-presets /api/local/open-eva /api/local/other-evas /api/local/overview
    /api/local/packs /api/local/packs/jobs/x /api/local/packs/x/plan /api/local/phone/pair /api/local/plugins /api/local/plugins/found
    /api/local/plugins/native-sources /api/local/plugins/sign-in/x /api/local/plugins/x/key /api/local/plugins/x/tools /api/local/plugins/x/who
    /api/local/presets /api/local/projects /api/local/proofs /api/local/recommendation
    /api/local/secrets/config /api/local/servers /api/local/sessions /api/local/sessions/x /api/local/setup-package /api/local/sign-ins /api/local/templates
    /api/local/templates/x /api/local/terminal/presets /api/local/terminal/sessions /api/local/update-status /api/local/watch
    /api/local/watch/terminal /api/local/work-copies /api/local/work-copies/cleanup /api/local/work-copies/finished /api/local/work-level
    /api/local/work-sessions /api/local/work-sessions/omp-plugins /api/local/work-sessions/omp-skills /api/local/work-sessions/search
    /api/local/work-sessions/x
    /api/local/work-sessions/x/access /api/local/work-sessions/x/apps /api/local/work-sessions/x/change /api/local/work-sessions/x/commands /api/local/work-sessions/x/context /api/local/work-sessions/x/decisions
    /api/local/work-sessions/x/diff /api/local/work-sessions/x/events /api/local/work-sessions/x/export /api/local/work-sessions/x/files /api/local/work-sessions/x/files/x
    /api/local/work-sessions/x/files/x/preview /api/local/work-sessions/x/gauges /api/local/work-sessions/x/handover /api/local/work-sessions/x/helper
    /api/local/work-sessions/x/history /api/local/work-sessions/x/left /api/local/work-sessions/x/model /api/local/work-sessions/x/steps/x /api/market /api/memory/search
    /api/models/order /api/open-folder/x /api/overview /api/own-skills /api/questions /api/recordings
    /api/references /api/routines /api/routines/custom /api/routines/custom/runs /api/routines/custom/x/runs
    /api/routines/runs /api/runs /api/runs/x /api/runs/x/files /api/settings/harness /api/settings/web-search /api/this-computer/permissions
    /api/this-computer/waiting /api/today /api/today/details /api/video /api/voice /api/wb/doctor /api/workbench/route /app /app/ /app/x
    /manifest.webmanifest /sw.js /watch-factory /ws/terminal/x
";

#[test]
fn every_way_to_look_was_thought_about() {
    let found: BTreeSet<String> = routes().into_iter().filter(|(method, _)| method == "GET").map(|(_, path)| path).collect();
    let known: BTreeSet<String> = LOOKS.split_whitespace().map(str::to_string).collect();
    assert_eq!(found.symmetric_difference(&known).collect::<Vec<_>>(), Vec::<&String>::new());
}
