//! The questions of another Eva about the sessions and terminals of this computer, and those of an
//! agent here that says `here`. Nothing in this file changes anything.
mod own;

use crate::config::EvaConfig;
use crate::db::EvaDb;
use crate::secrets::without_locks;
use eva_machines::other_eva::look::{Found, FoundSession, FoundTurn, History, Look, No, Screen, Sessions, Who};
use eva_sessions::{Env, Find, OsEnv, SessionError, TurnSpeaker};

/// What of [`Look`] this Eva answers.
pub(in crate::other_evas) const CAN: &[&str] = &[eva_machines::other_eva::look::CAN];

pub(in crate::other_evas) async fn answer(cfg: &EvaConfig, db: &EvaDb, ask: Look) -> Result<Found, No> {
    if let Look::ScreenText { id } = ask {
        if !cfg.terminal.enabled {
            return Err(No::TerminalOff);
        }
        let text = crate::watch::screen_of(&id).await.ok_or(No::Gone)?;
        return Ok(Found::Screen(Screen { text: hide(db, &text) }));
    }
    let db = db.clone();
    tokio::task::spawn_blocking(move || earlier(&db, &OsEnv, ask)).await.unwrap_or(Err(No::Failed))
}

/// A text of this computer without the passwords and keys that Eva knows or recognizes.
pub(in crate::other_evas) fn hide(db: &EvaDb, text: &str) -> String {
    without_locks(&db.secrets_vault.scrub_output(text))
}

fn earlier(db: &EvaDb, env: &dyn Env, ask: Look) -> Result<Found, No> {
    match ask {
        Look::SessionsFind { harness, words, project, before, limit } => {
            let find = Find { folder: None, project, words, harness, before, limit };
            let own = own::sessions(db, &find).map_err(|_| No::Failed)?;
            Ok(Found::Sessions(own::together(sessions(db, eva_sessions::list(env, &find)), own, limit)))
        }
        Look::SessionHistory { id, before, limit } => {
            let before = before.map(|n| usize::try_from(n).unwrap_or(usize::MAX));
            eva_sessions::read(env, &id, before, limit).map(|part| Found::History(history(db, part))).map_err(|e| no(&e))
        }
        Look::ScreenText { .. } => Err(No::Failed),
    }
}

fn no(error: &SessionError) -> No {
    match error {
        SessionError::Unavailable(_) => No::Gone,
        _ => No::Failed,
    }
}

fn sessions(db: &EvaDb, page: eva_sessions::Page) -> Sessions {
    let row = |found: eva_sessions::Found| {
        let (can_continue, project) = (found.can_continue(), hide(db, found.project()));
        let s = found.session;
        FoundSession {
            can_continue,
            running: found.running,
            title: hide(db, &s.title),
            project,
            updated: Some(s.updated),
            harness: s.harness,
            id: s.id,
        }
    };
    Sessions { sessions: page.sessions.into_iter().map(row).collect(), next: page.next }
}

fn history(db: &EvaDb, part: eva_sessions::Part) -> History {
    let turn = |(number, turn): (usize, eva_sessions::Turn)| FoundTurn {
        number: number as u64,
        who: match turn.speaker {
            TurnSpeaker::User => Who::User,
            TurnSpeaker::Assistant => Who::Assistant,
            TurnSpeaker::System => Who::System,
            TurnSpeaker::Tool => Who::Tool,
        },
        text: hide(db, &turn.text),
        at: Some(turn.timestamp),
    };
    History { more: part.first > 0, turns: (part.first..).zip(part.turns).map(turn).collect() }
}

#[cfg(test)]
mod tests;
