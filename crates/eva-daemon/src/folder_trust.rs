//! A folder can bring hooks, MCP servers and other programs that a vendor's tool starts by itself.
//! Before an agent starts there, Eva asks the person once whether they may run. Until somebody says
//! yes, and wherever nobody is there to ask, Eva starts the tool without them.
use crate::{approvals_exec, config::EvaConfig, db::EvaDb, router::Progress};
use eva_acp::Program;
use eva_approvals::{visible, visible_name};
use eva_trust::{Found, Question, Tool};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::HashSet,
    path::Path,
    sync::{atomic::AtomicBool, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// The name of the question where a card names its tool.
pub(crate) const TOOL: &str = "trust_folder";
/// How often a waiting card looks whether somebody answered for the folder elsewhere.
pub(crate) const LOOK: Duration = Duration::from_millis(500);

/// The tool as [`eva_trust`] knows it. `None` for one that starts nothing of a folder.
fn known(tool: &str) -> Option<Tool> {
    match tool {
        "claude" => Some(Tool::Claude),
        "codex" => Some(Tool::Codex),
        "omp" => Some(Tool::Omp),
        "eva" => Some(Tool::Eva),
        other => Program::parse(other).map(|_| Tool::Agent),
    }
}

/// Add the switches that this tool needs in this folder. Returns what is left out.
pub(crate) fn leave_out(data: &Path, tool: &str, folder: &Path, args: &mut Vec<String>) -> Result<Option<Found>, String> {
    known(tool).map_or(Ok(None), |tool| eva_trust::leave_out(data, tool, folder, args))
}

/// The name of a tool that cannot leave out what this folder brings, so that only a yes starts it.
pub(crate) fn needs_a_yes(tool: &str, folder: &Path) -> Option<&'static str> {
    match tool {
        "omp" => eva_trust::omp_refuses(folder).then_some("OMP"),
        other => Program::parse(other).filter(|program| program.without_folder().is_empty()).map(Program::label),
    }
}

/// What the person has to be asked before this tool starts in this folder.
pub(crate) fn question(data: &Path, tool: &str, folder: &Path) -> Option<Question> {
    eva_trust::question(data, folder, known(tool)?)
}

/// The question as a page shows it, with every sign written out that a page would hide.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Card {
    pub folder: String,
    /// What the folder brings, or what changed there.
    pub brings: String,
    /// Every single thing, with its file.
    pub rows: Vec<String>,
    pub yes: String,
    pub yes_means: String,
    pub no: String,
    pub no_means: String,
    /// The words of the button that leaves without an answer, and what that means.
    pub later: String,
    pub later_means: String,
    #[serde(skip)]
    pub checksum: String,
}

impl Card {
    pub(crate) fn of(ask: &Question, folder: &Path, wait: Duration) -> Self {
        let time = in_words(wait);
        Self {
            folder: visible_name(&folder.to_string_lossy()),
            brings: visible(&ask.brings()),
            rows: ask.rows().iter().map(|row| visible_name(row)).collect(),
            yes: eva_trust::YES.into(),
            yes_means: ask.yes_means(),
            no: eva_trust::NO.into(),
            no_means: ask.no_means(),
            later: eva_trust::LATER.into(),
            later_means: format!("{} It also works without them when nobody answers within {time}. A message that you already wrote goes on in each case.", ask.later_means()),
            checksum: ask.found.checksum.clone(),
        }
    }

    /// The words for a folder whose settings this tool cannot leave out. Only a yes starts it there.
    pub(crate) fn needs_a_yes(&mut self, name: &str, wait: Duration) {
        self.no_means = format!("{name} cannot leave out some settings of this folder, so it does not start here, also next time, until one of them changes.");
        self.later_means = format!(
            "{name} does not start here without a yes, and Eva asks again next time. The same holds when nobody answers within {}. A message that you already wrote goes on only after a yes.",
            in_words(wait)
        );
    }

    /// The whole question as text, for whoever has no page for it.
    pub(crate) fn text(&self) -> String {
        let rows: String = self.rows.iter().map(|row| format!("\n- {row}")).collect();
        format!(
            "Folder: {}\n{}{rows}\n\n{}: {}\n{}: {}\n{}: {}",
            self.folder, self.brings, self.yes, self.yes_means, self.no, self.no_means, self.later, self.later_means
        )
    }
}

fn in_words(wait: Duration) -> String {
    match wait.as_secs().div_ceil(60) {
        0 | 1 => "a minute".into(),
        minutes => format!("{minutes} minutes"),
    }
}

/// A turn of a chat whose person is there.
pub(crate) struct Turn<'a> {
    pub cfg: &'a EvaConfig,
    pub db: &'a EvaDb,
    pub dot: &'a str,
    pub thread: &'a str,
    pub turn: &'a str,
    pub actor: &'a str,
    pub cancel: &'a AtomicBool,
    pub progress: Progress<'a>,
}

impl Turn<'_> {
    /// Nobody is there to answer. Eva starts nothing of the folder herself, but its Git settings
    /// can, so one line says that a Git command waits for a question.
    pub(crate) fn nobody(&self, folder: &Path) {
        if let Some(ask) = question(&self.db.data_dir(), "eva", folder) {
            (self.progress)("context", &format!("{} {}", visible(&ask.brings()), ask.without_a_yes()), None);
        }
    }

    /// Ask before `tool` starts in the folder of the chat's project, and keep the answer. Without an
    /// answer nothing is kept, and this chat asks again only when the programs change.
    pub(crate) fn ask(&self, tool: &str, folder: &Path) {
        // More than once only when the folder changes while the question stands.
        for _ in 0..3 {
            let Some(ask) = question(&self.db.data_dir(), tool, folder) else { return };
            if !first_time(&format!("{}\0{}\0{}\0{}", self.db.data_dir().display(), self.dot, self.thread, ask.found.checksum)) {
                return;
            }
            match self.answer(tool, &ask, folder) {
                Some(trusted) => match eva_trust::remember(&self.db.data_dir(), folder, &ask.found.checksum, trusted) {
                    Ok(()) => {
                        let said = if trusted { "trusted" } else { "without" };
                        self.db.append_audit(self.actor, "folder_trust", &format!("folder={} answer={said}", folder.display()));
                        return;
                    }
                    // The next round asks about what is there now, or finds that nothing changed.
                    Err(why) => (self.progress)("context", &why, None),
                },
                None => return,
            }
        }
    }

    fn answer(&self, tool: &str, ask: &Question, folder: &Path) -> Option<bool> {
        let wait = Duration::from_secs(self.cfg.chat.approval_wait_secs.max(1));
        let mut card = Card::of(ask, folder, wait);
        if let Some(name) = needs_a_yes(tool, folder) {
            card.needs_a_yes(name, wait);
        }
        let until = chrono::Duration::from_std(wait).ok().and_then(|wait| chrono::Utc::now().checked_add_signed(wait));
        let text = card.text();
        // No `step`, no mode and nothing that a yes could cover later: only a person answers this.
        let payload = json!({
            "tool": TOOL,
            "summary": card.brings,
            "detail": text,
            "yes": card.yes,
            "no": card.no,
            "trust": card,
            "workspace": folder.to_string_lossy(),
            "dot_id": self.dot,
            "thread_id": self.thread,
            "turn_id": self.turn,
            "expires_at": until.map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        });
        let asked = approvals_exec::ask_and_wait(self.db, (self.dot, eva_trust::QUESTION, &text, &payload.to_string()), self.turn, &card.checksum);
        let (id, waiter) = asked.ok()?;
        (self.progress)("approval", "Waiting for your approval", Some(&id));
        if let Ok(Some(card)) = self.db.get_approval(&id) {
            crate::telegram::spawn_approval_notification(self.cfg.clone(), card, self.actor.to_string(), None, None);
        }
        let looked = Mutex::new(Instant::now());
        // An answer for the same folder can come from another chat, from Work or from the terminal.
        let open = || {
            let mut looked = looked.lock().unwrap_or_else(|p| p.into_inner());
            if looked.elapsed() < LOOK {
                return true;
            }
            *looked = Instant::now();
            eva_trust::answered(&self.db.data_dir(), folder, &card.checksum).is_none()
                && !matches!(self.db.get_approval(&id), Ok(Some(card)) if card.status == "expired")
        };
        let close = || self.db.expire_pending_approval(&id, Some("Nobody answered, so nothing was kept.")) != Ok(false);
        let outcome = approvals_exec::wait_while_it_applies(waiter, &id, self.turn, &card.checksum, wait, self.cancel, &open, &close);
        use approvals_exec::HarnessWaitOutcome as Got;
        let answer = match outcome {
            Got::Approved | Got::ApprovedWith(_) => Some(true),
            Got::Denied(_) => Some(false),
            Got::TimedOut | Got::Cancelled | Got::Withdrawn => {
                let _ = self.db.expire_pending_approval(&id, Some("Answered elsewhere, or left open."));
                None
            }
        };
        let trusted = answer.or_else(|| eva_trust::answered(&self.db.data_dir(), folder, &card.checksum)) == Some(true);
        (self.progress)("context", if trusted { "You trust this folder" } else { "Going on without the programs of this folder" }, None);
        answer
    }
}

/// Whether this chat was not asked about exactly this yet, since Eva started.
fn first_time(what: &str) -> bool {
    static ASKED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    ASKED.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner()).insert(what.to_string())
}

/// Leave the card of a folder open: nothing is kept and the turn goes on without the programs. False
/// when this is not such a card, or it no longer waits.
pub(crate) fn leave_open(db: &EvaDb, card: &str) -> bool {
    let ours = db.get_approval(card).ok().flatten().is_some_and(|card| {
        serde_json::from_str::<serde_json::Value>(&card.action_payload_json).is_ok_and(|payload| payload["tool"] == TOOL)
    });
    ours && db.expire_pending_approval(card, Some("Left without an answer, so nothing was kept.")) == Ok(true)
}

#[cfg(all(test, unix))]
mod tests;
