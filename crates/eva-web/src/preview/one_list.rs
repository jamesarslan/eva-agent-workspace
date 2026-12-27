//! The one list of the page and its search, made of the preview's own chats and Work.
use super::{other_evas, query_param, PreviewState, ServerContext};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

/// How long a page waits for news.
const WAIT: Duration = Duration::from_secs(25);

/// `GET /api/local/other-evas`: like Eva it answers when there is something new.
pub(super) fn answer(ctx: &ServerContext, query: &str) -> Value {
    let (seen, mark) = (query_param(query, "seen").unwrap_or_default(), query_param(query, "mine").unwrap_or_default());
    let until = Instant::now() + WAIT;
    loop {
        let here = here(ctx);
        let found = ctx.state.lock().unwrap_or_else(PoisonError::into_inner).other_eva_found;
        let version = 1 + u8::from(found);
        let mut news = json!({"version": version});
        if here["mark"] != mark.as_str() {
            news["here"] = here;
        }
        if seen != version.to_string() {
            news["computers"] = json!(other_evas::computers(found));
            news["ask_again_seconds"] = json!(180);
        }
        if news.as_object().is_some_and(|n| n.len() > 1) || Instant::now() >= until {
            return news;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn here(ctx: &ServerContext) -> Value {
    let work = ctx.work.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut rows, mut asks) = work.in_the_list();
    let work_archived = work.today().0.len() > rows.len();
    drop(work);
    let st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
    let mut waits = BTreeMap::new();
    for card in st.approvals.iter().filter(|a| a["status"] == "pending") {
        if card["kind"] == "harness_tool" {
            let payload: Value = card["action_payload_json"].as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
            waits.insert((text(&card["source_dot"]), text(&payload["thread_id"])), text(&card["title"]));
        } else {
            asks.push(json!({"kind":"card","agent":card["source_dot"],"id":card["id"],"title":card["title"],"text":""}));
        }
    }
    for b in &st.pending_questions {
        waits.insert((b["dot_id"].as_str().unwrap_or("eva").into(), text(&b["thread_id"])), text(&b["questions"][0]["prompt"]));
    }
    for chat in chats(&st).into_iter().filter(|t| t["archived_at"].is_null()) {
        let ask = waits.get(&(text(&chat["dot_id"]), text(&chat["id"])));
        if let Some(ask) = ask {
            asks.insert(0, json!({"kind":"chat","agent":chat["dot_id"],"id":chat["id"],"title":chat["title"],"text":ask}));
        }
        let mut row = json!({"kind":"chat","agent":chat["dot_id"],"id":chat["id"],"title":chat["title"],"project":"",
            "updated":chat["updated_at"],"said":chat["updated_at"],"state":if ask.is_some() { "needs_you" } else { "idle" }});
        if chat["project_id"].is_string() {
            row["project_id"] = chat["project_id"].clone();
        }
        rows.push(row);
    }
    rows.sort_by_key(|row| std::cmp::Reverse(text(&row["said"])));
    let archived = work_archived || st.threads.iter().any(|t| t["archived_at"].is_string());
    let used = json!({"routines": !st.routines.is_empty(), "agents": st.threads.iter().any(|t| t["dot_id"] != "eva"), "build": !st.factories.is_empty()});
    drop(st);
    let mut here = json!({"rows": rows, "more": 0, "asks": asks, "archived": archived, "used": used});
    let mut hash = DefaultHasher::new();
    here.to_string().hash(&mut hash);
    here["mark"] = json!(format!("{:016x}", hash.finish()));
    here
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// Every chat, with what was said before there were several with one agent.
fn chats(st: &PreviewState) -> Vec<Value> {
    let mut all = st.threads.clone();
    if let Some(last) = st.messages.iter().rfind(|m| m["dot_id"] == "eva" && m["thread_id"] == "") {
        all.push(json!({"dot_id":"eva","id":"","title":"Earlier messages","updated_at":last["created_at"],"archived_at":null}));
    }
    all
}

/// Chat links may name an archived conversation that is absent from the sidebar.
pub(super) fn references(ctx: &ServerContext, query: &str) -> Value {
    let id = query_param(query, "q").unwrap_or_default();
    let st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
    let mut found: Vec<_> = chats(&st).into_iter().filter(|chat| chat["id"] == id).collect();
    for chat in &mut found {
        chat["agent"] = chat["dot_id"].clone();
    }
    json!({ "chats": found, "sessions": [] })
}

/// `POST /api/search`.
pub(super) fn search(ctx: &ServerContext, body: &[u8]) -> Value {
    let sent: Value = serde_json::from_slice(body).unwrap_or_default();
    let words: Vec<String> = sent["q"].as_str().unwrap_or_default().split_whitespace().map(str::to_lowercase).collect();
    if words.concat().chars().count() < 2 {
        return json!({"found": [], "more": false});
    }
    let fits = |title: &Value, said: &str| {
        let both = format!("{}\n{said}", text(title)).to_lowercase();
        words.iter().all(|word| both.contains(word))
    };
    let any = |said: &str| words.iter().any(|word| said.to_lowercase().contains(word));
    let st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
    let mut found: Vec<Value> = chats(&st).into_iter().filter_map(|chat| {
        let hit = st.messages.iter().rfind(|m| {
            let said = m["content"].as_str().unwrap_or_default();
            m["dot_id"] == chat["dot_id"] && m["thread_id"] == chat["id"] && any(said) && fits(&chat["title"], said)
        });
        if hit.is_none() && chat["id"] != sent["q"] && !fits(&chat["title"], "") {
            return None;
        }
        let mut row = json!({"kind":"chat","agent":chat["dot_id"],"id":chat["id"],"title":chat["title"],"project":"",
            "archived":chat["archived_at"].is_string(),"at":chat["updated_at"],"line":""});
        if let Some(hit) = hit {
            row["at"] = hit["created_at"].clone();
            row["by"] = json!(if hit["sender"] == "user" { "you" } else { "eva" });
            row["line"] = json!(hit["content"].as_str().unwrap_or_default().lines().find(|line| any(line)).unwrap_or_default());
            row["message_id"] = hit["id"].clone();
        }
        Some(row)
    }).collect();
    drop(st);
    for mut row in ctx.work.lock().unwrap_or_else(PoisonError::into_inner).in_the_list().0 {
        if fits(&row["title"], "") {
            row["archived"] = json!(false);
            row["at"] = row["said"].clone();
            row["line"] = json!("");
            found.push(row);
        }
    }
    found.sort_by_key(|row| std::cmp::Reverse(text(&row["at"])));
    json!({"found": found, "more": false})
}
