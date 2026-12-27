//! `eva work rename`, `archive`, `delete` and `waiting`.

use super::{
    emit_error, encode_segment, extract_session_obj, io, json, map_work_error, out_line, print_json,
    str_of, truncate_single_line, ExitCode, Value, WorkApi,
};

fn change(api: &dyn WorkApi, id: &str, what: &str, body: &Value, json: bool, done: &str) -> io::Result<ExitCode> {
    let path = format!("/api/local/work-sessions/{}/{what}", encode_segment(id));
    match api.post_json(&path, body) {
        Ok(res) if json => print_json(&res),
        Ok(_) => {
            out_line(done)?;
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => emit_error(&map_work_error(err), json, 1),
    }
}

pub(super) fn rename(api: &dyn WorkApi, id: &str, title: &str, json: bool) -> io::Result<ExitCode> {
    change(api, id, "rename", &json!({ "title": title }), json, &format!("Renamed work session {id}."))
}

pub(super) fn archive(api: &dyn WorkApi, id: &str, archived: bool, json: bool) -> io::Result<ExitCode> {
    let done = if archived {
        format!("Archived work session {id}. See archived sessions with: eva work ls --archived")
    } else {
        format!("Work session {id} is back in the list.")
    };
    change(api, id, "archive", &json!({ "archived": archived }), json, &done)
}

pub(super) fn delete(api: &dyn WorkApi, id: &str, yes: bool, json: bool) -> io::Result<ExitCode> {
    if !yes {
        return emit_error(
            &format!(
                "This deletes the conversation and history Eva saved for {id}. It cannot be undone. \
                 The project folder and the agent's own history stay. Run it again with --yes to delete."
            ),
            json,
            2,
        );
    }
    change(api, id, "delete", &json!({}), json, &format!("Deleted work session {id}."))
}

/// Messages that wait, for example after a Stop. `send` and `remove` are numbers from the list.
pub(super) fn waiting(
    api: &dyn WorkApi,
    id: &str,
    send: Option<usize>,
    remove: Option<usize>,
    json: bool,
) -> io::Result<ExitCode> {
    let path = format!("/api/local/work-sessions/{}", encode_segment(id));
    let body = match api.get_json(&path) {
        Ok(body) => body,
        Err(err) => return emit_error(&map_work_error(err), json, 1),
    };
    let queue = body["queue"].as_array().cloned().unwrap_or_default();
    if let Some(number) = send.or(remove) {
        let Some(item) = number.checked_sub(1).and_then(|i| queue.get(i)) else {
            return emit_error(&format!("There is no waiting message {number}."), json, 1);
        };
        let what = if send.is_some() { "send" } else { "remove" };
        let done = if send.is_some() { "Sent the message." } else { "Removed the message." };
        let path = format!("queue/{}/{what}", encode_segment(str_of(item, &["id"])));
        return change(api, id, &path, &json!({}), json, done);
    }
    if json {
        return print_json(&json!({ "queue": queue }));
    }
    if queue.is_empty() {
        out_line("No messages are waiting.")?;
        return Ok(ExitCode::SUCCESS);
    }
    for (i, item) in queue.iter().enumerate() {
        let state = if item["held"] == true { "held" } else { "next" };
        out_line(&format!("  {}. [{state}] {}", i + 1, truncate_single_line(str_of(item, &["message"]), 80)))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// What to say after a Stop about the messages it holds back.
pub(super) fn held_after_stop(res: &Value, id: &str) -> Option<String> {
    let waiting = extract_session_obj(res)["queue_len"].as_u64().filter(|n| *n > 0)?;
    let count = if waiting == 1 { "1 message is".to_string() } else { format!("{waiting} messages are") };
    Some(format!(
        "{count} waiting. See them with: eva work waiting {id}. They go first when you send another message."
    ))
}
