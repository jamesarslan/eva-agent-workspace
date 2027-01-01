//! What this Eva does for another Eva of the same owner, and for an agent here that says `here`:
//! sessions, and single commands. They follow the rules of this computer.
mod chats;
pub(crate) mod news;
mod options;
mod run;
mod sessions;
mod tickets;
#[cfg(test)]
mod tests;

use crate::other_evas::here::Here;
use crate::work_sessions::WorkSessionError;
use eva_machines::other_eva::work::{self, Done, No, Work};
pub(in crate::other_evas) use chats::Mine;
pub(in crate::other_evas) use run::Runs;
pub(in crate::other_evas) use tickets::{init_schema, Turns};

/// What of [`Work`] this Eva does. Sessions and commands need the socket of this computer, which
/// Windows does not have.
pub(in crate::other_evas) const CAN: &[&str] = if cfg!(unix) {
    &[work::CAN, work::CAN_RUN, work::CAN_WHOLE, work::CAN_CHAT, work::CAN_CHAT_PLACE, work::CAN_MODELS, work::CAN_CHAT_ATTACH]
} else {
    &[work::CAN_CHAT, work::CAN_CHAT_PLACE, work::CAN_MODELS, work::CAN_CHAT_ATTACH]
};

/// `actor` is [`ACTOR`](super::ACTOR) for another Eva. Only then does it count what the owner allowed
/// their other Evas here. For an agent on this computer it is the person of its chat.
pub(in crate::other_evas) async fn answer(here: &Here, actor: &str, ask: Work) -> Result<Done, No> {
    match ask {
        Work::WorkOptions { below } => options::answer(here, below).await.map(Done::Options),
        Work::SessionStart { ticket, harness, preset, project, folder, prompt, model } => {
            let new = sessions::New { harness, preset, project, folder, prompt, model };
            sessions::start(here, actor, &ticket, new).await.map(Done::Started)
        }
        Work::SessionContinue { ticket, id, prompt } => {
            sessions::go_on(here, actor, &ticket, &id, &prompt).await.map(Done::Started)
        }
        Work::SessionSay { ticket, id, text } => sessions::say(here, actor, &ticket, &id, &text).await.map(Done::Said),
        Work::SessionRead { id, after, wait } => news::answer(here, &id, after, wait).await.map(Done::News),
        Work::SessionAnswer { id, request, answer } => {
            sessions::reply(here, actor, &id, &request, &answer).await.map(|()| Done::Ok(work::Empty {}))
        }
        Work::SessionInterrupt { id } => {
            here.sessions.interrupt(actor, &id).await.map(|_| Done::Ok(work::Empty {})).map_err(no)
        }
        // Their state is large, and every other request would carry it on the stack.
        ask if ask.is_chat() => Box::pin(chats::answer(here, actor, ask)).await,
        Work::RunAsk { command, project } => run::ask(here, actor, &run::Command { text: command, project }).map(Done::Ran),
        Work::Run { ticket, command, project, seconds, stamp, yes } => {
            let command = run::Command { text: command, project };
            run::answer(here, actor, &ticket, command, seconds, stamp.filter(|_| yes)).await.map(Done::Ran)
        }
        _ => Err(No::Failed),
    }
}

/// Another Eva started this session here. An agent in it gets no other computers, also after the
/// owner went on with it, so that two Evas cannot send each other around.
pub(in crate::other_evas) fn from_another_eva(db: &crate::db::EvaDb, session: &str) -> bool {
    tickets::started_by(db, session).is_none_or(|actor| actor.as_deref() == Some(super::ACTOR))
}

/// The code for the other side. Its words are written there.
fn no(error: WorkSessionError) -> No {
    match error {
        WorkSessionError::NotFound { .. } => No::Gone,
        WorkSessionError::BadRequest { code: "folder_missing" | "folder_changed", .. } => No::NoFolder,
        WorkSessionError::Conflict { code: "session_busy", .. } => No::Busy,
        WorkSessionError::Conflict { code: "session_ended" | "not_resumable", .. } => No::Gone,
        WorkSessionError::Conflict { code: "driver_start_failed", .. }
        | WorkSessionError::BadRequest { code: "native_tools_unavailable", .. } => No::NoProgram,
        WorkSessionError::BadRequest { code: "model_unavailable", .. }
        | WorkSessionError::Conflict { code: "model_unavailable" | "preset_unavailable", .. } => No::NoModel,
        WorkSessionError::Conflict { code: "sandbox_unavailable", .. } => No::NoSandbox,
        _ => No::Failed,
    }
}
