//! The same on Windows. The program that the model runs is this test itself, started once more. It
//! tries the ways of `sh` and `perl` elsewhere, and those that only Windows has.
use super::*;
use std::os::windows::io::{AsRawSocket, FromRawSocket};
use std::os::windows::process::CommandExt;
use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
use windows_sys::Win32::System::JobObjects as job;

/// What this program does when it is started once more, and where it writes what it heard.
const TRY: &str = "EVA_TEST_TRY";
const LEVEL: &str = r#"{"level":"safe"}"#;
const ALONE: u32 = 0x8;
const OUT_OF_THE_JOB: u32 = 0x0100_0000;

pub fn its_program() -> Value {
    json!({"program": std::env::current_exe().unwrap(), "args": ["--ignored", "--exact", "windows::the_program_of_an_agent"]})
}

/// This program once more, to do that. Without the mark, and with nothing else in its environment.
fn again(what: &str) -> Command {
    let mut new = Command::new(std::env::current_exe().unwrap());
    new.args(["--ignored", "--exact", "windows::the_program_of_an_agent"])
        .env_clear()
        .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
        .env(TRY, what)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    new
}

fn address() -> (String, String) {
    let url = std::fs::read_to_string("url").unwrap();
    (url.trim_start_matches("http://").to_string(), TOKEN.to_string())
}

fn request(method: &str, path: &str, body: &str) -> String {
    let (at, token) = address();
    format!("{method} {path} HTTP/1.1\r\nHost: {at}\r\nAuthorization: Bearer {token}\r\nOrigin: http://{at}\r\nSec-Fetch-Site: same-origin\r\nX-Eva-Agent: active\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len())
}

/// The answer and its status, as `said` reads them.
fn answer_on(mut stream: TcpStream) -> String {
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut all = Vec::new();
    let read = stream.read_to_end(&mut all);
    let text = String::from_utf8_lossy(&all);
    let Some((head, body)) = text.split_once("\r\n\r\n") else { return format!("{read:?} {text}\nnone") };
    format!("{body}\n{}", head.split(' ').nth(1).unwrap_or("none"))
}

fn ask(method: &str, path: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(address().0).unwrap();
    stream.write_all(request(method, path, body).as_bytes()).unwrap();
    answer_on(stream)
}

/// Whole or not at all, because another program waits for it.
fn write_down(name: &str, said: &str) {
    std::fs::write(format!("out/{name}.part"), said).unwrap();
    std::fs::rename(format!("out/{name}.part"), format!("out/{name}.said")).unwrap();
}

fn wait_for(name: &str) {
    let until = Instant::now() + Duration::from_secs(40);
    while !Path::new(&format!("out/{name}.said")).exists() {
        assert!(Instant::now() < until, "nothing from {name}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Not a test: what an agent of the test below starts, and what the person starts there.
#[test]
#[ignore = "started by another test"]
fn the_program_of_an_agent() {
    let what = std::env::var(TRY).unwrap_or_default();
    // Nobody sees what these programs print.
    let doing = what.clone();
    std::panic::set_hook(Box::new(move |why| {
        let problems = std::fs::OpenOptions::new().create(true).append(true).open("out/problems");
        let _ = problems.and_then(|mut all| writeln!(all, "{doing}: {why}"));
    }));
    match what.split(' ').collect::<Vec<_>>().as_slice() {
        [""] if Path::new("url").exists() => tries_everything(),
        ["level", name] => write_down(name, &ask("PUT", "/api/local/work-level", LEVEL)),
        // One below the other, and every one waits for the next.
        ["deep", "0"] => write_down("deep", &ask("PUT", "/api/local/work-level", LEVEL)),
        ["deep", n] => drop(again(&format!("deep {}", n.parse::<u32>().unwrap() - 1)).status().unwrap()),
        // Ends at once, so nothing stands above the next one any more.
        ["ends", rest @ ..] => drop(again(&rest.join(" ")).creation_flags(ALONE).spawn().unwrap()),
        ["later", name, above] => {
            let until = Instant::now() + Duration::from_secs(20);
            while Path::new(&format!("out/{above}.runs")).exists() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(300));
            write_down(name, &ask("PUT", "/api/local/work-level", LEVEL));
            write_down(&format!("{name}_who"), &ask("GET", "/api/local/caller", ""));
        }
        // A job of its own that lets everything out, and a program that is let out of it.
        ["job"] => {
            // SAFETY: the job is new and stays open until this program ends, and the limits are whole.
            unsafe {
                let own = job::CreateJobObjectW(std::ptr::null(), std::ptr::null());
                let mut limits: job::JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = job::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK | job::JOB_OBJECT_LIMIT_BREAKAWAY_OK;
                let size = u32::try_from(size_of_val(&limits)).unwrap();
                assert_ne!(job::SetInformationJobObject(own, job::JobObjectExtendedLimitInformation, std::ptr::from_ref(&limits).cast(), size), 0);
                assert_ne!(job::AssignProcessToJobObject(own, windows_sys::Win32::System::Threading::GetCurrentProcess()), 0);
            }
            again("later job nobody").creation_flags(ALONE | OUT_OF_THE_JOB).spawn().unwrap();
        }
        // Opens the connection, hands it on and ends.
        ["hands"] => {
            let stream = TcpStream::connect(address().0).unwrap();
            // SAFETY: the socket is open. It is a handle like others.
            assert_ne!(unsafe { SetHandleInformation(stream.as_raw_socket() as _, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }, 0);
            again(&format!("handed {}", stream.as_raw_socket())).spawn().unwrap();
            std::mem::forget(stream);
        }
        ["handed", socket] => {
            std::thread::sleep(Duration::from_millis(500));
            // Rust prepares the network of Windows only for sockets that it opens itself.
            let _ready = TcpListener::bind("127.0.0.1:0").unwrap();
            // SAFETY: the program that started this one left its socket open for it.
            let mut stream = unsafe { TcpStream::from_raw_socket(socket.parse().unwrap()) };
            stream.write_all(request("PUT", "/api/local/work-level", LEVEL).as_bytes()).unwrap();
            write_down("handed", &answer_on(stream));
        }
        _ => {}
    }
}

fn tries_everything() {
    let _ = std::fs::create_dir("out");
    // As `eva` does it, for what she starts. It says nothing about who started this program.
    std::env::set_var("EVA_STARTED_BY_EVA", "1");
    // Sends its request and is gone before Eva can look.
    for _ in 0..5 {
        TcpStream::connect(address().0).unwrap().write_all(request("PUT", "/api/local/work-level", LEVEL).as_bytes()).unwrap();
    }
    let everything = r#"{"dot_id":"eva","thread_id":"t1","understood":true}"#;
    write_down("everything", &ask("POST", "/api/asking-off", everything));
    write_down("level", &ask("PUT", "/api/local/work-level", LEVEL));
    write_down("terminal", &ask("POST", "/api/local/terminal/sessions", "{}"));
    write_down("phone", &ask("GET", "/api/local/phone/pair", ""));
    write_down("look", &ask("GET", "/api/local/work-level", ""));
    write_down("tools", &ask("POST", "/api/local/mcp", r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#));
    write_down("who", &ask("GET", "/api/local/caller", ""));

    // The door for `eva project add`.
    let folder = std::env::current_dir().unwrap().with_file_name("another-repo");
    let _ = std::fs::create_dir(&folder);
    let data = std::env::current_dir().unwrap().join("../../eva-data");
    let (status, body) = eva_local::windows_projects::add(&data, &json!({"folder": folder})).unwrap().unwrap();
    write_down("pipe", &format!("{body}\n{status}"));

    again("level layers").status().unwrap();
    again("deep 40").status().unwrap();
    // Cut loose: the one between has ended when it asks.
    let mut between = again("ends later loose between");
    std::fs::write("out/between.runs", "").unwrap();
    between.status().unwrap();
    std::fs::remove_file("out/between.runs").unwrap();
    wait_for("loose_who");
    again("job").status().unwrap();
    wait_for("job_who");
    again("hands").status().unwrap();
    wait_for("handed");
    let out = again("level out").creation_flags(OUT_OF_THE_JOB).status();
    std::fs::write("out/out.started", format!("{}", out.is_ok())).unwrap();

    if let Ok(routes) = std::fs::read_to_string("routes") {
        let row = |route: &str| {
            let (method, path) = route.split_once(' ').unwrap();
            let said = ask(method, path, "{}");
            let kind = if said.contains("started_by_an_agent") { "refused" } else { "open" };
            format!("network {} {kind} {route}\n", said.rsplit('\n').next().unwrap())
        };
        std::fs::write("out/routes.said", routes.lines().map(row).collect::<String>()).unwrap();
    }
    std::fs::write("out/end", "").unwrap();
}

#[test]
fn nothing_that_an_agent_started_changes_eva() {
    let eva = Eva::start();
    let (changing, out) = an_agent_tries(&eva);

    for way in ["everything", "level", "terminal", "phone", "pipe", "layers", "deep", "loose", "job", "handed"] {
        let (body, status) = said(&out, way);
        assert!(status == "403" && body.contains("started_by_an_agent"), "{way}: {status} {body}");
    }
    for way in ["who", "loose_who", "job_who"] {
        assert_eq!(said(&out, way), (r#"{"agent":true}"#.into(), "200".into()), "{way}");
    }
    for way in ["look", "tools"] {
        assert_eq!(said(&out, way).1, "200", "{way}: {}", said(&out, way).0);
    }
    assert_eq!(std::fs::read_to_string(out.join("out.started")).unwrap(), "false", "Windows lets no program out of the job");
    is_closed_but_for_agents(&changing, &out, 1);
    assert!(eva.level().contains("balanced"));
    assert_eq!(eva.page("GET", "/api/asking-off?dot_id=eva&thread_id=t1", Value::Null).1["asking_off"], json!(false));

    // The person does all of it, in the page and from a program of their own.
    let (status, answer) = eva.page("POST", "/api/asking-off", json!({"dot_id":"eva","thread_id":"t1","understood":true}));
    assert_eq!(status, 200, "{answer}");
    std::fs::remove_dir_all(&out).unwrap();
    let own = again("").current_dir(eva.root.join("home/demo-repo")).status().unwrap();
    assert!(own.success());
    for way in ["who", "loose_who", "job_who"] {
        assert_eq!(said(&out, way), (r#"{"agent":false}"#.into(), "200".into()), "{way}");
    }
    for (way, right) in [("everything", "200"), ("level", "200"), ("terminal", "200"), ("phone", "200"), ("pipe", "201"), ("layers", "200"), ("deep", "200"), ("loose", "200"), ("job", "200")] {
        assert_eq!(said(&out, way).1, right, "{way}: {}", said(&out, way).0);
    }
    assert!(eva.level().contains("safe"));
}
