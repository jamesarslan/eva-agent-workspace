//! Another Eva on a saved computer.
//!
//! It is asked over the same OpenSSH path as every other machine action, with one of two fixed
//! commands. Anything that varies travels as JSON on standard input, never in the command line.
//! What comes back is data from another computer: it has a size limit, strict types and plain
//! text, and nothing in it is ever carried out.

pub mod line;
pub mod look;
pub mod work;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cause::{cause, Cause};
use crate::heal::{gone, never_there};
use crate::host::{CommandError, MachineHost};
use crate::identity::{shlex_quote, target};
use crate::remote::RemoteOs;
use crate::{MachineError, Machines};

/// Changes whenever a field is added, removed or read differently. The number at its end says which
/// of two formats is newer.
pub const OVERVIEW_FORMAT: &str = "eva-overview-2";
const OVERVIEW_FAMILY: &str = "eva-overview-";
/// The newest format that this Eva reads. She reads the older ones too.
const NEWEST: u32 = 2;
/// Longest overview that is read, in bytes. One with every list full and every name long fits.
/// The request that ends free work there, because the owner took their yes back where it started.
pub const ASK_AGAIN: &str = "ask_again";
pub const MAX_OVERVIEW: usize = 768 * 1024;
/// Longest agent copy that is sent or read, in bytes.
pub const MAX_COPY: usize = 1024 * 1024;
/// Longest answer to any other request, in bytes. It holds the longest news about work, also when
/// every character takes four bytes.
pub const MAX_ANSWER: usize = 2 * 1024 * 1024;

pub const MAX_AGENTS: usize = 100;
pub const MAX_ROUTINES: usize = 200;
pub const MAX_SESSIONS: usize = 100;
pub const MAX_OTHERS: usize = 100;
/// Most programs that an Eva names, and most words for what she can do.
pub const MAX_TOOLS: usize = 40;
const MAX_NAME: usize = 120;
/// Nicknames of one computer, and characters of one.
const NICKNAMES: usize = 3;
const NICKNAME: usize = 40;
const MAX_WORD: usize = 40;

/// The folders where Eva's installers put `eva`. A command over SSH often runs without them.
const FIND_EVA: &str = "PATH=\"$PATH:$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/home/linuxbrew/.linuxbrew/bin\"; export PATH; exec eva";

/// What the Eva on one computer has and what it is doing. No notes, keys or folders, and of a
/// chat no more than its title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overview {
    pub format: String,
    pub version: String,
    /// Set when this Eva has an https address of its own.
    pub web_address: Option<String>,
    pub made_at: String,
    pub agents: Vec<AgentLine>,
    pub routines: Vec<RoutineLine>,
    pub sessions: Vec<SessionLine>,
    /// Questions, approvals and runs that wait for the owner. `null` when it could not be counted.
    pub needs_you: Option<u32>,
    /// How many were left out because a list was too long.
    pub left_out: LeftOut,
    /// What another Eva may ask of this one: `look`, `work` and `run`. An older Eva names nothing.
    #[serde(default)]
    pub can: Vec<String>,
    /// The safety level of that computer, in one word.
    #[serde(default)]
    pub level: Option<String>,
    /// The owner said there that work of their other Evas goes on without questions.
    #[serde(default)]
    pub free_work: bool,
    /// The coding agents that are installed there, by name.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Agents that work there without Eva.
    #[serde(default)]
    pub others: Vec<OtherLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentLine {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub model: String,
    pub last_used: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineLine {
    pub id: String,
    pub name: String,
    pub schedule: String,
    pub on: bool,
    pub next_run: Option<String>,
    pub last_result: Option<RunResult>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunResult {
    Running,
    Done,
    Failed,
    Skipped,
    Missed,
    Interrupted,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionLine {
    pub id: String,
    pub agent: String,
    pub project: String,
    pub state: SessionState,
    /// What it is about. An older Eva leaves it out.
    #[serde(default)]
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Starting,
    Running,
    NeedsYou,
    Idle,
}

/// An agent that a person or another program started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OtherLine {
    pub id: String,
    /// Its program: "OMP", "Claude Code".
    pub program: String,
    /// The last part of its folder.
    pub project: String,
    /// The name of its tmux session. `null` outside tmux.
    pub session: Option<String>,
    pub title: String,
    /// When its own history was last written.
    pub last_wrote: Option<String>,
    /// It runs in the background and is nobody's conversation.
    pub service: bool,
    /// The text of its terminal can be read with `screen_text`.
    pub screen: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeftOut {
    pub agents: usize,
    pub routines: usize,
    pub sessions: usize,
    #[serde(default)]
    pub others: usize,
}

impl Overview {
    /// Make this Eva's own answer fit the limits that the other side checks.
    pub fn fit(mut self) -> Self {
        fn keep<T>(rows: &mut Vec<T>, most: usize, id: impl Fn(&T) -> &str) -> usize {
            let before = rows.len();
            rows.retain(|row| id_ok(id(row)));
            rows.truncate(most);
            before - rows.len()
        }
        self.left_out = LeftOut {
            agents: keep(&mut self.agents, MAX_AGENTS, |a| &a.id),
            routines: keep(&mut self.routines, MAX_ROUTINES, |r| &r.id),
            sessions: keep(&mut self.sessions, MAX_SESSIONS, |s| &s.id),
            others: keep(&mut self.others, MAX_OTHERS, |o| &o.id),
        };
        self.web_address = self.web_address.filter(|a| https_address(a));
        for a in &mut self.agents {
            a.name = tidy(&a.name, MAX_NAME);
            a.model = tidy(&a.model, MAX_NAME);
        }
        for r in &mut self.routines {
            r.name = tidy(&r.name, MAX_NAME);
            r.schedule = tidy(&r.schedule, MAX_NAME);
        }
        for s in &mut self.sessions {
            s.agent = tidy(&s.agent, MAX_NAME);
            s.project = tidy(&s.project, MAX_NAME);
            s.title = tidy(&s.title, MAX_NAME);
        }
        for o in &mut self.others {
            o.program = tidy(&o.program, MAX_WORD);
            o.project = tidy(&o.project, MAX_NAME);
            o.session = o.session.take().map(|name| tidy(&name, MAX_NAME));
            o.title = tidy(&o.title, MAX_NAME);
        }
        keep(&mut self.can, MAX_TOOLS, |word| word);
        self.level = self.level.map(|level| tidy(&level, MAX_WORD));
        self.tools.truncate(MAX_TOOLS);
        for name in &mut self.tools {
            *name = tidy(name, MAX_WORD);
        }
        self
    }

    /// Read an answer from another computer. Anything unexpected refuses the whole answer.
    pub fn read(answer: Value) -> Result<Self, Problem> {
        let format = answer.get("format").and_then(Value::as_str).and_then(|f| f.strip_prefix(OVERVIEW_FAMILY));
        match format.and_then(|number| number.parse::<u32>().ok()) {
            Some(1..=NEWEST) => {}
            Some(0) | None => return Err(Problem::Unreadable),
            Some(_) => return Err(Problem::TooNew),
        }
        let seen: Self = serde_json::from_value(answer).map_err(|_| Problem::Unreadable)?;
        if seen.valid() {
            Ok(seen)
        } else {
            Err(Problem::Unreadable)
        }
    }

    fn valid(&self) -> bool {
        let time = |t: &Option<String>| t.as_deref().is_none_or(time_ok);
        plain(&self.version, 40)
            && time_ok(&self.made_at)
            && self.web_address.as_deref().is_none_or(https_address)
            && self.agents.len() <= MAX_AGENTS
            && self.routines.len() <= MAX_ROUTINES
            && self.sessions.len() <= MAX_SESSIONS
            && self.agents.iter().all(|a| {
                id_ok(&a.id)
                    && plain(&a.name, MAX_NAME)
                    && plain(&a.engine, 40)
                    && plain(&a.model, MAX_NAME)
                    && time(&a.last_used)
            })
            && self.routines.iter().all(|r| {
                id_ok(&r.id)
                    && plain(&r.name, MAX_NAME)
                    && plain(&r.schedule, MAX_NAME)
                    && time(&r.next_run)
            })
            && self
                .sessions
                .iter()
                .all(|s| id_ok(&s.id) && [&s.agent, &s.project, &s.title].iter().all(|text| plain(text, MAX_NAME)))
            && self.can.len() <= MAX_TOOLS
            && self.can.iter().all(|word| id_ok(word))
            && self.level.as_deref().is_none_or(|level| plain(level, MAX_WORD))
            && self.tools.len() <= MAX_TOOLS
            && self.tools.iter().all(|name| plain(name, MAX_WORD))
            && self.others.len() <= MAX_OTHERS
            && self.others.iter().all(|o| {
                id_ok(&o.id)
                    && plain(&o.program, MAX_WORD)
                    && plain(&o.project, MAX_NAME)
                    && o.session.as_deref().is_none_or(|name| plain(name, MAX_NAME))
                    && plain(&o.title, MAX_NAME)
                    && time(&o.last_wrote)
            })
    }

    /// Whether the Eva there answers these questions: `look`, `work` or `run`.
    pub fn can(&self, word: &str) -> bool {
        self.can.iter().any(|w| w == word)
    }
}

/// Small letters, digits, `_` and `-`, not starting with `-` or `_`, so it can never be read as
/// an option of a command.
pub fn id_ok(id: &str) -> bool {
    id.len() <= 80
        && id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// Characters that could change a terminal, or how the text around them reads.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// Also a sign that nobody sees. An Eva before this one still sends it, so it is only not sent.
fn unseen(c: char) -> bool {
    hidden(c) || c == '\u{61c}'
}

/// One line of ordinary text.
pub fn plain(text: &str, most: usize) -> bool {
    text.chars().count() <= most && !text.chars().any(hidden)
}

/// The same text as one ordinary line that passes [`plain`].
pub fn tidy(text: &str, most: usize) -> String {
    let line = text
        .split(|c: char| c.is_whitespace() || unseen(c))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() <= most {
        return line;
    }
    let mut short: String = line.chars().take(most - 1).collect();
    short.push('…');
    short
}

/// Text of several lines, such as an answer of an agent.
pub fn block(text: &str, most: usize) -> bool {
    text.chars().count() <= most && !text.chars().any(|c| hidden(c) && !matches!(c, '\n' | '\t'))
}

/// The same text so that it passes [`block`]. The end is cut off.
pub fn tidy_block(text: &str, most: usize) -> String {
    let mut kept: String = text.chars().filter(|c| !unseen(*c) || matches!(c, '\n' | '\t')).take(most + 1).collect();
    if kept.chars().count() > most {
        kept = kept.chars().take(most - 1).collect();
        kept.push('…');
    }
    kept
}

fn time_ok(time: &str) -> bool {
    (10..=40).contains(&time.len())
        && time
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b':' | b'.' | b'T' | b'Z'))
}

/// An https address with an ordinary host name and no sign-in inside it.
pub fn https_address(address: &str) -> bool {
    let Some(rest) = address.strip_prefix("https://") else {
        return false;
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (name, port) = host.split_once(':').unwrap_or((host, "443"));
    address.len() <= 200
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        && port.parse::<u16>().is_ok_and(|p| p != 0)
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/'))
}

/// Why another Eva gave no usable answer. The words shown to a person are always these, never
/// text from the other computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    NoSsh,
    NotReachable,
    HostKey,
    NotSignedIn,
    NoEva,
    /// Its `eva` does not have this command.
    TooOld,
    /// Its `eva` has the command, and the Eva that runs there is an older one.
    NotRestarted,
    TooNew,
    NotRunning,
    Refused,
    Unreadable,
}

impl Problem {
    pub fn text(self, name: &str) -> String {
        match self {
            Self::NoSsh => crate::NO_SSH.to_string(),
            Self::NotReachable => format!("{name} did not answer. Check that it is on and connected, then try again."),
            Self::HostKey => format!("The key of {name} is new or has changed. Choose Sign in again under Computers in Eva, or run eva machines pair {name}."),
            Self::NotSignedIn => format!("{name} refused the sign-in. Choose Sign in again under Computers in Eva, or run eva machines pair {name}."),
            Self::NoEva => format!("SSH works, but there is no eva command on {name}. Install Eva there. If it runs only in a container, use its own web address."),
            Self::TooOld => format!("The Eva on {name} cannot do this yet. Update it there, then try again."),
            Self::NotRestarted => format!("Eva on {name} was updated, but the old one is still running. Run eva service restart there, then try again."),
            Self::TooNew => format!("The Eva on {name} is newer than this one. Update Eva on this computer, then try again."),
            Self::NotRunning => format!("Eva is installed on {name} but is not running. Start it there with eva service start."),
            Self::Refused => format!("The Eva on {name} did not allow this over SSH. Use its own web address."),
            Self::Unreadable => format!("{name} sent an answer that this Eva does not understand. Nothing was used. The two Evas may have different versions. Then it helps to update both."),
        }
    }

    /// The problems that the Eva on the other side may name itself.
    fn named(code: &str) -> Self {
        match code {
            "not_running" => Self::NotRunning,
            "unanswered" => Self::NotReachable,
            "too_old" => Self::NotRestarted,
            "refused" | "started_by_an_agent" => Self::Refused,
            _ => Self::Unreadable,
        }
    }
}

/// The few things of an [`Overview`] that stay saved with the computer, also over a restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Told {
    pub can: Vec<String>,
    pub free_work: bool,
    pub tools: Vec<String>,
}

impl From<&Overview> for Told {
    fn from(seen: &Overview) -> Self {
        Self { can: seen.can.clone(), free_work: seen.free_work, tools: seen.tools.clone() }
    }
}

/// What every Eva can say about itself, also one without `eva overview`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Basics {
    pub version: String,
    /// Whether it runs there. `None` when it did not say.
    pub running: Option<bool>,
}

impl Basics {
    /// `eva version --json`, after anything the shell printed first.
    fn read(answer: &str) -> Option<Self> {
        let start = answer.match_indices('{').find(|(i, _)| *i == 0 || answer[..*i].ends_with('\n'))?.0;
        let told: Value = serde_json::Deserializer::from_str(&answer[start..]).into_iter().next()?.ok()?;
        Some(Self {
            version: version_ok(told["version"].as_str()?)?,
            running: told["daemon_running"].as_bool(),
        })
    }
}

/// `0.24.1`: numbers and dots, so it can be shown and compared.
fn version_ok(text: &str) -> Option<String> {
    let fine = (1..=20).contains(&text.len())
        && text.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    fine.then(|| text.to_owned())
}

/// Eva's installer for Windows does not add its folder to PATH.
fn windows_install(args: &str) -> String {
    format!("cmd /c \"set PATH=%PATH%;%LOCALAPPDATA%\\Programs\\Eva&& (where /q eva || exit 127) && eva {args}\"")
}

fn eva_command(windows: bool, args: &str) -> String {
    if windows {
        format!("eva {args}")
    } else {
        format!("sh -c '{FIND_EVA} {args}'")
    }
}

/// OpenSSH's own words for a connection that was never made.
fn connection_problem(stderr: &str) -> Problem {
    match cause(stderr) {
        Cause::NewKey | Cause::ChangedKey => Problem::HostKey,
        Cause::SignIn => Problem::NotSignedIn,
        Cause::NoSsh => Problem::NoSsh,
        _ => Problem::NotReachable,
    }
}

/// Why `eva` said nothing that can be read.
fn no_answer(code: i32, stderr: &str) -> Problem {
    match code {
        255 => connection_problem(stderr),
        127 => Problem::NoEva,
        _ if stderr.contains("is not recognized") => Problem::NoEva,
        // An `eva` without this command refuses it as a usage error.
        2 => Problem::TooOld,
        _ => Problem::Unreadable,
    }
}

impl<H: MachineHost> Machines<H> {
    /// Ask the Eva on `host` what it has: `eva overview --json`.
    pub fn eva_overview(&self, host: &str, timeout: Duration) -> Result<Overview, Problem> {
        self.ask_eva(host, "overview --json", None, timeout, MAX_OVERVIEW)
            .and_then(Overview::read)
    }

    /// Hand one JSON request to the Eva on `host`: `eva other-eva`, with the request on standard
    /// input. The answer is unchecked JSON; read it with a strict type.
    pub fn eva_request(&self, host: &str, request: &Value, timeout: Duration) -> Result<Value, Problem> {
        let body = request.to_string();
        self.ask_eva(host, "other-eva", Some(body.as_bytes()), timeout, MAX_ANSWER)
    }

    /// Tell the Eva on `host` that the owner took their yes to free work back here, so that the
    /// sessions she runs for other Evas ask again. `false` when she did not hear it.
    pub fn eva_asks_again(&self, host: &str, timeout: Duration) -> bool {
        self.eva_request(host, &serde_json::json!({"do": ASK_AGAIN}), timeout).is_ok_and(|answer| answer["ok"] == true)
    }

    /// Version and state of the Eva on `host`: `eva version --json`, else `eva --version`.
    pub fn eva_basics(&self, host: &str, timeout: Duration) -> Result<Basics, Problem> {
        let (code, out, err) = self.run_eva(host, "version --json", None, timeout, 16 * 1024)?;
        if let Some(told) = Basics::read(&out) {
            return Ok(told);
        }
        if code == 255 {
            return Err(connection_problem(&err));
        }
        let (code, out, err) = self.run_eva(host, "--version", None, timeout, 16 * 1024)?;
        let version = out.lines().rev().find_map(|l| version_ok(l.trim().strip_prefix("eva ")?.trim()));
        version.map(|version| Basics { version, running: None }).ok_or_else(|| no_answer(code, &err))
    }

    pub(crate) fn ask_eva(
        &self,
        host: &str,
        args: &str,
        body: Option<&[u8]>,
        timeout: Duration,
        most: usize,
    ) -> Result<Value, Problem> {
        let (code, out, err) = self.run_eva(host, args, body, timeout, most)?;
        // Shell startup files may print something first. The answer is the last line.
        let answer = out
            .lines()
            .rfind(|line| !line.trim().is_empty())
            .and_then(|line| serde_json::from_str::<Value>(line).ok())
            .filter(Value::is_object);
        match answer {
            Some(answer) => match answer.get("problem").and_then(Value::as_str) {
                Some(code) => Err(Problem::named(code)),
                None => Ok(answer),
            },
            None => Err(no_answer(code, &err)),
        }
    }

    /// Run `eva` there. Gives its exit code and what it said.
    pub(crate) fn run_eva(
        &self,
        host: &str,
        args: &str,
        body: Option<&[u8]>,
        timeout: Duration,
        most: usize,
    ) -> Result<(i32, String, String), Problem> {
        let known = self.system(host).and_then(|r| r.os);
        let mut windows = known == Some(RemoteOs::Windows);
        let run = |command: String| {
            let argv = self.eva_argv(host, command)?;
            let out = self.host.run_capped(&argv, body, timeout, most).map_err(|e| match e {
                CommandError::NotFound => Problem::NoSsh,
                CommandError::Timeout | CommandError::Io(_) => Problem::NotReachable,
            })?;
            if out.stdout.len() > most {
                return Err(Problem::Unreadable);
            }
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            Ok((out.exit_code, text(&out.stdout), text(&out.stderr)))
        };
        let mut first = run(eva_command(windows, args))?;
        if first.0 == 255 && never_there(&first.2) {
            match if self.may_look(host) { self.look_for(host) } else { Err(None) } {
                Ok(()) => first = run(eva_command(windows, args))?,
                Err(own) => {
                    let (why, said) = own.unwrap_or_else(|| (cause(&first.2), first.2.clone()));
                    self.note_missed(host, &gone(host, why, &said));
                }
            }
        }
        // Nobody has looked yet what runs there, and it does not understand the first words.
        if known.is_none() && first.1.trim().is_empty() && !matches!(first.0, 0 | 2 | 255)
            && self.detect(host) == Ok(RemoteOs::Windows)
        {
            windows = true;
            first = run(eva_command(true, args))?;
        }
        // A missing command is said in the language of that Windows.
        if windows && first.1.trim().is_empty() && !matches!(first.0, 0 | 2 | 255) {
            return run(windows_install(args));
        }
        Ok(first)
    }

    fn eva_argv(&self, host: &str, command: String) -> Result<Vec<String>, Problem> {
        let mut argv = self.batch_ssh_argv(host).map_err(|_| Problem::NotReachable)?;
        argv.extend(["-T", "-a", "-x", "-o", "ClearAllForwardings=yes", "--", host].map(String::from));
        argv.push(command);
        Ok(argv)
    }

    /// When the Eva on `host` last answered, in seconds since 1970. `None` until one has.
    pub fn eva_seen(&self, host: &str) -> Option<u64> {
        self.system(host).and_then(|r| r.eva_seen)
    }

    /// Remember that `host` has an Eva that answered now, or forget it.
    pub fn set_eva_seen(&self, host: &str, seen: bool) -> Result<(), MachineError> {
        let now = seen.then(|| self.host.now_unix_secs());
        self.mutate_system(target(host)?, false, |rec| {
            rec.eva_seen = now;
            rec.eva_told = rec.eva_told.take().filter(|_| seen);
        })
    }

    /// The owner took this computer out of the list of the side bar, or wants it there again.
    pub fn set_left_out(&self, host: &str, out: bool) -> Result<(), MachineError> {
        if self.system(host).is_some_and(|r| r.left_out) == out {
            return Ok(());
        }
        self.mutate_system(target(host)?, false, |rec| rec.left_out = out)
    }

    /// What the Eva on `host` said about itself when it last answered. Asks nobody.
    pub fn eva_told(&self, host: &str) -> Option<Told> {
        self.system(host).and_then(|r| r.eva_told)
    }

    /// Keep that for the times when nobody asks it.
    pub fn set_eva_told(&self, host: &str, told: Told) -> Result<(), MachineError> {
        if self.eva_told(host).as_ref() == Some(&told) {
            return Ok(());
        }
        self.mutate_system(target(host)?, false, |rec| rec.eva_told = Some(told))
    }

    /// What else the owner calls this computer, instead of the nicknames it had. A name belongs to
    /// one computer.
    pub fn set_nicknames(&self, host: &str, names: Vec<String>) -> Result<(), MachineError> {
        let no = |text: String| Err(MachineError::Message(text));
        let (host, rows) = (target(host)?, self.systems());
        let own = self.list().into_iter().find(|m| m.target == host).map(|m| m.label.to_lowercase());
        let mut kept: Vec<String> = Vec::new();
        for name in names.iter().map(|name| name.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|name| !name.is_empty()) {
            let plain = name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'));
            if !plain || !(2..=NICKNAME).contains(&name.chars().count()) {
                return no(format!("A nickname has 2 to {NICKNAME} letters or digits, and may have spaces and hyphens."));
            }
            let same = |other: &String| other.to_lowercase() == name.to_lowercase();
            if same(&"here".into()) || same(&"this computer".into()) {
                return no(format!("\"{name}\" is the computer you are at. Choose another nickname."));
            }
            let others = self.list().into_iter().filter(|m| m.target != host);
            let owner = others.into_iter().find(|m| same(&m.label) || rows.get(&m.target).is_some_and(|r| r.nicknames.iter().any(same)));
            if let Some(m) = owner {
                return no(format!("{} is called \"{name}\" already.", m.label));
            }
            // Its own name is no nickname.
            if !kept.iter().any(same) && own.as_ref() != Some(&name.to_lowercase()) {
                kept.push(name);
            }
        }
        if kept.len() > NICKNAMES {
            return no(format!("A computer has at most {NICKNAMES} nicknames."));
        }
        self.mutate_system(host, false, |rec| rec.nicknames = kept)
    }

    /// From now on this name means the computer wherever it stands, although it is a plain word.
    pub fn name_is_sure(&self, host: &str, name: &str) -> Result<(), MachineError> {
        let host = target(host)?;
        let same = |other: &String| other.to_lowercase() == name.to_lowercase();
        let own = self.list().into_iter().any(|m| m.target == host && same(&m.label)) || self.system(host).is_some_and(|r| r.nicknames.iter().any(same));
        if !own {
            return Err(MachineError::Message("The computer has no such name.".into()));
        }
        self.mutate_system(host, false, |rec| {
            if !rec.sure_names.iter().any(same) {
                rec.sure_names.push(name.into());
            }
        })
    }

    /// Keep the version of the Eva on `host` for its card, or that there is none.
    pub fn set_eva_version(&self, host: &str, version: Option<&str>) -> Result<(), MachineError> {
        if self.system(host).and_then(|r| r.eva_version).as_deref() == version {
            return Ok(());
        }
        self.mutate_system(target(host)?, false, |rec| rec.eva_version = version.map(str::to_owned))
    }

    /// The command that opens a chat with the Eva on `host` in a terminal.
    pub fn eva_chat_command(&self, host: &str) -> Result<String, MachineError> {
        let mut argv = self.ssh_args_inner(target(host)?, true, false)?;
        argv.extend(["-t", "--", host].map(String::from));
        argv.push(eva_command(self.windows(host), "chat"));
        Ok(argv.iter().map(|a| shlex_quote(a)).collect::<Vec<_>>().join(" "))
    }
}

#[cfg(test)]
mod tests;
