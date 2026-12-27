//! What a conversation needs whose answers this program works out itself: the files of a message,
//! and the questions that Eva has while she works.

use super::turn::{Approval, Decision, Questions, TurnEvent};
use super::working::Steering;
use crate::asking_off::LocalAsking;
use crate::harness_cmd::{AllowArg, AskPerson, Wanted, ALLOW_ONCE};
use eva_harness::{HarnessError, Message as Said, QuestionBatch, QuestionFuture, QuestionGate, Session};
use eva_turns::{message_with_files, sent_files};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

mod events;

pub(crate) use events::translate;
pub(crate) use events::trouble;

/// One person-to-model handoff, shared by the terminal and this turn alone.
#[derive(Default)]
pub(crate) struct InTurn(Mutex<Option<eva_tui::Message>>);

impl Steering for InTurn {
    fn ready(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).is_none()
    }

    fn offer(&self, message: &eva_tui::Message) -> bool {
        let mut pending = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if pending.is_some() {
            return false;
        }
        *pending = Some(message.clone());
        true
    }

    fn unsent(&self) -> Option<eva_tui::Message> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

impl InTurn {
    /// Only remove the message after a successful save. If it is too large,
    /// the ordinary turn path will return it to the editor with an explanation.
    pub(crate) fn deliver(
        &self,
        session: &mut Session,
        cancel: &eva_harness::Cancel,
        window: usize,
    ) -> Result<Option<eva_tui::Message>, HarnessError> {
        let mut pending = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(message) = pending.as_ref() else { return Ok(None) };
        let said = Said::user(message.text.trim_start());
        let room = session.effective_window().unwrap_or(window);
        if !said.begins_job() || session.estimator().estimate_message(&said) >= room || cancel.is_stopped() {
            return Ok(None);
        }
        session.append_message(said)?;
        Ok(pending.take())
    }
}

/// Files and commands that `--allow` lets run without a question.
pub(crate) fn allowed_from_start(allow: Option<AllowArg>) -> (bool, bool) {
    (allow.is_some(), matches!(allow, Some(AllowArg::All)))
}

/// A message to a model that this command talks to by itself.
pub(crate) fn with_files(session: &Session, text: &str, files: &[eva_tui::Attached]) -> Result<Said, String> {
    let named: Vec<(&std::path::Path, String)> = files.iter().map(|file| (file.path.as_path(), super::helper::sent_name(file))).collect();
    let named: Vec<(&std::path::Path, &str)> = named.iter().map(|(path, name)| (*path, name.as_str())).collect();
    let message = message_with_files(session, text, &named, &eva_video::ThisComputer { limit: std::time::Duration::from_secs(60) })?;
    // The message says where a command finds a file, also one of an earlier message.
    eva_approvals::sent_in_chat(&session.sent_folder());
    Ok(message)
}

/// A chat before a message, so that a message which no model takes can be taken back.
pub(crate) struct Before {
    end: u64,
    count: usize,
    files: Vec<PathBuf>,
}

impl Before {
    pub(crate) fn of(session: &Session) -> Result<Self, String> {
        let end = session.end().map_err(|e| e.to_string())?;
        Ok(Self { end, count: session.messages().len(), files: sent_files(session).into_values().collect() })
    }

    pub(crate) fn count(&self) -> usize {
        self.count
    }

    pub(crate) fn end(&self) -> u64 {
        self.end
    }

    /// Remove files copied into `session` since this snapshot was taken.
    pub(crate) fn clean_files(&self, session: &Session) {
        for folder in sent_files(session).into_values().filter(|file| !self.files.contains(file)).filter_map(|file| file.parent().map(PathBuf::from)) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }

    /// Take the message back when nobody answered it: the model was out of reach, it refused the
    /// files, or the message did not fit the context window. It would fail again with every later
    /// message.
    pub(crate) fn go_back_after(self, error: &HarnessError, session: &mut Session) -> bool {
        let answered = session.messages().get(self.count..).is_none_or(|new| new.iter().any(|message| matches!(message, Said::Assistant { .. })));
        let nobody = matches!(error, HarnessError::ModelTransient { .. } | HarnessError::ModelAccount(_))
            || eva_turns::refusal(error).is_some()
            || eva_harness::is_context_too_long(error);
        if answered || !nobody || session.back_to(self.end).is_err() {
            return false;
        }
        self.clean_files(session);
        true
    }
}

/// Puts approvals in front of the person while the harness waits in its own thread. With `asking`,
/// everything can be allowed at once.
pub(crate) fn ask_in_chat(send: &Sender<TurnEvent>, asking: Option<&Arc<LocalAsking>>) -> AskPerson {
    let (send, asking) = (send.clone(), asking.cloned());
    Box::new(move |Wanted { title, detail, change, why, always, tool, covered, step }| {
        let (reply, answer) = channel();
        let all = reply.clone();
        let approval = Approval {
            title,
            detail,
            change,
            cut: false,
            why,
            yes: ALLOW_ONCE.into(),
            no: None,
            always,
            tool,
            everything: asking.as_ref().filter(|_| covered).and_then(|asking| asking.offer(move || {
                let _ = all.send(Decision::Once);
            })),
            until: None,
            reply: Box::new(move |decision| reply.send(decision).map_err(|e| e.to_string())),
            local: asking.as_ref().cloned().zip(step),
            gone: Box::new(|| None),
        };
        if send.send(TurnEvent::Approval(approval)).is_err() {
            return Decision::No;
        }
        answer.recv().unwrap_or(Decision::No)
    })
}

pub(crate) struct AskQuestions(pub(crate) Mutex<Sender<TurnEvent>>);

impl QuestionGate for AskQuestions {
    fn ask(&self, batch: QuestionBatch) -> QuestionFuture<'_> {
        let (reply, answer) = channel();
        let questions = Questions {
            batch,
            reply: Box::new(move |response| reply.send(response).map_err(|e| e.to_string())),
        };
        let sent = self.0.lock().unwrap_or_else(|e| e.into_inner()).send(TurnEvent::Questions(questions));
        let result = match sent {
            Ok(()) => answer.recv().map_err(|_| "Nobody answered.".to_string()),
            Err(_) => Err("Nobody is there to answer.".to_string()),
        };
        Box::pin(async move { result })
    }
}
