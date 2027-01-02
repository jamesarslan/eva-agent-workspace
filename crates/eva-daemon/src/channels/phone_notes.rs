//! Notes are explicit and belong to one linked phone, across /new.
//! Neither chat text from a model nor a photo caption reaches the commands.
use super::*;

pub(super) fn for_thread(db: &EvaDb, thread: &str, link: &str) -> Result<Vec<(i64, String)>> {
    let c = db.open_conn().map_err(|_| NO_STORAGE)?;
    let selected = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM messaging_chats
         WHERE thread=?1 AND link=?2 AND selected=1 AND project='')",
        params![thread, link],
        |r| r.get::<_, bool>(0),
    ).map_err(|_| NO_STORAGE)?;
    if !selected || !link.starts_with("linked-") {
        return Err("This personal chat changed. Use /new.");
    }
    let mut notes = list(&c, link)?;
    hide_secrets(db, &mut notes);
    Ok(notes)
}

// A saved preference may predate a credential being added on this computer.
// Leave its number visible so the person can still remove it.
fn hide_secrets(db: &EvaDb, notes: &mut [(i64, String)]) {
    if notes.is_empty() {
        return;
    }
    let kept = eva_agent::secrets::kept_values(&db.data_dir());
    for (_, text) in notes {
        if db.secrets_vault.unsafe_for_memory(text) || kept.iter().any(|key| text.contains(key.as_str())) {
            *text = "[Hidden for privacy]".into();
        }
    }
}

fn list(c: &Connection, id: &str) -> Result<Vec<(i64, String)>> {
    let mut statement = c
        .prepare("SELECT number,note FROM phone_notes WHERE link=?1 ORDER BY number")
        .map_err(|_| NO_STORAGE)?;
    let notes = statement
        .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|_| NO_STORAGE)?;
    notes
        .collect::<rusqlite::Result<_>>()
        .map_err(|_| NO_STORAGE)
}
pub(super) fn command(db: &EvaDb, link: &Link, text: &str) -> Option<Result<String>> {
    if !link.id.starts_with("linked-") {
        return None;
    }
    let (cmd, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let arg = arg.trim();
    let cmd = cmd.to_ascii_lowercase();
    let note = match cmd.as_str() {
        "/remember" => Some(arg),
        "remember" if arg.to_ascii_lowercase().starts_with("that ") => Some(arg[5..].trim()),
        "/memory" | "/forget" => None,
        _ => return None,
    };
    Some(update(db, &link.id, &cmd, arg, note))
}
fn update(db: &EvaDb, id: &str, cmd: &str, arg: &str, note: Option<&str>) -> Result<String> {
    let mut c = db.open_conn().map_err(|_| NO_STORAGE)?;
    let tx = c.transaction().map_err(|_| NO_STORAGE)?;
    if let Some(note) = note {
        let notes = list(&tx, id)?;
        if note.is_empty()
            || note.chars().count() > 360
            || note.chars().any(char::is_control)
            || !crate::evidence_gate::scan_deterministic_secrets(note).is_empty()
            || db.secrets_vault.unsafe_for_memory(note)
            || crate::secret_values::in_text(db, note)
        {
            return Err("Use /remember with one short note without secrets.");
        }
        if notes.iter().any(|(_, s)| s == note) {
            return Ok("That note is already saved.".into());
        }
        if notes.len() >= 24 {
            return Err("Your 24 notes are full. Use /memory then /forget with a note number.");
        }
        tx.execute(
            "INSERT INTO phone_notes(link,number,note) VALUES(?1,?2,?3)",
            params![id, notes.last().map_or(1, |n| n.0 + 1), note],
        )
        .map_err(|_| NO_STORAGE)?;
        tx.commit().map_err(|_| NO_STORAGE)?;
        return Ok("Saved for your WhatsApp chats. Use /memory to review your notes.".into());
    }
    if cmd == "/forget" {
        let changed = if arg == "all" {
            tx.execute("DELETE FROM phone_notes WHERE link=?1", [id])
        } else {
            let n = arg
                .parse::<i64>()
                .map_err(|_| "Use /forget with a note number or /forget all.")?;
            tx.execute(
                "DELETE FROM phone_notes WHERE link=?1 AND number=?2",
                params![id, n],
            )
        }
        .map_err(|_| NO_STORAGE)?;
        tx.commit().map_err(|_| NO_STORAGE)?;
        return Ok(format!(
            "Removed {changed} saved notes. Earlier messages are unchanged."
        ));
    }
    let mut notes = list(&tx, id)?;
    hide_secrets(db, &mut notes);
    let shown = notes
        .iter()
        .map(|(n, s)| format!("{n}. {s}"))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!("Your notes\n{shown}\n/remember followed by a short note saves it across chats. /forget 1 removes note 1. /forget all clears your notes. Notes go to the model. The dashboard owner can see chats."))
}
