//! The agents of this user that Eva did not start, wherever they work, for `eva overview`: the
//! program, the last part of the folder, the tmux session and the title of the open conversation.
//!
//! No folder of a program is opened. Of its conversations only the start of the one file it has
//! open is read. A program whose conversation is not certain gets no title.
use super::*;
use eva_machines::other_eva::OtherLine;
use eva_sessions::{Env, OsEnv};
use serde_json::{Map, Value};
use std::time::SystemTime;

/// Another Eva and an open page wait for this.
const PATIENCE: Duration = Duration::from_secs(4);
const MOST: usize = 256;
/// Programs that also run all day in the background, for messages and timed jobs.
const SERVICES: [&str; 2] = ["hermes", "openclaw"];
const HOME: &str = "home folder";

/// The agents that work here without Eva. Empty when this takes too long.
pub(crate) async fn others() -> Vec<OtherLine> {
    look().await.into_iter().map(|agent| agent.line).collect()
}

/// What the terminal of one of [`others`] shows now. `None` when it is no longer there.
pub(crate) async fn screen_of(id: &str) -> Option<String> {
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let pane = |agents: Vec<Agent>| agents.into_iter().find(|a| a.line.id == id)?.pane;
    let before = pane(look().await)?;
    let text = capture(&before).await.ok()?;
    // The agent may have ended while its pane was read. Then this is the text of something else.
    (pane(look().await)? == before).then_some(text)
}

struct Agent {
    line: OtherLine,
    pane: Option<Pane>,
}

async fn look() -> Vec<Agent> {
    // A test must not see what really works on this computer.
    if cfg!(test) || !OUTSIDE_SUPPORTED {
        return Vec::new();
    }
    let all = async {
        let seen = Seen::now().await?;
        tokio::task::spawn_blocking(move || agents(&seen, &OsEnv)).await.ok()
    };
    tokio::time::timeout(PATIENCE, all).await.ok().flatten().unwrap_or_default()
}

/// What the system says about the programs of this user.
#[derive(Default)]
struct Seen {
    table: Table,
    open: HashMap<u32, Open>,
    panes: Vec<Pane>,
    /// The name of the tmux session on each terminal, also of one that cannot be read now.
    sessions: HashMap<String, String>,
}

/// The working folder and the conversation files of one program.
#[derive(Clone, Default, Debug, PartialEq)]
struct Open {
    folder: Option<PathBuf>,
    files: Vec<PathBuf>,
}

impl Seen {
    async fn now() -> Option<Self> {
        let table = process_table().await.ok()?;
        let pids: Vec<_> = table.values().filter(|p| is_agent(&table, p)).take(MOST).map(|p| p.pid).collect();
        if pids.is_empty() {
            return None;
        }
        let (open, tmux) = tokio::join!(open_files(&pids), async {
            // `-u`: without it tmux replaces every letter that is not plain English.
            let fields = format!("{PANE_FIELDS}|#{{session_name}}");
            command(tmux()?, &["-u", "list-panes", "-a", "-F", &fields], None, 256 * 1024).await.ok()
        });
        let mut seen = Self { table, open, ..Self::default() };
        seen.add_panes(&String::from_utf8_lossy(&tmux.unwrap_or_default()));
        Some(seen)
    }

    fn add_panes(&mut self, list: &str) {
        for line in list.lines() {
            // A name may hold the separator, so it comes last.
            let Some((at, _)) = line.match_indices('|').nth(9) else { continue };
            let (fields, name) = (&line[..at], &line[at + 1..]);
            if let Some(tty) = fields.split('|').nth(3).and_then(|t| t.strip_prefix("/dev/")) {
                self.sessions.insert(tty.into(), name.into());
            }
            self.panes.extend(Pane::parse(fields));
        }
    }
}

/// An agent that a person or another program started. What runs below Eva is in her own lists, and
/// what an agent started is a helper of it.
fn is_agent(table: &Table, p: &Process) -> bool {
    harness(&p.exe).is_some()
        && !ancestor(table, p, |row| row.pid == std::process::id() || row.exe == "eva-d" || harness(&row.exe).is_some())
}

fn agents(seen: &Seen, env: &dyn Env) -> Vec<Agent> {
    let mut found: Vec<Agent> = Vec::new();
    for p in seen.table.values().filter(|p| is_agent(&seen.table, p)) {
        let Some(harness) = harness(&p.exe) else { continue };
        let open = seen.open.get(&p.pid).cloned().unwrap_or_default();
        let talk = talk(harness, p, &open.files, env);
        let terminal = valid_tty(&p.tty);
        if !terminal && talk.is_none() {
            // One line for a service with several programs. Anything else here is a helper of an app.
            let known = found.iter().any(|a| a.line.service && a.line.program == program(harness));
            if SERVICES.contains(&harness) && !known {
                found.push(Agent { line: line(p, harness, true), pane: None });
            }
            continue;
        }
        let pane = pane_of(&seen.table, p, &seen.panes);
        let talk = talk.unwrap_or_default();
        found.push(Agent {
            line: OtherLine {
                project: open.folder.as_deref().map(|f| last_part(f, env)).unwrap_or_default(),
                session: seen.sessions.get(&p.tty).cloned(),
                title: talk.title,
                last_wrote: talk.wrote.map(iso),
                screen: pane.is_some(),
                ..line(p, harness, false)
            },
            pane,
        });
    }
    // The one that wrote last comes first, services come last.
    found.sort_by(|a, b| a.line.service.cmp(&b.line.service).then_with(|| b.line.last_wrote.cmp(&a.line.last_wrote)));
    found
}

fn line(p: &Process, harness: &str, service: bool) -> OtherLine {
    let mut key = DefaultHasher::new();
    (p.pid, &p.start, &p.exe, &p.tty).hash(&mut key);
    OtherLine {
        id: format!("{:016x}", key.finish()),
        program: program(harness).into(),
        project: String::new(),
        session: None,
        title: String::new(),
        last_wrote: None,
        service,
        screen: false,
    }
}

/// The names that the list of earlier sessions uses too.
fn program(harness: &str) -> &'static str {
    match harness {
        "omp" => "OMP",
        "pi" => "Pi",
        "codex" => "Codex",
        "claude" => "Claude Code",
        "openclaw" => "OpenClaw",
        "hermes" => "Hermes",
        "freehand" => "FreeHand",
        "gemini" => "Gemini",
        "agy" => "Antigravity",
        "opencode" => "opencode",
        _ => "Agent",
    }
}

/// The last part of a folder says enough. That of the home folder is the name of a person.
fn last_part(folder: &Path, env: &dyn Env) -> String {
    let home = env.home_dir();
    if home.as_deref().is_some_and(|h| folder == h || h.canonicalize().is_ok_and(|h| folder == h)) {
        return HOME.into();
    }
    folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn iso(time: SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The conversation that a program has open.
#[derive(Default)]
struct Talk {
    title: String,
    wrote: Option<SystemTime>,
}

fn talk(harness: &str, p: &Process, files: &[PathBuf], env: &dyn Env) -> Option<Talk> {
    if harness == "claude" {
        return claude_talk(p, env);
    }
    let name = program(harness);
    let wrote = |file: &PathBuf| std::fs::metadata(file).ok()?.modified().ok();
    let mine = files.iter().filter(|file| is_conversation(name, file, env));
    // Codex also keeps those of its helpers open.
    let (file, rows) = mine
        .map(|file| (file, rows(file)))
        .filter(|(_, rows)| !rows.first().is_some_and(is_helper))
        .max_by_key(|(file, _)| wrote(file))?;
    Some(Talk { title: title(&rows), wrote: wrote(file) })
}

/// Whether this file is a conversation of its own in the store of this program. Those of OMP's
/// helpers lie deeper.
fn is_conversation(name: &str, file: &Path, env: &dyn Env) -> bool {
    let depth = match name {
        "OMP" | "Pi" => 2,
        "Codex" => 4,
        _ => return false,
    };
    file.extension().is_some_and(|e| e == "jsonl")
        && eva_sessions::stores(env, name).iter().any(|store| {
            let root = store.root.canonicalize().unwrap_or_else(|_| store.root.clone());
            file.strip_prefix(root).is_ok_and(|rest| rest.components().count() == depth)
        })
}

/// The first records of a conversation. One that is cut off or still being written is left out.
fn rows(file: &Path) -> Vec<Map<String, Value>> {
    let data = eva_sessions::head(file, eva_sessions::HEAD).unwrap_or_default();
    data.split(|b| *b == b'\n')
        .filter_map(|line| match eva_sessions::parse(line)? {
            Value::Object(row) => Some(row),
            _ => None,
        })
        .collect()
}

fn is_helper(first: &Map<String, Value>) -> bool {
    first.get("payload").is_some_and(|body| body["source"]["subagent"] != Value::Null)
}

/// The title that the program gave, or else the first thing the person asked for.
fn title(rows: &[Map<String, Value>]) -> String {
    let given = rows.first().filter(|row| row.get("type").is_some_and(|t| t == "title"));
    let given = given.and_then(|row| row.get("title")?.as_str()).filter(|t| !t.trim().is_empty());
    title_or_asked(given, rows)
}

/// Claude Code can name a conversation again, so the last name counts.
fn claude_title(rows: &[Map<String, Value>]) -> String {
    let named = |row: &Map<String, Value>| {
        let names = ["customTitle", "aiTitle", "summary"].into_iter().filter_map(|key| row.get(key)?.as_str());
        names.filter(|name| !name.trim().is_empty()).last().map(str::to_string)
    };
    title_or_asked(rows.iter().rev().find_map(named).as_deref(), rows)
}

fn title_or_asked(title: Option<&str>, rows: &[Map<String, Value>]) -> String {
    let text = title.map(str::to_string).or_else(|| rows.iter().find_map(asked)).unwrap_or_default();
    eva_sessions::clean(&text, eva_sessions::TITLE_CAP)
}

fn asked(row: &Map<String, Value>) -> Option<String> {
    // Codex calls it `payload`, the others `message`.
    let message = row.get("payload").or_else(|| row.get("message"))?;
    if message["role"] != "user" || row.get("isMeta").is_some_and(|meta| meta == true) {
        return None;
    }
    let content = &message["content"];
    let parts = content.as_array().into_iter().flatten().filter_map(|part| part["text"].as_str());
    // What a program puts before the first question is not from the person.
    let own = |text: &&str| !text.trim().is_empty() && !text.trim_start().starts_with(['<', '#']);
    content.as_str().into_iter().chain(parts).find(own).map(str::to_string)
}

/// Claude Code writes down which conversation each of its programs has open, and keeps no file open.
fn claude_talk(p: &Process, env: &dyn Env) -> Option<Talk> {
    eva_sessions::stores(env, "Claude Code").into_iter().find_map(|store| {
        let note = eva_sessions::head(&store.home.join(format!("sessions/{}.json", p.pid)), 64 * 1024).ok()?;
        let note: Value = serde_json::from_slice(&note).ok()?;
        // The number of a program that ended can belong to another one now.
        let begun = started(&p.start)?;
        let noted = note["startedAt"].as_i64()? / 1000;
        if note["pid"] != p.pid || !(begun - 2..=begun + 60).contains(&noted) {
            return None;
        }
        let id = note["sessionId"].as_str().filter(|id| eva_sessions::is_valid_session_id(id))?;
        let file = std::fs::read_dir(&store.root)
            .ok()?
            .flatten()
            .map(|project| project.path().join(format!("{id}.jsonl")))
            .find(|file| file.is_file());
        let named = note["name"].as_str().filter(|_| note["nameSource"] == "user");
        let title = match (named, &file) {
            (Some(name), _) => eva_sessions::clean(name, eva_sessions::TITLE_CAP),
            (None, Some(file)) => claude_title(&rows(file)),
            (None, None) => String::new(),
        };
        Some(Talk { title, wrote: file.and_then(|file| std::fs::metadata(file).ok()?.modified().ok()) })
    })
}

/// `ps` says when a program started in the time of this computer: "Mon Jan 12 03:04:05 2026".
fn started(start: &str) -> Option<i64> {
    let time = chrono::NaiveDateTime::parse_from_str(start, "%a %b %d %H:%M:%S %Y").ok()?;
    time.and_local_timezone(chrono::Local).earliest().map(|t| t.timestamp())
}

#[cfg(target_os = "linux")]
async fn open_files(pids: &[u32]) -> HashMap<u32, Open> {
    let of = |pid: &u32| {
        let link = |name: &str| std::fs::read_link(format!("/proc/{pid}/{name}")).ok();
        let numbers = std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten().take(4096);
        let files = numbers.filter_map(|n| std::fs::read_link(n.path()).ok()).filter(|f| is_history(f)).collect();
        (*pid, Open { folder: link("cwd"), files })
    };
    pids.iter().map(of).collect()
}

#[cfg(target_os = "macos")]
async fn open_files(pids: &[u32]) -> HashMap<u32, Open> {
    let list = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let args = ["-nP", "-a", "-p", &list, "-d", "cwd,0-4095", "-F0pfn"];
    // It also calls it a failure when one of these programs has just ended. The rest still counts.
    let data = finished("/usr/sbin/lsof", &args, None, 4 * 1024 * 1024).await;
    data.map(|(data, _)| read_open(&data)).unwrap_or_default()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
async fn open_files(_: &[u32]) -> HashMap<u32, Open> {
    HashMap::new()
}

/// The list of `lsof -F0pfn`: a program, then each of its files with its number or use and name.
#[cfg(any(test, target_os = "macos"))]
fn read_open(data: &[u8]) -> HashMap<u32, Open> {
    let mut all: HashMap<u32, Open> = HashMap::new();
    let (mut pid, mut folder) = (None, false);
    for field in data.split(|b| *b == 0) {
        let Ok(field) = std::str::from_utf8(field) else { continue };
        let field = field.trim_start_matches('\n');
        if let Some(number) = field.strip_prefix('p') {
            pid = number.parse::<u32>().ok();
        } else if let Some(kind) = field.strip_prefix('f') {
            folder = kind == "cwd";
        } else if let (Some(pid), Some(name)) = (pid, field.strip_prefix('n')) {
            let open = all.entry(pid).or_default();
            let path = PathBuf::from(name);
            if folder {
                open.folder = Some(path);
            } else if is_history(&path) {
                open.files.push(path);
            }
        }
    }
    all
}

#[cfg(any(test, target_os = "linux", target_os = "macos"))]
fn is_history(file: &Path) -> bool {
    file.is_absolute() && file.extension().is_some_and(|e| e == "jsonl")
}

#[cfg(test)]
mod tests;
